//! Being a dev (see [`crate::dev`]): where it is with its ticket, the tickets and verdicts
//! it's sent, and what it shows of that above the prompt.

use std::path::{Path, PathBuf};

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
    /// Whether the ticket ships without the user's review, as its factory said handing it
    /// over: the dev goes from its review straight to shipping, and is never in `Review`.
    skip_review: bool,
    /// The ticket is done with, and its conversation goes once the dev has said its last
    /// about it: the next ticket starts from a clear one.
    clear_due: bool,
    /// A ticket that arrived before then. It starts once the conversation is clear.
    held: Option<Held>,
    /// Its factory took the ticket back before it was done, so the dev is free of it.
    taken_back: bool,
}

/// A ticket as a factory sends it.
struct Held {
    id: String,
    title: String,
    text: String,
    skip_review: bool,
    left: Option<wire::Left>,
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
    /// ticket of its is being worked, or failed and may be picked up again from here.
    pub(super) fn writes_for_factory(&self) -> bool {
        self.dev
            .as_ref()
            .is_some_and(|dev| dev.from_factory && (dev.phase.busy() || dev.failed_here()))
    }

    /// A factory sent a ticket: the dev starts on it, unless it has another. With
    /// `skip_review` the ticket ships without the user's review (see
    /// [`Self::dev_turn_ended`]). One that was started before comes with what that `left`,
    /// and goes on from there: its rounds are counted on, and the change is still all of it
    /// since the ticket began.
    pub fn take_ticket(
        &mut self,
        id: String,
        title: String,
        text: String,
        skip_review: bool,
        left: Option<wire::Left>,
    ) {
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
        // A ticket starts from a clear conversation, not from the last one's: that one
        // shipped here, or failed and was left, or was taken back. (The one that failed or
        // was taken back, sent again, is picked up where it was left.)
        let stale = state.clear_due
            || match state.phase {
                Phase::Shipped => true,
                Phase::Failed => state.ticket != id,
                Phase::Idle => state.taken_back && state.ticket != id,
                _ => false,
            };
        if stale && self.task.is_some() {
            // It's still saying how the last one ended: this one waits for that.
            state.clear_due = true;
            state.held = Some(Held {
                id,
                title,
                text,
                skip_review,
                left,
            });
            return;
        }
        if stale && self.has_conversation() {
            self.clear_after_ticket();
        }
        let left = left.unwrap_or_default();
        // Its branch and worktree are only this dev's to go on with in the same repository.
        let worktree = PathBuf::from(&left.worktree);
        let ours = crate::worker::repository_of(&worktree).is_some_and(|repo| {
            let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            real(&self.workspace.cwd).starts_with(real(repo))
        });
        let Some(state) = &mut self.dev else { return };
        *state = DevState {
            ticket: id,
            title,
            phase: Phase::Working,
            round: left.round,
            from_factory: true,
            skip_review,
            ..DevState::default()
        };
        if ours {
            state.branch = left.branch;
            state.worktree = Some(worktree);
            state.base = left.base;
        }
        self.plain_prompts = false;
        self.scroll_back = 0;
        if self.is_running() {
            // Whatever it was doing, the ticket comes next.
            self.queued.lock().unwrap().push(text);
        } else {
            self.send_user_prompt(text);
        }
    }

    /// Its factory took ticket `id` back (it stops the dev's turn itself): the dev is free
    /// of it, and takes another. The conversation stays, to be picked up in if this ticket
    /// is sent again; another one starts from a clear one.
    pub fn ticket_taken_back(&mut self, id: &str) {
        let Some(state) = &mut self.dev else { return };
        if !state.from_factory || state.ticket != id || !state.phase.busy() {
            return;
        }
        state.phase = Phase::Idle;
        state.taken_back = true;
        state.review_due = false;
        let name = state.name();
        self.entries.push(Entry::Info(format!(
            "The factory took {name} back: this dev is free for another ticket."
        )));
        self.save_session();
    }

    /// A worker started: the ticket is being worked, in another round if it was before.
    pub(super) fn on_worker_started(&mut self, branch: String, worktree: PathBuf, base: String) {
        let asked = self.last_prompt();
        let Some(state) = &mut self.dev else {
            return;
        };
        if !state.phase.busy() && !state.failed_here() {
            state.typed(asked);
        }
        state.phase = Phase::Working;
        state.round += 1;
        if state.round == 1 || state.base.is_empty() {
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
            // Told to ship with no review to wait for, it's shipping: putting the work up
            // again changes nothing, and doesn't have it told to ship a second time.
            Note::Review { .. } if state.skip_review && state.phase == Phase::Shipping => {}
            Note::Review { headline } => {
                if !state.phase.busy() && !state.failed_here() {
                    state.typed(asked);
                }
                state.round = state.round.max(1);
                // What the repository is on may have moved, and been brought into the work.
                if let Some(worktree) = &state.worktree
                    && let Some(base) =
                        crate::worker::begins_at(&self.workspace.cwd, worktree, &state.base)
                {
                    state.base = base;
                }
                // One that ships without review isn't up for one: it stays at work while
                // the review is written, and ships when the turn ends.
                state.phase = if state.skip_review {
                    Phase::Working
                } else {
                    Phase::Review
                };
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
                // One that failed keeps its conversation, which says what went wrong, until
                // the dev is given something else.
                state.clear_due = shipped;
            }
        }
    }

    /// The ticket a dev has, by its title: what a list of sessions calls the dev while it
    /// has one.
    pub(super) fn dev_ticket_title(&self) -> Option<String> {
        let state = self.dev.as_ref()?;
        let on_it = matches!(
            state.phase,
            Phase::Working | Phase::Review | Phase::Shipping
        );
        (on_it && !state.title.trim().is_empty())
            .then(|| state.title.trim().chars().take(80).collect())
    }

    /// Where a dev stands, for a list of sessions: its ticket and how far it is, and
    /// whether it waits for the user's verdict.
    pub(super) fn dev_standing(&self) -> Option<(String, bool)> {
        let state = self.dev.as_ref()?;
        let ticket = state.ticket.as_str();
        let with = |what: &str, own: &str| match ticket {
            "" => own.to_string(),
            ticket => format!("{ticket} · {what}"),
        };
        Some(match state.phase {
            Phase::Idle => ("Free".into(), false),
            Phase::Working => (with("working", "Working"), false),
            Phase::Review => match ticket {
                "" => ("Your verdict".into(), true),
                ticket => (format!("Your verdict · {ticket}"), true),
            },
            Phase::Shipping => (with("shipping", "Shipping"), false),
            // It's done with it, and takes the next.
            Phase::Shipped => match ticket {
                "" => ("Free".into(), false),
                ticket => (format!("Free · shipped {ticket}"), false),
            },
            Phase::Failed => (with("failed", "Failed"), false),
        })
    }

    /// The dev's turn is over. If it put work up for review, what it said last is the review.
    ///
    /// A ticket that ships without review goes on to shipping from here, with no verdict to
    /// wait for: the go is put where the next thing said to the dev is taken from. Only when
    /// the turn `finished`, though: one that was interrupted (the ticket taken back, Esc) or
    /// that broke off leaves the ticket at work with nothing shipped, for the dev to be told
    /// to carry on, which has it put the work up again.
    pub(super) fn dev_turn_ended(&mut self, finished: bool) {
        if !self.dev.as_ref().is_some_and(|state| state.review_due) {
            return;
        }
        let review = self.last_reply();
        let mut ship = false;
        if let Some(state) = &mut self.dev {
            state.review_due = false;
            if state.skip_review && !finished {
                state.headline.clear();
            } else {
                state.review = if review.trim().is_empty() {
                    state.headline.clone()
                } else {
                    review
                };
                ship = state.skip_review;
            }
            if ship {
                state.phase = Phase::Shipping;
            }
        }
        if ship {
            // Before anything typed meanwhile: it's what the turn was for.
            self.queued
                .lock()
                .unwrap()
                .insert(0, dev::SHIP_UNREVIEWED_PROMPT.to_string());
        }
        self.save_session();
    }

    /// The dev has nothing more to say, and nothing more was asked of it. If its ticket is
    /// done with, the conversation is cleared (as `/clear` does, so it stays saved), and a
    /// ticket that was waiting for that starts.
    pub(super) fn dev_went_idle(&mut self) {
        let due = |state: &DevState| state.clear_due && !state.phase.busy();
        if self.is_running() || !self.dev.as_ref().is_some_and(due) {
            return;
        }
        let held = self.dev.as_mut().and_then(|state| state.held.take());
        self.clear_after_ticket();
        if let Some(Held {
            id,
            title,
            text,
            skip_review,
            left,
        }) = held
        {
            self.take_ticket(id, title, text, skip_review, left);
        }
    }

    /// Clears the conversation of a ticket that's done with, and says how the ticket ended
    /// in what's left. Where the dev is with it stays, for its page and a factory to read.
    fn clear_after_ticket(&mut self) {
        let Some(state) = &mut self.dev else { return };
        state.clear_due = false;
        let how = match state.phase {
            Phase::Shipped => "shipped",
            Phase::Failed => "failed",
            Phase::Idle if state.taken_back => "was taken back",
            _ => "is closed",
        };
        let mut line = format!("{} {how}", state.name());
        let notes = state.headline.trim().trim_end_matches('.');
        if !notes.is_empty() {
            line.push_str(": ");
            line.push_str(notes);
        }
        self.clear_conversation();
        self.entries.push(Entry::Info(format!(
            "{line}. Its conversation was cleared so the next ticket starts fresh; /resume \
             brings it back."
        )));
    }

    /// Whether anything has been asked or answered here since the conversation began.
    fn has_conversation(&self) -> bool {
        !self.history.is_empty() || self.entries.iter().any(|e| matches!(e, Entry::User(_)))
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
            skip_review: saved.skip_review,
            review_due: false,
            clear_due: false,
            held: None,
            taken_back: false,
        };
        if state.phase.busy() {
            let line = format!(
                "Back on {} ({}).",
                state.name(),
                match state.phase {
                    Phase::Review => "up for review: /go ships it, /nogo <feedback> sends it back",
                    Phase::Shipping if state.skip_review => {
                        "it ships without review, and was being shipped; say to carry on"
                    }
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
    /// Whether the factory's ticket that failed here is still what this conversation is
    /// about: it's kept until the dev is given another, so work that starts in it now (the
    /// user said in here to try again) is on that ticket.
    fn failed_here(&self) -> bool {
        self.phase == Phase::Failed && self.from_factory
    }

    /// Work typed in here rather than sent as a ticket, called what was asked. A ticket
    /// that's waiting for a clear conversation still is.
    fn typed(&mut self, asked: String) {
        let held = self.held.take();
        *self = DevState {
            title: asked,
            clear_due: held.is_some(),
            held,
            ..DevState::default()
        };
    }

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
            skip_review: self.skip_review,
        }
    }
}
