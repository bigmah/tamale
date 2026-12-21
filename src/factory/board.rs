//! The factory's board: its tickets and the devs it knows, as they're kept on disk.
//!
//! One JSON file, `factory/board.json` beside the saved sessions, rewritten whole whenever
//! the board changes. The factory is its only writer (a machine has one, see
//! `background::hold_factory_lock`), so nothing here locks the file.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::web::wire::Left;

/// Where a ticket is on the board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Written, not yet picked up.
    #[default]
    Backlog,
    /// Picked up: waiting for a dev, or for the word to start.
    Ready,
    /// A dev is on it.
    Working,
    /// The dev put it up for a go or a no go.
    Review,
    /// It was a go, and the dev is shipping it.
    Shipping,
    Done,
    /// The dev couldn't do it, or couldn't ship it.
    Failed,
}

impl Status {
    pub const ALL: [Status; 7] = [
        Status::Backlog,
        Status::Ready,
        Status::Working,
        Status::Review,
        Status::Shipping,
        Status::Done,
        Status::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Ready => "ready",
            Self::Working => "working",
            Self::Review => "review",
            Self::Shipping => "shipping",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|s| s.as_str() == text)
            .or(match text.as_str() {
                "todo" => Some(Self::Backlog),
                "in progress" | "in-progress" | "in_progress" => Some(Self::Ready),
                "shipped" => Some(Self::Done),
                _ => None,
            })
    }

    /// Whether a dev has it: its card moves by what the dev does, not by hand.
    pub fn with_dev(self) -> bool {
        matches!(self, Self::Working | Self::Review | Self::Shipping)
    }
}

/// A piece of work.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ticket {
    pub id: String,
    pub title: String,
    pub project: String,
    pub repos: Vec<String>,
    pub effort: String,
    pub description: String,
    pub ship_plan: String,
    pub acceptance: String,
    /// Whether it ships without the user's review: its dev does the work, verifies it and
    /// writes its review as for any ticket, then ships by the ship plan with no go to wait
    /// for. Off unless the user asked for it, and absent from the file while it's off.
    #[serde(skip_serializing_if = "is_false")]
    pub skip_review: bool,
    /// The day it's planned for, `YYYY-MM-DD` where the factory runs; empty if none. It's a
    /// plan and nothing more: nothing starts because of it, and its dev isn't told.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub day: String,
    pub status: Status,
    /// The dev it's assigned to, by its id here; empty if none.
    pub dev: String,
    pub round: u32,
    pub note: String,
    pub created: u64,
    pub updated: u64,
    /// Whether the dev has said it took the ticket, since it was last started: until then
    /// what the dev says of an earlier run of it doesn't count.
    pub taken: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    /// What its last run left, when that failed or was taken back: whoever is sent the
    /// ticket next goes on from there. It stays while they do, and goes once it's done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
    /// When it went in the trash (Unix seconds); 0 for one on the board.
    #[serde(skip_serializing_if = "is_zero")]
    pub trashed: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_false(on: &bool) -> bool {
    !*on
}

/// How long a ticket stays in the trash before it's gone for good.
pub const TRASH_DAYS: u64 = 30;

/// What a dev put up for a go or a no go.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    pub round: u32,
    pub headline: String,
    /// The review as the dev wrote it: markdown, with its artifact.
    pub text: String,
    pub branch: String,
    /// Where the change is, on the dev's machine, and the commit it's a change from.
    pub worktree: String,
    pub base: String,
    pub asked: Vec<Asked>,
    /// The no goes so far, oldest first.
    pub feedback: Vec<String>,
}

/// A question put to the dev about its review.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asked {
    pub question: String,
    pub answer: Option<String>,
    pub error: bool,
}

/// A dev the factory hands tickets to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevEntry {
    /// What the board calls it by, like `dev-2`.
    pub id: String,
    pub name: String,
    /// Its session's id on a hub, which a listing of this machine's sessions has too. A dev
    /// that's restarted gets another.
    pub sid: String,
    /// Its conversation, which a dev started again with `--continue` still has: how one on
    /// this machine is found after that.
    pub session_id: String,
    pub host: String,
    pub cwd: String,
    /// The tickets it takes next, by id, in the order it takes them: each is ready and
    /// assigned to it, and is sent to it when the one before has shipped.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<String>,
    /// Why nothing is being sent from its queue, if nothing is: [`PAUSED`] when the user
    /// said to wait, or else what stopped it, in words (a ticket of its failed, or was
    /// taken back from it).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub held: String,
}

/// What a queue is held by when the user paused it: only they set it going again. One held
/// by something that happened goes on by itself once its dev next ships a ticket.
pub const PAUSED: &str = "paused";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    pub tickets: Vec<Ticket>,
    /// Tickets taken off the board, which can be put back: oldest first. Nothing else
    /// looks at them, and each goes for good [`TRASH_DAYS`] after it was put here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trash: Vec<Ticket>,
    pub devs: Vec<DevEntry>,
    /// The numbers the next ticket and the next dev get.
    next_ticket: u32,
    next_dev: u32,
}

/// What a ticket is written with: each field given replaces what's there.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Fields {
    pub title: Option<String>,
    pub project: Option<String>,
    pub repos: Option<Vec<String>>,
    pub effort: Option<String>,
    pub description: Option<String>,
    pub ship_plan: Option<String>,
    pub acceptance: Option<String>,
    pub skip_review: Option<bool>,
    /// The day it's planned for (see [`Ticket::day`]); empty takes it off its day.
    pub day: Option<String>,
}

impl Fields {
    /// Why these can't be written to a ticket, if they can't: the day isn't one.
    pub fn check(&self) -> Result<(), String> {
        match self.day.as_deref().map(str::trim) {
            None | Some("") => Ok(()),
            Some(day) => date(day).map(|_| ()),
        }
    }

    /// Whether these only plan a ticket (or take it off its day), which leaves the ticket
    /// itself as it was.
    fn only_plans(&self) -> bool {
        self.day.is_some()
            && *self
                == Fields {
                    day: self.day.clone(),
                    ..Fields::default()
                }
    }

    fn apply(self, ticket: &mut Ticket) {
        let set = |slot: &mut String, value: Option<String>| {
            if let Some(value) = value {
                *slot = value.trim().to_string();
            }
        };
        set(&mut ticket.title, self.title);
        set(&mut ticket.project, self.project);
        set(&mut ticket.effort, self.effort);
        set(&mut ticket.description, self.description);
        set(&mut ticket.ship_plan, self.ship_plan);
        set(&mut ticket.acceptance, self.acceptance);
        set(&mut ticket.day, self.day);
        if let Some(repos) = self.repos {
            ticket.repos = repos
                .iter()
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect();
        }
        if let Some(skip) = self.skip_review {
            ticket.skip_review = skip;
        }
    }
}

impl Board {
    /// The board in `path`, or an empty one if there's none yet.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(|mut board: Self| {
                    board.on_this_machine(crate::web::this_machine, &crate::web::hostname());
                    board.failed_before();
                    board
                })
                .with_context(|| format!("reading {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Puts the devs kept under a name this machine went by before (`was_this` says which
    /// are) under `name`, the one it has now: they're this machine's still, and the next
    /// save keeps them so.
    fn on_this_machine(&mut self, was_this: impl Fn(&str) -> bool, name: &str) {
        for dev in &mut self.devs {
            if dev.host != name && was_this(&dev.host) {
                dev.host = name.to_string();
            }
        }
    }

    /// A ticket that failed before the board kept what a run leaves has that made up from
    /// what's there: why it failed, and its review's branch if it got as far as one.
    fn failed_before(&mut self) {
        for ticket in self.tickets.iter_mut().chain(&mut self.trash) {
            if ticket.status == Status::Failed && ticket.left.is_none() {
                let during = match ticket.review {
                    Some(_) => Status::Shipping,
                    None => Status::Working,
                };
                ticket.left = Some(ticket.leaves(None, ticket.note.clone(), during));
            }
        }
    }

    /// Written whole, then moved into place, so a reader never sees half of it.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            crate::secure::private_dir(dir)
                .with_context(|| format!("securing {}", dir.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        crate::secure::write_private(&tmp, serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }

    pub fn ticket(&self, id: &str) -> Option<&Ticket> {
        let id = ticket_id(id);
        self.tickets.iter().find(|t| t.id.eq_ignore_ascii_case(&id))
    }

    pub fn ticket_mut(&mut self, id: &str) -> Option<&mut Ticket> {
        let id = ticket_id(id);
        self.tickets
            .iter_mut()
            .find(|t| t.id.eq_ignore_ascii_case(&id))
    }

    /// A ticket in the trash.
    pub fn trashed(&self, id: &str) -> Option<&Ticket> {
        let id = ticket_id(id);
        self.trash.iter().find(|t| t.id.eq_ignore_ascii_case(&id))
    }

    /// Moves ticket `id` off the board into the trash, and empties the trash of what's been
    /// there longer than [`TRASH_DAYS`]. Whether there was one.
    pub fn trash_ticket(&mut self, id: &str, now: u64) -> bool {
        let id = ticket_id(id);
        let Some(at) = self
            .tickets
            .iter()
            .position(|t| t.id.eq_ignore_ascii_case(&id))
        else {
            return false;
        };
        let mut ticket = self.tickets.remove(at);
        ticket.trashed = now.max(1);
        self.trash.push(ticket);
        let keep = TRASH_DAYS * 24 * 3600;
        self.trash.retain(|t| now.saturating_sub(t.trashed) < keep);
        true
    }

    /// Puts ticket `id` back on the board from the trash, where it was. One assigned to a
    /// dev that's no longer on the board is assigned to no one.
    pub fn restore_ticket(&mut self, id: &str, now: u64) -> Option<&Ticket> {
        let id = ticket_id(id);
        let at = self
            .trash
            .iter()
            .position(|t| t.id.eq_ignore_ascii_case(&id))?;
        let mut ticket = self.trash.remove(at);
        ticket.trashed = 0;
        ticket.updated = now;
        if !ticket.dev.is_empty() && !self.devs.iter().any(|d| d.id == ticket.dev) {
            ticket.dev.clear();
        }
        self.tickets.push(ticket);
        self.tickets.last()
    }

    /// Removes ticket `id` from the trash for good. Whether it was there.
    pub fn purge_ticket(&mut self, id: &str) -> bool {
        let id = ticket_id(id);
        let before = self.trash.len();
        self.trash.retain(|t| !t.id.eq_ignore_ascii_case(&id));
        self.trash.len() != before
    }

    /// The dev `key` names: its id, or else its name, its folder or its session.
    pub fn dev(&self, key: &str) -> Option<&DevEntry> {
        let key = key.trim().to_lowercase();
        if key.is_empty() {
            return None;
        }
        self.devs
            .iter()
            .find(|d| d.id == key)
            .or_else(|| self.devs.iter().find(|d| d.name.to_lowercase() == key))
            .or_else(|| {
                let mut found = self
                    .devs
                    .iter()
                    .filter(|d| d.sid.starts_with(&key) || d.cwd.to_lowercase().ends_with(&key));
                let first = found.next()?;
                found.next().is_none().then_some(first)
            })
    }

    /// The dev whose queue ticket `id` is in, and its place there, from 0.
    pub fn queued(&self, id: &str) -> Option<(&DevEntry, usize)> {
        let id = ticket_id(id);
        self.devs.iter().find_map(|dev| {
            let at = dev.queue.iter().position(|q| q.eq_ignore_ascii_case(&id))?;
            Some((dev, at))
        })
    }

    /// Puts ticket `id` in the queue of dev `dev` (its id), and takes it out of any place
    /// it had in one: at `at` among the others there, or last. Where it is now.
    pub fn enqueue(&mut self, dev: &str, id: &str, at: Option<usize>) -> Option<usize> {
        let id = self.ticket(id)?.id.clone();
        self.unqueue(&id);
        let entry = self.devs.iter_mut().find(|d| d.id == dev)?;
        let at = at.unwrap_or(usize::MAX).min(entry.queue.len());
        entry.queue.insert(at, id);
        Some(at)
    }

    /// Takes ticket `id` out of the queue it's in. Whether it was in one.
    pub fn unqueue(&mut self, id: &str) -> bool {
        let id = ticket_id(id);
        let mut was = false;
        for dev in &mut self.devs {
            let before = dev.queue.len();
            dev.queue.retain(|q| !q.eq_ignore_ascii_case(&id));
            was |= dev.queue.len() != before;
        }
        was
    }

    /// Keeps the queues to what can still be waiting in them: a ticket that's ready and
    /// assigned to the dev whose queue it's in, once. Anything else was started, moved,
    /// given to another or taken off the board since, whoever did that. And a queue with
    /// nothing left in it isn't held by what happened before: that was about what waited.
    pub fn tidy_queues(&mut self) {
        let Board { tickets, devs, .. } = self;
        for dev in devs {
            let mut seen: Vec<String> = Vec::new();
            dev.queue.retain(|id| {
                let waiting = tickets
                    .iter()
                    .any(|t| t.id == *id && t.dev == dev.id && t.status == Status::Ready);
                let first = !seen.contains(id);
                seen.push(id.clone());
                waiting && first
            });
            if dev.queue.is_empty() && dev.held != PAUSED {
                dev.held.clear();
            }
        }
    }

    /// Adds a ticket in the backlog. `None` if it has no title.
    pub fn add_ticket(&mut self, fields: Fields, now: u64) -> Option<&Ticket> {
        let mut ticket = Ticket::default();
        fields.apply(&mut ticket);
        if ticket.title.is_empty() {
            return None;
        }
        self.next_ticket += 1;
        ticket.id = format!("T-{}", self.next_ticket);
        ticket.created = now;
        ticket.updated = now;
        self.tickets.push(ticket);
        self.tickets.last()
    }

    /// Rewrites the fields given of ticket `id`. Whether there was one. Planning it for a
    /// day isn't news of the ticket: `updated` stays, which orders the columns and says when
    /// a done one was done.
    pub fn edit_ticket(&mut self, id: &str, fields: Fields, now: u64) -> bool {
        let Some(ticket) = self.ticket_mut(id) else {
            return false;
        };
        let title = ticket.title.clone();
        let planned = fields.only_plans();
        fields.apply(ticket);
        if ticket.title.is_empty() {
            ticket.title = title;
        }
        if !planned {
            ticket.updated = now;
        }
        true
    }

    /// Takes on a dev, under a name of its own on the board. One that's here already (the
    /// same session, or the same conversation started again) is brought up to date instead.
    pub fn add_dev(&mut self, mut dev: DevEntry) -> &DevEntry {
        let known = self.devs.iter().position(|d| {
            (!dev.sid.is_empty() && d.sid == dev.sid)
                || (!dev.session_id.is_empty() && d.session_id == dev.session_id)
        });
        if let Some(at) = known {
            let entry = &mut self.devs[at];
            entry.sid = dev.sid;
            if !dev.session_id.is_empty() {
                entry.session_id = dev.session_id;
            }
            entry.host = dev.host;
            entry.cwd = dev.cwd;
            return &self.devs[at];
        }
        self.next_dev += 1;
        dev.id = format!("dev-{}", self.next_dev);
        if dev.name.trim().is_empty() {
            dev.name = folder(&dev.cwd).unwrap_or(&dev.id).to_string();
        }
        self.devs.push(dev);
        self.devs.last().expect("just added")
    }
}

/// A ticket's id as the board writes it: `7`, `t7` and `T-7` all name `T-7`.
pub fn ticket_id(key: &str) -> String {
    let key = key.trim().trim_start_matches('#');
    let digits = key
        .strip_prefix(['T', 't'])
        .map(|rest| rest.trim_start_matches('-'))
        .unwrap_or(key);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        format!("T-{digits}")
    } else {
        key.to_string()
    }
}

/// The calendar date `text` writes as `YYYY-MM-DD`, or why it's none.
pub fn date(text: &str) -> Result<NaiveDate, String> {
    let text = text.trim();
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        // As it's written, and no other way (`2026-1-2`): days are compared as text.
        .filter(|day| day.to_string() == text)
        .ok_or_else(|| format!("“{text}” isn't a day. Write one like 2026-12-24."))
}

/// The last part of a path.
pub(super) fn folder(path: &str) -> Option<&str> {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty() && *name != "~")
}

/// Where the board is kept.
pub fn path() -> Result<PathBuf> {
    Ok(crate::session::dir()
        .context("couldn't find a data directory (HOME isn't set)")?
        .join("factory")
        .join("board.json"))
}

/// What a ticket that ships without review says of that to its dev, in the ticket's own
/// text: a dev that doesn't know the option (an older tamale) reads it too, and by putting
/// the work up as it always does it waits for a go, which is the safe way to be wrong.
pub const SKIPS_REVIEW: &str = "not needed. The user chose that this ticket ships as soon as \
    it's done, without their go. Do the work and verify it as you would before any review, \
    put it up with submit_review and write the review all the same (it's what the user reads \
    afterwards), and the go to ship follows at once. If you can't verify it against every \
    acceptance criterion, or shipping fails, don't ship it: call finish_ticket with `failed` \
    and say why";

impl Ticket {
    /// What its run leaves as it ends without shipping, over `why`, having got as far as
    /// `during`: the branch and worktree its dev (`dev`) last had for it, or else those of
    /// its review, or of the run before.
    pub fn leaves(&self, dev: Option<&crate::web::wire::Dev>, why: String, during: Status) -> Left {
        let mut left = Left {
            why,
            during: during.as_str().into(),
            round: self.round,
            ..Left::default()
        };
        let places = dev
            .map(|d| (&d.branch, &d.worktree, &d.base))
            .into_iter()
            .chain(
                self.review
                    .as_ref()
                    .map(|r| (&r.branch, &r.worktree, &r.base)),
            )
            .chain(
                self.left
                    .as_ref()
                    .map(|l| (&l.branch, &l.worktree, &l.base)),
            );
        for (branch, worktree, base) in places {
            if !branch.is_empty() {
                left.branch = branch.clone();
                left.worktree = worktree.clone();
                left.base = base.clone();
                break;
            }
        }
        left
    }

    /// What's added to [`Self::prompt`] for a dev that picks the ticket up after a run that
    /// didn't ship it: how that ended, what it left, and how to go on from there. It stands
    /// alone, since the dev may not be the one that had it, or may have had another since.
    /// Empty for a ticket that starts from nothing.
    pub fn pick_up(&self) -> String {
        let Some(left) = &self.left else {
            return String::new();
        };
        let mut out = String::from(
            "\n## Picking it up again\n\nThis ticket was started before and hasn't shipped. Go on \
             from where it was left rather than starting over.\n\n",
        );
        let why = match left.why.trim() {
            "" => "no reason was given",
            why => &why.replace('\n', "\n  "),
        };
        let stage = match Status::parse(&left.during) {
            Some(Status::Shipping) => "while it was being shipped",
            Some(Status::Review) => "while it was up for review",
            _ => "while it was being worked on",
        };
        let round = match left.round {
            0 => String::new(),
            n => format!(", in round {n}"),
        };
        out.push_str(&format!("- How it ended, {stage}{round}: {why}\n"));
        if left.branch.is_empty() {
            out.push_str(
                "- No branch was kept for it. `git worktree list` and `git branch --list \
                 'tamale/*'` show whether a worker left one.\n",
            );
        } else {
            out.push_str(&format!("- The work so far: branch `{}`", left.branch));
            if !left.worktree.is_empty() {
                out.push_str(&format!(", in the worktree `{}`", left.worktree));
            }
            if !left.base.is_empty() {
                out.push_str(&format!(", begun at commit `{}`", left.base));
            }
            out.push('\n');
        }
        let feedback = self.review.as_ref().map(|r| r.feedback.as_slice());
        for said in feedback.unwrap_or_default() {
            out.push_str(&format!(
                "- It was a no go before, with this feedback: {}\n",
                said.trim().replace('\n', "\n  ")
            ));
        }
        if !left.say.trim().is_empty() {
            out.push_str(&format!(
                "\nWhat the user says now, which goes before anything below:\n\n{}\n",
                left.say.trim()
            ));
        }
        out.push_str(
            "\nFirst see where things stand: whether that branch and worktree are still there, \
             what's on them (committed or not), and what has changed in the repository since. \
             Then check whether what stopped it still holds; if it does and you can't put it \
             right, say so with finish_ticket rather than run into it again.\n\n",
        );
        out.push_str(if left.during == Status::Shipping.as_str() {
            "The work itself was finished, so don't have it done again. Find out how far \
             shipping got (a merge half done, a branch pushed, a pull request opened) so that \
             nothing is done twice, and put right what stopped it: with a fresh worker whose \
             `base` is that branch if the change has to be different (a conflict to resolve, a \
             check to fix), or yourself if it doesn't.\n"
        } else {
            "Keep what's good of the work: a fresh worker gets that branch as its `base`, and a \
             spec that says what's there, what went wrong and what's left to do. If nothing \
             there is worth keeping, start from the ticket as it's written above.\n"
        });
        out.push_str(if self.skip_review {
            "\nThen put it up with submit_review and a review that says what went wrong and \
             what's different now; it ships after that as the ticket says.\n"
        } else {
            "\nThen put it up for review again, with a review that says what went wrong and \
             what's different now. A go it had before doesn't count for this: wait for a new \
             one.\n"
        });
        out
    }

    /// The ticket as a dev is given it.
    pub fn prompt(&self) -> String {
        let mut out = format!("# Ticket {}: {}\n", self.id, self.title);
        let mut line = |label: &str, value: &str| {
            if !value.trim().is_empty() {
                out.push_str(&format!("\n- {label}: {}", value.trim()));
            }
        };
        line("Project", &self.project);
        line("Repositories", &self.repos.join(", "));
        line("Effort", &self.effort);
        if self.skip_review {
            line("Review", SKIPS_REVIEW);
        }
        out.push('\n');
        let mut section = |heading: &str, body: &str, missing: &str| {
            let body = body.trim();
            out.push_str(&format!(
                "\n## {heading}\n\n{}\n",
                if body.is_empty() { missing } else { body }
            ));
        };
        section(
            "Description",
            &self.description,
            "(none written: go by the title)",
        );
        section(
            "Acceptance",
            &self.acceptance,
            "(none written: it works, and what's there still does)",
        );
        section(
            "Ship plan",
            &self.ship_plan,
            "(none written: merge the worker's branch into the branch this repository is on, \
             and nothing more)",
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(title: &str) -> Fields {
        Fields {
            title: Some(title.into()),
            ..Fields::default()
        }
    }

    #[test]
    fn tickets_are_numbered_and_found_however_their_id_is_written() {
        let mut board = Board::default();
        assert_eq!(
            board.add_ticket(fields("Rate limits"), 10).unwrap().id,
            "T-1"
        );
        assert_eq!(board.add_ticket(fields("Dark mode"), 11).unwrap().id, "T-2");
        assert!(board.add_ticket(fields("  "), 12).is_none());
        for key in ["T-2", "t2", "2", "#2", " t-2 "] {
            assert_eq!(board.ticket(key).unwrap().title, "Dark mode", "{key}");
        }
        assert!(board.ticket("3").is_none());
        // A number isn't used again once its ticket is gone.
        board.tickets.clear();
        assert_eq!(board.add_ticket(fields("Again"), 13).unwrap().id, "T-3");
    }

    #[test]
    fn a_ticket_that_failed_before_what_it_left_was_kept_can_be_picked_up() {
        let mut board = Board::default();
        board.add_ticket(fields("Rate limits"), 10);
        board.add_ticket(fields("Dark mode"), 10);
        for ticket in &mut board.tickets {
            ticket.status = Status::Failed;
            ticket.note = "The tests don't build on main.".into();
            ticket.round = 1;
        }
        board.tickets[1].review = Some(Review {
            branch: "tamale/dark-mode".into(),
            ..Review::default()
        });
        board.failed_before();
        let left = board.tickets[0].left.clone().unwrap();
        assert_eq!(
            (left.why.as_str(), left.during.as_str(), left.round),
            ("The tests don't build on main.", "working", 1)
        );
        // It doesn't make up a branch, and says how to look for one.
        let told = board.tickets[0].pick_up();
        assert!(told.contains("git worktree list"), "{told}");
        let left = board.tickets[1].left.clone().unwrap();
        assert_eq!(
            (left.branch.as_str(), left.during.as_str()),
            ("tamale/dark-mode", "shipping")
        );
        // One that ships without review still does, once it's picked up.
        board.tickets[1].skip_review = true;
        let told = board.tickets[1].pick_up();
        assert!(
            told.contains("ships after that as the ticket says"),
            "{told}"
        );
        assert!(!told.contains("wait for a new"), "{told}");
    }

    #[test]
    fn an_edit_replaces_only_what_it_gives() {
        let mut board = Board::default();
        board.add_ticket(
            Fields {
                title: Some("Rate limits".into()),
                acceptance: Some("429 past 10 requests a second".into()),
                repos: Some(vec!["~/dev/api".into(), " ".into()]),
                ..Fields::default()
            },
            10,
        );
        let edit = Fields {
            title: Some(" ".into()),
            ship_plan: Some("Merge and push".into()),
            ..Fields::default()
        };
        assert!(board.edit_ticket("1", edit, 20));
        let ticket = board.ticket("1").unwrap();
        assert_eq!(ticket.title, "Rate limits", "a blank title doesn't take");
        assert_eq!(ticket.acceptance, "429 past 10 requests a second");
        assert_eq!(ticket.ship_plan, "Merge and push");
        assert_eq!(ticket.repos, ["~/dev/api"]);
        assert_eq!((ticket.created, ticket.updated), (10, 20));
        assert!(!board.edit_ticket("9", Fields::default(), 20));
    }

    #[test]
    fn a_ticket_is_planned_for_a_day_and_an_older_board_reads_and_saves_without_one() {
        let dir = std::env::temp_dir().join(format!("tamale-board-{}", crate::session::new_id()));
        let path = dir.join("factory").join("board.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = r#"{ "tickets": [{ "id": "T-1", "title": "Rate limits", "status": "done",
            "created": 10, "updated": 15 }], "devs": [], "next_ticket": 1, "next_dev": 0 }"#;
        std::fs::write(&path, old).unwrap();
        let mut board = Board::load(&path).unwrap();
        assert_eq!(board.tickets[0].day, "");
        board.save(&path).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("\"day\""), "{written}");

        let on = |day: &str| Fields {
            day: Some(day.into()),
            ..Fields::default()
        };
        // Set, moved, and left by an edit that doesn't give it. Planning it says nothing
        // new of the ticket, which was done when it was.
        assert!(board.edit_ticket("1", on("2026-12-24"), 20));
        assert!(board.edit_ticket("1", on(" 2026-12-28 "), 21));
        assert_eq!(
            (board.tickets[0].day.as_str(), board.tickets[0].updated),
            ("2026-12-28", 15)
        );
        assert!(board.edit_ticket("1", fields("Rate limits on search"), 22));
        assert_eq!(
            (board.tickets[0].day.as_str(), board.tickets[0].updated),
            ("2026-12-28", 22)
        );
        // It's on disk, and goes to the trash and back with the ticket.
        board.save(&path).unwrap();
        let mut board = Board::load(&path).unwrap();
        assert_eq!(board.tickets[0].day, "2026-12-28");
        assert!(board.trash_ticket("1", 30));
        assert_eq!(board.trashed("1").unwrap().day, "2026-12-28");
        assert_eq!(board.restore_ticket("1", 40).unwrap().day, "2026-12-28");
        // Its dev is told nothing of it.
        assert!(!board.tickets[0].prompt().contains("2026-12-28"));
        // Cleared, it's gone from the file too.
        assert!(board.edit_ticket("1", on(""), 50));
        assert_eq!(board.tickets[0].updated, 40);
        let written = serde_json::to_string(&board).unwrap();
        assert!(!written.contains("\"day\""), "{written}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_day_there_is_is_a_day() {
        assert_eq!(date(" 2028-02-29 ").unwrap().to_string(), "2028-02-29");
        for not in [
            "2026-02-30",
            "2026-13-01",
            "2026-1-2",
            "tomorrow",
            "24.12.2026",
            "2026-12-24T09:00",
            "+2026-12-24",
            "",
        ] {
            assert!(date(not).unwrap_err().contains("isn't a day"), "{not}");
        }
    }

    #[test]
    fn a_dev_is_named_after_its_folder_and_known_again_when_it_comes_back() {
        let mut board = Board::default();
        let dev = |sid: &str, session: &str, cwd: &str| DevEntry {
            sid: sid.into(),
            session_id: session.into(),
            cwd: cwd.into(),
            host: "laptop".into(),
            ..DevEntry::default()
        };
        let first = board.add_dev(dev("aaaa", "s1", "~/dev/api")).clone();
        assert_eq!((first.id.as_str(), first.name.as_str()), ("dev-1", "api"));
        assert_eq!(board.add_dev(dev("bbbb", "s2", "~/dev/web")).id, "dev-2");
        // The same conversation, started again: another session id, the same dev.
        assert_eq!(board.add_dev(dev("cccc", "s1", "~/dev/api")).id, "dev-1");
        assert_eq!(board.devs.len(), 2);
        assert_eq!(board.devs[0].sid, "cccc");
        for key in ["dev-1", "API", "cc", "dev/api"] {
            assert_eq!(
                board.dev(key).map(|d| d.id.as_str()),
                Some("dev-1"),
                "{key}"
            );
        }
        assert!(board.dev("nothing").is_none());
        // A folder two of them are in names neither.
        board.add_dev(dev("dddd", "s3", "~/work/web"));
        assert!(board.dev("/web").is_none());
        assert_eq!(board.dev("dev/web").map(|d| d.id.as_str()), Some("dev-2"));
    }

    #[test]
    fn a_dev_kept_under_the_name_its_machine_went_by_before_is_still_that_machines() {
        // A Mac that went by what its network called it, and goes by its own name now.
        let (name, legacy) = ("tony-mbp-m4.local", "Mac-735.lan");
        let was_this = |host: &str| host == name || host == legacy;
        let mut board = Board::default();
        let dev = |sid: &str, cwd: &str, host: &str| DevEntry {
            sid: sid.into(),
            cwd: cwd.into(),
            host: host.into(),
            ..DevEntry::default()
        };
        board.add_dev(dev("aaaa", "~/dev/api", legacy));
        board.add_dev(dev("bbbb", "~/dev/web", name));
        board.add_dev(dev("cccc", "~/dev/site", "Tonys-Mac-mini.local"));
        // As it's kept, the first is still this machine's by the old name.
        assert!(was_this(&board.devs[0].host));
        board.on_this_machine(was_this, name);
        let hosts: Vec<&str> = board.devs.iter().map(|dev| dev.host.as_str()).collect();
        // Its own are under the name it has now; another machine's is left alone.
        assert_eq!(hosts, [name, name, "Tonys-Mac-mini.local"]);

        // Read from disk, a board's devs under this machine's old name come back under
        // its name: whatever compares a dev's host with this machine's finds it here.
        let Some(legacy) = tamale_core::machine::legacy_name() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("tamale-board-{}", crate::session::new_id()));
        let path = dir.join("factory").join("board.json");
        let mut kept = Board::default();
        kept.add_dev(dev("dddd", "~/dev/api", &legacy));
        assert!(crate::web::this_machine(&kept.devs[0].host));
        kept.save(&path).unwrap();
        let read = Board::load(&path).unwrap();
        assert_eq!(read.devs[0].host, crate::web::hostname());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_board_reads_back_as_it_was_saved() {
        let dir = std::env::temp_dir().join(format!("tamale-board-{}", crate::session::new_id()));
        let path = dir.join("factory").join("board.json");
        assert_eq!(Board::load(&path).unwrap(), Board::default());
        let mut board = Board::default();
        board.add_ticket(fields("Rate limits"), 10);
        board.tickets[0].status = Status::Review;
        board.tickets[0].review = Some(Review {
            round: 2,
            headline: "Ready".into(),
            asked: vec![Asked {
                question: "Why a bucket?".into(),
                answer: None,
                error: false,
            }],
            ..Review::default()
        });
        board.save(&path).unwrap();
        let read = Board::load(&path).unwrap();
        assert_eq!(read, board);
        // The next ticket still gets the next number.
        let mut read = read;
        assert_eq!(read.add_ticket(fields("Next"), 11).unwrap().id, "T-2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_trashed_ticket_leaves_the_board_until_its_put_back_or_its_time_is_up() {
        let mut board = Board::default();
        board.add_ticket(fields("Rate limits"), 10);
        board.add_ticket(fields("Dark mode"), 11);
        board.tickets[0].dev = "dev-9".into();
        assert!(board.trash_ticket("1", 100));
        assert!(!board.trash_ticket("1", 100), "it's gone from the board");
        assert!(board.ticket("1").is_none());
        assert_eq!(board.trashed("t1").unwrap().trashed, 100);
        // Back where it was, with the dev that's gone meanwhile let go of.
        let back = board.restore_ticket("T-1", 200).unwrap();
        assert_eq!(
            (back.trashed, back.updated, back.dev.as_str()),
            (0, 200, "")
        );
        assert!(board.trashed("1").is_none());
        assert!(board.restore_ticket("1", 200).is_none());
        // Gone for good: by hand, or once it's been there long enough.
        board.trash_ticket("2", 300);
        assert!(board.purge_ticket("2"));
        assert!(!board.purge_ticket("2"));
        board.trash_ticket("1", 300);
        board.add_ticket(fields("Next"), 400);
        board.trash_ticket("3", 300 + TRASH_DAYS * 24 * 3600);
        let ids: Vec<&str> = board.trash.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["T-3"]);
        // A number isn't used again while its ticket is in the trash, or after.
        assert_eq!(board.add_ticket(fields("Later"), 500).unwrap().id, "T-4");
    }

    #[test]
    fn a_devs_queue_keeps_its_order_and_only_what_still_waits_for_it() {
        let mut board = Board::default();
        for title in ["One", "Two", "Three", "Four"] {
            board.add_ticket(fields(title), 1);
        }
        let dev = |cwd: &str| DevEntry {
            sid: cwd.into(),
            cwd: cwd.into(),
            ..DevEntry::default()
        };
        let api = board.add_dev(dev("/srv/api")).id.clone();
        let web = board.add_dev(dev("/srv/web")).id.clone();
        for ticket in &mut board.tickets {
            ticket.status = Status::Ready;
            ticket.dev = api.clone();
        }
        // Last unless a place is given; however its id is written; never twice.
        assert_eq!(board.enqueue(&api, "T-1", None), Some(0));
        assert_eq!(board.enqueue(&api, "t2", None), Some(1));
        assert_eq!(board.enqueue(&api, "3", Some(0)), Some(0));
        assert_eq!(board.enqueue(&api, "T-1", Some(9)), Some(2));
        assert_eq!(board.devs[0].queue, ["T-3", "T-2", "T-1"]);
        assert_eq!(
            board.queued("t-2").map(|(d, at)| (d.id.as_str(), at)),
            Some(("dev-1", 1))
        );
        assert!(board.queued("T-4").is_none());
        assert_eq!(board.enqueue(&api, "T-9", None), None);
        assert_eq!(board.enqueue("dev-9", "T-4", None), None);
        // Into another's queue is out of the one it was in.
        board.ticket_mut("T-2").unwrap().dev = web.clone();
        assert_eq!(board.enqueue(&web, "T-2", None), Some(0));
        assert_eq!(board.devs[0].queue, ["T-3", "T-1"]);
        assert_eq!(board.devs[1].queue, ["T-2"]);
        // What's no longer waiting for its dev isn't in its queue: started, or given away.
        board.ticket_mut("T-3").unwrap().status = Status::Working;
        board.ticket_mut("T-2").unwrap().dev = api.clone();
        board.devs[0].held = "T-9 failed.".into();
        board.devs[1].held = PAUSED.into();
        board.tidy_queues();
        assert_eq!(board.devs[0].queue, ["T-1"]);
        assert!(board.devs[1].queue.is_empty());
        // A hold was about what waited; a pause is the user's, and stays.
        assert_eq!(board.devs[0].held, "T-9 failed.");
        assert_eq!(board.devs[1].held, PAUSED);
        assert!(board.unqueue("T-1"));
        assert!(!board.unqueue("T-1"));
        board.tidy_queues();
        assert_eq!(board.devs[0].held, "");
        // And it's on disk only when there is one.
        let saved = serde_json::to_value(&board).unwrap();
        assert!(saved["devs"][0].get("queue").is_none());
        assert!(saved["devs"][0].get("held").is_none());
        assert_eq!(saved["devs"][1]["held"], PAUSED);
    }

    #[test]
    fn statuses_read_in_the_words_people_use() {
        for status in Status::ALL {
            assert_eq!(Status::parse(status.as_str()), Some(status));
        }
        assert_eq!(Status::parse("In Progress"), Some(Status::Ready));
        assert_eq!(Status::parse("todo"), Some(Status::Backlog));
        assert_eq!(Status::parse("nowhere"), None);
    }

    #[test]
    fn a_ticket_reads_to_a_dev_with_what_to_do_when_a_part_is_missing() {
        let ticket = Ticket {
            id: "T-4".into(),
            title: "Rate limits".into(),
            project: "api".into(),
            description: "Limit /search.".into(),
            ..Ticket::default()
        };
        let prompt = ticket.prompt();
        assert!(
            prompt.starts_with("# Ticket T-4: Rate limits\n"),
            "{prompt}"
        );
        assert!(prompt.contains("- Project: api"));
        assert!(!prompt.contains("Effort"), "{prompt}");
        assert!(prompt.contains("## Description\n\nLimit /search."));
        assert!(prompt.contains("## Ship plan\n\n(none written: merge"));
        // An ordinary ticket says nothing of its review: it waits for one, as ever.
        assert!(!prompt.contains("Review"), "{prompt}");
    }

    #[test]
    fn a_ticket_that_skips_review_says_so_to_its_dev() {
        let ticket = Ticket {
            id: "T-5".into(),
            title: "Bump the copyright year".into(),
            skip_review: true,
            ..Ticket::default()
        };
        let prompt = ticket.prompt();
        assert!(prompt.contains("- Review: not needed."), "{prompt}");
        // It still writes its review, which is what's read afterwards, and what it can't
        // verify or ship ends as failed rather than shipped.
        assert!(prompt.contains("submit_review") && prompt.contains("write the review"));
        assert!(prompt.contains("finish_ticket with `failed`"), "{prompt}");
    }

    #[test]
    fn a_board_written_before_tickets_could_skip_review_reads_as_it_was() {
        // No `skip_review` in the file: every ticket needs its review, as it did.
        let old = r#"{ "tickets": [{ "id": "T-1", "title": "Rate limits", "status": "ready" }],
            "devs": [], "next_ticket": 1, "next_dev": 0 }"#;
        let mut board: Board = serde_json::from_str(old).unwrap();
        assert!(!board.tickets[0].skip_review);
        // And one that needs its review is written as it always was.
        let written = serde_json::to_string(&board).unwrap();
        assert!(!written.contains("skip_review"), "{written}");
        // It's set as any field is, kept by an edit that doesn't give it, and read back.
        let skip = |on| Fields {
            skip_review: Some(on),
            ..Fields::default()
        };
        assert!(board.edit_ticket("1", skip(true), 20));
        assert!(board.edit_ticket("1", fields("Rate limits on search"), 21));
        assert!(board.ticket("1").unwrap().skip_review);
        let written = serde_json::to_string(&board).unwrap();
        assert!(written.contains("\"skip_review\":true"), "{written}");
        let read: Board = serde_json::from_str(&written).unwrap();
        assert_eq!(read, board);
        assert!(board.edit_ticket("1", skip(false), 22));
        assert!(!board.ticket("1").unwrap().skip_review);
    }
}
