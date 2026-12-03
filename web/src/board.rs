//! A factory's board, as the page keeps it (see tamale's `src/factory.rs`): the tickets and
//! devs it's told of by `factory` messages, what's open over them, and what it asks of the
//! factory when a card is moved, started or given a verdict. The components that draw it
//! are in `ui/factory.rs`. A dev's own page has the smallest part of this: the verdict on
//! what it put up for review.

use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use serde_json::{Value, json};

use crate::app::{App, Layer, View, spawn_session};
use crate::host;
use crate::wire::{Dev, Factory, Ticket};

/// How long the factory gets to answer the board. Starting a dev waits for it to come up.
const OP_TIMEOUT: u64 = 30_000;

/// What's open over the board.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct BoardUi {
    /// The ticket open for a look or a verdict, by id.
    pub open: Option<String>,
    /// Whether that ticket's code is showing, where there's room for one thing at a time.
    pub code: bool,
    /// The ticket being written or changed.
    pub draft: Option<Draft>,
    /// Whether the devs are open.
    pub devs: bool,
    /// The ticket they were opened for, by id: a new dev starts in its repository.
    pub devs_for: Option<String>,
    /// The card being dragged, by its ticket's id.
    pub dragging: Option<String>,
    /// What the board is waiting on the factory for (`start T-3`), so its button says so.
    pub busy: Option<String>,
}

/// A ticket as its form has it.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Draft {
    /// The ticket's id; empty for a new one.
    pub id: String,
    pub title: String,
    pub project: String,
    /// One to a line, or with commas between.
    pub repos: String,
    pub effort: String,
    pub description: String,
    pub acceptance: String,
    pub ship_plan: String,
    /// Where a new ticket goes: the backlog, or picked up.
    pub status: String,
}

impl Draft {
    fn of(ticket: &Ticket) -> Self {
        Draft {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
            project: ticket.project.clone(),
            repos: ticket.repos.join("\n"),
            effort: ticket.effort.clone(),
            description: ticket.description.clone(),
            acceptance: ticket.acceptance.clone(),
            ship_plan: ticket.ship_plan.clone(),
            status: ticket.status.clone(),
        }
    }

    /// The repositories it's for, as a list.
    fn repo_list(&self) -> Vec<&str> {
        self.repos
            .split(['\n', ','])
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .collect()
    }

    /// The form as the factory takes it (see `Shop::write_ticket`).
    fn request(&self) -> Value {
        let repos = self.repo_list();
        let mut request = json!({
            "op": "save",
            "title": self.title,
            "project": self.project,
            "repos": repos,
            "effort": self.effort,
            "description": self.description,
            "acceptance": self.acceptance,
            "ship_plan": self.ship_plan,
        });
        if self.id.is_empty() {
            request["status"] = json!(self.status);
        } else {
            request["ticket"] = json!(self.id);
        }
        request
    }
}

/// The repository a ticket's dev works in: the first it names.
pub fn first_repo(ticket: &Ticket) -> Option<String> {
    ticket
        .repos
        .iter()
        .map(|repo| repo.trim())
        .find(|repo| !repo.is_empty())
        .map(str::to_string)
}

/// Where the devs offer to start a new one, as they open: in the repository of the ticket
/// they were opened for, or of the one being written; nowhere yet otherwise.
pub fn devs_dir(board: &BoardUi, factory: Option<&Factory>) -> String {
    let ticket = board
        .devs_for
        .as_ref()
        .and_then(|id| factory.and_then(|f| f.tickets.iter().find(|t| &t.id == id)));
    match (ticket, &board.draft) {
        (Some(ticket), _) => first_repo(ticket),
        (None, Some(draft)) if board.devs_for.is_none() => {
            draft.repo_list().first().map(|r| r.to_string())
        }
        _ => None,
    }
    .unwrap_or_default()
}

/// The board's columns: what each is called, and the statuses in it, in the order its
/// cards go.
pub const COLUMNS: [(&str, &str, &[&str]); 4] = [
    ("backlog", "Backlog", &["backlog"]),
    (
        "progress",
        "In progress",
        &["failed", "shipping", "working", "ready"],
    ),
    ("review", "Review", &["review"]),
    ("done", "Done", &["done"]),
];

/// The tickets of one column, in the order of its statuses and then newest first.
pub fn column<'a>(factory: &'a Factory, statuses: &[&str]) -> Vec<&'a Ticket> {
    let mut tickets: Vec<&Ticket> = statuses
        .iter()
        .flat_map(|status| {
            let mut of: Vec<&Ticket> = factory
                .tickets
                .iter()
                .filter(|t| t.status == *status)
                .collect();
            of.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.created.cmp(&a.created)));
            of
        })
        .collect();
    // The backlog reads top to bottom in the order it was written.
    if statuses == ["backlog"] {
        tickets.sort_by_key(|t| t.created);
    }
    tickets
}

impl App {
    // ------------------------------------------------------------ the factory

    pub(crate) fn set_up_factory(mut self) {
        if self.mem.read().factory_ready {
            return;
        }
        self.mem.write().factory_ready = true;
        self.is_factory.set(true);
        host::body_class("factory", true);
        host::theme_color("#141a24");
        // The board is what a factory is for: beside the chat where there's room, and
        // alone where there isn't.
        let view = if self.media.peek().tight {
            View::Code
        } else {
            View::Split
        };
        self.set_view(view, false);
    }

    pub(crate) fn apply_factory(mut self, factory: Factory) {
        self.set_up_factory();
        let mut seen = HashMap::new();
        let mut changed = HashSet::new();
        {
            let mem = self.mem.read();
            for t in &factory.tickets {
                seen.insert(t.id.clone(), t.status.clone());
                if !mem.tickets_seen.is_empty() && mem.tickets_seen.get(&t.id) != Some(&t.status) {
                    changed.insert(t.id.clone());
                }
            }
        }
        // A ticket that came up for review while the page was out of sight says so in the tab.
        let came_up = factory
            .tickets
            .iter()
            .any(|t| t.status == "review" && changed.contains(&t.id));
        if came_up && !host::has_focus() {
            self.warn.set(true);
            self.update_title();
        }
        self.mem.write().tickets_seen = seen;
        self.tickets_changed.set(changed);
        // The ticket that's open may have gone.
        let open = self.board.peek().open.clone();
        if open.is_some_and(|id| !factory.tickets.iter().any(|t| t.id == id)) {
            self.close_ticket();
        }
        self.factory.set(Some(factory));
    }

    /// The ticket `id`, as the board last had it.
    pub fn ticket(&self, id: &str) -> Option<Ticket> {
        self.factory
            .peek()
            .as_ref()
            .and_then(|f| f.tickets.iter().find(|t| t.id == id).cloned())
    }

    /// Asks the factory for something on its board (see `Shop::op`), and says how it went:
    /// what went wrong always, and what was done when `say`.
    pub fn board_op(mut self, request: Value, say: bool) {
        let what = format!(
            "{} {}",
            request["op"].as_str().unwrap_or(""),
            request["ticket"]
                .as_str()
                .or(request["dev"].as_str())
                .unwrap_or("")
        );
        self.board.write().busy = Some(what.clone());
        spawn_session(async move {
            let reply = self.request_reply("factory_op", request, OP_TIMEOUT).await;
            if self.board.peek().busy.as_deref() == Some(what.as_str()) {
                self.board.write().busy = None;
            }
            match reply {
                Ok(m) if m["ok"].as_bool() == Some(true) => {
                    if say && let Some(message) = m["message"].as_str() {
                        self.toast(message, 4000);
                    }
                }
                Ok(m) => self.toast(
                    m["error"]
                        .as_str()
                        .unwrap_or("The factory couldn't do that.")
                        .to_string(),
                    8000,
                ),
                Err(e) => self.toast(e, 6000),
            }
        });
    }

    /// Whether the board is waiting on the factory for `what` (`start T-3`).
    pub fn board_busy(&self, what: &str) -> bool {
        self.board.read().busy.as_deref() == Some(what)
    }

    // ------------------------------------------------------------ a ticket, open

    /// Opens a ticket: one that hasn't started in its form, to write; any other to read,
    /// with its review and, when it's up for one, the verdict.
    pub fn open_ticket(mut self, id: &str) {
        let Some(ticket) = self.ticket(id) else {
            return;
        };
        if matches!(ticket.status.as_str(), "backlog" | "ready") {
            return self.edit_ticket(Some(id));
        }
        let was = self.board.peek().open.clone();
        {
            let mut board = self.board.write();
            board.open = Some(id.to_string());
            board.code = false;
        }
        if was.is_none() {
            self.push_layer(Layer::Ticket);
        }
        // The code view reads this ticket's change now.
        if was.as_deref() != Some(id) && self.mem.read().review_link.is_some() {
            self.review_link().changed();
        }
    }

    pub fn close_ticket(mut self) {
        if self.board.peek().open.is_none() {
            return;
        }
        self.close_full();
        self.board.write().open = None;
        self.drop_layer(Layer::Ticket);
    }

    /// What the code view is asked of: the ticket open for review, in a factory. Nothing
    /// in a session of its own, whose page has one workspace to read.
    pub fn review_scope(&self) -> Value {
        match self.board.peek().open.clone() {
            Some(ticket) if self.is_factory() => json!({ "ticket": ticket }),
            _ => json!({}),
        }
    }

    /// A go or a no go on the ticket open for review, from the factory's board.
    pub fn ticket_verdict(mut self, go: bool, feedback: &str) {
        let Some(id) = self.board.peek().open.clone() else {
            return;
        };
        self.board_op(
            json!({ "op": "verdict", "ticket": id, "go": go, "feedback": feedback }),
            true,
        );
        self.close_ticket();
    }

    // ------------------------------------------------------------ a ticket, written

    /// Opens the form on ticket `id`, or on a new one.
    pub fn edit_ticket(mut self, id: Option<&str>) {
        let draft = match id.and_then(|id| self.ticket(id)) {
            Some(ticket) => Draft::of(&ticket),
            None => Draft {
                status: "backlog".into(),
                ..Draft::default()
            },
        };
        let was = self.board.peek().draft.is_some();
        self.board.write().draft = Some(draft);
        if !was {
            self.push_layer(Layer::TicketEditor);
        }
        spawn_session(async move {
            host::next_frame().await;
            host::focus("tk-title");
        });
    }

    pub fn close_editor(mut self) {
        if self.board.peek().draft.is_none() {
            return;
        }
        self.board.write().draft = None;
        self.drop_layer(Layer::TicketEditor);
    }

    /// Saves the form, and closes it.
    pub fn save_ticket(mut self) {
        let Some(draft) = self.board.peek().draft.clone() else {
            return;
        };
        if draft.title.trim().is_empty() {
            self.toast("A ticket needs a title.", 4000);
            host::focus("tk-title");
            return;
        }
        self.board_op(draft.request(), false);
        self.close_editor();
    }

    // ------------------------------------------------------------ the devs

    /// Opens the devs: for ticket `id`, whose repository a new dev is offered to start in,
    /// or for none.
    pub fn open_devs(mut self, id: Option<&str>) {
        if self.board.peek().devs {
            return;
        }
        {
            let mut board = self.board.write();
            board.devs = true;
            board.devs_for = id.map(str::to_string);
        }
        self.push_layer(Layer::Devs);
        // Opened for a ticket, it's a new dev that's wanted.
        if id.is_some() {
            spawn_session(async move {
                host::next_frame().await;
                host::focus("dv-dir");
            });
        }
    }

    pub fn close_devs(mut self) {
        if !self.board.peek().devs {
            return;
        }
        {
            let mut board = self.board.write();
            board.devs = false;
            board.devs_for = None;
        }
        self.drop_layer(Layer::Devs);
    }

    // ------------------------------------------------------------ a dev's own page

    pub(crate) fn apply_dev(mut self, dev: Dev) {
        let was = self.dev.peek().as_ref().map(|d| d.phase.clone());
        let up = dev.phase == "review" && was.as_deref() != Some("review");
        // The code view reads the worker's worktree while there's a ticket, and the
        // workspace again once it has ended.
        let moved = was.as_deref() != Some(dev.phase.as_str());
        self.dev.set(Some(dev));
        if up {
            self.show_chat();
            if !host::has_focus() {
                self.warn.set(true);
            }
        } else if moved && !self.dev_in_review() {
            self.warn.set(false);
        }
        self.update_title();
        if moved {
            self.after_tool_result();
        }
    }

    /// Whether this dev has work up for review.
    pub fn dev_in_review(&self) -> bool {
        self.dev
            .peek()
            .as_ref()
            .is_some_and(|dev| dev.phase == "review")
    }

    /// The verdict on what this dev put up for review, from its own page.
    pub fn verdict(mut self, go: bool, feedback: &str) {
        if self.send(
            json!({ "t": "verdict", "go": go, "feedback": feedback }),
            false,
        ) {
            self.warn.set(false);
            self.update_title();
            self.scroll_to_bottom(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(id: &str, status: &str, created: u64, updated: u64) -> Ticket {
        Ticket {
            id: id.into(),
            status: status.into(),
            created,
            updated,
            ..Ticket::default()
        }
    }

    #[test]
    fn a_column_puts_what_needs_a_look_first_and_the_backlog_in_the_order_written() {
        let factory = Factory {
            tickets: vec![
                ticket("T-1", "backlog", 1, 9),
                ticket("T-2", "backlog", 2, 2),
                ticket("T-3", "ready", 3, 3),
                ticket("T-4", "working", 4, 4),
                ticket("T-5", "failed", 5, 5),
                ticket("T-6", "working", 6, 8),
                ticket("T-7", "done", 7, 7),
            ],
            ..Factory::default()
        };
        let ids = |name: &str| -> Vec<String> {
            let (_, _, statuses) = COLUMNS.iter().find(|c| c.0 == name).unwrap();
            column(&factory, statuses)
                .iter()
                .map(|t| t.id.clone())
                .collect()
        };
        assert_eq!(ids("backlog"), ["T-1", "T-2"]);
        assert_eq!(ids("progress"), ["T-5", "T-6", "T-4", "T-3"]);
        assert_eq!(ids("review"), Vec::<String>::new());
        assert_eq!(ids("done"), ["T-7"]);
        // Every status has a column.
        for status in [
            "backlog", "ready", "working", "review", "shipping", "done", "failed",
        ] {
            assert!(COLUMNS.iter().any(|c| c.2.contains(&status)), "{status}");
        }
    }

    #[test]
    fn a_form_asks_for_a_new_ticket_or_a_change_to_one() {
        let new = Draft {
            title: "Rate limits".into(),
            repos: "~/dev/api, ~/dev/web\n\n".into(),
            status: "ready".into(),
            ..Draft::default()
        };
        let request = new.request();
        assert_eq!(request["op"], "save");
        assert_eq!(request["repos"], json!(["~/dev/api", "~/dev/web"]));
        assert_eq!(request["status"], "ready");
        assert!(request.get("ticket").is_none());

        let existing = Draft::of(&Ticket {
            id: "T-3".into(),
            title: "Rate limits".into(),
            repos: vec!["~/dev/api".into()],
            status: "ready".into(),
            ..Ticket::default()
        });
        let request = existing.request();
        assert_eq!(request["ticket"], "T-3");
        // Where it is on the board isn't the form's to say once it's there.
        assert!(request.get("status").is_none());
    }

    #[test]
    fn the_devs_offer_to_start_one_where_the_ticket_is() {
        let factory = Factory {
            tickets: vec![
                Ticket {
                    repos: vec![" ".into(), " ~/dev/api ".into(), "~/dev/web".into()],
                    ..ticket("T-1", "ready", 1, 1)
                },
                ticket("T-2", "ready", 2, 2),
            ],
            ..Factory::default()
        };
        let draft = Some(Draft {
            repos: "\n ~/dev/web, ~/dev/api".into(),
            ..Draft::default()
        });
        let dir = |devs_for: Option<&str>, draft: &Option<Draft>| {
            let board = BoardUi {
                devs: true,
                devs_for: devs_for.map(str::to_string),
                draft: draft.clone(),
                ..BoardUi::default()
            };
            devs_dir(&board, Some(&factory))
        };
        assert_eq!(
            first_repo(&factory.tickets[0]).as_deref(),
            Some("~/dev/api")
        );
        // The ticket it was opened for, before the one being written.
        assert_eq!(dir(Some("T-1"), &draft), "~/dev/api");
        assert_eq!(dir(Some("T-1"), &None), "~/dev/api");
        // A ticket with no repository: nowhere, even with a form open.
        assert_eq!(dir(Some("T-2"), &draft), "");
        // Opened from the board, with the form open or not.
        assert_eq!(dir(None, &draft), "~/dev/web");
        assert_eq!(dir(None, &None), "");
        assert_eq!(dir(None, &Some(Draft::default())), "");
    }
}
