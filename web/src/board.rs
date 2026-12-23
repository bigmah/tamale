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
pub(crate) const OP_TIMEOUT: u64 = 30_000;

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
    /// Where a new dev is to start, as typed or picked there.
    pub dev_dir: String,
    /// The card being dragged, by its ticket's id.
    pub dragging: Option<String>,
    /// What the board is waiting on the factory for (`start T-3`), so its button says so.
    pub busy: Option<String>,
    /// The repository picker, open over the ticket's form.
    pub repos: Option<RepoPicker>,
    /// Whether the trash is open.
    pub trash: bool,
    /// Whether the devs under the columns are folded down to a line.
    pub devs_folded: bool,
    /// The repositories whose tickets are folded away, by [`Repo::key`].
    pub repos_folded: Vec<String>,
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
    /// What the directory is picked for.
    pub wanted: Wanted,
}

/// What a directory is picked for.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Wanted {
    /// A repository of the ticket being written.
    #[default]
    Repo,
    /// The session's scope (`/add-dir`).
    Scope,
    /// Where a new dev works.
    Dev,
}

impl Wanted {
    /// What the picker is called, and what its button says.
    pub fn words(self) -> (&'static str, &'static str) {
        match self {
            Wanted::Repo => ("Choose a repository", "Choose this folder"),
            Wanted::Scope => (
                "Add a directory to the scope",
                "Add this folder to the scope",
            ),
            Wanted::Dev => ("Choose where the dev works", "Start the dev here"),
        }
    }
}

impl RepoPicker {
    /// Takes tamale's answer about a directory (its `dirs` reply), or why there's none.
    pub fn took(&mut self, reply: Result<Value, String>) {
        self.loading = false;
        match reply {
            Ok(m) => {
                let text = |key: &str| m[key].as_str().map(str::to_string);
                self.path = text("path").unwrap_or_default();
                self.shown = text("shown").unwrap_or_else(|| self.path.clone());
                self.parent = text("parent");
                self.git = m["git"].as_bool().unwrap_or(false);
                self.dirs = crate::wire::read(m.get("dirs"));
                self.error = text("error");
                self.filter.clear();
            }
            // Not connected, or not answered: what's shown stays, to try again from.
            Err(e) => self.error = Some(e),
        }
    }

    /// The directory `name` in the one that's shown.
    pub fn child(&self, name: &str) -> Option<String> {
        (!self.path.is_empty()).then(|| join_dir(&self.path, name))
    }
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
    /// Whether it ships as soon as its dev is done, without the user's review.
    pub skip_review: bool,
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
            skip_review: ticket.skip_review,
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
            "skip_review": self.skip_review,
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

/// A repository with tickets on the board.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Repo {
    /// Its path, written one way however the tickets have it. Empty for the tickets that
    /// name no repository.
    pub key: String,
    /// What its heading says: its folder, with the one that's in where two are called the
    /// same.
    pub name: String,
}

/// What [`Repo::key`] a ticket goes under: `~/dev/api/` is `/Users/me/dev/api`, since a
/// factory's tickets are for its own machine and user.
fn repo_key(ticket: &Ticket) -> String {
    let path = first_repo(ticket).unwrap_or_default();
    let path = path.trim_end_matches('/');
    let home = ["/Users/", "/home/"].iter().find_map(|homes| {
        let (_, rest) = path.strip_prefix(homes)?.split_once('/')?;
        Some(format!("~/{rest}"))
    });
    home.unwrap_or_else(|| path.to_string())
}

/// The repositories the board's tickets are for, by name, and last the tickets with none:
/// the order every column has them in.
pub fn repos(factory: &Factory) -> Vec<Repo> {
    let mut keys: Vec<String> = factory.tickets.iter().map(repo_key).collect();
    keys.sort();
    keys.dedup();
    let tail = |key: &str, parts: usize| {
        let mut last: Vec<&str> = key.rsplit('/').take(parts).collect();
        last.reverse();
        last.join("/")
    };
    let mut repos: Vec<Repo> = keys
        .iter()
        .map(|key| {
            let short = tail(key, 1);
            let shared = keys.iter().filter(|k| tail(k, 1) == short).count() > 1;
            let name = match (key.is_empty(), shared) {
                (true, _) => "No repository".into(),
                (_, true) => tail(key, 2),
                (_, false) => short,
            };
            Repo {
                key: key.clone(),
                name,
            }
        })
        .collect();
    repos.sort_by_key(|repo| (repo.key.is_empty(), repo.name.to_lowercase()));
    repos
}

/// One column's tickets by the repository they're for, those it has any of. Within one
/// they're as [`column`] has them.
pub fn by_repo<'a>(factory: &'a Factory, statuses: &[&str]) -> Vec<(Repo, Vec<&'a Ticket>)> {
    let tickets = column(factory, statuses);
    repos(factory)
        .into_iter()
        .map(|repo| {
            let of = tickets.iter().copied().filter(|t| repo_key(t) == repo.key);
            let of = of.collect();
            (repo, of)
        })
        .filter(|(_, of): &(Repo, Vec<&Ticket>)| !of.is_empty())
        .collect()
}

/// The tickets beside `id` in its column, as the column lists them: the one before it and
/// the one after, to go to without closing the one that's open.
pub fn neighbors(factory: &Factory, id: &str) -> (Option<String>, Option<String>) {
    for (_, _, statuses) in COLUMNS {
        let tickets: Vec<&Ticket> = by_repo(factory, statuses)
            .into_iter()
            .flat_map(|(_, of)| of)
            .collect();
        if let Some(at) = tickets.iter().position(|t| t.id == id) {
            let beside =
                |at: Option<usize>| at.and_then(|at| tickets.get(at)).map(|t| t.id.clone());
            return (beside(at.checked_sub(1)), beside(Some(at + 1)));
        }
    }
    (None, None)
}

/// Whether a ticket can still be written: a dev hasn't been given it yet.
pub fn can_edit(status: &str) -> bool {
    matches!(status, "backlog" | "ready" | "failed")
}

/// Whether starting a ticket goes on from where an earlier run left it, rather than from
/// nothing: it failed, or was taken back, and no dev has it now.
pub fn picks_up(ticket: &Ticket) -> bool {
    ticket.left.is_some() && matches!(ticket.status.as_str(), "backlog" | "ready" | "failed")
}

/// How Start stands for a ticket that could be started: whether there's anyone, or
/// anywhere, for it to go, and what the picker and the button say of that.
#[derive(Clone, PartialEq, Debug)]
pub struct Start {
    /// Nothing to start it with: no dev, and no repository to find or start one in.
    pub blocked: bool,
    /// What stands in for a dev while none is picked.
    pub nobody: String,
    /// What Start will do.
    pub hint: String,
    /// What its button says.
    pub verb: &'static str,
}

/// With no dev, Start finds it one: the dev in the repository it's for, or a new one
/// started there.
pub fn start_of(ticket: &Ticket) -> Start {
    let repo = first_repo(ticket);
    let (nobody, hint) = match (&repo, ticket.dev.is_empty()) {
        (_, false) => (
            "No dev yet".to_string(),
            "Send it to its dev, which starts on it".to_string(),
        ),
        (Some(repo), true) => (
            format!("A dev in {repo}"),
            format!("Give it to the dev in {repo}, starting one there if there's none"),
        ),
        (None, true) => (
            "No dev yet".to_string(),
            "Give it to a dev first, or say which repository it's for".to_string(),
        ),
    };
    let again = picks_up(ticket);
    Start {
        blocked: ticket.dev.is_empty() && repo.is_none(),
        nobody,
        hint: if again {
            format!("{hint}. It goes on from where it was left")
        } else {
            hint
        },
        verb: if again { "Pick back up" } else { "Start" },
    }
}

/// What a ticket's dev is saying of it right now, beyond the ticket's own note.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Watch {
    /// What the dev is doing, while it works on this ticket.
    pub step: String,
    /// The dev waits on the user in its own session: an approval, or a question.
    pub needs: bool,
    /// The dev's sign-in ran out in the middle of it.
    pub signed_out: bool,
    /// The dev can't be reached, and the ticket is its to move.
    pub unreachable: bool,
}

impl Watch {
    /// What's wrong, in a sentence each, for the user to act on.
    pub fn warnings(&self) -> Vec<&'static str> {
        [
            (
                self.needs,
                "Its dev is waiting on you: an approval or a question, in the dev's session.",
            ),
            (
                self.signed_out,
                "Its dev's sign-in ran out. Sign in again on its machine (its session offers to), and it goes on from where it stopped.",
            ),
            (self.unreachable, "Its dev can't be reached right now."),
        ]
        .into_iter()
        .filter_map(|(on, said)| on.then_some(said))
        .collect()
    }
}

pub fn watch(ticket: &Ticket, dev: Option<&FactoryDev>) -> Watch {
    let Some(dev) = dev else {
        return Watch::default();
    };
    let status = ticket.status.as_str();
    let at_work = matches!(status, "working" | "shipping");
    let on_it = dev.ticket == ticket.id;
    Watch {
        step: if at_work && on_it {
            dev.step.clone()
        } else {
            String::new()
        },
        needs: dev.state == "approval" && on_it && status != "review",
        signed_out: dev.state == "signin" && on_it && at_work,
        unreachable: dev.state == "offline"
            && matches!(status, "ready" | "working" | "shipping" | "review"),
    }
}

/// One step of a ticket's life, as its view draws the line of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// Behind it.
    Past,
    /// Where it is.
    Now,
    /// Still to come.
    Ahead,
    /// Not on its way: the review of a ticket that ships without one.
    Skipped,
    /// Where it failed.
    Failed,
}

/// A ticket's life, a step at a time: `(status, what it's called, where the ticket is with
/// it)`. Failed isn't a step of its own, it's where the line stops: where the ticket's last
/// run got to, or, from a factory that doesn't say, in shipping if a review was put up and
/// at work if none was.
pub fn life(ticket: &Ticket) -> Vec<(&'static str, &'static str, Step)> {
    const LIFE: [(&str, &str); 6] = [
        ("backlog", "Backlog"),
        ("ready", "Ready"),
        ("working", "Working"),
        ("review", "Review"),
        ("shipping", "Shipping"),
        ("done", "Done"),
    ];
    let failed = ticket.status == "failed";
    let during = ticket.left.as_ref().map(|left| left.during.as_str());
    let at = match ticket.status.as_str() {
        "failed" if during == Some("working") => "working",
        "failed" if during.is_some() || ticket.review.is_some() => "shipping",
        "failed" => "working",
        status => status,
    };
    let now = LIFE
        .iter()
        .position(|(status, _)| *status == at)
        .unwrap_or(0);
    LIFE.iter()
        .enumerate()
        .map(|(i, (status, label))| {
            let step = match i.cmp(&now) {
                std::cmp::Ordering::Equal if failed => Step::Failed,
                // Done is an end, not somewhere it's still at.
                std::cmp::Ordering::Equal if *status == "done" => Step::Past,
                std::cmp::Ordering::Equal => Step::Now,
                _ if *status == "review" && ticket.skip_review => Step::Skipped,
                std::cmp::Ordering::Less => Step::Past,
                std::cmp::Ordering::Greater => Step::Ahead,
            };
            (*status, *label, step)
        })
        .collect()
}

/// Where a dev stands, as its card under the board says it.
#[derive(Clone, PartialEq, Debug)]
pub struct Standing {
    /// What its dot shows: a dev's `state`, or `review` for one whose work waits.
    pub dot: &'static str,
    /// In a word or two: free, working, needs you, needs sign-in, can't be reached, stopped.
    pub words: &'static str,
    /// Whether it's the user it waits for, and for what.
    pub needs: Option<&'static str>,
}

/// A dev's standing: its session's state, and where it is with its ticket.
pub fn standing(dev: &FactoryDev) -> Standing {
    let busy = matches!(dev.phase.as_str(), "working" | "review" | "shipping");
    let (dot, words, needs) = match (dev.state.as_str(), dev.phase.as_str()) {
        ("offline", _) if dev.restart => ("offline", "stopped", None),
        ("offline", _) => ("offline", "can't be reached", None),
        ("approval", _) => (
            "approval",
            "needs you",
            Some("An approval or a question waits in its session."),
        ),
        ("signin", _) => (
            "signin",
            "needs sign-in",
            Some("Its sign-in ran out: sign in again on its machine, and it goes on."),
        ),
        (_, "review") => (
            "review",
            "needs you",
            Some("Its work is up for your go or no go."),
        ),
        ("working", "shipping") => ("shipping", "shipping", None),
        ("working", _) => ("working", "working", None),
        // Between turns, with a ticket in hand.
        (_, _) if busy => ("idle", "paused", None),
        _ => ("idle", "free", None),
    };
    Standing { dot, words, needs }
}

/// The ticket a dev is on, if it's one of the board's and the dev hasn't finished it.
pub fn dev_ticket<'a>(factory: &'a Factory, dev: &FactoryDev) -> Option<&'a Ticket> {
    let busy = matches!(dev.phase.as_str(), "working" | "review" | "shipping");
    factory
        .tickets
        .iter()
        .find(|t| busy && !dev.ticket.is_empty() && t.id == dev.ticket)
}

/// What a dev takes next: its queue, in the order the factory sends them.
pub fn up_next<'a>(factory: &'a Factory, dev: &FactoryDev) -> Vec<&'a Ticket> {
    dev.queue
        .iter()
        .filter_map(|id| factory.tickets.iter().find(|t| t.id == *id))
        .collect()
}

/// The tickets that are a dev's and ready, but in no queue: given to it and never lined
/// up, or taken back from it. They wait to be started or queued by hand.
pub fn set_aside<'a>(factory: &'a Factory, dev: &FactoryDev) -> Vec<&'a Ticket> {
    column(factory, &["ready"])
        .into_iter()
        .filter(|t| !dev.id.is_empty() && t.dev == dev.id && !dev.queue.contains(&t.id))
        .collect()
}

/// What a dev has in hand, if it's busy: a ticket of the board's that's with it, or what
/// it says itself it's on (`its own work` when that's no ticket).
pub fn in_hand(factory: &Factory, dev: &FactoryDev) -> Option<String> {
    let with = |t: &&Ticket| {
        t.dev == dev.id && matches!(t.status.as_str(), "working" | "review" | "shipping")
    };
    if let Some(ticket) = factory.tickets.iter().find(with) {
        return Some(ticket.id.clone());
    }
    matches!(dev.phase.as_str(), "working" | "review" | "shipping").then(|| {
        match dev.ticket.as_str() {
            "" => "its own work".to_string(),
            ticket => ticket.to_string(),
        }
    })
}

/// The dev a ticket goes to: the one it's assigned to, or, with none, the board's dev in
/// one of its repositories, as the factory finds it (one that's free first, then the one
/// with the least lined up).
pub fn dev_for<'a>(factory: &'a Factory, ticket: &Ticket) -> Option<&'a FactoryDev> {
    if !ticket.dev.is_empty() {
        return factory.devs.iter().find(|d| d.id == ticket.dev);
    }
    let works_in = |dev: &FactoryDev, repo: &str| {
        let repo = repo.trim().trim_end_matches('/');
        let cwd = dev.cwd.trim_end_matches('/');
        if repo.is_empty() {
            false
        } else if repo.starts_with(['~', '/']) {
            cwd == repo
        } else {
            let folder = cwd.rsplit('/').next().unwrap_or(cwd);
            folder.eq_ignore_ascii_case(repo)
        }
    };
    let mut there: Vec<&FactoryDev> = Vec::new();
    for repo in &ticket.repos {
        for dev in factory.devs.iter().filter(|dev| works_in(dev, repo)) {
            if !there.iter().any(|have| have.id == dev.id) {
                there.push(dev);
            }
        }
    }
    there
        .into_iter()
        .min_by_key(|dev| (in_hand(factory, dev).is_some(), dev.queue.len()))
}

/// How a ticket that could be started stands with its dev's queue.
#[derive(Clone, PartialEq, Debug)]
pub enum Line {
    /// Its dev is free, or it has none yet: Start sends it now.
    Start,
    /// Its dev is busy, so it's lined up instead: behind `ahead` others, after what the
    /// dev is `on`.
    Queue {
        dev: String,
        on: String,
        ahead: usize,
    },
    /// It's in its dev's queue: at `place` (from 1) of `of`. `held` says why nothing is
    /// being sent from that queue, if nothing is; `free`, that its dev has nothing in hand.
    Queued {
        dev: String,
        place: usize,
        of: usize,
        held: String,
        free: bool,
    },
}

pub fn line_of(factory: &Factory, ticket: &Ticket) -> Line {
    let queued = factory.devs.iter().find_map(|dev| {
        let at = dev.queue.iter().position(|id| *id == ticket.id)?;
        Some((dev, at))
    });
    if let Some((dev, at)) = queued {
        return Line::Queued {
            dev: dev.name.clone(),
            place: at + 1,
            of: dev.queue.len(),
            held: dev.held.clone(),
            free: in_hand(factory, dev).is_none(),
        };
    }
    match dev_for(factory, ticket) {
        Some(dev) => match in_hand(factory, dev) {
            Some(on) if on != ticket.id => Line::Queue {
                dev: dev.name.clone(),
                on,
                ahead: dev.queue.len(),
            },
            _ => Line::Start,
        },
        None => Line::Start,
    }
}

/// `1st`, `2nd`, `3rd`, `11th`.
pub fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Where a ticket dragged from `from` in a queue lands when it's dropped on the row at
/// `on`: before it. The factory counts places with the ticket taken out, so one moved down
/// its own queue lands a place earlier than the row it was dropped on. `None` when that's
/// where it already is.
pub fn dropped_at(from: Option<usize>, on: usize) -> Option<usize> {
    match from {
        Some(from) if from == on || from + 1 == on => None,
        Some(from) if from < on => Some(on - 1),
        _ => Some(on),
    }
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
        // The devs under the columns, folded or open as they were left: open where there's
        // room for them, until it's said otherwise.
        self.board.write().devs_folded = host::store_get("devsFolded")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| self.media.peek().tight);
        self.board.write().repos_folded = host::store_get("reposFolded")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        self.set_up_calendar();
        // The board, or its calendar, is what a factory is for, so it's what its page opens
        // on: the chat is a switch away, beside it or in its place.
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

    /// Lines ticket `id` up for dev `dev` (its own, or the one the factory finds it, when
    /// empty): at `at` in the queue, or last. A dev that's free starts on it at once.
    pub fn queue_ticket(self, id: &str, dev: &str, at: Option<usize>) {
        let mut request = json!({ "op": "queue", "ticket": id, "dev": dev });
        if let Some(at) = at {
            request["at"] = json!(at);
        }
        self.board_op(request, true);
    }

    /// A ticket being dragged was dropped on dev `dev`'s card: on the row at `on` of its
    /// queue, or on the card itself, which is the end of it. Only a ticket that could be
    /// started is lined up.
    pub fn drop_on_dev(mut self, dev: &FactoryDev, on: Option<usize>) {
        let Some(id) = self.board.write().dragging.take() else {
            return;
        };
        let Some(ticket) = self.ticket(&id) else {
            return;
        };
        if !matches!(ticket.status.as_str(), "backlog" | "ready" | "failed") {
            self.toast(
                format!(
                    "{id} is {}: only a ticket that isn't started yet is queued.",
                    ticket.status
                ),
                5000,
            );
            return;
        }
        let from = dev.queue.iter().position(|q| *q == id);
        let at = match on {
            Some(on) => match dropped_at(from, on) {
                Some(at) => Some(at),
                None => return,
            },
            // Already last.
            None if from.is_some_and(|from| from + 1 == dev.queue.len()) => return,
            None => None,
        };
        self.queue_ticket(&id, &dev.id, at);
    }

    /// Whether the board is waiting on the factory for `what` (`start T-3`).
    pub fn board_busy(&self, what: &str) -> bool {
        self.board.read().busy.as_deref() == Some(what)
    }

    // ------------------------------------------------------------ a ticket, open

    /// Opens a ticket to read, wherever it is: what it asks for, where it stands and what
    /// can be done with it there, with its review and, when it's up for one, the verdict.
    /// One that hasn't started is changed from there (see [`Self::edit_open_ticket`]).
    pub fn open_ticket(mut self, id: &str) {
        if self.ticket(id).is_none() {
            return;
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

    /// Opens the form on the ticket that's open, if it can still be written.
    pub fn edit_open_ticket(self) {
        let Some(id) = self.board.peek().open.clone() else {
            return;
        };
        if self.ticket(&id).is_some_and(|t| can_edit(&t.status)) {
            self.edit_ticket(Some(&id));
        }
    }

    /// Goes from the open ticket to the one before it in its column (`back`), or after.
    pub fn step_ticket(self, back: bool) {
        let Some(id) = self.board.peek().open.clone() else {
            return;
        };
        let beside = self.factory.peek().as_ref().map(|f| neighbors(f, &id));
        let to = match beside {
            Some((before, _)) if back => before,
            Some((_, after)) => after,
            None => None,
        };
        if let Some(to) = to {
            self.open_ticket(&to);
            // From its top, wherever the last one was left.
            spawn_session(async move {
                host::next_frame().await;
                host::scroll_into_view("tv-top", true);
            });
        }
    }

    /// A key pressed while a ticket is open and nothing is over it, outside any field:
    /// `e` changes it, and ← → (or k and j) go to the tickets beside it. Whether it was
    /// one of those.
    pub fn ticket_key(self, key: &str) -> bool {
        let board = self.board.peek().clone();
        let covered = board.draft.is_some() || board.devs || board.repos.is_some() || board.trash;
        if board.open.is_none() || covered || self.full.peek().is_some() {
            return false;
        }
        match key {
            "e" | "E" => self.edit_open_ticket(),
            "ArrowLeft" | "k" | "K" => self.step_ticket(true),
            "ArrowRight" | "j" | "J" => self.step_ticket(false),
            _ => return false,
        }
        true
    }

    /// Folds the devs under the columns down to a line, or opens them, and keeps which.
    pub fn fold_devs(mut self, folded: bool) {
        self.board.write().devs_folded = folded;
        host::store_set("devsFolded", &json!(folded));
    }

    /// Folds a repository's tickets away in every column, or has them back, and keeps which.
    pub fn fold_repo(mut self, key: &str) {
        let folded = {
            let folded = &mut self.board.write().repos_folded;
            match folded.iter().position(|k| k == key) {
                Some(at) => {
                    folded.remove(at);
                }
                None => folded.push(key.to_string()),
            }
            folded.clone()
        };
        host::store_set("reposFolded", &json!(folded));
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
        if self.is_prs() {
            // A pull request's change is found as a ticket's is, by its id.
            return match self.inbox.peek().open.clone() {
                Some(id) => json!({ "ticket": id }),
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
            wanted: Wanted::Scope,
            ..RepoPicker::default()
        });
        self.push_layer(Layer::RepoPicker);
        self.browse_repos(cwd, true);
    }

    /// Opens the picker for the directory a new dev works in, from the devs: near what's
    /// typed there, or beside the board's last dev, where the other repositories are.
    pub fn open_dev_picker(mut self) {
        if self.board.peek().repos.is_some() || !self.board.peek().devs {
            return;
        }
        let typed = self.board.peek().dev_dir.trim().to_string();
        let near = if typed.is_empty() {
            let factory = self.factory.peek();
            let devs = factory.as_ref().map(|f| f.devs.as_slice()).unwrap_or(&[]);
            devs.iter()
                .rev()
                .find(|dev| dev.here && !dev.cwd.is_empty())
                .map(|dev| dev.cwd.clone())
                .unwrap_or_default()
        } else {
            typed
        };
        self.board.write().repos = Some(RepoPicker {
            loading: true,
            wanted: Wanted::Dev,
            ..RepoPicker::default()
        });
        self.push_layer(Layer::RepoPicker);
        self.browse_repos(near, true);
    }

    pub fn close_repo_picker(mut self) {
        let Some(wanted) = self.board.peek().repos.as_ref().map(|p| p.wanted) else {
            return;
        };
        self.board.write().repos = None;
        self.drop_layer(Layer::RepoPicker);
        // Back where the picker was opened from: the prompt, the form, or the devs.
        match wanted {
            Wanted::Scope => self.focus_prompt(),
            _ if self.media.peek().touch => {}
            Wanted::Repo => host::focus("tk-repos"),
            Wanted::Dev => host::focus("dv-dir"),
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
                picker.took(reply);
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
        let into = self.board.peek().repos.as_ref().and_then(|p| p.child(name));
        if let Some(into) = into {
            self.browse_repos(into, false);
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
        match picker.wanted {
            Wanted::Scope => {
                // The session adds it, and says so.
                self.close_repo_picker();
                let added = json!({ "t": "send", "text": format!("/add-dir {}", picker.path) });
                if self.send(added, false) {
                    self.scroll_to_bottom(true);
                }
            }
            Wanted::Repo => {
                if let Some(draft) = self.board.write().draft.as_mut() {
                    draft.repos = append_repo(&draft.repos, &picker.shown, &[&picker.path]);
                }
                self.close_repo_picker();
            }
            // Picked is as good as typed and started: the dev starts there.
            Wanted::Dev => {
                self.board.write().dev_dir = picker.shown.clone();
                self.close_repo_picker();
                self.start_dev();
            }
        }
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
            // A new dev is offered the repository of the ticket they're opened for.
            board.dev_dir = devs_dir(&board, self.factory.peek().as_ref());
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
        // The picker over them goes with them.
        if self.board.peek().repos.is_some() {
            self.board.write().repos = None;
            self.drop_layer(Layer::RepoPicker);
        }
        {
            let mut board = self.board.write();
            board.devs = false;
            board.devs_for = None;
            board.dev_dir.clear();
        }
        self.drop_layer(Layer::Devs);
    }

    /// Starts a dev in the directory typed or picked in the devs.
    pub fn start_dev(mut self) {
        let typed = self.board.peek().dev_dir.trim().to_string();
        if typed.is_empty() {
            host::focus("dv-dir");
            return;
        }
        self.board_op(json!({ "op": "start_dev", "dir": typed }), true);
        self.board.write().dev_dir.clear();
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
    use crate::wire::Left;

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
    fn a_dev_takes_next_what_its_queue_has_in_the_queues_order() {
        let of = |id: &str, status: &str, dev: &str, updated: u64| Ticket {
            dev: dev.into(),
            repos: vec!["~/dev/api".into()],
            ..ticket(id, status, 1, updated)
        };
        let dev = |id: &str, queue: &[&str]| FactoryDev {
            id: id.into(),
            name: id.replace("dev-", "d"),
            cwd: "~/dev/api".into(),
            queue: queue.iter().map(|q| q.to_string()).collect(),
            ..FactoryDev::default()
        };
        let mut factory = Factory {
            tickets: vec![
                of("T-1", "ready", "dev-1", 5),
                of("T-2", "ready", "dev-2", 6),
                of("T-3", "ready", "dev-1", 9),
                of("T-4", "working", "dev-1", 7),
                of("T-5", "backlog", "dev-1", 8),
                of("T-6", "ready", "", 4),
                of("T-7", "ready", "dev-1", 3),
            ],
            devs: vec![dev("dev-1", &["T-1", "T-3", "T-99"]), dev("dev-2", &[])],
            ..Factory::default()
        };
        let ids = |tickets: Vec<&Ticket>| -> Vec<String> {
            tickets.iter().map(|t| t.id.clone()).collect()
        };
        // Its queue, as the factory has it, whatever order the column lists them in; one
        // the board no longer has isn't shown.
        assert_eq!(ids(up_next(&factory, &factory.devs[0])), ["T-1", "T-3"]);
        assert!(up_next(&factory, &factory.devs[1]).is_empty());
        // What's its and ready but was never lined up is set aside, to start or queue.
        assert_eq!(ids(set_aside(&factory, &factory.devs[0])), ["T-7"]);
        assert_eq!(ids(set_aside(&factory, &factory.devs[1])), ["T-2"]);
        assert!(set_aside(&factory, &FactoryDev::default()).is_empty());
        // A dev with a ticket of the board's is busy, whatever it has said yet; so is one
        // that says it's on work of its own.
        assert_eq!(in_hand(&factory, &factory.devs[0]).as_deref(), Some("T-4"));
        assert_eq!(in_hand(&factory, &factory.devs[1]), None);
        let own = FactoryDev {
            phase: "working".into(),
            ..dev("dev-3", &[])
        };
        assert_eq!(in_hand(&factory, &own).as_deref(), Some("its own work"));

        // A ticket in a queue says its place there; one whose dev is busy is lined up
        // rather than started; one whose dev is free starts.
        let line = |factory: &Factory, id: &str| {
            line_of(
                factory,
                factory.tickets.iter().find(|t| t.id == id).unwrap(),
            )
        };
        assert_eq!(
            line(&factory, "T-3"),
            Line::Queued {
                dev: "d1".into(),
                place: 2,
                of: 3,
                held: String::new(),
                free: false
            }
        );
        assert_eq!(
            line(&factory, "T-7"),
            Line::Queue {
                dev: "d1".into(),
                on: "T-4".into(),
                ahead: 3
            }
        );
        assert_eq!(line(&factory, "T-2"), Line::Start);
        // With no dev, it's the dev in its repository: the free one of two.
        assert_eq!(
            dev_for(&factory, &factory.tickets[5]).map(|d| d.id.as_str()),
            Some("dev-2")
        );
        assert_eq!(line(&factory, "T-6"), Line::Start);
        factory.devs.pop();
        assert_eq!(
            line(&factory, "T-6"),
            Line::Queue {
                dev: "d1".into(),
                on: "T-4".into(),
                ahead: 3
            }
        );
        // A repository written as its folder's name finds the dev there too; one no dev
        // works in finds none, and Start is what finds or starts one.
        factory.tickets[5].repos = vec!["API".into()];
        assert!(dev_for(&factory, &factory.tickets[5]).is_some());
        factory.tickets[5].repos = vec!["~/dev/web".into()];
        assert!(dev_for(&factory, &factory.tickets[5]).is_none());
        assert_eq!(line(&factory, "T-6"), Line::Start);

        // What it's on now is the board's ticket, while it has it.
        let dev = |ticket: &str, phase: &str| FactoryDev {
            id: "dev-1".into(),
            ticket: ticket.into(),
            phase: phase.into(),
            ..FactoryDev::default()
        };
        let on = |dev: &FactoryDev| dev_ticket(&factory, dev).map(|t| t.id.clone());
        assert_eq!(on(&dev("T-4", "working")).as_deref(), Some("T-4"));
        assert_eq!(on(&dev("T-4", "shipped")), None);
        assert_eq!(on(&dev("", "working")), None);
        assert_eq!(on(&dev("T-99", "working")), None);
    }

    #[test]
    fn a_ticket_dropped_on_a_queues_row_lands_before_it() {
        // From outside the queue: where it was dropped.
        assert_eq!(dropped_at(None, 0), Some(0));
        assert_eq!(dropped_at(None, 2), Some(2));
        // Up its own queue: the same. Down it: a place earlier, since it's taken out first.
        assert_eq!(dropped_at(Some(3), 1), Some(1));
        assert_eq!(dropped_at(Some(0), 2), Some(1));
        assert_eq!(dropped_at(Some(0), 3), Some(2));
        // On itself, or on the one after it, is where it is.
        assert_eq!(dropped_at(Some(1), 1), None);
        assert_eq!(dropped_at(Some(1), 2), None);
        assert_eq!(
            [1, 2, 3, 4, 11, 12, 13, 21, 22, 103, 111].map(ordinal),
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "103rd",
                "111th"
            ]
        );
    }

    #[test]
    fn a_dev_stands_as_its_session_and_its_ticket_have_it() {
        let dev = |state: &str, phase: &str, restart: bool| FactoryDev {
            state: state.into(),
            phase: phase.into(),
            restart,
            ..FactoryDev::default()
        };
        let words = |state: &str, phase: &str| standing(&dev(state, phase, false)).words;
        assert_eq!(words("idle", ""), "free");
        assert_eq!(words("idle", "shipped"), "free");
        assert_eq!(words("working", "working"), "working");
        assert_eq!(words("working", "shipping"), "shipping");
        assert_eq!(words("working", ""), "working");
        assert_eq!(words("idle", "working"), "paused");
        assert_eq!(words("signin", "working"), "needs sign-in");
        assert_eq!(words("offline", "working"), "can't be reached");
        assert_eq!(standing(&dev("offline", "", true)).words, "stopped");
        // What waits for the user says so, and for what: an approval, a sign-in, a verdict.
        for (state, phase) in [("approval", "working"), ("signin", ""), ("idle", "review")] {
            assert!(
                standing(&dev(state, phase, false)).needs.is_some(),
                "{state} {phase}"
            );
        }
        assert_eq!(words("idle", "review"), "needs you");
        assert_eq!(standing(&dev("idle", "review", false)).dot, "review");
        for (state, phase) in [("idle", ""), ("working", "working"), ("offline", "review")] {
            assert!(
                standing(&dev(state, phase, false)).needs.is_none(),
                "{state} {phase}"
            );
        }
    }

    #[test]
    fn a_tickets_life_is_a_line_of_steps_with_where_it_is() {
        let steps = |ticket: &Ticket| -> Vec<Step> {
            life(ticket).into_iter().map(|(_, _, step)| step).collect()
        };
        use Step::*;
        assert_eq!(
            steps(&ticket("T-1", "backlog", 1, 1)),
            [Now, Ahead, Ahead, Ahead, Ahead, Ahead]
        );
        assert_eq!(
            steps(&ticket("T-1", "review", 1, 1)),
            [Past, Past, Past, Now, Ahead, Ahead]
        );
        assert_eq!(steps(&ticket("T-1", "done", 1, 1)), [Past; 6]);
        // One that ships without review has no review on its way...
        let skips = |status: &str| Ticket {
            skip_review: true,
            ..ticket("T-1", status, 1, 1)
        };
        assert_eq!(
            steps(&skips("working")),
            [Past, Past, Now, Skipped, Ahead, Ahead]
        );
        assert_eq!(
            steps(&skips("done")),
            [Past, Past, Past, Skipped, Past, Past]
        );
        // ...unless its dev put it up for one all the same (an older dev).
        assert_eq!(steps(&skips("review"))[3], Now);
        // A ticket fails at work, or in shipping once its review was up.
        assert_eq!(
            steps(&ticket("T-1", "failed", 1, 1)),
            [Past, Past, Failed, Ahead, Ahead, Ahead]
        );
        let shipped_badly = Ticket {
            review: Some(tamale_core::wire::Review::default()),
            ..ticket("T-1", "failed", 1, 1)
        };
        assert_eq!(
            steps(&shipped_badly),
            [Past, Past, Past, Past, Failed, Ahead]
        );
        assert_eq!(life(&shipped_badly)[4].1, "Shipping");
        // Sent back once and then failed, it has a review and never got to shipping.
        let second_round = Ticket {
            left: Some(Left {
                during: "working".into(),
                ..Left::default()
            }),
            ..shipped_badly
        };
        assert_eq!(steps(&second_round)[2], Failed);
    }

    #[test]
    fn a_ticket_is_read_with_what_can_be_done_where_it_is() {
        // Written while no dev has it.
        for (status, edit) in [
            ("backlog", true),
            ("ready", true),
            ("working", false),
            ("review", false),
            ("shipping", false),
            ("done", false),
            // What stopped it may be the ticket itself.
            ("failed", true),
        ] {
            assert_eq!(can_edit(status), edit, "{status}");
        }
        // Start needs a dev, or a repository to find or start one in.
        let of = |dev: &str, repos: &[&str]| Ticket {
            dev: dev.into(),
            repos: repos.iter().map(|r| r.to_string()).collect(),
            ..ticket("T-1", "ready", 1, 1)
        };
        assert!(start_of(&of("", &[])).blocked);
        let found = start_of(&of("", &["~/dev/api"]));
        assert!(!found.blocked);
        assert_eq!(found.nobody, "A dev in ~/dev/api");
        assert!(found.hint.contains("starting one there"));
        assert!(!start_of(&of("dev-1", &[])).blocked);
        // One whose last run didn't ship goes on from there, wherever it waits now.
        assert_eq!(start_of(&of("dev-1", &[])).verb, "Start");
        let left = |status: &str| Ticket {
            left: Some(Left::default()),
            ..ticket("T-1", status, 1, 1)
        };
        for status in ["backlog", "ready", "failed"] {
            assert!(picks_up(&left(status)), "{status}");
            assert_eq!(start_of(&left(status)).verb, "Pick back up");
        }
        assert!(!picks_up(&left("working")) && !picks_up(&ticket("T-1", "failed", 1, 1)));
        // What its dev says of it: the step while it works on this ticket, and what's wrong.
        let dev = |state: &str, on: &str| FactoryDev {
            id: "dev-1".into(),
            state: state.into(),
            ticket: on.into(),
            step: "Run the tests".into(),
            ..FactoryDev::default()
        };
        let working = ticket("T-1", "working", 1, 1);
        assert_eq!(
            watch(&working, Some(&dev("working", "T-1"))).step,
            "Run the tests"
        );
        assert_eq!(watch(&working, Some(&dev("working", "T-2"))).step, "");
        assert_eq!(watch(&working, None), Watch::default());
        assert!(watch(&working, Some(&dev("approval", "T-1"))).needs);
        assert!(
            !watch(
                &ticket("T-1", "review", 1, 1),
                Some(&dev("approval", "T-1"))
            )
            .needs
        );
        assert!(watch(&working, Some(&dev("signin", "T-1"))).signed_out);
        let gone = watch(&working, Some(&dev("offline", "T-1")));
        assert!(gone.unreachable);
        assert_eq!(gone.warnings(), ["Its dev can't be reached right now."]);
        assert!(!watch(&ticket("T-1", "done", 1, 1), Some(&dev("offline", ""))).unreachable);
    }

    #[test]
    fn the_tickets_beside_one_are_its_columns() {
        let factory = Factory {
            tickets: vec![
                ticket("T-1", "backlog", 1, 9),
                ticket("T-2", "backlog", 2, 2),
                ticket("T-3", "ready", 3, 3),
                ticket("T-4", "working", 4, 4),
                ticket("T-5", "failed", 5, 5),
                ticket("T-7", "done", 7, 7),
            ],
            ..Factory::default()
        };
        let beside = |id: &str| {
            let (before, after) = neighbors(&factory, id);
            (before.unwrap_or_default(), after.unwrap_or_default())
        };
        assert_eq!(beside("T-1"), (String::new(), "T-2".into()));
        assert_eq!(beside("T-2"), ("T-1".into(), String::new()));
        // In progress lists what failed first, then what's working, then what's ready.
        assert_eq!(beside("T-4"), ("T-5".into(), "T-3".into()));
        assert_eq!(beside("T-7"), (String::new(), String::new()));
        assert_eq!(beside("T-99"), (String::new(), String::new()));
    }

    #[test]
    fn a_columns_tickets_are_together_by_repository_in_the_same_order_everywhere() {
        let of = |id: &str, status: &str, created: u64, repo: &str| Ticket {
            repos: vec![repo.into()],
            ..ticket(id, status, created, created)
        };
        let factory = Factory {
            tickets: vec![
                of("T-1", "backlog", 1, "~/dev/web"),
                of("T-2", "backlog", 2, ""),
                of("T-3", "backlog", 3, "/Volumes/SD1/API/"),
                of("T-4", "backlog", 4, "/Users/me/dev/web/"),
                of("T-5", "ready", 5, "~/dev/web"),
                of("T-6", "working", 6, "/Volumes/SD1/API"),
                of("T-7", "working", 7, "~/dev/web"),
            ],
            ..Factory::default()
        };
        let shown = |factory: &Factory, statuses: &[&str]| -> Vec<(String, Vec<String>)> {
            by_repo(factory, statuses)
                .into_iter()
                .map(|(repo, of)| (repo.name, of.iter().map(|t| t.id.clone()).collect()))
                .collect()
        };
        let group = |name: &str, ids: &[&str]| {
            (
                name.to_string(),
                ids.iter().map(|id| id.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            shown(&factory, COLUMNS[0].2),
            [
                group("API", &["T-3"]),
                // One path, written three ways.
                group("web", &["T-1", "T-4"]),
                group("No repository", &["T-2"]),
            ]
        );
        assert_eq!(
            shown(&factory, COLUMNS[1].2),
            [group("API", &["T-6"]), group("web", &["T-7", "T-5"])]
        );
        // The arrow keys go down the column as it's shown.
        assert_eq!(
            neighbors(&factory, "T-1"),
            (Some("T-3".into()), Some("T-4".into()))
        );
        // Two folders of one name are told apart.
        let twins = Factory {
            tickets: vec![
                of("T-1", "backlog", 1, "~/work/api"),
                of("T-2", "backlog", 2, "~/play/api"),
            ],
            ..Factory::default()
        };
        assert_eq!(
            shown(&twins, COLUMNS[0].2),
            [group("play/api", &["T-2"]), group("work/api", &["T-1"])]
        );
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
        // A ticket is reviewed unless the form says it isn't, and a form opened on one that
        // ships without review keeps that.
        assert_eq!(new.request()["skip_review"], false);
        assert_eq!(request["skip_review"], false);
        let skips = Draft::of(&Ticket {
            id: "T-4".into(),
            skip_review: true,
            ..Ticket::default()
        });
        assert_eq!(skips.request()["skip_review"], true);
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
