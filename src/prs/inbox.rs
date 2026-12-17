//! The pull requests that are kept, as they're kept on disk, and the rules of the inbox:
//! what's new, what tags the user, what happened since they last looked, and where that
//! puts each one in the list.
//!
//! One JSON file, `prs/prs.json` beside the saved sessions. A machine's `tamale prs` is its
//! only writer (see `background::hold_prs_lock`). What's been looked at is known here alone:
//! GitHub isn't told.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::web::wire::{News, Pull, Said, Told};

/// How long one that was merged or closed stays in the list.
const CLOSED_DAYS: u64 = 14;
/// How far back something that tags the user still counts as news, on a pull request that's
/// only just been found: an old one has been dealt with, or won't be.
const TAG_DAYS: u64 = 14;
const DAY: u64 = 86_400;
/// How much of a description, and of a comment, is kept.
const MAX_BODY: usize = 40_000;
const MAX_COMMENT: usize = 12_000;
/// As many as one question brings back (see `gh::find`): a full list may have more.
const FULL: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Inbox {
    /// Who `gh` is signed in as, and the teams they're in, as `org/team`.
    pub me: String,
    pub teams: Vec<String>,
    /// The repositories followed, as `owner/name`.
    pub repos: Vec<String>,
    /// Those of them GitHub has been asked about: what was open in one when it was first
    /// followed isn't news.
    pub known_repos: Vec<String>,
    pub pulls: Vec<Kept>,
    /// Whether GitHub has been looked at before. What the first look finds was there
    /// already, so none of it is new.
    pub started: bool,
}

/// A pull request that's kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// GitHub's own id for it, and the one it's called by here: `owner/name#12`.
    pub node: String,
    pub id: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub state: String,
    pub base: String,
    pub head: String,
    pub base_sha: String,
    pub head_sha: String,
    pub added: u64,
    pub removed: u64,
    pub files: u64,
    pub commits: u64,
    pub checks: String,
    pub decision: String,
    pub labels: Vec<String>,
    pub created: u64,
    pub updated: u64,
    /// When it was merged or closed.
    pub ended: u64,

    /// `watch`, `ignore`, or nothing.
    pub mark: String,
    /// Whether the user's review is asked for, whether it has to do with them in any way,
    /// and whether they added it by its address.
    pub requested: bool,
    pub involved: bool,
    pub by_hand: bool,
    /// Whether it's the user's own.
    pub mine: bool,
    /// Whether it came in since the user last cleared the new ones, and hasn't been opened.
    pub new: bool,
    /// When it was found, when it was last looked at (0 for never), and the commit it was
    /// at then.
    pub found: u64,
    pub seen: u64,
    pub seen_sha: String,

    /// What was said on it, and which `updated` that's from.
    pub body: String,
    pub talk: Vec<Said>,
    pub reviewers: Vec<String>,
    pub read: Option<u64>,

    /// What was asked of its reviewer, and what that said.
    pub thread: Vec<Told>,
}

impl Inbox {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("reading {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            crate::secure::private_dir(dir)
                .with_context(|| format!("securing {}", dir.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        crate::secure::write_private(&tmp, serde_json::to_vec(self)?)
            .with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
    }

    /// The pull request called `key`: its id, its address, or its number where only one
    /// has it.
    pub fn find(&self, key: &str) -> Option<usize> {
        let key = key.trim();
        let named = named(key).map(|(repo, number)| format!("{repo}#{number}"));
        let id = named.as_deref().unwrap_or(key);
        if let Some(at) = self
            .pulls
            .iter()
            .position(|p| p.id.eq_ignore_ascii_case(id))
        {
            return Some(at);
        }
        let number: u64 = key.trim_start_matches('#').parse().ok()?;
        let mut with = (0..self.pulls.len()).filter(|at| self.pulls[*at].number == number);
        with.next().filter(|_| with.next().is_none())
    }

    /// Takes what `gh::find` found. Gives GitHub's ids of those kept that it didn't find
    /// and that have to be asked after (see [`Self::looked`]).
    pub fn found(&mut self, data: &Value, now: u64) -> Vec<String> {
        if let Some(me) = data["viewer"]["login"].as_str() {
            // Another account's inbox isn't this one's: what it tagged is someone else.
            if !self.me.is_empty() && self.me != me {
                self.started = false;
                self.teams.clear();
                self.pulls.retain(|p| p.mark == "watch" || p.by_hand);
            }
            self.me = me.to_string();
        }
        let list = |value: &Value| -> Option<Vec<Value>> { value["nodes"].as_array().cloned() };
        let node = |pull: &Value| pull["id"].as_str().unwrap_or("").to_string();
        let mut here: HashSet<String> = HashSet::new();
        let mut full = false;
        // With one list missing, what it would have had isn't known to be gone.
        let mut whole = true;

        let mut involved: HashSet<String> = HashSet::new();
        for name in ["requested", "mentioned", "mine", "involved"] {
            let Some(pulls) = list(&data[name]) else {
                whole = false;
                continue;
            };
            full |= pulls.len() >= FULL;
            for pull in &pulls {
                self.take(pull, self.started, now);
                involved.insert(node(pull));
            }
        }
        if let Some(requested) = list(&data["requested"]) {
            let asked: HashSet<String> = requested.iter().map(node).collect();
            for kept in &mut self.pulls {
                kept.requested = asked.contains(&kept.node);
            }
        }
        for i in 0.. {
            let Some(repo) = data.get(format!("r{i}")) else {
                break;
            };
            let (Some(name), Some(pulls)) =
                (repo["nameWithOwner"].as_str(), list(&repo["pullRequests"]))
            else {
                whole = false;
                continue;
            };
            let known = self
                .known_repos
                .iter()
                .any(|r| r.eq_ignore_ascii_case(name));
            full |= pulls.len() >= FULL;
            for pull in &pulls {
                self.take(pull, known, now);
                here.insert(node(pull));
            }
            if !known {
                self.known_repos.push(name.to_string());
            }
        }
        for kept in &mut self.pulls {
            if involved.contains(&kept.node) {
                kept.involved = true;
            } else if whole && !full {
                kept.involved = false;
            }
        }
        self.started = true;
        here.extend(involved);
        self.pulls
            .iter()
            .filter(|p| !here.contains(&p.node) && !p.over())
            .map(|p| p.node.clone())
            .collect()
    }

    /// Takes what `gh::look` said of some that are kept.
    pub fn looked(&mut self, data: &Value, now: u64) {
        for pull in data["nodes"].as_array().into_iter().flatten() {
            if self
                .pulls
                .iter()
                .any(|p| Some(p.node.as_str()) == pull["id"].as_str())
            {
                self.take(pull, false, now);
            }
        }
    }

    /// Takes one pull request as a list has it, adding it if it isn't kept. `new` is
    /// whether one that's added has only now come in. Gives the id it's called by here.
    pub fn take(&mut self, pull: &Value, new: bool, now: u64) -> Option<String> {
        let text = |value: &Value| value.as_str().unwrap_or("").to_string();
        let node = pull["id"].as_str()?.to_string();
        let repo = pull["repository"]["nameWithOwner"].as_str()?.to_string();
        let number = pull["number"].as_u64()?;
        let id = format!("{repo}#{number}");
        let at = match self.pulls.iter().position(|p| p.node == node) {
            Some(at) => at,
            None => {
                let mine = pull["author"]["login"].as_str() == Some(self.me.as_str());
                self.pulls.push(Kept {
                    node,
                    found: now,
                    // Your own, you care about: it's watched until you say otherwise.
                    mark: if mine { "watch".into() } else { String::new() },
                    new: new && !mine,
                    ..Kept::default()
                });
                self.pulls.len() - 1
            }
        };
        let kept = &mut self.pulls[at];
        kept.id = id.clone();
        kept.repo = repo;
        kept.number = number;
        kept.title = text(&pull["title"]);
        kept.url = text(&pull["url"]);
        // An account that's been deleted has no name; GitHub calls it this.
        kept.author = login(&pull["author"]);
        kept.mine = !self.me.is_empty() && kept.author == self.me;
        kept.state = match pull["state"].as_str() {
            Some("MERGED") => "merged",
            Some("CLOSED") => "closed",
            _ if pull["isDraft"].as_bool() == Some(true) => "draft",
            _ => "open",
        }
        .into();
        kept.base = text(&pull["baseRefName"]);
        kept.head = text(&pull["headRefName"]);
        kept.base_sha = text(&pull["baseRefOid"]);
        kept.head_sha = text(&pull["headRefOid"]);
        let count = |value: &Value| value.as_u64().unwrap_or(0);
        kept.added = count(&pull["additions"]);
        kept.removed = count(&pull["deletions"]);
        kept.files = count(&pull["changedFiles"]);
        kept.commits = count(&pull["commits"]["totalCount"]);
        let checks = &pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"];
        kept.checks = match checks.as_str() {
            Some("SUCCESS") => "passing",
            Some("FAILURE" | "ERROR") => "failing",
            Some(_) => "pending",
            None => "",
        }
        .into();
        kept.decision = match pull["reviewDecision"].as_str() {
            Some("APPROVED") => "approved",
            Some("CHANGES_REQUESTED") => "changes",
            Some("REVIEW_REQUIRED") => "required",
            _ => "",
        }
        .into();
        kept.labels = pull["labels"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|label| text(&label["name"]))
            .collect();
        kept.created = unix(&pull["createdAt"]);
        kept.updated = unix(&pull["updatedAt"]);
        kept.ended = unix(&pull["mergedAt"]).max(unix(&pull["closedAt"]));
        Some(id)
    }

    /// GitHub's ids of those something was said or done on since they were read in full.
    /// One that's ignored isn't kept up with, and one that's only there because its
    /// repository is followed is read once it's opened.
    pub fn unread(&self) -> Vec<String> {
        self.pulls
            .iter()
            .filter(|p| p.mark != "ignore" && p.read != Some(p.updated))
            .filter(|p| p.involved || p.requested || p.by_hand || p.seen > 0 || p.mark == "watch")
            .map(|p| p.node.clone())
            .collect()
    }

    /// Takes what `gh::read` read, each as of the `updated` it was asked at.
    pub fn read(&mut self, data: &Value, asked: &HashMap<String, u64>) {
        for pull in data["nodes"].as_array().into_iter().flatten() {
            let Some(kept) = pull["id"]
                .as_str()
                .and_then(|node| self.pulls.iter_mut().find(|p| p.node == node))
            else {
                continue;
            };
            kept.body = clip(pull["body"].as_str().unwrap_or(""), MAX_BODY);
            kept.reviewers = pull["reviewRequests"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|asked| {
                    let who = &asked["requestedReviewer"];
                    match (who["login"].as_str(), who["slug"].as_str()) {
                        (Some(login), _) => Some(login.to_string()),
                        (_, Some(team)) => Some(format!(
                            "{}/{team}",
                            who["organization"]["login"].as_str().unwrap_or("")
                        )),
                        _ => None,
                    }
                })
                .collect();
            kept.talk = talk(pull, &self.me, &self.teams);
            kept.read = asked.get(&kept.node).copied().or(Some(kept.updated));
        }
    }

    /// Lets go of what there's no reason to keep: ones that ended a while ago, and open
    /// ones that were never marked and have nothing to do with the user or a repository
    /// they follow any more. Gives the ids of those that went.
    pub fn prune(&mut self, now: u64) -> Vec<String> {
        let repos = &self.repos;
        let mut gone = Vec::new();
        self.pulls.retain(|p| {
            let followed = repos.iter().any(|r| r.eq_ignore_ascii_case(&p.repo));
            let keep = match p.over() {
                true => now < p.ended + CLOSED_DAYS * DAY,
                false => p.involved || p.requested || followed || p.by_hand || p.mark == "watch",
            };
            if !keep {
                gone.push(p.id.clone());
            }
            keep
        });
        gone
    }
}

impl Kept {
    /// Whether it was merged or closed.
    pub fn over(&self) -> bool {
        matches!(self.state.as_str(), "merged" | "closed")
    }

    /// Marks it as looked at now.
    pub fn look(&mut self, now: u64) {
        self.seen = now;
        self.seen_sha = self.head_sha.clone();
        self.new = false;
    }

    /// When it was last looked at, for someone who last opened it here at `seen` (0 for
    /// never), and from when on a tag counts. Something the user said on GitHub since is a
    /// look too: they had read what was there to say it.
    fn looked(&self, seen: u64) -> (u64, u64) {
        let spoke = self
            .talk
            .iter()
            .flat_map(|s| std::iter::once(s).chain(&s.replies))
            .filter(|s| s.mine && s.kind != "commit")
            .map(|s| s.at)
            .max()
            .unwrap_or(0);
        match seen {
            // A tag from just before it was found is why it was found.
            0 => (
                self.found.max(spoke),
                self.found.saturating_sub(TAG_DAYS * DAY).max(spoke),
            ),
            seen => (seen.max(spoke), seen.max(spoke)),
        }
    }

    /// What others said on it since it was looked at, at `seen`.
    fn said_since(&self, seen: u64) -> Vec<News> {
        let said: Vec<(&Said, bool)> = self
            .talk
            .iter()
            .flat_map(|s| {
                let mine = s.mine || s.replies.iter().any(|r| r.mine);
                std::iter::once((s, false)).chain(s.replies.iter().map(move |r| (r, mine)))
            })
            .collect();
        let (looked, tags) = self.looked(seen);
        let mut news: Vec<News> = Vec::new();
        for (s, in_mine) in said {
            let shown =
                !s.md.trim().is_empty() || matches!(s.verdict.as_str(), "approved" | "changes");
            if s.mine || s.kind == "commit" || s.kind == "thread" && !s.replies.is_empty() || !shown
            {
                continue;
            }
            let kind = match s.verdict.as_str() {
                _ if s.tagged() => "tagged",
                "approved" | "changes" => s.verdict.as_str(),
                _ if in_mine => "reply",
                _ => "comment",
            };
            if s.at > if s.tagged() { tags } else { looked } {
                news.push(News {
                    kind: kind.into(),
                    who: s.who.clone(),
                    text: gist(if s.tagged() { &s.tag } else { &s.md }),
                    at: s.at,
                });
            }
        }
        // The description tags people too.
        if seen == 0 && self.created > tags && self.body_tags() {
            news.push(News {
                kind: "tagged".into(),
                who: self.author.clone(),
                text: "In the description".into(),
                at: self.created,
            });
        }
        news
    }

    /// What happened since it was last looked at, oldest first.
    pub fn news(&self) -> Vec<News> {
        let mut news = self.said_since(self.seen);
        if !self.seen_sha.is_empty() && self.seen_sha != self.head_sha {
            let pushed: Vec<&Said> = self
                .talk
                .iter()
                .filter(|s| s.kind == "commit" && s.at > self.seen)
                .collect();
            if pushed.iter().any(|s| !s.mine) || pushed.is_empty() {
                news.push(News {
                    kind: "push".into(),
                    who: pushed.last().map_or(&self.author, |s| &s.who).clone(),
                    text: match pushed.len() {
                        0 => "The branch was rewritten".into(),
                        1 => pushed[0].md.clone(),
                        n => format!("{n} commits"),
                    },
                    at: pushed.last().map_or(self.updated, |s| s.at),
                });
            }
        }
        if let Some(told) = self.thread.last()
            && !told.user
            && told.at > self.seen
        {
            news.push(News {
                kind: "reviewed".into(),
                text: gist(&told.md),
                at: told.at,
                ..News::default()
            });
        }
        if self.over() && self.ended > self.looked(self.seen).0 {
            news.push(News {
                kind: self.state.clone(),
                at: self.ended,
                ..News::default()
            });
        }
        news.sort_by_key(|n| n.at);
        news
    }

    fn body_tags(&self) -> bool {
        // Kept with the description's entry, which is worked out as it's read.
        self.talk
            .first()
            .is_some_and(|s| s.kind == "body" && s.tagged())
    }

    /// What on it asks for the user, given its `news`, until they choose to watch or ignore
    /// it. While it's open, having looked at it isn't choosing: only that, or answering on
    /// GitHub, settles what someone asked of them there.
    pub fn calls(&self, news: &[News]) -> Vec<News> {
        if !self.mark.is_empty() {
            return Vec::new();
        }
        let mut calls = match self.over() {
            true => Vec::new(),
            false => self.said_since(0),
        };
        for n in news {
            if !calls.contains(n) {
                calls.push(n.clone());
            }
        }
        calls.retain(|n| match n.kind.as_str() {
            "tagged" | "reply" | "reviewed" => true,
            "changes" => self.mine,
            _ => false,
        });
        calls.sort_by_key(|n| n.at);
        calls
    }

    /// Where the list has it, given its `news`. What the user chose comes before anything
    /// that asks for them: "needs" is only what they haven't chosen about.
    pub fn place(&self, news: &[News]) -> &'static str {
        match self.mark.as_str() {
            "ignore" => "ignored",
            "watch" if !self.over() || !news.is_empty() => "watching",
            _ if !self.calls(news).is_empty() => "needs",
            _ if self.requested && !self.over() => "needs",
            _ if self.over() => "closed",
            _ if self.new => "new",
            _ => "open",
        }
    }

    /// As the list shows it. How its code and its reviewer stand are the desk's to add.
    pub fn view(&self) -> Pull {
        let news = self.news();
        Pull {
            id: self.id.clone(),
            repo: self.repo.clone(),
            number: self.number,
            title: self.title.clone(),
            url: self.url.clone(),
            author: self.author.clone(),
            state: self.state.clone(),
            mark: self.mark.clone(),
            place: self.place(&news).into(),
            base: self.base.clone(),
            head: self.head.clone(),
            added: self.added,
            removed: self.removed,
            files: self.files,
            commits: self.commits,
            checks: self.checks.clone(),
            decision: self.decision.clone(),
            labels: self.labels.clone(),
            requested: self.requested,
            mine: self.mine,
            unread: self.new,
            calls: self.calls(&news),
            news,
            created: self.created,
            updated: self.updated,
            ..Pull::default()
        }
    }

    /// What was said, without the description's entry (see [`talk`]).
    pub fn said(&self) -> impl Iterator<Item = &Said> {
        self.talk.iter().filter(|s| s.kind != "body")
    }
}

/// What was said and done on a pull request, oldest first. Its first entry stands for the
/// description (`body`): who wrote it and whether it tags the user, without its text.
fn talk(pull: &Value, me: &str, teams: &[String]) -> Vec<Said> {
    let items = |value: &Value| value["nodes"].as_array().cloned().unwrap_or_default();
    let said = |kind: &str, value: &Value, at: &Value| {
        let md = clip(value["body"].as_str().unwrap_or(""), MAX_COMMENT);
        let who = login(&value["author"]);
        Said {
            kind: kind.into(),
            mine: !me.is_empty() && who == me,
            tag: tag(&md, me, teams).unwrap_or_default().to_string(),
            who,
            at: unix(at),
            url: value["url"].as_str().unwrap_or("").into(),
            md,
            ..Said::default()
        }
    };
    let mut all: Vec<Said> = Vec::new();
    for comment in items(&pull["comments"]) {
        all.push(said("comment", &comment, &comment["createdAt"]));
    }
    for review in items(&pull["reviews"]) {
        let mut entry = said("review", &review, &review["submittedAt"]);
        entry.verdict = match review["state"].as_str() {
            Some("APPROVED") => "approved",
            Some("CHANGES_REQUESTED") => "changes",
            Some("DISMISSED") => "dismissed",
            // One that's still being written isn't anyone's to read.
            Some("PENDING") => continue,
            _ => "commented",
        }
        .into();
        // A review that's only its comments on lines says nothing itself.
        if entry.md.trim().is_empty() && entry.verdict == "commented" {
            continue;
        }
        all.push(entry);
    }
    for thread in items(&pull["reviewThreads"]) {
        let mut comments = items(&thread["comments"]).into_iter();
        let Some(first) = comments.next() else {
            continue;
        };
        let first = said("comment", &first, &first["createdAt"]);
        let mut replies = vec![first.clone()];
        replies.extend(comments.map(|c| said("comment", &c, &c["createdAt"])));
        all.push(Said {
            kind: "thread".into(),
            path: thread["path"].as_str().unwrap_or("").into(),
            line: thread["line"].as_u64().unwrap_or(0),
            resolved: thread["isResolved"].as_bool().unwrap_or(false),
            who: first.who,
            at: first.at,
            url: first.url,
            mine: first.mine,
            replies,
            ..Said::default()
        });
    }
    for commit in items(&pull["recent"]) {
        let commit = &commit["commit"];
        let who = commit["author"]["user"]["login"]
            .as_str()
            .or(commit["author"]["name"].as_str())
            .unwrap_or("someone")
            .to_string();
        all.push(Said {
            kind: "commit".into(),
            mine: !me.is_empty() && who == me,
            who,
            at: unix(&commit["committedDate"]),
            md: commit["messageHeadline"].as_str().unwrap_or("").into(),
            // Which one it is, short.
            path: commit["oid"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(7)
                .collect(),
            ..Said::default()
        });
    }
    all.sort_by_key(|s| s.at);
    let body = pull["body"].as_str().unwrap_or("");
    let author = pull["author"]["login"].as_str().unwrap_or("");
    all.insert(
        0,
        Said {
            kind: "body".into(),
            who: author.into(),
            tag: tag(body, me, teams).unwrap_or_default().to_string(),
            mine: !me.is_empty() && author == me,
            ..Said::default()
        },
    );
    all
}

/// The line of `md` that tags the user (`@me`) or a team of theirs (`@org/team`), outside
/// code and outside what it quotes: someone answering a comment that tagged them repeats
/// the tag.
pub fn tag<'a>(md: &'a str, me: &str, teams: &[String]) -> Option<&'a str> {
    if me.is_empty() || !md.contains('@') {
        return None;
    }
    let mut fenced = false;
    for line in md.lines() {
        let line = line.trim_start();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.starts_with('>') {
            continue;
        }
        // Every other piece between backticks is code.
        for text in line.split('`').step_by(2) {
            for (at, _) in text.match_indices('@') {
                let word = |c: char| c.is_alphanumeric() || c == '_';
                // An address has one too.
                if text[..at].chars().next_back().is_some_and(word) {
                    continue;
                }
                let name: String = text[at + 1..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/'))
                    .collect();
                let name = name.trim_end_matches(['-', '/']);
                if name.eq_ignore_ascii_case(me)
                    || teams.iter().any(|team| team.eq_ignore_ascii_case(name))
                {
                    return Some(line);
                }
            }
        }
    }
    None
}

/// A pull request's repository and number, from its address or from `owner/name#12`.
pub fn named(text: &str) -> Option<(String, u64)> {
    let text = text.trim();
    let (repo, number) = match text.split_once('#') {
        Some((repo, number)) if !repo.contains(':') => (repo.to_string(), number.to_string()),
        _ => {
            let path = text
                .strip_prefix("https://")
                .or_else(|| text.strip_prefix("http://"))?
                .split_once('/')?
                .1;
            let mut parts = path.split(['/', '?', '#']);
            let (owner, name) = (parts.next()?, parts.next()?);
            (parts.next()? == "pull").then_some(())?;
            (format!("{owner}/{name}"), parts.next()?.to_string())
        }
    };
    (super::gh::is_repo(&repo)).then_some((repo, number.trim().parse().ok()?))
}

/// The start of a comment, in a line: the first that's the writer's own words, without its
/// markup.
fn gist(md: &str) -> String {
    let line = md
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with(['>', '<', '|']) && !l.starts_with("```"))
        .unwrap_or("");
    let mut text = String::new();
    for event in pulldown_cmark::Parser::new(line) {
        if let pulldown_cmark::Event::Text(t) | pulldown_cmark::Event::Code(t) = event {
            text.push_str(&t);
        }
    }
    clip(text.trim(), 160)
}

fn login(value: &Value) -> String {
    value["login"].as_str().unwrap_or("ghost").to_string()
}

pub fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        None => text.to_string(),
        Some((cut, _)) => format!("{}…", &text[..cut]),
    }
}

/// A time as GitHub writes one (`2026-12-15T19:06:37Z`), in Unix seconds. 0 for none.
fn unix(value: &Value) -> u64 {
    let Some(text) = value.as_str() else { return 0 };
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let read = || {
        let (y, m, d) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
        let (h, min, s) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
        // Days since 1970, counting years from March so that a leap day comes last.
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let year = y - era * 400;
        let day = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
        let days = era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468;
        u64::try_from(days * 86_400 + h * 3600 + min * 60 + s).ok()
    };
    read().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: u64 = 1_797_000_000;

    /// `at` as GitHub writes it, near enough: `secs` before [`NOW`].
    fn ago(secs: u64) -> String {
        let at = NOW - secs;
        let (days, rest) = ((at / DAY) as i64, at % DAY);
        // 2026-12-01 is day 20788.
        let d = days - 20_788;
        let (m, d) = if d >= 0 { (12, d + 1) } else { (11, 31 + d) };
        format!(
            "2026-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            rest / 3600,
            rest % 3600 / 60,
            rest % 60
        )
    }

    fn pull(number: u64, author: &str) -> Value {
        json!({
            "id": format!("N{number}"), "number": number, "title": format!("Change {number}"),
            "url": format!("https://github.com/acme/api/pull/{number}"),
            "state": "OPEN", "isDraft": false, "createdAt": ago(40 * DAY / 2), "updatedAt": ago(3600),
            "repository": { "nameWithOwner": "acme/api" }, "author": { "login": author },
            "baseRefName": "main", "headRefName": "fix", "baseRefOid": "a".repeat(40), "headRefOid": "b".repeat(40),
            "additions": 3, "deletions": 1, "changedFiles": 2, "reviewDecision": "REVIEW_REQUIRED",
            "labels": { "nodes": [{ "name": "bug" }] },
            "commits": { "totalCount": 1, "nodes": [{ "commit": { "statusCheckRollup": { "state": "FAILURE" } } }] },
        })
    }

    fn lists(requested: &[Value], involved: &[Value], repo: Option<&[Value]>) -> Value {
        let mut data = json!({
            "viewer": { "login": "me" },
            "requested": { "nodes": requested }, "mentioned": { "nodes": [] },
            "mine": { "nodes": [] }, "involved": { "nodes": involved },
        });
        if let Some(pulls) = repo {
            data["r0"] = json!({ "nameWithOwner": "acme/api", "pullRequests": { "nodes": pulls } });
        }
        data
    }

    fn comment(who: &str, secs: u64, body: &str) -> Value {
        json!({ "author": { "login": who }, "createdAt": ago(secs), "body": body, "url": "https://x" })
    }

    fn say(inbox: &mut Inbox, number: u64, comments: Vec<Value>) {
        let author = inbox.pulls[inbox.find(&number.to_string()).unwrap()]
            .author
            .clone();
        inbox.read(
            &json!({ "nodes": [{ "id": format!("N{number}"), "author": { "login": author }, "body": "Why.",
                                "comments": { "nodes": comments } }] }),
            &HashMap::new(),
        );
    }

    fn place(inbox: &Inbox, number: u64) -> &'static str {
        let kept = &inbox.pulls[inbox.find(&number.to_string()).unwrap()];
        kept.place(&kept.news())
    }

    #[test]
    fn times_read_as_github_writes_them() {
        let at = |text: &str| unix(&json!(text));
        assert_eq!(at("1970-01-01T00:00:00Z"), 0);
        assert_eq!(at("2000-02-29T12:00:00Z"), 951_825_600);
        assert_eq!(at("2026-12-15T19:06:37Z"), 1_797_361_597);
        assert_eq!(at(&ago(0)), NOW);
        assert_eq!(at(&ago(9 * DAY)), NOW - 9 * DAY);
        assert_eq!(unix(&Value::Null), 0);
        assert_eq!(at("soon"), 0);
    }

    #[test]
    fn what_comes_in_is_new_and_what_was_there_is_not() {
        let mut inbox = Inbox {
            repos: vec!["acme/api".into()],
            ..Inbox::default()
        };
        // The first look: one to review, one of mine, and the repository as it stands.
        inbox.found(
            &lists(&[pull(1, "ann")], &[pull(2, "me")], Some(&[pull(3, "bo")])),
            NOW,
        );
        assert_eq!(place(&inbox, 1), "needs");
        assert_eq!(place(&inbox, 2), "watching");
        assert_eq!(place(&inbox, 3), "open");
        // Then one is opened there.
        inbox.found(
            &lists(
                &[pull(1, "ann")],
                &[pull(2, "me")],
                Some(&[pull(3, "bo"), pull(4, "cy")]),
            ),
            NOW + 60,
        );
        assert_eq!(place(&inbox, 4), "new");
        let view = inbox.pulls[3].view();
        assert!(view.unread && view.checks == "failing" && view.labels == ["bug"]);
        // Looked at, it's one of the open ones; marked, it's where the mark says.
        inbox.pulls[3].look(NOW + 70);
        assert_eq!(place(&inbox, 4), "open");
        inbox.pulls[3].mark = "watch".into();
        assert_eq!(place(&inbox, 4), "watching");
        // One that asks for the user too: what they chose is where it is.
        inbox.pulls[0].mark = "watch".into();
        assert_eq!(place(&inbox, 1), "watching");
        inbox.pulls[0].mark = "ignore".into();
        assert_eq!(place(&inbox, 1), "ignored");
        // Reviewed, GitHub no longer asks for it.
        inbox.pulls[0].mark.clear();
        inbox.found(
            &lists(
                &[],
                &[pull(1, "ann"), pull(2, "me")],
                Some(&[pull(3, "bo")]),
            ),
            NOW + 80,
        );
        assert_eq!(place(&inbox, 1), "open");
    }

    #[test]
    fn a_tag_calls_the_user_until_they_choose_or_answer() {
        let mut inbox = Inbox::default();
        inbox.found(&lists(&[], &[pull(1, "ann")], None), NOW);
        say(
            &mut inbox,
            1,
            vec![comment("ann", 3600, "@me can you look?")],
        );
        assert_eq!(place(&inbox, 1), "needs");
        let news = inbox.pulls[0].news();
        assert_eq!(
            (
                news[0].kind.as_str(),
                news[0].who.as_str(),
                news[0].text.as_str()
            ),
            ("tagged", "ann", "@me can you look?")
        );
        // Answered on GitHub: nothing to say about it here.
        let answered = vec![
            comment("ann", 3600, "@me can you look?"),
            comment("me", 1800, "On it"),
        ];
        say(&mut inbox, 1, answered);
        assert!(inbox.pulls[0].news().is_empty());
        // One from long before it was found has been dealt with, or won't be.
        say(&mut inbox, 1, vec![comment("ann", 16 * DAY, "@me ping")]);
        assert!(inbox.pulls[0].news().is_empty());
        // Looked at here, it isn't news any more, but what to do with it is still to be
        // chosen, and the list still says why.
        say(&mut inbox, 1, vec![comment("ann", 3600, "@me again")]);
        inbox.pulls[0].look(NOW);
        let view = inbox.pulls[0].view();
        assert!(view.news.is_empty());
        assert_eq!((view.place.as_str(), view.calls.len()), ("needs", 1));
        assert_eq!(view.calls[0].text, "@me again");
        // Chosen, it's where they put it, whoever tags them on it after.
        inbox.pulls[0].mark = "watch".into();
        say(
            &mut inbox,
            1,
            vec![comment("ann", 3600, "@me again"), {
                let mut later = comment("bo", 0, "@me and this?");
                later["createdAt"] = json!("2026-12-30T00:00:00Z");
                later
            }],
        );
        let view = inbox.pulls[0].view();
        assert_eq!((view.place.as_str(), view.calls.len()), ("watching", 0));
        assert_eq!(view.news[0].kind, "tagged");
        // The choice taken back, it's to be made again.
        inbox.pulls[0].mark.clear();
        assert_eq!(place(&inbox, 1), "needs");
        // Merged, there's nothing left to choose once it's been looked at.
        inbox.pulls[0].state = "merged".into();
        assert_eq!(place(&inbox, 1), "needs");
        inbox.pulls[0].look(NOW + 30 * DAY);
        assert_eq!(place(&inbox, 1), "closed");
    }

    #[test]
    fn what_happened_since_the_last_look_is_news_and_what_the_user_did_is_not() {
        let mut inbox = Inbox::default();
        inbox.found(&lists(&[], &[pull(1, "ann")], None), NOW - 2 * DAY);
        inbox.pulls[0].look(NOW - DAY);
        let thread = json!({ "isResolved": false, "path": "src/a.rs", "line": 4, "comments": { "nodes": [
            comment("me", 2 * DAY, "Why this?"), comment("ann", 600, "Because.") ] } });
        inbox.read(
            &json!({ "nodes": [{ "id": "N1", "author": { "login": "ann" }, "body": "",
                "comments": { "nodes": [comment("bo", 2 * DAY, "Old"), comment("bo", 900, "## New\nmore")] },
                "reviews": { "nodes": [
                    { "author": { "login": "cy" }, "state": "APPROVED", "body": "", "submittedAt": ago(500) },
                    { "author": { "login": "cy" }, "state": "COMMENTED", "body": "", "submittedAt": ago(400) } ] },
                "reviewThreads": { "nodes": [thread] } }] }),
            &HashMap::new(),
        );
        let kinds = |inbox: &Inbox| -> Vec<(String, String)> {
            inbox.pulls[0]
                .news()
                .into_iter()
                .map(|n| (n.kind, n.text))
                .collect()
        };
        assert_eq!(
            kinds(&inbox),
            [
                ("comment".into(), "New".into()),
                ("reply".into(), "Because.".into()),
                ("approved".into(), String::new()),
            ]
        );
        // An answer to something the user asked is for them.
        assert_eq!(place(&inbox, 1), "needs");
        // A push, and then it's merged.
        inbox.pulls[0].look(NOW);
        let mut moved = pull(1, "ann");
        moved["headRefOid"] = json!("c".repeat(40));
        moved["state"] = json!("MERGED");
        moved["mergedAt"] = json!("2026-12-30T00:00:00Z");
        inbox.looked(&json!({ "nodes": [moved, null] }), NOW + 60);
        assert_eq!(
            kinds(&inbox)
                .iter()
                .map(|k| k.0.as_str())
                .collect::<Vec<_>>(),
            ["push", "merged"]
        );
        assert_eq!(place(&inbox, 1), "closed");
        inbox.pulls[0].mark = "watch".into();
        assert_eq!(place(&inbox, 1), "watching");
    }

    #[test]
    fn a_tag_is_a_name_of_the_users_outside_code_and_quotes() {
        let teams = vec!["acme/core".to_string()];
        let tagged = |md: &str| tag(md, "me", &teams).is_some();
        for md in [
            "@me",
            "cc @Me, please",
            "(@me)",
            "@acme/core ptal",
            "a\n- @me",
        ] {
            assert!(tagged(md), "{md}");
        }
        for md in [
            "@meg",
            "@me-too",
            "mail@me",
            "`@me`",
            "```\n@me\n```",
            "> @me said so\n\nAgreed",
            "@acme/web",
            "me",
        ] {
            assert!(!tagged(md), "{md}");
        }
        assert!(tag("@", "", &[]).is_none());
        // What's shown of it is the line that does, as text.
        let md = "Fixed in [the next one](https://x.dev).\n\n> @me hm\n\n- @me does **this** look right?";
        assert_eq!(
            gist(tag(md, "me", &[]).unwrap()),
            "@me does this look right?"
        );
        assert_eq!(gist(md), "Fixed in the next one.");
        assert_eq!(
            gist("> quoted\n\n`take_token` ![shot](https://x.dev/a.png) is _slow_"),
            "take_token shot is slow"
        );
    }

    #[test]
    fn a_pull_request_is_found_by_its_address_its_name_or_its_number() {
        let id = |text: &str| named(text).map(|(repo, n)| format!("{repo}#{n}"));
        for text in [
            "https://github.com/acme/api/pull/12",
            "https://github.com/acme/api/pull/12/files#diff-1",
            " acme/api#12 ",
        ] {
            assert_eq!(id(text).as_deref(), Some("acme/api#12"), "{text}");
        }
        for text in [
            "https://github.com/acme/api/issues/12",
            "acme#12",
            "12",
            "../x#1",
        ] {
            assert_eq!(id(text), None, "{text}");
        }
        let mut inbox = Inbox::default();
        inbox.found(&lists(&[], &[pull(12, "ann"), pull(13, "ann")], None), NOW);
        assert_eq!(inbox.find("#13"), Some(1));
        assert_eq!(inbox.find("ACME/api#12"), Some(0));
        assert_eq!(inbox.find("14"), None);
    }

    #[test]
    fn what_there_is_no_reason_to_keep_goes() {
        let mut inbox = Inbox::default();
        inbox.found(
            &lists(&[], &[pull(1, "ann"), pull(2, "ann"), pull(3, "me")], None),
            NOW,
        );
        inbox.pulls[1].mark = "watch".into();
        // Nothing found any more: those still open are asked after first.
        let missing = inbox.found(&lists(&[], &[], None), NOW + 60);
        assert_eq!(missing, ["N1", "N2", "N3"]);
        let mut merged = pull(3, "me");
        merged["state"] = json!("MERGED");
        merged["mergedAt"] = json!(ago(0));
        inbox.looked(&json!({ "nodes": [merged] }), NOW + 60);
        assert_eq!(inbox.prune(NOW + 60), ["acme/api#1"]);
        assert_eq!(inbox.pulls.len(), 2);
        assert_eq!(inbox.prune(NOW + 15 * DAY), ["acme/api#3"]);
        // A list that didn't come back says nothing about what was in it.
        inbox.found(&lists(&[], &[pull(4, "ann")], None), NOW);
        inbox.found(
            &json!({ "viewer": { "login": "me" }, "requested": null }),
            NOW,
        );
        assert!(inbox.prune(NOW).is_empty());
    }
}
