//! The tamale factory in the app (see [`crate::factory`]): the board it shows beside the
//! chat and in the web UI, what the page's board asks of it, and `/factory` and `/dev` to
//! go to one or start the other.

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::view::truncate_chars;
use super::{App, AppEvent};
use crate::factory::Shop;
use crate::session::Entry;
use crate::web::wire;

/// The board panel's width, and the narrowest terminal that has room for it.
const PANEL_WIDTH: u16 = 44;
const PANEL_MIN_TERMINAL: u16 = 110;
/// The factory's colour.
pub(super) const FACTORY: Color = Color::LightBlue;

/// A factory's board and devs.
pub(super) struct FactoryState {
    shop: Arc<Shop>,
}

/// The columns, in the order the panel lists them: what needs the user first.
const COLUMNS: [(&str, &[&str]); 4] = [
    ("REVIEW", &["review"]),
    ("IN PROGRESS", &["working", "shipping", "failed", "ready"]),
    ("BACKLOG", &["backlog"]),
    ("DONE", &["done"]),
];

impl App {
    /// Makes this session the tamale factory: opens the board, and starts watching its devs.
    pub fn set_factory(&mut self) -> Result<(), String> {
        let tx = self.tx.clone();
        let shop = Shop::open(self.settings.hub.clone(), move |said| {
            let _ = tx.send(AppEvent::Factory(said));
        })?;
        self.factory = Some(FactoryState { shop });
        self.tell_factory_backend();
        Ok(())
    }

    /// The backend may have changed, or its sign-in: the devs the factory starts use it.
    pub(super) fn tell_factory_backend(&self) {
        if let Some(factory) = &self.factory {
            factory.shop.set_backend(&self.backend);
        }
    }

    /// Makes this session a factory over `shop`: a board somewhere of its own.
    #[cfg(test)]
    pub(super) fn set_factory_shop(&mut self, shop: Arc<Shop>) {
        self.factory = Some(FactoryState { shop });
    }

    pub fn is_factory(&self) -> bool {
        self.factory.is_some()
    }

    /// What the factory's tools work on.
    pub(super) fn factory_tools(&self) -> Option<Arc<Shop>> {
        self.factory.as_ref().map(|factory| factory.shop.clone())
    }

    /// The board as the web UI shows it.
    pub(super) fn factory_view(&self) -> Option<wire::Factory> {
        self.factory.as_ref().map(|factory| factory.shop.view())
    }

    /// Where each change in review can be read from this machine, for the code view.
    pub(super) fn factory_reviews(&self) -> Vec<(String, std::path::PathBuf, String)> {
        self.factory
            .as_ref()
            .map(|factory| factory.shop.reviews())
            .unwrap_or_default()
    }

    /// The board has something to say (`None` when it only changed, which a redraw shows).
    pub(super) fn on_factory(&mut self, said: Option<Result<String, String>>) {
        match said {
            Some(Ok(text)) => self.entries.push(Entry::Info(text)),
            Some(Err(text)) => self.entries.push(Entry::Error(text)),
            None => {}
        }
    }

    /// One thing the page's board asked for (see [`Shop::op`]). Resolves to the reply.
    pub fn factory_op(&self, seq: u64, request: Value) -> BoxFuture<'static, Value> {
        let Some(shop) = self.factory_tools() else {
            return async move {
                json!({ "t": "factory_op", "seq": seq, "ok": false,
                        "error": "This session isn't the factory." })
            }
            .boxed();
        };
        // A draft is the factory's model's to write, not the board's to do.
        if request["op"] == "draft" {
            let draft = self.draft_ticket(&shop, &request);
            return async move {
                match draft.await {
                    Ok(draft) => json!({ "t": "factory_op", "seq": seq, "ok": true,
                                         "message": "Drafted.", "draft": draft }),
                    Err(error) => {
                        json!({ "t": "factory_op", "seq": seq, "ok": false, "error": error })
                    }
                }
            }
            .boxed();
        }
        async move {
            match shop.op(&request).await {
                Ok(message) => {
                    json!({ "t": "factory_op", "seq": seq, "ok": true, "message": message })
                }
                Err(error) => json!({ "t": "factory_op", "seq": seq, "ok": false, "error": error }),
            }
        }
        .boxed()
    }

    /// Fills a ticket's form from a note of the user's (the page's `draft`): a run of its
    /// own on the factory's backend, apart from its conversation, which may read the
    /// ticket's repository when the form names one on this machine, and changes nothing.
    /// Nothing is written to the board: the fields go back to the form, for the user to
    /// change and save.
    fn draft_ticket(
        &self,
        shop: &Shop,
        request: &Value,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let note = request["blurb"].as_str().unwrap_or("").trim().to_string();
        if note.is_empty() {
            return async { Err("Say what the ticket is for, in a sentence or two.".to_string()) }
                .boxed();
        }
        if !self.backend.signed_in() || matches!(self.backend, crate::backend::Backend::Unset) {
            return async {
                Err("The factory has no backend to draft with: /backend picks one.".to_string())
            }
            .boxed();
        }
        let repo = crate::factory::draft::repository(request);
        let prompt = crate::factory::draft::prompt(&note, request, &shop.known(), repo.as_deref());
        let mut history = Vec::new();
        crate::agent::push_user_text(&mut history, prompt.clone());
        let turn = crate::backend::Turn {
            model: self.settings.model.name.clone(),
            history,
            prompt,
            thread: None,
            // A coding agent's instructions and tools, to read the repository with.
            config: self.settings.turn_config(0),
            workspace: crate::workspace::Workspace {
                cwd: repo.unwrap_or_else(|| self.workspace.cwd.clone()),
                additional_dirs: Vec::new(),
            },
        };
        let run = self.look_and_answer(turn);
        async move {
            match tokio::time::timeout(crate::factory::draft::TIMEOUT, run).await {
                Ok((reply, false)) => crate::factory::draft::parse(&reply),
                Ok((error, true)) => Err(format!("Couldn't draft the ticket: {error}")),
                Err(_) => Err("The draft took too long. Try a shorter note, or write it \
                     here."
                    .into()),
            }
        }
        .boxed()
    }

    /// `/factory`: goes to this machine's factory, starting it if it isn't running.
    pub(super) fn factory_command(&mut self) {
        if self.is_factory() {
            self.entries.push(Entry::Info(
                "This is the factory. Ask it to write tickets or start work; /sessions goes \
                 back to a session."
                    .into(),
            ));
            return;
        }
        #[cfg(unix)]
        {
            if !self.detachable {
                self.entries.push(Entry::Error(
                    "This session runs in this terminal (--foreground), so it can't switch. \
                     Leave it and run: tamale factory"
                        .into(),
                ));
                return;
            }
            if let Some(factory) = crate::background::running_factory() {
                self.switch_request = Some(factory);
                return;
            }
            self.entries
                .push(Entry::Info("🏭 Starting the tamale factory…".into()));
            let tx = self.tx.clone();
            let (args, env) = self.factory_start();
            tokio::spawn(async move {
                let started = crate::background::client::start_factory(args, &env)
                    .await
                    .map_err(|e| format!("Couldn't start the factory: {e:#}"));
                let _ = tx.send(AppEvent::Started(started));
            });
        }
        #[cfg(not(unix))]
        self.entries.push(Entry::Error(
            "The factory needs background sessions, which this platform doesn't have.".into(),
        ));
    }

    /// What the factory is started with from this session: on this session's backend,
    /// which may be one chosen here and in no setting (see `factory::backend_args`). The
    /// devs the factory starts then use it too.
    #[cfg(unix)]
    fn factory_start(&self) -> (Vec<String>, Vec<(&'static str, std::ffi::OsString)>) {
        let (backend, env) = crate::factory::backend_args(&self.backend);
        let mut args = vec!["factory".to_string()];
        args.extend(backend);
        (args, env)
    }

    /// Starts this machine's factory for someone outside the session (`tamale web factory
    /// <id>`, which the desktop app runs with the session it has on screen), as `/factory`
    /// typed here would: on this session's backend. `reply` gets the factory's id, the one
    /// running if there is one.
    #[cfg(unix)]
    pub fn start_factory_for(&self, reply: crate::background::FactoryReply) {
        if let Some(factory) = crate::background::running_factory() {
            let _ = reply.send(Ok(factory));
            return;
        }
        let (args, env) = self.factory_start();
        tokio::spawn(async move {
            let started = crate::background::client::start_factory(args, &env)
                .await
                .map_err(|e| format!("Couldn't start the factory: {e:#}"));
            let _ = reply.send(started);
        });
    }

    /// Starts a session on this machine for someone looking at this one from another (the
    /// desktop app there, through a hub): a new session in folder `dir`, which is on the
    /// hub from the start so that whoever asked can open it, or the machine's factory, the
    /// one running if there is one. Either is on this session's backend, as `/dev` and
    /// `/factory` typed here would have it. The answer is the session's number here and its
    /// id on the hub, or why there's none.
    pub fn web_start(&self, seq: u64, what: &str, dir: &str) -> BoxFuture<'static, Value> {
        let problem = move |why: String| json!({ "t": "start", "seq": seq, "error": why });
        #[cfg(unix)]
        {
            let started = move |started: Result<u32, String>| match started {
                Ok(id) => {
                    let sid = crate::background::status_of(id)
                        .map(|status| status.sid)
                        .unwrap_or_default();
                    json!({
                        "t": "start", "seq": seq,
                        "body": { "id": id, "sid": sid, "host": crate::web::hostname() },
                    })
                }
                Err(why) => problem(why),
            };
            match what {
                "factory" => {
                    if let Some(factory) = crate::background::running_factory() {
                        return futures::future::ready(started(Ok(factory))).boxed();
                    }
                    let (args, env) = self.factory_start();
                    async move {
                        started(
                            crate::background::client::start_factory(args, &env)
                                .await
                                .map_err(|e| format!("Couldn't start the factory: {e:#}")),
                        )
                    }
                    .boxed()
                }
                "prs" => {
                    if let Some(prs) = crate::background::running_prs() {
                        return futures::future::ready(started(Ok(prs))).boxed();
                    }
                    let (args, env) = self.prs_start();
                    async move {
                        started(
                            crate::background::client::start_prs(args, &env)
                                .await
                                .map_err(|e| format!("Couldn't open the pull requests: {e:#}")),
                        )
                    }
                    .boxed()
                }
                "session" => {
                    let dir = match start_folder(dir) {
                        Ok(dir) => dir,
                        Err(why) => return futures::future::ready(problem(why)).boxed(),
                    };
                    let (backend, env) = crate::factory::backend_args(&self.backend);
                    let mut args = vec!["--remote".to_string()];
                    args.extend(backend);
                    async move {
                        started(
                            crate::background::client::start_server_in(args, Some(&dir), &env)
                                .await
                                .map_err(|e| format!("Couldn't start a session: {e:#}")),
                        )
                    }
                    .boxed()
                }
                _ => futures::future::ready(problem(
                    "The tamale there doesn't know how to start that. Update it.".into(),
                ))
                .boxed(),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (what, dir);
            futures::future::ready(problem(
                "Starting a session from another machine needs background sessions, which \
                 that machine's platform doesn't have."
                    .into(),
            ))
            .boxed()
        }
    }

    /// `/dev [dir]`: starts a dev in `dir` (or here) and goes to it.
    pub(super) fn dev_command(&mut self, dir: &str) {
        #[cfg(unix)]
        {
            let dir = dir.trim();
            let dir = if dir.is_empty() {
                self.workspace.cwd.clone()
            } else {
                match std::env::var("HOME") {
                    Ok(home) if dir == "~" || dir.starts_with("~/") => {
                        std::path::PathBuf::from(format!("{home}{}", &dir[1..]))
                    }
                    _ => self.workspace.cwd.join(dir),
                }
            };
            if !dir.is_dir() {
                self.entries.push(Entry::Error(format!(
                    "There's no directory {}.",
                    dir.display()
                )));
                return;
            }
            self.entries.push(Entry::Info(format!(
                "Starting a dev in {}…",
                crate::factory::tilde(&dir)
            )));
            let tx = self.tx.clone();
            let detachable = self.detachable;
            // On this session's backend, which may be one chosen here and in no setting.
            let (backend, env) = crate::factory::backend_args(&self.backend);
            let mut args = vec!["dev".to_string()];
            args.extend(backend);
            tokio::spawn(async move {
                let started = crate::background::client::start_server_in(args, Some(&dir), &env)
                    .await
                    .map_err(|e| format!("Couldn't start a dev: {e:#}"));
                let _ = tx.send(match started {
                    // A session that can't leave its terminal says where the dev is.
                    Ok(id) if !detachable => AppEvent::Factory(Some(Ok(format!(
                        "Started a dev in {} (session {id}). `tamale attach {id}` opens it.",
                        crate::factory::tilde(&dir)
                    )))),
                    started => AppEvent::Started(started),
                });
            });
        }
        #[cfg(not(unix))]
        {
            let _ = dir;
            self.entries.push(Entry::Error(
                "Devs need background sessions, which this platform doesn't have.".into(),
            ));
        }
    }

    /// A session `/factory` or `/dev` started (its server's id), which the terminal goes
    /// to, or why it couldn't start.
    #[cfg(unix)]
    pub(super) fn on_started(&mut self, started: Result<u32, String>) {
        match started {
            Ok(id) => {
                // For whoever asked from a page, which doesn't go anywhere: where it is.
                self.entries.push(Entry::Info(format!(
                    "Started session {id}. It's in /sessions, and `tamale attach {id}` opens it."
                )));
                self.switch_request = Some(id);
            }
            Err(e) => self.entries.push(Entry::Error(e)),
        }
    }

    /// The factory's welcome, above an empty conversation.
    pub(super) fn factory_banner_height(&self, area: Rect) -> u16 {
        let started = self.entries.iter().any(|e| matches!(e, Entry::User(_)));
        if self.factory.is_none() || started || area.height < 20 {
            0
        } else {
            BANNER_HEIGHT.min(area.height / 2 + 4)
        }
    }

    pub(super) fn draw_factory_banner(&self, frame: &mut Frame, area: Rect) {
        let Some(view) = self.factory_view().filter(|_| !area.is_empty()) else {
            return;
        };
        let dim = Style::new().fg(Color::DarkGray);
        let wall = Style::new().fg(FACTORY);
        let mut lines = vec![
            Line::default(),
            Line::from(Span::styled("  ▄   ▄   ▄ ", dim)),
            Line::from(Span::styled("█▄█▄▄▄█▄▄▄█▄█", wall)),
            Line::from(Span::styled("█ ▪ ▪ ▪ ▪ ▪ █", wall)),
            Line::from(Span::styled("▀▀▀▀▀▀▀▀▀▀▀▀▀", wall)),
            Line::default(),
            Line::from(vec![
                Span::styled("t a m a l e", Style::new().fg(Color::White).bold()),
                Span::raw("   "),
                Span::styled("f a c t o r y", Style::new().fg(FACTORY).bold()),
            ]),
            Line::from(Span::styled(
                "Write tickets, hand them to devs, and give the go or the no go.",
                dim,
            )),
            Line::default(),
            Line::from(board_summary(&view)),
            Line::default(),
        ];
        let widest = IDEAS.iter().map(|idea| idea.width() + 2).max().unwrap_or(0);
        for (i, idea) in IDEAS.iter().enumerate() {
            let idea = format!("“{idea}”");
            let pad = widest - idea.width();
            lines.push(Line::from(vec![
                Span::styled(if i == 0 { "try  " } else { "     " }, dim),
                Span::styled(idea, Style::new().fg(Color::Gray).italic()),
                Span::raw(" ".repeat(pad)),
            ]));
        }
        let lines: Vec<Line> = lines.into_iter().map(Line::centered).collect();
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// Splits the chat's area for the board panel (or the inbox's, see `prs`), on a terminal wide enough for it.
    pub(super) fn factory_panel_split(&self, area: Rect, full_width: u16) -> (Rect, Option<Rect>) {
        if (self.factory.is_none() && !self.is_prs()) || full_width < PANEL_MIN_TERMINAL {
            return (area, None);
        }
        let [chat, _gap, panel] = Layout::horizontal([
            Constraint::Min(40),
            Constraint::Length(1),
            Constraint::Length(PANEL_WIDTH),
        ])
        .areas(area);
        (chat, Some(panel))
    }

    pub(super) fn draw_board(&self, frame: &mut Frame, area: Rect) {
        let Some(view) = self.factory_view() else {
            return;
        };
        let n = view.tickets.len();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::DarkGray))
            .title(Line::from(vec![
                Span::raw(" 🏭 "),
                Span::styled("Board ", Style::new().fg(FACTORY).bold()),
            ]))
            .title_bottom(
                Line::from(Span::styled(
                    format!(
                        " {n} ticket{} · {} dev{} ",
                        if n == 1 { "" } else { "s" },
                        view.devs.len(),
                        if view.devs.len() == 1 { "" } else { "s" }
                    ),
                    Style::new().fg(Color::DarkGray),
                ))
                .right_aligned(),
            );
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let width = inner.width.saturating_sub(1) as usize;
        let dim = Style::new().fg(Color::DarkGray);
        let mut lines: Vec<Line> = Vec::new();
        if view.tickets.is_empty() {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                " No tickets yet. Ask for some, or open",
                dim,
            )));
            lines.push(Line::from(Span::styled(" /web for the board itself.", dim)));
        }
        for (heading, statuses) in &COLUMNS {
            let tickets: Vec<&wire::Ticket> = statuses
                .iter()
                .flat_map(|status| view.tickets.iter().filter(move |t| t.status == *status))
                .collect();
            if tickets.is_empty() {
                continue;
            }
            lines.push(Line::from(vec![
                Span::styled(format!(" {heading} "), dim.add_modifier(Modifier::BOLD)),
                Span::styled(tickets.len().to_string(), dim),
            ]));
            // The done pile only shows its latest.
            let shown = if *heading == "DONE" { 3 } else { tickets.len() };
            for ticket in tickets.iter().rev().take(shown).rev() {
                let (mark, color) = match ticket.status.as_str() {
                    "review" => ("◆", Color::LightRed),
                    "working" => ("◉", Color::Yellow),
                    "shipping" => ("▲", Color::Cyan),
                    "failed" => ("✗", Color::Red),
                    "done" => ("✓", Color::Green),
                    "ready" => ("○", Color::White),
                    _ => ("·", Color::DarkGray),
                };
                let head = format!(" {mark} {} ", ticket.id);
                lines.push(Line::from(vec![
                    Span::styled(head.clone(), Style::new().fg(color)),
                    Span::styled(
                        truncate_chars(&ticket.title, width.saturating_sub(head.width())),
                        Style::new().fg(Color::White),
                    ),
                ]));
                // One that's lined up for its dev says where in the line.
                let queued = view.devs.iter().find_map(|dev| {
                    let at = dev.queue.iter().position(|id| *id == ticket.id)?;
                    Some(if dev.held.is_empty() {
                        format!(" · queued #{}", at + 1)
                    } else {
                        format!(" · queued #{}, on hold", at + 1)
                    })
                });
                let who = match ticket.dev.as_str() {
                    "" => "unassigned".to_string(),
                    dev => format!("{dev}{}", queued.unwrap_or_default()),
                };
                let round = if ticket.round > 1 {
                    format!(" · round {}", ticket.round)
                } else {
                    String::new()
                };
                let note = if ticket.note.is_empty() || ticket.status == "backlog" {
                    String::new()
                } else {
                    format!(" · {}", ticket.note.lines().next().unwrap_or(""))
                };
                if ticket.status != "backlog" && ticket.status != "done" {
                    lines.push(Line::from(Span::styled(
                        truncate_chars(&format!("     {who}{round}{note}"), width),
                        dim,
                    )));
                }
            }
            if tickets.len() > shown {
                lines.push(Line::from(Span::styled(
                    format!("     and {} earlier", tickets.len() - shown),
                    dim,
                )));
            }
            lines.push(Line::default());
        }
        if !view.devs.is_empty() {
            lines.push(Line::from(Span::styled(
                " DEVS ",
                dim.add_modifier(Modifier::BOLD),
            )));
        }
        for dev in &view.devs {
            let (mark, color) = match dev.state.as_str() {
                "working" => ("◉", Color::Yellow),
                "approval" => ("◆", Color::LightRed),
                "idle" => ("●", Color::Green),
                _ => ("○", Color::DarkGray),
            };
            let doing = match (dev.state.as_str(), dev.ticket.as_str()) {
                ("offline", _) => "offline".to_string(),
                ("approval", _) => "needs you".to_string(),
                (_, "") => "free".to_string(),
                (_, ticket) => format!("{ticket} {}", dev.phase),
            };
            let head = format!(" {mark} {} ", dev.id);
            let rest = format!("{} · {doing}", dev.name);
            lines.push(Line::from(vec![
                Span::styled(head.clone(), Style::new().fg(color)),
                Span::styled(
                    truncate_chars(&rest, width.saturating_sub(head.width())),
                    Style::new().fg(Color::Gray),
                ),
            ]));
            // What it takes next, in order; and why it isn't, if it's on hold.
            if !dev.queue.is_empty() || !dev.held.is_empty() {
                let next = match dev.queue.len() {
                    0 => "nothing queued".to_string(),
                    _ => format!("next: {}", dev.queue.join(" → ")),
                };
                let held = match dev.held.as_str() {
                    "" => String::new(),
                    _ if dev.paused => " · paused".to_string(),
                    why => format!(" · on hold: {}", why.trim_end_matches('.')),
                };
                lines.push(Line::from(Span::styled(
                    truncate_chars(&format!("     {next}{held}"), width),
                    if dev.held.is_empty() {
                        dim
                    } else {
                        Style::new().fg(Color::Yellow)
                    },
                )));
            }
        }
        if !view.available.is_empty() {
            let n = view.available.len();
            lines.push(Line::from(Span::styled(
                format!(
                    " {n} dev session{} could join the board",
                    if n == 1 { "" } else { "s" }
                ),
                dim,
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// The input box's title in a factory.
    pub(super) fn factory_input_title(&self) -> Option<Line<'static>> {
        self.factory.as_ref().map(|_| {
            Line::from(vec![
                Span::raw(" 🏭 "),
                Span::styled("factory ", Style::new().fg(FACTORY).bold()),
            ])
        })
    }
}

const BANNER_HEIGHT: u16 = 16;

/// What the welcome suggests asking.
const IDEAS: [&str; 3] = [
    "Write tickets for adding rate limits to the search API",
    "What needs me right now?",
    "Start a dev in ~/dev/api and give it T-1",
];

fn board_summary(view: &wire::Factory) -> Vec<Span<'static>> {
    let count = |status: &str| view.tickets.iter().filter(|t| t.status == status).count();
    let n = view.tickets.len();
    let dim = Style::new().fg(Color::DarkGray);
    if n == 0 {
        return vec![Span::styled("No tickets on the board yet.", dim)];
    }
    let mut spans = vec![Span::styled(
        format!("{n} ticket{}", if n == 1 { "" } else { "s" }),
        Style::new().fg(Color::White).bold(),
    )];
    for (status, label, color) in [
        ("review", "in review", Color::LightRed),
        ("working", "working", Color::Yellow),
        ("shipping", "shipping", Color::Cyan),
        ("failed", "failed", Color::Red),
        ("ready", "ready", Color::White),
        ("done", "done", Color::Green),
    ] {
        let k = count(status);
        if k > 0 {
            spans.push(Span::styled("  ·  ", dim));
            spans.push(Span::styled(format!("{k} {label}"), Style::new().fg(color)));
        }
    }
    spans
}

/// The folder a session asked for from another machine starts in: typed there, so it's
/// read as a whole path here, from the home directory (`~/…`) or the root.
#[cfg(unix)]
fn start_folder(typed: &str) -> Result<std::path::PathBuf, String> {
    let typed = typed.trim();
    let home = std::env::var("HOME").ok().filter(|home| !home.is_empty());
    let dir = match (typed, home) {
        ("~", Some(home)) => std::path::PathBuf::from(home),
        (typed, Some(home)) if typed.starts_with("~/") => {
            std::path::PathBuf::from(home).join(&typed[2..])
        }
        (typed, _) if typed.starts_with('/') => std::path::PathBuf::from(typed),
        _ => {
            return Err(format!(
                "A folder on {} starts with ~ or /.",
                crate::web::hostname()
            ));
        }
    };
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!(
            "There's no folder {typed} on {}.",
            crate::web::hostname()
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::start_folder;

    #[test]
    fn a_session_asked_for_from_another_machine_starts_in_a_folder_that_is_there() {
        let Ok(home) = std::env::var("HOME") else {
            return;
        };
        if !std::path::Path::new(&home).is_dir() {
            return;
        }
        assert_eq!(start_folder("~").unwrap(), std::path::PathBuf::from(&home));
        assert_eq!(start_folder(" / ").unwrap(), std::path::PathBuf::from("/"));
        // A path from wherever the asked session happens to be would mean nothing there.
        assert!(
            start_folder("dev/api")
                .unwrap_err()
                .contains("starts with ~ or /")
        );
        assert!(start_folder("").unwrap_err().contains("starts with ~ or /"));
        let missing = start_folder("~/no/such/folder/here").unwrap_err();
        assert!(
            missing.contains("There's no folder ~/no/such/folder/here"),
            "{missing}"
        );
    }
}
