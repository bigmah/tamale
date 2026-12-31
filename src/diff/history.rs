//! What there is to compare besides the working tree: the repository's branches and their
//! commits, for the terminal's `/diff` and the page's code view to pick from.
//!
//! git runs here as it does for a diff (see [`super::git_command`]), and without fetching
//! what a partial clone is missing.

use std::path::{Path, PathBuf};
use std::process::Output;

use anyhow::{Context, Result, bail};
use serde::Serialize;

/// How many branches [`refs`] lists: the ones that moved last.
const MAX_REFS: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Branch {
    pub name: String,
    pub sha: String,
    pub time: u64,
    pub remote: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Refs {
    /// The branch checked out; empty when none is.
    pub current: String,
    /// The one to compare with unless told otherwise: the remote's own, or `main`, or `master`.
    pub default: String,
    /// This repository's and those it has of its remotes, the ones that moved last first.
    pub branches: Vec<Branch>,
}

impl Refs {
    /// The two branches to compare before anyone has said, as `(base, head)`: the one checked
    /// out against the main one, or on the main one, the branch that moved last. The page
    /// picks the same two (`compared` in `web/src/review.rs`).
    pub fn compared(&self) -> (String, String) {
        let base = match self.default.as_str() {
            "" => self.current.clone(),
            default => default.to_string(),
        };
        if !self.current.is_empty() && self.current != base {
            return (base, self.current.clone());
        }
        let others = || self.branches.iter().filter(|branch| branch.name != base);
        let head = others()
            .find(|branch| !branch.remote)
            .or_else(|| others().next())
            .map_or_else(|| base.clone(), |branch| branch.name.clone());
        (base, head)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Commit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: u64,
    pub subject: String,
}

/// Some of a branch's commits, newest first, and whether there are more before them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Log {
    pub commits: Vec<Commit>,
    pub more: bool,
}

fn git(dir: &Path, args: &[&str]) -> Result<Output> {
    super::git_command(dir)
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .output()
        .context("couldn't run git")
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The top level of the repository `dir` is in.
pub fn toplevel(dir: &Path) -> Result<PathBuf> {
    let out = git(dir, &["rev-parse", "--show-toplevel"])?;
    if !out.status.success() {
        bail!("{} is not inside a git repository", dir.display());
    }
    Ok(PathBuf::from(said(&out)))
}

/// The commit `rev` names in the repository at `root`, if it names one. `rev` is whatever
/// was typed or the page sent, so it's given to git as a revision and nothing else, and only
/// what git made of it (a hash) goes into any other command.
pub fn commit_of(root: &Path, rev: &str) -> Result<Option<String>> {
    if rev.is_empty() || rev.contains(['\0', '\n']) {
        return Ok(None);
    }
    let out = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
    )?;
    let commit = said(&out);
    Ok((out.status.success() && is_sha(&commit)).then_some(commit))
}

/// Commit `rev`, and the one it's read against: its first parent, which for a merge is the
/// branch it was merged into. `None` for a repository's first commit.
pub fn commit_sides(root: &Path, rev: &str) -> Result<(Option<String>, String)> {
    let Some(commit) = commit_of(root, rev)? else {
        bail!("{rev} isn't a commit in this repository");
    };
    Ok((commit_of(root, &format!("{commit}^1"))?, commit))
}

/// The commits to read `head` against `base` by: where the two parted, so what `base` has
/// gained since isn't shown as `head` losing it, and `head`'s tip. Two histories with
/// nothing in common are read tip against tip.
pub fn compare_sides(root: &Path, base: &str, head: &str) -> Result<(String, String)> {
    let tip = |rev: &str| match commit_of(root, rev)? {
        Some(commit) => Ok(commit),
        None => bail!("{rev} isn't a branch or commit in this repository"),
    };
    let (base, head) = (tip(base)?, tip(head)?);
    let parted = said(&git(root, &["merge-base", &base, &head])?);
    Ok((if is_sha(&parted) { parted } else { base }, head))
}

/// The branches of the repository `dir` is in.
pub fn refs(dir: &Path) -> Result<Refs> {
    let root = toplevel(dir)?;
    let out = git(
        &root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            &format!("--count={MAX_REFS}"),
            "--format=%(refname)%00%(objectname)%00%(committerdate:unix)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    if !out.status.success() {
        bail!(
            "git for-each-ref failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let mut branches = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut fields = line.split('\0');
        let (Some(name), Some(sha), Some(time)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (name, remote) = match (
            name.strip_prefix("refs/heads/"),
            name.strip_prefix("refs/remotes/"),
        ) {
            (Some(local), _) => (local, false),
            // A remote's `HEAD` is a pointer to one of its branches, which is listed itself.
            (None, Some(remote)) if !remote.ends_with("/HEAD") => (remote, true),
            _ => continue,
        };
        branches.push(Branch {
            name: name.to_string(),
            sha: sha.to_string(),
            time: time.trim().parse().unwrap_or(0),
            remote,
        });
    }
    let current = said(&git(
        &root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    )?);
    // What the remote calls its main branch, where a clone recorded that.
    let remote_head = said(&git(
        &root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )?);
    let default = [
        remote_head.strip_prefix("origin/").unwrap_or_default(),
        "main",
        "master",
        remote_head.as_str(),
        "origin/main",
        "origin/master",
    ]
    .into_iter()
    .find(|name| !name.is_empty() && branches.iter().any(|branch| branch.name == *name))
    .unwrap_or_default()
    .to_string();
    Ok(Refs {
        current,
        default,
        branches,
    })
}

/// The commits of `rev` (a branch or a commit; `HEAD` when empty), newest first: `limit` of
/// them after the first `skip`.
pub fn log(dir: &Path, rev: &str, skip: usize, limit: usize) -> Result<Log> {
    let root = toplevel(dir)?;
    let rev = match rev.trim() {
        "" => "HEAD",
        rev => rev,
    };
    let Some(tip) = commit_of(&root, rev)? else {
        // A repository with nothing committed has no commits to list.
        if rev == "HEAD" {
            return Ok(Log::default());
        }
        bail!("{rev} isn't a branch or commit in this repository");
    };
    // One more than asked for, to know whether there are more.
    let out = git(
        &root,
        &[
            "log",
            "-z",
            // Checking signatures runs the program the repository's config names for it.
            "--no-show-signature",
            "--format=%H%x1f%P%x1f%an%x1f%at%x1f%s",
            &format!("--skip={skip}"),
            "-n",
            &(limit + 1).to_string(),
            &tip,
        ],
    )?;
    if !out.status.success() {
        bail!(
            "git log failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let mut commits: Vec<Commit> = String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter_map(|record| {
            let mut fields = record.splitn(5, '\u{1f}');
            let (sha, parents, author, time, subject) = (
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            );
            is_sha(sha).then(|| Commit {
                sha: sha.to_string(),
                parents: parents.split_whitespace().map(str::to_string).collect(),
                author: author.to_string(),
                time: time.parse().unwrap_or(0),
                subject: subject.to_string(),
            })
        })
        .collect();
    let more = commits.len() > limit;
    commits.truncate(limit);
    Ok(Log { commits, more })
}
