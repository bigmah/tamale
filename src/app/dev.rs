//! Being a dev (see [`crate::dev`]): where it is with its ticket, the tickets and verdicts
//! it's sent, and what it shows of that above the prompt.

use std::path::PathBuf;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::App;
use super::view::truncate_chars;
use crate::dev::{self, Note, Phase};
use crate::session::Entry;
use crate::web::wire;

/// The dev's colour.
pub(super) const DEV: Color = Color::LightGreen;

/// Where a dev is with its ticket.
#[derive(Default)]
pub(super) struct DevState {
    /// The ticket's id on a factory's board; empty for work typed in here.
    ticket: String,
    title: String,
    phase: Phase,
    /// Which worker this is for the ticket: one more after each no go.
    round: u32,
    /// The latest worker's branch and worktree, and the commit the ticket's work began at.
    branch: String,
    worktree: Option<PathBuf>,
    base: String,
    /// What's up for review, or how the ticket ended.
    headline: String,
    /// The review: the reply that ended the turn it was put up in.
    review: String,
    /// The work was put up for review this turn, and the reply that ends it is the review.
    review_due: bool,
    /// Whether the ticket came from a factory, which shows its review in a page.
    from_factory: bool,
}

impl App {
    /// Makes this session a dev.
    pub fn set_dev(&mut self) {
        self.dev = Some(DevState::default());
    }

    pub fn is_dev(&self) -> bool {
        self.dev.is_some()
    }

    /// The conversation was cleared, and a dev's ticket went with it.
    pub(super) fn forget_ticket(&mut self) {
        if let Some(state) = &mut self.dev {
            *state = DevState::default();
        }
    }

    /// Whether replies are written for a page because a factory shows them in one: a
    /// ticket of its is being worked.
    pub(super) fn writes_for_factory(&self) -> bool {
        self.dev
            .as_ref()
            .is_some_and(|dev| dev.from_factory && dev.phase.busy())
    }

    /// A factory sent a ticket: the dev starts on it, unless it has another.
    pub fn take_ticket(&mut self, id: String, title: String, text: String) {
        let Some(state) = &mut self.dev else {
            self.entries.push(Entry::Error(format!(
                "A factory sent ticket {id}, but this session isn't a dev. `tamale dev` starts one."
            )));
            return;
        };
        if state.phase.busy() && state.ticket != id {
            self.entries.push(Entry::Error(format!(
                "A factory sent ticket {id}, but this dev is still on {} ({}).",
                state.name(),
                state.phase.as_str()
            )));
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        *state = DevState {
            ticket: id,
            title,
            phase: Phase::Working,
            from_factory: true,
            ..DevState::default()
        };
        self.plain_prompts = false;
        self.scroll_back = 0;
        if self.is_running() {
            // Whatever it was doing, the ticket comes next.
            self.queued.lock().unwrap().push(text);
        } else {
            self.send_user_prompt(text);
        }
    }

    /// A worker started: the ticket is being worked, in another round if it was before.
    pub(super) fn on_worker_started(&mut self, branch: String, worktree: PathBuf, base: String) {
        let asked = self.last_prompt();
        let Some(state) = &mut self.dev else {
            return;
        };
        if !state.phase.busy() {
            // Work typed in here rather than sent as a ticket: called what was asked.
            *state = DevState {
                title: asked,
                ..DevState::default()
            };
        }
        state.phase = Phase::Working;
        state.round += 1;
        if state.round == 1 {
            state.base = base;
        }
        state.branch = branch;
        state.worktree = Some(worktree);
        state.headline.clear();
        state.review.clear();
        state.review_due = false;
    }

    /// One of the dev's own tools ran.
    pub(super) fn on_dev_note(&mut self, note: Note) {
        let asked = self.last_prompt();
        let Some(state) = &mut self.dev else {
            return;
        };
        match note {
            Note::Review { headline } => {
                if !state.phase.busy() {
                    *state = DevState {
                        title: asked,
                        ..DevState::default()
                    };
                }
                state.round = state.round.max(1);
                state.phase = Phase::Review;
                state.headline = headline;
                state.review.clear();
                state.review_due = true;
            }
            Note::Finished { shipped, notes } => {
                state.phase = if shipped {
                    Phase::Shipped
                } else {
                    Phase::Failed
                };
                state.headline = notes;
                state.review_due = false;
            }
        }
    }

    /// The dev's turn is over. If it put work up for review, what it said last is the review.
    pub(super) fn dev_turn_ended(&mut self) {
        if !self.dev.as_ref().is_some_and(|state| state.review_due) {
            return;
        }
        let review = self.last_reply();
        if let Some(state) = &mut self.dev {
            state.review_due = false;
            state.review = if review.trim().is_empty() {
                state.headline.clone()
            } else {
                review
            };
        }
        self.save_session();
    }

    /// The user's verdict on what's up for review, from the page's buttons, `/go` and
    /// `/nogo`, or a factory: a go ships it, a no go sends it back with `feedback`.
    pub fn verdict(&mut self, go: bool, feedback: &str) {
        let Some(state) = &mut self.dev else {
            self.entries.push(Entry::Error(
                "Only a dev takes a verdict. `tamale dev` starts one.".into(),
            ));
            return;
        };
        if state.phase != Phase::Review {
            self.entries.push(Entry::Error(
                "Nothing is up for review, so there's nothing to give a verdict on.".into(),
            ));
            return;
        }
        let (shown, mut prompt) = if go {
            state.phase = Phase::Shipping;
            (dev::GO_SHOWN.to_string(), dev::GO_PROMPT.to_string())
        } else {
            state.phase = Phase::Working;
            (dev::no_go_shown(feedback), dev::no_go_prompt(feedback))
        };
        if state.from_factory {
            self.plain_prompts = false;
        }
        self.scroll_back = 0;
        if self.is_running() {
            // It's answering a question about the review: the verdict comes next.
            self.queued.lock().unwrap().push(prompt);
            return;
        }
        if self.writes_for_web() {
            prompt.push_str(crate::web::ARTIFACT_PROMPT);
        }
        self.send_prompt_as(shown, prompt);
    }

    /// Where the dev is with its ticket, as its page and a factory are told.
    pub(super) fn dev_view(&self) -> Option<wire::Dev> {
        self.dev.as_ref().map(DevState::wire)
    }

    /// The dev's state as saved with its session.
    pub(super) fn saved_dev(&self) -> Option<wire::Dev> {
        self.dev
            .as_ref()
            .filter(|state| state.phase != Phase::Idle)
            .map(DevState::wire)
    }

    /// Brings back a resumed session's ticket, where a dev resumes it.
    pub(super) fn restore_dev(&mut self, saved: Option<wire::Dev>) {
        let (Some(state), Some(saved)) = (&mut self.dev, saved) else {
            return;
        };
        *state = DevState {
            from_factory: !saved.ticket.is_empty(),
            ticket: saved.ticket,
            title: saved.title,
            phase: Phase::parse(&saved.phase),
            round: saved.round,
            branch: saved.branch,
            worktree: Some(PathBuf::from(saved.worktree)).filter(|p| !p.as_os_str().is_empty()),
            base: saved.base,
            headline: saved.headline,
            review: saved.review,
            review_due: false,
        };
        if state.phase.busy() {
            let line = format!(
                "Back on {} ({}).",
                state.name(),
                match state.phase {
                    Phase::Review => "up for review: /go ships it, /nogo <feedback> sends it back",
                    Phase::Shipping => "it was a go; say so again to carry on shipping",
                    _ => "the work was under way; say to carry on",
                }
            );
            self.entries.push(Entry::Info(line));
        }
    }

    /// The change under review, where the code view reads it: the worker's worktree, and
    /// the commit the ticket's work began at.
    pub(super) fn dev_review_root(&self) -> Option<(PathBuf, String)> {
        let state = self.dev.as_ref()?;
        let worktree = state.worktree.as_ref()?;
        (state.phase.busy() && !state.base.is_empty() && worktree.is_dir())
            .then(|| (worktree.clone(), state.base.clone()))
    }

    /// What the user last asked for, in a line.
    fn last_prompt(&self) -> String {
        self.entries
            .iter()
            .rev()
            .find_map(|e| match e {
                Entry::User(text) => Some(truncate_chars(text.lines().next().unwrap_or(""), 80)),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// What the agent said last, since the user last spoke.
    fn last_reply(&self) -> String {
        self.entries
            .iter()
            .rev()
            .take_while(|e| !matches!(e, Entry::User(_)))
            .find_map(|e| match e {
                Entry::Assistant(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// `/go` and `/nogo <feedback>`.
    pub(super) fn verdict_command(&mut self, go: bool, feedback: &str) {
        if !go && feedback.trim().is_empty() {
            self.entries.push(Entry::Error(
                "A no go needs feedback: /nogo <what should change>".into(),
            ));
            return;
        }
        self.verdict(go, feedback);
    }

    /// The line above the prompt in a dev with a ticket: 1 row, or none.
    pub(super) fn dev_line_height(&self) -> u16 {
        self.dev
            .as_ref()
            .is_some_and(|state| state.phase != Phase::Idle) as u16
    }

    pub(super) fn draw_dev_line(&self, frame: &mut Frame, area: Rect) {
        let Some(state) = self.dev.as_ref().filter(|_| !area.is_empty()) else {
            return;
        };
        let dim = Style::new().fg(Color::DarkGray);
        let (mark, color, label) = match state.phase {
            Phase::Idle => return,
            Phase::Working => ("◉", Color::Yellow, "working"),
            Phase::Review => ("◆", Color::LightRed, "up for review"),
            Phase::Shipping => ("▲", Color::Cyan, "shipping"),
            Phase::Shipped => ("✓", Color::Green, "shipped"),
            Phase::Failed => ("✗", Color::Red, "failed"),
        };
        let mut spans = vec![
            Span::styled(format!(" {mark} "), Style::new().fg(color)),
            Span::styled(state.name(), Style::new().fg(Color::White).bold()),
            Span::styled(format!("  {label}"), Style::new().fg(color)),
        ];
        if state.round > 1 {
            spans.push(Span::styled(format!(" · round {}", state.round), dim));
        }
        let rest = match state.phase {
            Phase::Review => "  /go ships it · /nogo <feedback> sends it back".to_string(),
            _ if !state.headline.is_empty() => format!("  {}", state.headline),
            _ if !state.branch.is_empty() => format!("  {}", state.branch),
            _ => String::new(),
        };
        let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let room = (area.width as usize).saturating_sub(used);
        spans.push(Span::styled(truncate_chars(&rest, room), dim));
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    /// The input box's title in a dev.
    pub(super) fn dev_input_title(&self) -> Option<Line<'static>> {
        self.dev.as_ref().map(|_| {
            Line::from(vec![
                Span::raw(" 🫔 "),
                Span::styled("dev ", Style::new().fg(DEV).bold()),
            ])
        })
    }
}

impl DevState {
    /// What the ticket is called: its id and title, or just what was asked.
    fn name(&self) -> String {
        match (self.ticket.as_str(), self.title.as_str()) {
            ("", "") => "its work".into(),
            ("", title) => format!("“{title}”"),
            (id, "") => id.to_string(),
            (id, title) => format!("{id} “{title}”"),
        }
    }

    fn wire(&self) -> wire::Dev {
        wire::Dev {
            ticket: self.ticket.clone(),
            title: self.title.clone(),
            phase: self.phase.as_str().into(),
            round: self.round,
            branch: self.branch.clone(),
            worktree: self
                .worktree
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            base: self.base.clone(),
            headline: self.headline.clone(),
            review: self.review.clone(),
        }
    }
}
