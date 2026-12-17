//! This machine's pull requests in the app (see [`crate::prs`]): the inbox it shows beside
//! the chat and in the web UI, what the page asks of it, what its reviewers run on, and
//! `/prs` to go to it.

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::view::truncate_chars;
use super::{App, AppEvent};
use crate::prs::Desk;
use crate::prs::reviewer::{Job, Reviewer};
use crate::session::Entry;
use crate::web::{Replier, wire};

/// The inbox's colour.
pub(super) const PRS: Color = Color::LightMagenta;

/// What the panel lists, in the page's order: what the user watches first.
const PLACES: [(&str, &str, &str); 4] = [
    ("WATCHING", "watching", "○"),
    ("NEEDS YOU", "needs", "◆"),
    ("NEW", "new", "●"),
    ("OPEN", "open", "·"),
];

const BANNER_HEIGHT: u16 = 12;

impl App {
    /// Makes this session the machine's pull requests: opens the inbox, and starts looking
    /// at GitHub.
    pub fn set_prs(&mut self) -> Result<(), String> {
        let tx = self.tx.clone();
        let desk = Desk::open(move |said| {
            let _ = tx.send(AppEvent::Prs(said));
        })?;
        self.prs = Some(desk);
        Ok(())
    }

    pub fn is_prs(&self) -> bool {
        self.prs.is_some()
    }

    /// The inbox its tools work on. Its reviewers run on the session's backend and model as
    /// they are now.
    pub(super) fn prs_tools(&self) -> Option<Arc<Desk>> {
        let desk = self.prs.clone()?;
        let reviewer = Reviewer {
            backend: self.backend.clone(),
            model: self.settings.model.name.clone(),
            config: self.settings.turn_config(0),
            policy: self.permissions.lock().unwrap().clone(),
        };
        desk.set_run(Arc::new(move |job: Job, step| {
            reviewer.clone().run(job, step).boxed()
        }));
        Some(desk)
    }

    /// The inbox as the web UI shows it.
    pub(super) fn prs_view(&self) -> Option<wire::Prs> {
        self.prs.as_ref().map(|desk| desk.view())
    }

    /// Where each pull request's change can be read from this machine, for the code view.
    pub(super) fn prs_reviews(&self) -> Vec<(String, std::path::PathBuf, String)> {
        self.prs.as_ref().map(|d| d.reviews()).unwrap_or_default()
    }

    /// The inbox has something to say (`None` when it only changed, which a redraw shows).
    pub(super) fn on_prs(&mut self, said: Option<Result<String, String>>) {
        match said {
            Some(Ok(text)) => self.entries.push(Entry::Info(text)),
            Some(Err(text)) => self.entries.push(Entry::Error(text)),
            None => {}
        }
    }

    /// One thing the page asked of the inbox (see [`Desk::op`]). Resolves to the reply, its
    /// artifacts kept with `replier`'s to be asked for.
    pub fn prs_op(&self, seq: u64, request: Value, replier: Replier) -> BoxFuture<'static, Value> {
        let desk = self.prs_tools();
        async move {
            let Some(desk) = desk else {
                return json!({ "t": "prs_op", "seq": seq, "ok": false,
                               "error": "This session has no pull requests." });
            };
            match desk.op(&request).await {
                Ok((message, page)) => {
                    let page = page.map(|page| replier.drawn(page));
                    json!({ "t": "prs_op", "seq": seq, "ok": true, "message": message, "page": page })
                }
                Err(error) => json!({ "t": "prs_op", "seq": seq, "ok": false, "error": error }),
            }
        }
        .boxed()
    }

    /// `/prs`: goes to this machine's pull requests, starting the session that keeps them
    /// if it isn't running.
    pub(super) fn prs_command(&mut self) {
        if self.is_prs() {
            self.entries.push(Entry::Info(
                "These are your pull requests. Ask about them, or open one in /web; /sessions \
                 goes back to a session."
                    .into(),
            ));
            return;
        }
        #[cfg(unix)]
        {
            if !self.detachable {
                self.entries.push(Entry::Error(
                    "This session runs in this terminal (--foreground), so it can't switch. \
                     Leave it and run: tamale prs"
                        .into(),
                ));
                return;
            }
            if let Some(prs) = crate::background::running_prs() {
                self.switch_request = Some(prs);
                return;
            }
            self.entries
                .push(Entry::Info("Opening your pull requests…".into()));
            let tx = self.tx.clone();
            let (args, env) = self.prs_start();
            tokio::spawn(async move {
                let started = crate::background::client::start_prs(args, &env)
                    .await
                    .map_err(|e| format!("Couldn't open your pull requests: {e:#}"));
                let _ = tx.send(AppEvent::Started(started));
            });
        }
        #[cfg(not(unix))]
        self.entries.push(Entry::Error(
            "Your pull requests need background sessions, which this platform doesn't have.".into(),
        ));
    }

    /// What it's started with from this session: on this session's backend.
    #[cfg(unix)]
    pub(super) fn prs_start(&self) -> (Vec<String>, Vec<(&'static str, std::ffi::OsString)>) {
        let (backend, env) = crate::factory::backend_args(&self.backend);
        let mut args = vec!["prs".to_string()];
        args.extend(backend);
        (args, env)
    }

    /// Starts it for someone outside the session (`tamale web prs <id>`), as `/prs` typed
    /// here would. `reply` gets its id, the one running if there is one.
    #[cfg(unix)]
    pub fn start_prs_for(&self, reply: crate::background::FactoryReply) {
        if let Some(prs) = crate::background::running_prs() {
            let _ = reply.send(Ok(prs));
            return;
        }
        let (args, env) = self.prs_start();
        tokio::spawn(async move {
            let started = crate::background::client::start_prs(args, &env)
                .await
                .map_err(|e| format!("Couldn't open your pull requests: {e:#}"));
            let _ = reply.send(started);
        });
    }

    // ------------------------------------------------------------ in the terminal

    /// Its welcome, above an empty conversation.
    pub(super) fn prs_banner_height(&self, area: Rect) -> u16 {
        let started = self.entries.iter().any(|e| matches!(e, Entry::User(_)));
        match self.prs.is_none() || started || area.height < 20 {
            true => 0,
            false => BANNER_HEIGHT,
        }
    }

    pub(super) fn draw_prs_banner(&self, frame: &mut Frame, area: Rect) {
        let Some(desk) = self.prs.as_ref().filter(|_| !area.is_empty()) else {
            return;
        };
        let dim = Style::new().fg(Color::DarkGray);
        let quote = Style::new().fg(Color::Gray).italic();
        let lines = vec![
            Line::default(),
            Line::from(vec![
                Span::styled("t a m a l e", Style::new().fg(Color::White).bold()),
                Span::raw("   "),
                Span::styled("p u l l   r e q u e s t s", Style::new().fg(PRS).bold()),
            ]),
            Line::default(),
            Line::from(Span::styled(
                "/web opens the inbox: each one's change, its conversation and a reviewer to ask.",
                dim,
            )),
            Line::from(Span::styled(
                "It only reads from GitHub. Comments, approvals and merges are yours to do there.",
                dim,
            )),
            Line::default(),
            Line::from(Span::styled(desk.standing().0, Style::new().fg(PRS))),
            Line::default(),
            Line::from(Span::styled("“What needs me?”", quote)),
            Line::from(Span::styled("“Follow acme/api”", quote)),
        ];
        let lines: Vec<Line> = lines.into_iter().map(Line::centered).collect();
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// The inbox beside the chat, in the panel a factory has its board in.
    pub(super) fn draw_inbox(&self, frame: &mut Frame, area: Rect) {
        let Some(view) = self.prs_view() else { return };
        let dim = Style::new().fg(Color::DarkGray);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(dim)
            .title(Line::from(Span::styled(
                " Pull requests ",
                Style::new().fg(PRS).bold(),
            )));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let width = inner.width.saturating_sub(1) as usize;
        let mut lines: Vec<Line> = Vec::new();
        if let Some(problem) = &view.problem {
            lines.push(Line::from(Span::styled(
                truncate_chars(&format!(" {problem}"), width),
                Style::new().fg(Color::Red),
            )));
        }
        for (heading, place, mark) in PLACES {
            let pulls: Vec<&wire::Pull> = view.pulls.iter().filter(|p| p.place == place).collect();
            if pulls.is_empty() {
                continue;
            }
            let color = match place {
                "needs" => Color::LightRed,
                "new" => PRS,
                _ => Color::Gray,
            };
            lines.push(Line::from(vec![
                Span::styled(format!(" {heading} "), dim.add_modifier(Modifier::BOLD)),
                Span::styled(pulls.len().to_string(), dim),
            ]));
            for pull in pulls {
                let head = format!(" {mark} #{} ", pull.number);
                lines.push(Line::from(vec![
                    Span::styled(head.clone(), Style::new().fg(color)),
                    Span::styled(
                        truncate_chars(&pull.title, width.saturating_sub(head.width())),
                        Style::new().fg(Color::White),
                    ),
                ]));
                let why = match pull.calls.last().or(pull.news.last()) {
                    Some(news) if !news.who.is_empty() => format!(" · {} {}", news.who, news.kind),
                    Some(news) => format!(" · {}", news.kind),
                    None if pull.requested => " · review asked for".into(),
                    None => String::new(),
                };
                lines.push(Line::from(Span::styled(
                    truncate_chars(&format!("     {}{why}", pull.repo), width),
                    dim,
                )));
            }
        }
        if lines.is_empty() {
            let said = match view.checked {
                0 => " Looking at GitHub…",
                _ => " Nothing open that has to do with you.",
            };
            lines.push(Line::from(Span::styled(said, dim)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn prs_input_title(&self) -> Option<Line<'static>> {
        self.prs
            .as_ref()
            .map(|_| Line::from(Span::styled(" pull requests ", Style::new().fg(PRS).bold())))
    }
}
