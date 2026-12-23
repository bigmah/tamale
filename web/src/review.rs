//! The code view: pullspace, rendered in this page, on the working tree against HEAD.
//!
//! pullspace asks for both sides' file lists and for blobs; [`Code`] answers by asking
//! tamale over the socket (sealed, on an encrypted session; tamale's side is
//! `src/web/pullspace.rs`). The app tells it, through the [`Link`], when files may have
//! changed and which file the chat linked to; it tells the app what the reader asked about.
//!
//! The two sides are whatever tamale answers with, and the bar over pullspace
//! (`ui::codebar`) picks which: the working tree, one commit against the one before it, or
//! one branch against another ([`Target`]). pullspace has a commit list and a branch
//! compare of its own, but they read GitHub, which it never does embedded; here the
//! repository on the session's machine is asked instead ([`Picked`]).

use base64::Engine;
use dioxus::prelude::*;
use futures_channel::oneshot;
use pullspace::protocol::{BlobsReply, Open, Quote, Snapshot, Want};
use pullspace::{Host, Link, Reply};
use serde_json::{Value, json};

use crate::app::{App, View, spawn_session};
use crate::board::Show;
use crate::host;

const REVIEW_TIMEOUT: u64 = 60_000;

/// What the code view holds up against what.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub enum Target {
    /// The working tree against `HEAD` (in a dev with a ticket, its change).
    #[default]
    Worktree,
    /// One commit against the one before it.
    Commit(String),
    /// What `head` has that `base` hasn't, from where the two parted.
    Compare { base: String, head: String },
}

impl Target {
    /// As tamale is asked for it, in a `ps_snapshot`.
    pub fn scope(&self) -> Value {
        match self {
            Target::Worktree => json!({}),
            Target::Commit(sha) => json!({ "commit": sha }),
            Target::Compare { base, head } => json!({ "base": base, "head": head }),
        }
    }
}

/// Which of the bar's three the reader is on.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mode {
    #[default]
    Worktree,
    Commits,
    Branches,
}

#[derive(Clone, PartialEq, Default, Debug, serde::Deserialize)]
#[serde(default)]
pub struct Branch {
    pub name: String,
    pub sha: String,
    pub time: u64,
    pub remote: bool,
}

/// The repository's branches, the one checked out, and the one to compare with.
#[derive(Clone, PartialEq, Default, Debug, serde::Deserialize)]
#[serde(default)]
pub struct Refs {
    pub current: String,
    pub default: String,
    pub branches: Vec<Branch>,
}

#[derive(Clone, PartialEq, Default, Debug, serde::Deserialize)]
#[serde(default)]
pub struct Commit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: u64,
    pub subject: String,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct LogPage {
    commits: Vec<Commit>,
    more: bool,
}

/// What the bar over the code has picked, and what it picks from.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Picked {
    pub mode: Mode,
    pub target: Target,
    /// Asked for the first time the bar leaves the working tree.
    pub refs: Option<Refs>,
    /// The branch whose commits are listed; empty for the one checked out.
    pub branch: String,
    pub commits: Vec<Commit>,
    /// Whether the branch has commits before the ones listed.
    pub more: bool,
    pub loading: bool,
    /// Whether the list of commits is open.
    pub listing: bool,
    /// The two branches compared.
    pub base: String,
    pub head: String,
    /// Why there's nothing to pick from.
    pub problem: String,
}

impl Picked {
    /// The commit shown, where it's among those listed.
    pub fn at(&self) -> Option<usize> {
        match &self.target {
            Target::Commit(sha) => self.commits.iter().position(|commit| &commit.sha == sha),
            _ => None,
        }
    }
}

/// The two branches to hold up against each other before the reader has said: the one
/// checked out against the repository's main one. On the main one itself, the branch that
/// moved last against it, which is the likeliest to be what's being reviewed.
pub fn compared(refs: &Refs) -> (String, String) {
    let base = match refs.default.as_str() {
        "" => refs.current.clone(),
        default => default.to_string(),
    };
    let head = if !refs.current.is_empty() && refs.current != base {
        refs.current.clone()
    } else {
        refs.branches
            .iter()
            .find(|branch| branch.name != base && !branch.remote)
            .or_else(|| refs.branches.iter().find(|branch| branch.name != base))
            .map(|branch| branch.name.clone())
            .unwrap_or_else(|| base.clone())
    };
    (base, head)
}

/// Where a path comes in pullspace's explorer: a folder's folders before its files, each
/// by name.
fn explorer_order(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.split('/').peekable(), b.split('/').peekable());
    loop {
        let (Some(x), Some(y)) = (a.next(), b.next()) else {
            return std::cmp::Ordering::Equal;
        };
        // Whether each is a folder here: it has more of the path after it.
        let (x_dir, y_dir) = (a.peek().is_some(), b.peek().is_some());
        let order = y_dir
            .cmp(&x_dir)
            .then_with(|| x.to_lowercase().cmp(&y.to_lowercase()))
            .then_with(|| x.cmp(y));
        if order.is_ne() {
            return order;
        }
    }
}

/// The first file `snapshot` changes that is still there to read, as the explorer lists
/// them, which is the order pullspace's stepper walks.
fn first_changed(snapshot: &Snapshot) -> Option<String> {
    let before: std::collections::HashMap<&str, &str> = snapshot
        .base
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.sha.as_str()))
        .collect();
    snapshot
        .head
        .files
        .iter()
        .filter(|file| before.get(file.path.as_str()) != Some(&file.sha.as_str()))
        .map(|file| file.path.as_str())
        .min_by(|a, b| explorer_order(a, b))
        .map(String::from)
}

#[cfg(test)]
mod tests {
    use pullspace::protocol::{Entry, Side};

    use super::*;

    fn side(files: &[(&str, &str)]) -> Side {
        Side {
            label: String::new(),
            commit: String::new(),
            files: files
                .iter()
                .map(|(path, sha)| Entry {
                    path: path.to_string(),
                    sha: sha.to_string(),
                    size: 1,
                })
                .collect(),
        }
    }

    #[test]
    fn something_else_to_review_opens_on_its_first_changed_file() {
        let snapshot = Snapshot {
            name: "repo".into(),
            base: side(&[
                ("README.md", "a"),
                ("src/main.rs", "b"),
                ("src/web/app.rs", "c"),
                ("gone.txt", "d"),
            ]),
            head: side(&[
                ("README.md", "a2"),
                ("src/main.rs", "b2"),
                ("src/web/app.rs", "c2"),
                ("Zed.toml", "e"),
            ]),
        };
        // Folders come before files, as the explorer has them; what's gone isn't there to open.
        assert_eq!(first_changed(&snapshot).as_deref(), Some("src/web/app.rs"));
        let mut paths = vec![
            "scratch.txt",
            "README.md",
            "src/main.rs",
            "src/web/app.rs",
            "docs/a.md",
        ];
        paths.sort_by(|a, b| explorer_order(a, b));
        assert_eq!(
            paths,
            [
                "docs/a.md",
                "src/web/app.rs",
                "src/main.rs",
                "README.md",
                "scratch.txt"
            ]
        );
        // Nothing changed: nothing to open.
        let same = Snapshot {
            name: "repo".into(),
            base: side(&[("a", "1")]),
            head: side(&[("a", "1")]),
        };
        assert_eq!(first_changed(&same), None);
    }

    #[test]
    fn the_branches_compared_before_the_reader_says_are_the_one_checked_out_and_main() {
        let branch = |name: &str, remote: bool| Branch {
            name: name.into(),
            remote,
            ..Default::default()
        };
        let refs = |current: &str, default: &str, names: &[(&str, bool)]| Refs {
            current: current.into(),
            default: default.into(),
            branches: names
                .iter()
                .map(|(name, remote)| branch(name, *remote))
                .collect(),
        };
        let all = [("origin/main", true), ("fix", false), ("main", false)];
        assert_eq!(
            compared(&refs("fix", "main", &all)),
            ("main".into(), "fix".into())
        );
        // On the main branch: the branch that moved last, this repository's before a remote's.
        assert_eq!(
            compared(&refs("main", "main", &all)),
            ("main".into(), "fix".into())
        );
        // Only the one branch: it against itself, which is nothing, and says so.
        assert_eq!(
            compared(&refs("main", "main", &[("main", false)])),
            ("main".into(), "main".into())
        );
        // No main branch known (a detached checkout of a repository without one).
        assert_eq!(
            compared(&refs("", "", &[("topic", false)])),
            (String::new(), "topic".into())
        );
        assert_eq!(
            Target::Commit("abc".into()).scope(),
            json!({ "commit": "abc" })
        );
        assert_eq!(
            Target::Compare {
                base: "main".into(),
                head: "fix".into()
            }
            .scope(),
            json!({ "base": "main", "head": "fix" })
        );
        assert_eq!(Target::Worktree.scope(), json!({}));
    }
}

/// What pullspace asks this page.
struct Code {
    app: App,
}

/// Why a question of pullspace's goes unanswered: its session isn't the one on screen.
const LEFT: &str = "This session isn't open any more.";

impl Code {
    /// Runs `work` as one of the session's own tasks and waits for it. pullspace asks from
    /// tasks that outlive its view, and so the session: asked that way, an answer is the
    /// session's to give while it's there, and a plain refusal once it isn't.
    fn asked<T: 'static>(
        &self,
        work: impl AsyncFnOnce(App) -> Result<T, String> + 'static,
    ) -> Reply<T> {
        let app = self.app;
        Box::pin(async move {
            if !app.on_screen() {
                return Err(LEFT.to_string());
            }
            let (tx, rx) = oneshot::channel();
            spawn_session(async move {
                let _ = tx.send(work(app).await);
            });
            rx.await.unwrap_or_else(|_| Err(LEFT.to_string()))
        })
    }

    /// The same for what pullspace tells the page rather than asks it.
    fn told(&self, work: impl FnOnce(App) + 'static) {
        let app = self.app;
        if app.on_screen() {
            dioxus::core::Runtime::current().in_scope(crate::app::session_scope(), || work(app));
        }
    }
}

impl Host for Code {
    fn snapshot(&self) -> Reply<Snapshot> {
        self.asked(async |mut app: App| {
            let reply = app.review_ask("ps_snapshot", app.review_scope()).await;
            // It has the workspace (or why not), so it has something to draw.
            spawn_session(async move {
                host::next_frame().await;
                host::next_frame().await;
                app.review_shown();
            });
            let snapshot: Snapshot =
                serde_json::from_value(reply?).map_err(|e| format!("tamale's answer: {e}"))?;
            // pullspace opens the first changed file the first time it's given something
            // to show, and leaves the reader where they were after that. Something else
            // picked in the bar is a first time: the file they were in was the last
            // comparison's. Asked for now, it's opened once this answer is drawn.
            let picked = std::mem::take(&mut app.mem.write().review_picked);
            if picked && let Some(path) = first_changed(&snapshot) {
                app.review_link().open(Open {
                    path,
                    line: None,
                    diff: true,
                });
            }
            Ok(snapshot)
        })
    }

    fn blobs(&self, wants: Vec<Want>) -> Reply<Vec<(String, Vec<u8>)>> {
        self.asked(async move |app: App| {
            let wants: Vec<Want> = wants.into_iter().take(1024).collect();
            let mut body = app.review_scope();
            body["wants"] = json!(wants);
            let reply = app.review_ask("ps_blobs", body).await?;
            let reply: BlobsReply =
                serde_json::from_value(reply).map_err(|e| format!("tamale's answer: {e}"))?;
            let engine = base64::engine::general_purpose::STANDARD;
            Ok(reply
                .blobs
                .into_iter()
                .filter_map(|(sha, b64)| Some((sha, engine.decode(b64?).ok()?)))
                .collect())
        })
    }

    fn quote(&self, quote: Quote) {
        self.told(move |app| app.review_quote(quote));
    }

    fn missing(&self, open: Open) {
        self.told(move |app| {
            let path: String = open.path.chars().take(200).collect();
            app.toast(format!("`{path}` isn't a file in this repository."), 5000);
        });
    }
}

impl App {
    pub fn set_view(mut self, view: View, focus: bool) {
        let mut view = view;
        if view == View::Split && self.media.peek().tight {
            view = View::Code;
        }
        if view != View::Chat && self.is_chef() {
            view = View::Chat;
        }
        let stick = self.near_bottom();
        // A factory has its board where a session has its code, and starts on it. So it is
        // with the inbox of pull requests.
        let factory = self.is_factory() || self.is_prs();
        if !factory {
            host::store_set("view", &json!(view.name()));
        }
        if view != View::Chat {
            self.mem.write().review_last = Some(view);
            if factory {
                // The board is there already: it's the page's own.
            } else {
                host::store_set("reviewFull", &json!(view == View::Code));
                if !self.review.peek().loaded {
                    self.load_review();
                } else if self.mem.read().review_stale {
                    self.mem.write().review_stale = false;
                    self.review_link().changed();
                }
            }
        }
        self.view.set(view);
        // The chat is a different width now; stay at the end of it.
        if view != View::Code {
            self.stick(stick);
        }
        if !focus {
            return;
        }
        spawn_session(async move {
            host::next_frame().await;
            if view == View::Code {
                host::focus_code();
            } else {
                self.focus_prompt();
            }
        });
    }

    /// Brings the chat back beside the code (or in place of it, with no room for both): the
    /// agent is waiting on an answer there.
    pub fn show_chat(mut self) {
        if *self.view.peek() == View::Code {
            let view = if self.media.peek().tight {
                View::Chat
            } else {
                View::Split
            };
            self.set_view(view, false);
        }
    }

    /// The code, away and back: ⌘B, /review.
    pub fn toggle_review(mut self) {
        let view = *self.view.peek();
        if view == View::Chat {
            let last = self.mem.read().review_last.unwrap_or(View::Code);
            self.set_view(last, true);
        } else {
            self.set_view(View::Chat, true);
        }
    }

    /// The link to pullspace, made the first time it's asked for. Events sent on it before
    /// pullspace is drawn wait for it.
    pub fn review_link(mut self) -> Link {
        if let Some(link) = self.mem.read().review_link.clone() {
            return link;
        }
        let link = Link::new(Code { app: self });
        self.mem.write().review_link = Some(link.clone());
        link
    }

    /// The pointer has come to what shows the code: it's read and drawn out of sight, to be
    /// there by the press.
    pub fn ready_code(self) {
        if self.has_code() && self.is_ready() && !self.review.peek().loaded {
            self.load_review();
        }
    }

    fn load_review(mut self) {
        self.mem.write().review_stale = false;
        self.review_link();
        self.review.write().loaded = true;
        // Shown once it has something to show; a module that never answers gets to say so.
        spawn_session(async move {
            host::sleep(10_000).await;
            if self.review.peek().shown {
                return;
            }
            self.review.write().note = "Still loading pullspace…".into();
            host::sleep(20_000).await;
            self.review_shown();
        });
    }

    fn review_shown(mut self) {
        if !self.review.peek().shown {
            self.review.write().shown = true;
        }
    }

    /// After the agent changed files: the code view reads them again (when it's looking).
    pub fn review_changed(mut self) {
        if !self.review.peek().loaded {
            return;
        }
        if *self.view.peek() != View::Chat {
            self.review_link().changed();
        } else {
            self.mem.write().review_stale = true;
        }
    }

    /// Shows a file in the code view, opening it if need be: its changes, or a line of it.
    pub fn open_in_code(mut self, path: &str, line: Option<u64>, diff: bool) {
        if self.is_chef() {
            return;
        }
        if self.is_factory() {
            // The only code a factory shows is the change of the ticket that's open.
            let readable = self
                .board
                .peek()
                .open
                .as_ref()
                .and_then(|id| self.ticket(id))
                .and_then(|ticket| ticket.review)
                .is_some_and(|review| review.code);
            if readable {
                // Beside the review where there's room, as a session's code is beside its chat.
                if self.board.peek().show == Show::Review {
                    let tight = self.media.peek().tight;
                    self.show_of_ticket(if tight { Show::Change } else { Show::Both });
                }
                self.review_link().open(Open {
                    path: path.to_string(),
                    line: line.map(|l| l as usize),
                    diff,
                });
            }
            return;
        }
        if self.is_prs() {
            // As it is here, where the only code is the open pull request's.
            if self.pull_code() {
                self.review_link().open(Open {
                    path: path.to_string(),
                    line: line.map(|l| l as usize),
                    diff,
                });
            }
            return;
        }
        if *self.view.peek() == View::Chat {
            let last = self.mem.read().review_last.unwrap_or(View::Code);
            self.set_view(last, false);
        }
        self.review_link().open(Open {
            path: path.to_string(),
            line: line.map(|l| l as usize),
            diff,
        });
    }

    /// Shows `target` in the code view, if it isn't what's there.
    fn code_show(mut self, target: Target) {
        if self.review.peek().picked.target == target {
            return;
        }
        self.review.write().picked.target = target;
        self.mem.write().review_picked = true;
        self.review_link().changed();
    }

    /// The bar's three: the working tree, a commit, two branches.
    pub fn code_mode(mut self, mode: Mode) {
        let was = self.review.peek().picked.mode;
        {
            let mut review = self.review.write();
            review.picked.mode = mode;
            review.picked.problem.clear();
            // Pressed again, "Commits" opens and shuts its list.
            review.picked.listing =
                mode == Mode::Commits && !(was == mode && review.picked.listing);
        }
        match mode {
            Mode::Worktree => self.code_show(Target::Worktree),
            Mode::Commits | Mode::Branches => {
                spawn_session(async move {
                    if !self.code_refs().await {
                        return;
                    }
                    if self.review.peek().picked.mode != mode {
                        return;
                    }
                    if mode == Mode::Branches {
                        let (base, head) = {
                            let review = self.review.peek();
                            (review.picked.base.clone(), review.picked.head.clone())
                        };
                        self.code_show(Target::Compare { base, head });
                    } else if self.review.peek().picked.commits.is_empty() {
                        self.code_log(false).await;
                    } else if let Some(shown) = self.code_last_commit() {
                        self.code_show(Target::Commit(shown));
                    }
                });
            }
        }
    }

    /// The commit to go back to on returning to "Commits": the newest listed.
    fn code_last_commit(self) -> Option<String> {
        let review = self.review.peek();
        review
            .picked
            .commits
            .first()
            .map(|commit| commit.sha.clone())
    }

    /// The repository's branches, asked for once. Whether there are any to pick from.
    async fn code_refs(mut self) -> bool {
        if self.review.peek().picked.refs.is_some() {
            return true;
        }
        self.review.write().picked.loading = true;
        let reply = self.review_ask("ps_refs", json!({})).await;
        let mut review = self.review.write();
        review.picked.loading = false;
        match reply.and_then(|body| {
            serde_json::from_value::<Refs>(body).map_err(|e| format!("tamale's answer: {e}"))
        }) {
            Ok(refs) => {
                let (base, head) = compared(&refs);
                review.picked.base = base;
                review.picked.head = head;
                review.picked.refs = Some(refs);
                true
            }
            Err(why) => {
                // A tamale from before it could list them says nothing it knows of.
                review.picked.problem = match why.as_str() {
                    "tamale took too long to answer." => {
                        "The tamale running this session is too old to list commits and \
                         branches. Update it."
                            .into()
                    }
                    _ => why,
                };
                false
            }
        }
    }

    /// Lists the branch's commits: from the newest, showing it, or (`older`) those before
    /// the ones listed.
    async fn code_log(mut self, older: bool) {
        let (branch, skip) = {
            let review = self.review.peek();
            let skip = if older {
                review.picked.commits.len()
            } else {
                0
            };
            (review.picked.branch.clone(), skip)
        };
        self.review.write().picked.loading = true;
        let reply = self
            .review_ask(
                "ps_log",
                json!({ "rev": branch, "skip": skip, "limit": 50 }),
            )
            .await;
        // Another branch was picked while this one's were on their way.
        if self.review.peek().picked.branch != branch {
            return;
        }
        let page = reply.and_then(|body| {
            serde_json::from_value::<LogPage>(body).map_err(|e| format!("tamale's answer: {e}"))
        });
        let first = {
            let mut review = self.review.write();
            review.picked.loading = false;
            match page {
                Ok(page) => {
                    if !older {
                        review.picked.commits.clear();
                    }
                    review.picked.commits.extend(page.commits);
                    review.picked.more = page.more;
                    review.picked.problem.clear();
                    if review.picked.commits.is_empty() {
                        review.picked.problem = "Nothing is committed here yet.".into();
                    }
                }
                Err(why) => review.picked.problem = why,
            }
            review
                .picked
                .commits
                .first()
                .map(|commit| commit.sha.clone())
        };
        if !older
            && self.review.peek().picked.mode == Mode::Commits
            && let Some(sha) = first
        {
            self.code_show(Target::Commit(sha));
        }
    }

    /// The commits before the ones listed.
    pub fn code_older(self) {
        if self.review.peek().picked.loading || !self.review.peek().picked.more {
            return;
        }
        spawn_session(async move { self.code_log(true).await });
    }

    /// Another branch's commits.
    pub fn code_branch(mut self, branch: &str) {
        {
            let mut review = self.review.write();
            // The one checked out is asked for as nothing, so it follows a checkout.
            let current = review
                .picked
                .refs
                .as_ref()
                .is_some_and(|refs| refs.current == branch);
            review.picked.branch = if current {
                String::new()
            } else {
                branch.to_string()
            };
            review.picked.commits.clear();
            review.picked.more = false;
        }
        spawn_session(async move { self.code_log(false).await });
    }

    /// One of the commits listed.
    pub fn code_commit(mut self, sha: &str) {
        self.review.write().picked.listing = false;
        self.code_show(Target::Commit(sha.to_string()));
    }

    /// The commit after the one shown (`-1`, newer) or before it (`1`, older).
    pub fn code_step(self, by: i64) {
        let (next, short) = {
            let review = self.review.peek();
            let picked = &review.picked;
            let at = picked.at().map_or(0, |at| at as i64) + by;
            (
                usize::try_from(at)
                    .ok()
                    .and_then(|at| picked.commits.get(at))
                    .map(|commit| commit.sha.clone()),
                at >= picked.commits.len() as i64 && picked.more,
            )
        };
        match next {
            Some(sha) => self.code_show(Target::Commit(sha)),
            // Past the last one listed: the ones before it are a question away.
            None if short => spawn_session(async move {
                let had = self.review.peek().picked.commits.len();
                self.code_log(true).await;
                let next = self
                    .review
                    .peek()
                    .picked
                    .commits
                    .get(had)
                    .map(|c| c.sha.clone());
                if let Some(sha) = next {
                    self.code_show(Target::Commit(sha));
                }
            }),
            None => {}
        }
    }

    pub fn code_listing(mut self, open: bool) {
        if self.review.peek().picked.listing != open {
            self.review.write().picked.listing = open;
        }
    }

    /// One side of the comparison (`base`, or the head).
    pub fn code_side(mut self, base: bool, name: &str) {
        let target = {
            let mut review = self.review.write();
            if base {
                review.picked.base = name.to_string();
            } else {
                review.picked.head = name.to_string();
            }
            Target::Compare {
                base: review.picked.base.clone(),
                head: review.picked.head.clone(),
            }
        };
        self.code_show(target);
    }

    /// The same two the other way round.
    pub fn code_swap(mut self) {
        let target = {
            let mut review = self.review.write();
            let picked = &mut review.picked;
            std::mem::swap(&mut picked.base, &mut picked.head);
            Target::Compare {
                base: picked.base.clone(),
                head: picked.head.clone(),
            }
        };
        self.code_show(target);
    }

    /// One of pullspace's questions, asked of tamale. Asked before the connection is up (a
    /// reload that comes back side by side), or while it's down, it goes once there is one,
    /// rather than failing a read that only has to wait.
    async fn review_ask(mut self, t: &'static str, body: Value) -> Result<Value, String> {
        if !self.is_ready() {
            let (tx, rx) = oneshot::channel();
            self.mem.write().review_held.push(tx);
            let _ = rx.await;
        }
        let m = self
            .request_reply(t, body, REVIEW_TIMEOUT)
            .await
            .map_err(|e| match e.as_str() {
                "tamale didn't answer in time." => "tamale took too long to answer.".to_string(),
                _ => e,
            })?;
        match m.get("error") {
            Some(error) if !error.is_null() => Err(error
                .as_str()
                .map_or_else(|| error.to_string(), str::to_string)),
            _ => Ok(m.get("body").cloned().unwrap_or(Value::Null)),
        }
    }

    /// What the reader asked about in the code (a line, a selection, or the file), quoted
    /// into the prompt.
    fn review_quote(mut self, quote: Quote) {
        let path = quote.path;
        if path.is_empty() {
            return;
        }
        let line = quote.line;
        let end = quote.end.filter(|e| line.is_some_and(|l| *e > l));
        let text: String = quote
            .text
            .unwrap_or_default()
            .replace('\r', "")
            .trim_end_matches('\n')
            .chars()
            .take(20_000)
            .collect();
        let place = match (line, end) {
            (None, _) => String::new(),
            (Some(l), Some(e)) => format!(" (lines {l}–{e})"),
            (Some(l), None) => format!(" (line {l})"),
        };
        // A fence longer than any run of backticks in what it quotes.
        let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat((longest + 1).max(3));
        let quote = if text.trim().is_empty() {
            format!("In `{path}`{place}:\n\n")
        } else {
            format!("In `{path}`{place}:\n{fence}\n{text}\n{fence}\n\n")
        };
        // In a factory the change is a ticket's, and what's said of it is for the ticket's
        // dev: it goes in the box under the review, not the factory's own prompt.
        if self.is_factory() {
            self.write_to_dev(&quote);
            return;
        }
        if self.is_prs() {
            self.write_to_reviewer(&quote);
            return;
        }
        // The prompt has to be on screen to be typed into.
        self.show_chat();
        self.append_to_input(&quote);
    }
}
