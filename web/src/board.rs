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
use crate::wire::{Dev, Factory, FactoryDev, Ticket};

/// How long the factory gets to answer the board. Starting a dev waits for it to come up.
const OP_TIMEOUT: u64 = 30_000;

/// How long the factory gets to draft a ticket from a note: it may read the repository
/// first (tamale's `factory::draft::TIMEOUT`, and a little for the way there and back).
const DRAFT_TIMEOUT: u64 = 160_000;

/// The box under a ticket's review, where what's said goes to its dev.
pub const SAY: &str = "rv-say";

/// How long tamale gets to list a directory for the repository picker.
const DIRS_TIMEOUT: u64 = 15_000;

/// What's open over the board.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct BoardUi {
    /// The ticket open for a look or a verdict, by id.
    pub open: Option<String>,
    /// What of that ticket is on screen, where it has a change to read.
    pub show: Show,
    /// What's being written to that ticket's dev, under its review.
    pub say: String,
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
    /// The repository picker, open over the ticket's form.
    pub repos: Option<RepoPicker>,
    /// Whether the trash is open.
    pub trash: bool,
}

/// What of an open ticket is on screen when it has a change to read: the dev's review, the
/// change, or both side by side, as a session has its chat, its code, or both.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Show {
    Review,
    #[default]
    Both,
    Change,
}

impl Show {
    pub fn name(self) -> &'static str {
        match self {
            Show::Review => "review",
            Show::Both => "both",
            Show::Change => "change",
        }
    }

    pub fn parse(name: &str) -> Option<Show> {
        [Show::Review, Show::Both, Show::Change]
            .into_iter()
            .find(|show| show.name() == name)
    }

    /// What's on screen for this choice: only the review when there's no change to read,
    /// and one thing at a time where there's no room for both.
    pub fn shown(self, code: bool, tight: bool) -> Show {
        match self {
            _ if !code => Show::Review,
            Show::Both if tight => Show::Review,
            show => show,
        }
    }
}

/// Browsing for a repository to put in a ticket: the directories on the machine tamale
/// runs on (which needn't be the one the page is on), as tamale lists them (a `dirs`
/// message, see tamale's `src/dirs.rs`).
#[derive(Clone, PartialEq, Default, Debug)]
pub struct RepoPicker {
    /// The directory shown, as tamale has it.
    pub path: String,
    /// The same, from `~`: how it goes in the ticket.
    pub shown: String,
    pub parent: Option<String>,
    /// Whether the directory shown is a repository.
    pub git: bool,
    pub dirs: Vec<DirRow>,
    pub filter: String,
    /// Why the directory couldn't be listed.
    pub error: Option<String>,
    pub loading: bool,
    /// Counts what's been asked, so the answer for a directory already left is dropped.
    pub asked: u64,
    /// Whether it's for the session's scope (`/add-dir`) rather than a ticket's form.
    pub scope: bool,
}

/// One subdirectory in the picker.
#[derive(Clone, PartialEq, Default, Debug, serde::Deserialize)]
#[serde(default)]
pub struct DirRow {
    pub name: String,
    /// Whether it's a repository.
    pub git: bool,
}

/// The repositories in the field, however they're separated.
fn repo_entries(field: &str) -> impl Iterator<Item = &str> {
    field
        .split(['\n', ','])
        .map(|r| r.trim().trim_end_matches('/'))
        .filter(|r| !r.is_empty())
}

/// The last repository in the field, where the picker opens beside.
pub fn last_repo(field: &str) -> Option<&str> {
    repo_entries(field).last()
}

/// The field with `repo` added after a comma, unless it's there already (as `repo` or as
/// any of `aliases`, the same directory written another way).
pub fn append_repo(field: &str, repo: &str, aliases: &[&str]) -> String {
    let repo = repo.trim();
    let same = |entry: &str| {
        std::iter::once(repo)
            .chain(aliases.iter().copied())
            .any(|r| !r.is_empty() && r.trim_end_matches('/') == entry)
    };
    if repo.is_empty() || repo_entries(field).any(same) {
        return field.to_string();
    }
    let kept = field.trim_end().trim_end_matches(',').trim_end();
    if kept.trim().is_empty() {
        repo.to_string()
    } else {
        format!("{kept}, {repo}")
    }
}

/// The subdirectories matching the filter, a case-insensitive substring. Hidden ones only
/// show when the filter starts with `.`, as in `/add-dir`.
pub fn visible_dirs<'a>(dirs: &'a [DirRow], filter: &str) -> Vec<&'a DirRow> {
    let filter = filter.trim();
    let lower = filter.to_lowercase();
    let hidden = filter.starts_with('.');
    dirs.iter()
        .filter(|d| hidden || !d.name.starts_with('.'))
        .filter(|d| d.name.to_lowercase().contains(&lower))
        .collect()
}

/// `name` in the directory `dir`.
fn join_dir(dir: &str, name: &str) -> String {
    match dir.trim_end_matches('/') {
        "" => format!("/{name}"),
        dir => format!("{dir}/{name}"),
    }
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
    /// A sentence or two on what's wanted, for the factory to fill the form in from.
    pub blurb: String,
    /// Whether the factory is drafting it now, and which asking that is: a form that was
    /// closed and opened again isn't filled in by an answer to the last one.
    pub drafting: Option<u64>,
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
            ..Draft::default()
        }
    }

    /// What the factory is asked to draft from (its `draft`): the note, and what the form
    /// already says, which it keeps.
    fn draft_request(&self) -> Value {
        let mut request = self.request();
        request["op"] = json!("draft");
        request["blurb"] = json!(self.blurb.trim());
        request
    }

    /// Takes the factory's draft into the form: every field it filled in. The note stays,
    /// to draft again from.
    fn fill(&mut self, draft: &Value) {
        let text = |key: &str| draft[key].as_str().unwrap_or("").trim().to_string();
        let mut set = |slot: &mut String, value: String| {
            if !value.is_empty() {
                *slot = value;
            }
        };
        set(&mut self.title, text("title"));
        set(&mut self.project, text("project"));
        set(&mut self.effort, text("effort"));
        set(&mut self.description, text("description"));
        set(&mut self.acceptance, text("acceptance"));
        set(&mut self.ship_plan, text("ship_plan"));
        let repos: Vec<&str> = draft["repos"]
            .as_array()
            .map(|repos| repos.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        set(&mut self.repos, repos.join("\n"));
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

/// Devs by the machine they run on: the factory's own (`this`) first, then the others by
/// name, each in the order given.
pub fn by_machine<'a>(devs: &'a [FactoryDev], this: &str) -> Vec<(String, Vec<&'a FactoryDev>)> {
    let mut machines: Vec<(String, Vec<&FactoryDev>)> = Vec::new();
    for dev in devs {
        match machines.iter_mut().find(|(host, _)| *host == dev.host) {
            Some((_, on)) => on.push(dev),
            None => machines.push((dev.host.clone(), vec![dev])),
        }
    }
    machines.sort_by(|(a, _), (b, _)| (a != this, a).cmp(&(b != this, b)));
    machines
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
        // The board is what a factory is for, so it's what its page opens on: the chat is
        // a switch away, beside it or in its place.
        self.set_view(View::Code, false);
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
            // As it was last read: the review, the change, or both.
            board.show = host::store_get("reviewShow")
                .and_then(|v| v.as_str().and_then(Show::parse))
                .unwrap_or_default();
            if was.as_deref() != Some(id) {
                board.say.clear();
            }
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

    /// Shows the open ticket's review, its change, or both, and keeps the choice.
    pub fn show_of_ticket(mut self, show: Show) {
        self.board.write().show = show;
        host::store_set("reviewShow", &json!(show.name()));
    }

    /// Whether the open ticket's review is on screen, and so the box under it.
    fn ticket_review_shown(&self) -> bool {
        let code = self
            .board
            .peek()
            .open
            .as_ref()
            .and_then(|id| self.ticket(id))
            .and_then(|ticket| ticket.review)
            .is_some_and(|review| review.code);
        let tight = self.media.peek().tight;
        self.board.peek().show.shown(code, tight) != Show::Change
    }

    /// Says `text` to the open ticket's dev, in its conversation (the factory's `tell`): a
    /// comment on a review is for whoever wrote it, not for the factory's own chat.
    pub fn tell_dev(self, text: &str) {
        let text = text.trim();
        let Some(id) = self.board.peek().open.clone() else {
            return;
        };
        if !text.is_empty() {
            self.board_op(json!({ "op": "tell", "ticket": id, "text": text }), true);
        }
    }

    /// Sends what's written under the review to the ticket's dev.
    pub fn send_to_dev(mut self) {
        let text = std::mem::take(&mut self.board.write().say);
        self.tell_dev(&text);
    }

    /// Puts `text` in the box under the open ticket's review, to finish and send to its
    /// dev: a quote from its change, or the start of a request. The review comes on screen
    /// if only the change was.
    pub fn write_to_dev(mut self, text: &str) {
        {
            let mut board = self.board.write();
            if !board.say.is_empty() && !board.say.ends_with('\n') {
                board.say.push_str("\n\n");
            }
            board.say.push_str(text);
        }
        if !self.ticket_review_shown() {
            let tight = self.media.peek().tight;
            self.show_of_ticket(if tight { Show::Review } else { Show::Both });
        }
        spawn_session(async move {
            host::next_frame().await;
            host::focus(SAY);
            host::set_caret(SAY, None);
        });
    }

    /// What the code view is asked of: the ticket open for review, in a factory. In a
    /// session of its own, whose page has one workspace to read, what the bar over the
    /// code picked of it: nothing for the working tree, or a commit, or two branches.
    pub fn review_scope(&self) -> Value {
        if self.is_factory() {
            return match self.board.peek().open.clone() {
                Some(ticket) => json!({ "ticket": ticket }),
                None => json!({}),
            };
        }
        self.review.peek().picked.target.scope()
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
        // A new ticket starts at the note, for the factory to draft from; one that's
        // written, at its title.
        let start = if draft.id.is_empty() {
            "tk-blurb"
        } else {
            "tk-title"
        };
        self.board.write().draft = Some(draft);
        if !was {
            self.push_layer(Layer::TicketEditor);
        }
        spawn_session(async move {
            host::next_frame().await;
            host::focus(start);
        });
    }

    pub fn close_editor(mut self) {
        if self.board.peek().draft.is_none() {
            return;
        }
        if self.board.peek().repos.is_some() {
            self.board.write().repos = None;
            self.drop_layer(Layer::RepoPicker);
        }
        self.board.write().draft = None;
        self.drop_layer(Layer::TicketEditor);
    }

    /// Has the factory fill the form in from the note at its top (its `draft`): the fields
    /// come back to the form, to change and save. Nothing is on the board until it's saved.
    pub fn draft_ticket(mut self) {
        let Some(draft) = self.board.peek().draft.clone() else {
            return;
        };
        if draft.drafting.is_some() {
            return;
        }
        if draft.blurb.trim().is_empty() {
            host::focus("tk-blurb");
            return;
        }
        let asking = host::now_ms() as u64;
        if let Some(draft) = self.board.write().draft.as_mut() {
            draft.drafting = Some(asking);
        }
        spawn_session(async move {
            let reply = self
                .request_reply("factory_op", draft.draft_request(), DRAFT_TIMEOUT)
                .await;
            // The form it was for may have been closed, or closed and opened again.
            let ours = |draft: &Draft| draft.drafting == Some(asking);
            if !self.board.peek().draft.as_ref().is_some_and(ours) {
                return;
            }
            let problem = match reply {
                Ok(m) if m["ok"].as_bool() == Some(true) && m["draft"].is_object() => {
                    if let Some(form) = self.board.write().draft.as_mut() {
                        form.fill(&m["draft"]);
                        form.drafting = None;
                    }
                    self.toast(
                        "Drafted: check it over, change what you like, then add it.",
                        5000,
                    );
                    host::focus("tk-title");
                    return;
                }
                Ok(m) => m["error"]
                    .as_str()
                    .unwrap_or("The factory couldn't draft that.")
                    .to_string(),
                Err(e) => e,
            };
            if let Some(form) = self.board.write().draft.as_mut() {
                form.drafting = None;
            }
            self.toast(problem, 8000);
        });
    }

    /// Saves the form, and closes it.
    pub fn save_ticket(mut self) {
        let Some(draft) = self.board.peek().draft.clone() else {
            return;
        };
        // What's being drafted would be saved half written.
        if draft.drafting.is_some() {
            return;
        }
        if draft.title.trim().is_empty() {
            self.toast("A ticket needs a title.", 4000);
            host::focus("tk-title");
            return;
        }
        self.board_op(draft.request(), false);
        self.close_editor();
    }

    // ------------------------------------------------------------ the repository picker

    /// Opens the picker near the last repository in the form (see tamale's `dirs::start`), or
    /// at the home directory.
    pub fn open_repo_picker(mut self) {
        if self.board.peek().repos.is_some() {
            return;
        }
        let Some(last) = self
            .board
            .peek()
            .draft
            .as_ref()
            .map(|d| last_repo(&d.repos).unwrap_or("").to_string())
        else {
            return;
        };
        self.board.write().repos = Some(RepoPicker {
            loading: true,
            ..RepoPicker::default()
        });
        self.push_layer(Layer::RepoPicker);
        self.browse_repos(last, true);
    }

    /// Opens the picker for a directory to add to the agent's scope (`/add-dir` alone): it
    /// starts beside the session's own.
    pub fn open_scope_picker(mut self) {
        if self.board.peek().repos.is_some() {
            return;
        }
        let cwd = self
            .status
            .peek()
            .as_ref()
            .map(|s| s.cwd.clone())
            .unwrap_or_default();
        self.board.write().repos = Some(RepoPicker {
            loading: true,
            scope: true,
            ..RepoPicker::default()
        });
        self.push_layer(Layer::RepoPicker);
        self.browse_repos(cwd, true);
    }

    pub fn close_repo_picker(mut self) {
        let Some(scope) = self.board.peek().repos.as_ref().map(|p| p.scope) else {
            return;
        };
        self.board.write().repos = None;
        self.drop_layer(Layer::RepoPicker);
        // Back where the picker was opened from: the prompt, or the form.
        if scope {
            self.focus_prompt();
        } else if !self.media.peek().touch {
            host::focus("tk-repos");
        }
    }

    /// Shows the directory `path` (with `start`, where the picker opens for it).
    pub fn browse_repos(mut self, path: String, start: bool) {
        let asked = {
            let mut board = self.board.write();
            let Some(picker) = board.repos.as_mut() else {
                return;
            };
            picker.asked += 1;
            picker.loading = true;
            picker.asked
        };
        spawn_session(async move {
            let reply = self
                .request_reply(
                    "dirs",
                    json!({ "path": path, "start": start }),
                    DIRS_TIMEOUT,
                )
                .await;
            {
                let mut board = self.board.write();
                let Some(picker) = board.repos.as_mut().filter(|p| p.asked == asked) else {
                    return;
                };
                picker.loading = false;
                match reply {
                    Ok(m) => {
                        let text = |key: &str| m[key].as_str().map(str::to_string);
                        picker.path = text("path").unwrap_or_default();
                        picker.shown = text("shown").unwrap_or_else(|| picker.path.clone());
                        picker.parent = text("parent");
                        picker.git = m["git"].as_bool().unwrap_or(false);
                        picker.dirs = crate::wire::read(m.get("dirs"));
                        picker.error = text("error");
                        picker.filter.clear();
                    }
                    // Not connected, or not answered: what's shown stays, to try again from.
                    Err(e) => picker.error = Some(e),
                }
            }
            if !self.media.peek().touch {
                host::next_frame().await;
                host::focus("repo-find");
            }
        });
    }

    pub fn repo_up(self) {
        let parent = self
            .board
            .peek()
            .repos
            .as_ref()
            .and_then(|p| p.parent.clone());
        if let Some(parent) = parent {
            self.browse_repos(parent, false);
        }
    }

    pub fn repo_into(self, name: &str) {
        let path = self.board.peek().repos.as_ref().map(|p| p.path.clone());
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            self.browse_repos(join_dir(&path, name), false);
        }
    }

    /// Puts the directory shown in the form's repositories, and closes the picker.
    pub fn choose_repo(mut self) {
        let Some(picker) = self.board.peek().repos.clone() else {
            return;
        };
        if picker.path.is_empty() || picker.error.is_some() {
            return;
        }
        if picker.scope {
            // The session adds it, and says so.
            self.close_repo_picker();
            let added = json!({ "t": "send", "text": format!("/add-dir {}", picker.path) });
            if self.send(added, false) {
                self.scroll_to_bottom(true);
            }
            return;
        }
        if let Some(draft) = self.board.write().draft.as_mut() {
            draft.repos = append_repo(&draft.repos, &picker.shown, &[&picker.path]);
        }
        self.close_repo_picker();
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

    // ------------------------------------------------------------ the trash

    pub fn open_trash(mut self) {
        if self.board.peek().trash {
            return;
        }
        self.board.write().trash = true;
        self.push_layer(Layer::Trash);
    }

    pub fn close_trash(mut self) {
        if !self.board.peek().trash {
            return;
        }
        self.board.write().trash = false;
        self.drop_layer(Layer::Trash);
    }

    /// Moves ticket `id` off the board into the trash, where it can be put back from.
    pub fn trash_ticket(self, id: &str) {
        self.board_op(json!({ "op": "delete", "ticket": id }), true);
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
    fn an_open_ticket_shows_its_review_its_change_or_both_where_there_is_room() {
        // The choice is kept by name, and is both until one is made.
        for show in [Show::Review, Show::Both, Show::Change] {
            assert_eq!(Show::parse(show.name()), Some(show));
        }
        assert_eq!(Show::parse("code"), None);
        assert_eq!(Show::default(), Show::Both);
        // With a change to read and room for it, what was chosen is what's shown.
        for show in [Show::Review, Show::Both, Show::Change] {
            assert_eq!(show.shown(true, false), show);
            // Without one, there's only the review.
            assert_eq!(show.shown(false, false), Show::Review);
            assert_eq!(show.shown(false, true), Show::Review);
        }
        // Where two don't fit side by side it's one at a time.
        assert_eq!(Show::Both.shown(true, true), Show::Review);
        assert_eq!(Show::Change.shown(true, true), Show::Change);
        assert_eq!(Show::Review.shown(true, true), Show::Review);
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
    fn a_picked_repository_goes_after_the_others_once() {
        assert_eq!(append_repo("", "~/dev/api", &[]), "~/dev/api");
        assert_eq!(append_repo("  ", "~/dev/api", &[]), "~/dev/api");
        assert_eq!(
            append_repo("~/dev/api", "~/dev/web", &[]),
            "~/dev/api, ~/dev/web"
        );
        assert_eq!(
            append_repo("~/dev/api, ", "~/dev/web", &[]),
            "~/dev/api, ~/dev/web"
        );
        assert_eq!(
            append_repo("~/dev/api\n~/dev/x", "~/dev/web", &[]),
            "~/dev/api\n~/dev/x, ~/dev/web"
        );
        // There already, however it was written.
        assert_eq!(
            append_repo("~/dev/api/, ~/dev/web", "~/dev/api", &[]),
            "~/dev/api/, ~/dev/web"
        );
        assert_eq!(
            append_repo("/home/me/dev/api", "~/dev/api", &["/home/me/dev/api"]),
            "/home/me/dev/api"
        );
        assert_eq!(last_repo("~/dev/api, ~/dev/web/ ,"), Some("~/dev/web"));
        assert_eq!(last_repo(" , "), None);
        assert_eq!(join_dir("/", "home"), "/home");
        assert_eq!(join_dir("/home/me/", "dev"), "/home/me/dev");
    }

    #[test]
    fn the_picker_hides_hidden_folders_until_asked() {
        let row = |name: &str| DirRow {
            name: name.into(),
            git: false,
        };
        let dirs = [row(".cache"), row("Api"), row("notes"), row("web")];
        let names = |filter| -> Vec<String> {
            visible_dirs(&dirs, filter)
                .into_iter()
                .map(|d| d.name.clone())
                .collect()
        };
        assert_eq!(names(""), ["Api", "notes", "web"]);
        assert_eq!(names("A"), ["Api"]);
        assert_eq!(names(".c"), [".cache"]);
        assert_eq!(names("."), [".cache"]);
        assert!(names("zzz").is_empty());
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
    fn a_note_is_drafted_into_the_form_which_keeps_what_the_draft_leaves_out() {
        let mut form = Draft {
            blurb: " rate limit the export ".into(),
            project: "api".into(),
            ship_plan: "Merge into main and push.".into(),
            status: "backlog".into(),
            ..Draft::default()
        };
        // The factory is told the note and what's written already.
        let request = form.draft_request();
        assert_eq!(request["op"], "draft");
        assert_eq!(request["blurb"], "rate limit the export");
        assert_eq!(request["project"], "api");
        assert_eq!(request["ship_plan"], "Merge into main and push.");

        form.fill(&json!({
            "title": "Rate limits on export",
            "project": "",
            "repos": ["~/dev/api", "~/dev/web"],
            "effort": "M",
            "description": "Guard /api/export.",
            "acceptance": "- A 429 past the limit",
            "ship_plan": "",
        }));
        assert_eq!(form.title, "Rate limits on export");
        assert_eq!(form.repo_list(), ["~/dev/api", "~/dev/web"]);
        assert_eq!(form.effort, "M");
        assert_eq!(form.description, "Guard /api/export.");
        assert_eq!(form.acceptance, "- A 429 past the limit");
        // What it left empty stays as the user had it, and so do the note and where it goes.
        assert_eq!(form.project, "api");
        assert_eq!(form.ship_plan, "Merge into main and push.");
        assert_eq!(form.blurb, " rate limit the export ");
        assert_eq!(form.status, "backlog");
        // What's saved is the ticket, not the note.
        assert!(form.request().get("blurb").is_none());
    }

    #[test]
    fn devs_are_listed_by_machine_the_factorys_own_first() {
        let dev = |id: &str, host: &str| FactoryDev {
            id: id.into(),
            host: host.into(),
            ..FactoryDev::default()
        };
        let devs = [
            dev("dev-1", "studio"),
            dev("dev-2", "laptop"),
            dev("dev-3", "box"),
            dev("dev-4", "studio"),
        ];
        let grouped: Vec<(String, Vec<String>)> = by_machine(&devs, "studio")
            .into_iter()
            .map(|(host, on)| (host, on.iter().map(|d| d.id.clone()).collect()))
            .collect();
        assert_eq!(
            grouped,
            [
                (
                    "studio".to_string(),
                    vec!["dev-1".to_string(), "dev-4".to_string()]
                ),
                ("box".to_string(), vec!["dev-3".to_string()]),
                ("laptop".to_string(), vec!["dev-2".to_string()]),
            ]
        );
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
