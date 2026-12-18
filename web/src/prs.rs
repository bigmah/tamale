//! This machine's pull requests, as the page keeps them (see tamale's `src/prs.rs`): the
//! inbox it's told of by `prs` messages, the one that's open with what was said on it, and
//! what the page asks for. The components that draw it are in `ui/prs.rs`.
//!
//! Nothing here writes to GitHub, and tamale has no way to: where there's something to
//! write, the page has a link to it there.

use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use serde_json::{Value, json};

use crate::app::{App, Layer, View, spawn_session};
use crate::board::Show;
use crate::host;
use crate::wire::{self, News, Prs, Pull, PullPage};

/// How long tamale gets to answer. Opening one it hasn't read asks GitHub first.
const OP_TIMEOUT: u64 = 60_000;

/// The box under an open pull request, where its reviewer is asked.
pub const ASK: &str = "pr-say";

/// What the thread shows for a full review (tamale's `reviewer::REVIEW_SAID`).
pub const REVIEW_SAID: &str = "Review this pull request.";

/// What the thread shows for a pattern audit (tamale's `reviewer::AUDIT_SAID`).
pub const AUDIT_SAID: &str = "Audit this pull request's patterns.";

/// What's open over the inbox, and how the list is shown.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct InboxUi {
    /// The pull request that's open, by id, and what was said on it once it's here.
    pub open: Option<String>,
    /// The list as it was when one was opened from it, by id, to step through: looking at
    /// one moves it to another section, and what came after it still comes after it.
    pub along: Vec<String>,
    pub page: Option<PullPage>,
    /// Why it couldn't be read.
    pub problem: Option<String>,
    /// What was new on it when it was opened, and when it had been looked at before:
    /// looking at it makes none of it new any more, but not while it's being read.
    pub news: Vec<News>,
    pub since: u64,
    pub show: Show,
    pub tab: Tab,
    /// What's being written to its reviewer.
    pub say: String,
    /// What's typed in the box that adds a repository or a pull request, and whether
    /// that's being done.
    pub adding: String,
    pub busy: bool,
    /// Only this repository's are listed.
    pub only: Option<String>,
    /// The sections folded or opened by hand, against how they start out.
    pub turned: HashSet<String>,
}

/// What's beside an open pull request's change.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Tab {
    /// Its description and its conversation on GitHub.
    #[default]
    Talk,
    /// Its reviewer here.
    Reviewer,
}

/// The inbox's sections, in its order: the place tamale puts a pull request in, what it's
/// called, and whether it starts out folded.
pub const SECTIONS: [(&str, &str, bool); 6] = [
    ("watching", "Watching", false),
    ("needs", "Needs you", false),
    ("new", "New", false),
    ("open", "Open", false),
    ("closed", "Merged or closed lately", true),
    ("ignored", "Ignored", true),
];

/// Those of `prs` in `place`, of repository `only` where one is picked.
pub fn section<'a>(prs: &'a Prs, place: &str, only: Option<&str>) -> Vec<&'a Pull> {
    prs.pulls
        .iter()
        .filter(|p| p.place == place && only.is_none_or(|repo| p.repo == repo))
        .collect()
}

/// Those on screen in the list, by id, from its top: what's folded isn't.
pub fn shown(prs: &Prs, ui: &InboxUi) -> Vec<String> {
    SECTIONS
        .iter()
        .filter(|(place, _, folded)| *folded == ui.turned.contains(*place))
        .flat_map(|(place, ..)| section(prs, place, ui.only.as_deref()))
        .map(|pull| pull.id.clone())
        .collect()
}

/// The pull requests before and after `id` in `along`, of those there still are.
pub fn beside(prs: &Prs, along: &[String], id: &str) -> (Option<String>, Option<String>) {
    let there = |other: &&String| prs.pulls.iter().any(|p| p.id == **other);
    match along.iter().position(|other| other == id) {
        Some(at) => (
            along[..at].iter().rev().find(there).cloned(),
            along[at + 1..].iter().find(there).cloned(),
        ),
        None => (None, None),
    }
}

/// What a typed address is of: a pull request to add, or a repository to follow.
pub fn adds(text: &str) -> Value {
    let text = text.trim();
    match text.contains('#') || text.contains("/pull/") {
        true => json!({ "op": "add", "url": text }),
        false => json!({ "op": "follow", "repo": text }),
    }
}

/// What happened, in a few words, after the name of who did it.
pub fn did(news: &News) -> &'static str {
    match news.kind.as_str() {
        "tagged" => "tagged you",
        "reply" => "replied to you",
        "comment" => "commented",
        "approved" => "approved it",
        "changes" => "asked for changes",
        "push" => "pushed",
        "merged" => "It was merged",
        "closed" => "It was closed",
        "reviewed" => "Your reviewer answered",
        _ => "did something",
    }
}

/// The one thing to say of what's new in a row of the list: what calls for the user before
/// what doesn't, and the latest of those. With how many more there are.
pub fn headline(news: &[News]) -> Option<(&News, usize)> {
    let weight = |n: &News| match n.kind.as_str() {
        "tagged" => 4,
        "reply" => 3,
        "reviewed" | "changes" => 2,
        "approved" | "merged" | "closed" => 1,
        _ => 0,
    };
    let top = news.iter().max_by_key(|n| (weight(n), n.at))?;
    Some((top, news.len() - 1))
}

/// What a row of the list has to say of `pull`: what asks for the user until they've chosen
/// to watch or ignore it, though they've looked, and what's new.
pub fn said_of(pull: &Pull) -> Vec<News> {
    let mut all = pull.calls.clone();
    for news in &pull.news {
        if !all.contains(news) {
            all.push(news.clone());
        }
    }
    all
}

impl App {
    pub(crate) fn set_up_prs(mut self) {
        if self.is_prs() {
            return;
        }
        self.is_prs.set(true);
        host::body_class("prs", true);
        host::theme_color("#1d1826");
        // The inbox is what it's for, so it's what its page opens on.
        self.set_view(View::Code, false);
    }

    pub(crate) fn apply_prs(mut self, prs: Prs) {
        self.set_up_prs();
        let before: HashMap<String, (String, u64)> = self
            .prs
            .peek()
            .iter()
            .flat_map(|prs| &prs.pulls)
            .map(|p| (p.id.clone(), (p.place.clone(), p.rev)))
            .collect();
        // One that came to call for the user while the page was out of sight says so in
        // the tab.
        let came_up = !before.is_empty()
            && prs.pulls.iter().any(|p| {
                p.place == "needs" && before.get(&p.id).is_none_or(|(was, _)| was != "needs")
            });
        if came_up && !host::has_focus() {
            self.warn.set(true);
            self.update_title();
        }
        let open = self.inbox.peek().open.clone();
        let now = open
            .as_ref()
            .and_then(|id| prs.pulls.iter().find(|p| p.id == *id))
            .map(|p| p.rev);
        self.prs.set(Some(prs));
        match (open, now) {
            (Some(_), None) => self.close_pull(),
            (Some(id), Some(rev)) if before.get(&id).is_some_and(|(_, was)| *was != rev) => {
                self.read_pull(&id, false);
            }
            _ => {}
        }
    }

    pub fn pull(&self, id: &str) -> Option<Pull> {
        let prs = self.prs.peek();
        prs.as_ref()?.pulls.iter().find(|p| p.id == id).cloned()
    }

    fn open_pull_now(&self) -> Option<Pull> {
        let open = self.inbox.peek().open.clone()?;
        self.pull(&open)
    }

    /// Asks tamale for something, and says how it went.
    pub fn prs_op(self, request: Value) {
        spawn_session(async move {
            self.prs_asked(request).await;
        });
    }

    /// The same, waited for. Whether it was done.
    async fn prs_asked(self, request: Value) -> bool {
        match self.request_reply("prs_op", request, OP_TIMEOUT).await {
            Ok(m) if m["ok"].as_bool() == Some(true) => {
                if let Some(said) = m["message"].as_str().filter(|said| !said.is_empty()) {
                    self.toast(said, 4000);
                }
                true
            }
            Ok(m) => {
                let why = m["error"].as_str().unwrap_or("That couldn't be done.");
                self.toast(why, 8000);
                false
            }
            Err(e) => {
                self.toast(e, 6000);
                false
            }
        }
    }

    // ------------------------------------------------------------ one, open

    pub fn open_pull(mut self, id: &str) {
        let Some(pull) = self.pull(id) else { return };
        let was = self.inbox.peek().open.clone();
        if was.as_deref() == Some(id) {
            return;
        }
        self.leave_pull();
        let along = match was {
            Some(_) => None,
            None => self
                .prs
                .peek()
                .as_ref()
                .map(|prs| shown(prs, &self.inbox.peek())),
        };
        {
            let mut inbox = self.inbox.write();
            if let Some(along) = along {
                inbox.along = along;
            }
            inbox.open = Some(id.to_string());
            inbox.page = None;
            inbox.problem = None;
            inbox.since = 0;
            inbox.say.clear();
            inbox.show = host::store_get("pullShow")
                .and_then(|v| v.as_str().and_then(Show::parse))
                .unwrap_or_default();
            // Its reviewer, when that's what's new; what was said on it otherwise.
            let reviewed = pull.news.iter().any(|n| n.kind == "reviewed");
            inbox.tab = match reviewed || pull.reviewer == "working" {
                true => Tab::Reviewer,
                false => Tab::Talk,
            };
            inbox.news = pull.news;
        }
        if was.is_none() {
            self.push_layer(Layer::Pull);
        }
        // The code view reads this one's change now, from its first changed file.
        if self.mem.read().review_link.is_some() {
            self.mem.write().review_picked = true;
            self.review_link().changed();
        }
        self.read_pull(id, true);
    }

    /// Asks for what was said on pull request `id`: as it's opened (`first`), or again when
    /// something on it changed.
    pub fn read_pull(mut self, id: &str, first: bool) {
        let id = id.to_string();
        // Only what's looked at has been seen.
        let seen = !host::page_hidden() && host::has_focus();
        let request = match first {
            true => json!({ "op": "open", "id": id }),
            false => json!({ "op": "page", "id": id, "seen": seen }),
        };
        spawn_session(async move {
            let reply = self.request_reply("prs_op", request, OP_TIMEOUT).await;
            // Another may have been opened meanwhile.
            if self.inbox.peek().open.as_deref() != Some(id.as_str()) {
                return;
            }
            let page = match &reply {
                Ok(m) if m["ok"].as_bool() == Some(true) => {
                    wire::read_opt::<PullPage>(m.get("page")).ok_or("It couldn't be read.".into())
                }
                Ok(m) => Err(m["error"].as_str().unwrap_or("It couldn't be read.").into()),
                Err(e) => Err(e.clone()),
            };
            let mut inbox = self.inbox.write();
            match page {
                Ok(page) => {
                    // Answers can come back in another order than they were asked.
                    if inbox.page.as_ref().is_some_and(|had| had.rev > page.rev) {
                        return;
                    }
                    if first {
                        inbox.since = page.since;
                    }
                    inbox.problem = None;
                    inbox.page = Some(page);
                }
                Err(why) => inbox.problem = Some(why),
            }
        });
    }

    /// What came in on it while it was open and in sight has been seen.
    fn leave_pull(self) {
        let Some(pull) = self.open_pull_now() else {
            return;
        };
        if !pull.news.is_empty() && !host::page_hidden() {
            self.prs_op(json!({ "op": "seen", "id": pull.id }));
        }
    }

    pub fn close_pull(mut self) {
        if self.inbox.peek().open.is_none() {
            return;
        }
        self.close_full();
        self.leave_pull();
        {
            let mut inbox = self.inbox.write();
            inbox.open = None;
            inbox.page = None;
        }
        self.drop_layer(Layer::Pull);
    }

    /// Goes from the open pull request to the one before it in the list, or after.
    pub fn step_pull(self, back: bool) {
        let inbox = self.inbox.peek().clone();
        let Some(id) = inbox.open else { return };
        let prs = self.prs.peek().clone().unwrap_or_default();
        let (before, after) = beside(&prs, &inbox.along, &id);
        if let Some(to) = if back { before } else { after } {
            self.open_pull(&to);
        }
    }

    /// A key pressed while a pull request is open and nothing is over it, outside any
    /// field. Whether it was one of its.
    pub fn pull_key(self, key: &str) -> bool {
        if self.full.peek().is_some() {
            return false;
        }
        let Some(pull) = self.open_pull_now() else {
            return false;
        };
        match key {
            "ArrowLeft" | "k" | "K" => self.step_pull(true),
            "ArrowRight" | "j" | "J" => self.step_pull(false),
            "w" | "W" => self.mark_pull(&pull, "watch"),
            "i" | "I" => self.mark_pull(&pull, "ignore"),
            _ => return false,
        }
        true
    }

    /// Watches or ignores one, or takes that back where it's what it's marked already.
    pub fn mark_pull(self, pull: &Pull, mark: &str) {
        let mark = if pull.mark == mark { "" } else { mark };
        self.prs_op(json!({ "op": "mark", "id": pull.id, "mark": mark }));
    }

    /// Shows what was said, the change, or both, and keeps the choice.
    pub fn show_of_pull(mut self, show: Show) {
        self.inbox.write().show = show;
        host::store_set("pullShow", &json!(show.name()));
    }

    /// Follows the repository, or adds the pull request, that's typed in the box for it.
    pub fn add_typed(mut self) {
        let typed = self.inbox.peek().adding.trim().to_string();
        if typed.is_empty() || self.inbox.peek().busy {
            return;
        }
        self.inbox.write().busy = true;
        spawn_session(async move {
            let done = self.prs_asked(adds(&typed)).await;
            let mut inbox = self.inbox.write();
            inbox.busy = false;
            if done {
                inbox.adding.clear();
            }
        });
    }

    // ------------------------------------------------------------ its reviewer

    /// Has the open pull request reviewed in full.
    pub fn review_pull(mut self) {
        let Some(id) = self.inbox.peek().open.clone() else {
            return;
        };
        self.inbox.write().tab = Tab::Reviewer;
        self.prs_op(json!({ "op": "review", "id": id }));
    }

    /// Has the open pull request checked against the patterns already in its code.
    pub fn audit_pull(mut self) {
        let Some(id) = self.inbox.peek().open.clone() else {
            return;
        };
        self.inbox.write().tab = Tab::Reviewer;
        self.prs_op(json!({ "op": "audit", "id": id }));
    }

    /// Asks the open pull request's reviewer `text`.
    pub fn ask_reviewer(mut self, text: &str) {
        let text = text.trim().to_string();
        let Some(id) = self.inbox.peek().open.clone() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        self.inbox.write().tab = Tab::Reviewer;
        self.prs_op(json!({ "op": "ask", "id": id, "text": text }));
        spawn_session(async move {
            host::sleep(150).await;
            host::scroll_into_view("pr-end", false);
        });
    }

    /// Stops the open pull request's reviewer. What it was asked goes back in the box, to be
    /// asked another way.
    pub fn stop_reviewer(mut self) {
        let Some(id) = self.inbox.peek().open.clone() else {
            return;
        };
        let asked = {
            let inbox = self.inbox.peek();
            let last = inbox.page.as_ref().and_then(|page| page.thread.last());
            last.filter(|told| told.user && told.md != REVIEW_SAID && told.md != AUDIT_SAID)
                .map(|told| told.md.clone())
        };
        if let Some(asked) = asked
            && self.inbox.peek().say.is_empty()
        {
            self.inbox.write().say = asked;
        }
        self.prs_op(json!({ "op": "stop", "id": id }));
    }

    /// Sends what's written in the box, unless the last question is still being answered.
    pub fn send_to_reviewer(mut self) {
        if self.open_pull_now().is_none_or(|p| p.reviewer == "working") {
            return;
        }
        let text = std::mem::take(&mut self.inbox.write().say);
        self.ask_reviewer(&text);
    }

    /// Puts `text` in the box, to finish and send: a quote from the change, or the start of
    /// a request. The box comes on screen if only the change was.
    pub fn write_to_reviewer(mut self, text: &str) {
        {
            let mut inbox = self.inbox.write();
            if !inbox.say.is_empty() && !inbox.say.ends_with('\n') {
                inbox.say.push_str("\n\n");
            }
            inbox.say.push_str(text);
        }
        let tight = self.media.peek().tight;
        if self.inbox.peek().show.shown(true, tight) == Show::Change {
            self.show_of_pull(if tight { Show::Review } else { Show::Both });
        }
        spawn_session(async move {
            host::next_frame().await;
            host::focus(ASK);
            host::set_caret(ASK, None);
        });
    }

    /// Whether the open pull request's change is here to read. Brings it on screen, beside
    /// what was said where there's room, when it is.
    pub fn pull_code(self) -> bool {
        let ready = self.open_pull_now().is_some_and(|p| p.code == "ready");
        if ready && self.inbox.peek().show == Show::Review {
            let tight = self.media.peek().tight;
            self.show_of_pull(if tight { Show::Change } else { Show::Both });
        }
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(id: &str, repo: &str, place: &str) -> Pull {
        Pull {
            id: id.into(),
            repo: repo.into(),
            place: place.into(),
            ..Pull::default()
        }
    }

    #[test]
    fn stepping_goes_down_the_list_as_it_was_when_one_was_opened() {
        let mut prs = Prs {
            pulls: vec![
                pull("a#4", "a", "open"),
                pull("a#1", "a", "needs"),
                pull("b#3", "b", "needs"),
                pull("a#2", "a", "new"),
                pull("a#9", "a", "ignored"),
                pull("b#7", "b", "watching"),
            ],
            ..Prs::default()
        };
        let mut ui = InboxUi::default();
        let along = shown(&prs, &ui);
        assert_eq!(along, ["b#7", "a#1", "b#3", "a#2", "a#4"]);
        // Looked at, it isn't one that needs them any more; the next is still the next.
        prs.pulls[1].place = "open".into();
        let some = |id: &str| Some(id.to_string());
        assert_eq!(beside(&prs, &along, "b#7"), (None, some("a#1")));
        assert_eq!(beside(&prs, &along, "a#1"), (some("b#7"), some("b#3")));
        assert_eq!(beside(&prs, &along, "a#2"), (some("b#3"), some("a#4")));
        // One that's gone meanwhile is stepped over.
        prs.pulls.retain(|p| p.id != "b#3");
        assert_eq!(beside(&prs, &along, "a#1"), (some("b#7"), some("a#2")));
        assert_eq!(beside(&prs, &along, "a#9"), (None, None));
        // What's listed is what's stepped through.
        ui.only = Some("a".into());
        ui.turned = ["open".to_string(), "ignored".to_string()].into();
        assert_eq!(shown(&prs, &ui), ["a#2", "a#9"]);
    }

    #[test]
    fn what_is_typed_is_a_repository_or_a_pull_request() {
        let op = |text: &str| adds(text)["op"].as_str().unwrap().to_string();
        assert_eq!(op("acme/api"), "follow");
        assert_eq!(op("https://github.com/acme/api"), "follow");
        assert_eq!(op("acme/api#12"), "add");
        assert_eq!(op(" https://github.com/acme/api/pull/12 "), "add");
    }

    #[test]
    fn a_row_says_what_calls_for_the_user_first() {
        let news = |kind: &str, at: u64| News {
            kind: kind.into(),
            at,
            ..News::default()
        };
        let all = [news("tagged", 1), news("comment", 5), news("push", 9)];
        let (top, more) = headline(&all).unwrap();
        assert_eq!((top.kind.as_str(), more), ("tagged", 2));
        let all = [news("comment", 5), news("push", 9)];
        assert_eq!(headline(&all).unwrap().0.kind, "push");
        assert!(headline(&[]).is_none());
        // Looked at and not chosen about, it still says who asked; what's new and asks is
        // said once.
        let mut pull = pull("a#1", "a", "needs");
        pull.calls = vec![news("tagged", 1), news("reply", 4)];
        pull.news = vec![news("reply", 4), news("comment", 5)];
        let said = said_of(&pull);
        let (top, more) = headline(&said).unwrap();
        assert_eq!((top.kind.as_str(), more), ("tagged", 2));
    }
}
