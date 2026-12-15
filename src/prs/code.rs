//! A pull request's code, on this machine: the two commits it's between, fetched into a
//! repository of tamale's own, and what it has checked out beside that.
//!
//! The user's clones are left alone, whether or not they have one. A fetch brings those two
//! commits' files and none of the history, so a large repository takes seconds, and it's
//! signed in to GitHub as `gh` is. Nothing here pushes, and the repository has no remote to
//! push to.
//!
//! What's fetched is whatever someone proposed, so none of it gets to run or to point
//! anywhere: no hooks, no filters and none of the user's git settings (an LFS smudge, say),
//! and a symbolic link is written as the text it is, so nothing read through the checkout is
//! outside it.

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use super::gh;

/// How long a fetch may take.
const TIMEOUT: Duration = Duration::from_secs(300);

/// What's checked out for a pull request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checkout {
    pub tree: PathBuf,
    /// The commit it's read from, and the one it's at.
    pub base: String,
    pub head: String,
}

/// Where a pull request's code goes, under tamale's directory for them.
#[derive(Clone, Debug)]
pub struct Place {
    repo: PathBuf,
    pub tree: PathBuf,
    /// Beside the tree: what its reviewer is given to read (see `reviewer`).
    pub notes: PathBuf,
    /// Where it's fetched from.
    url: String,
    number: u64,
}

impl Place {
    /// `repo` is `owner/name`, which is checked: it goes into paths.
    pub fn new(dir: &Path, repo: &str, number: u64, url: String) -> Result<Self, String> {
        if !gh::is_repo(repo) {
            return Err(format!("{repo} isn't a repository on GitHub."));
        }
        let name = repo.to_lowercase().replace('/', "__");
        let own = dir.join("trees").join(format!("{name}__{number}"));
        Ok(Self {
            repo: dir.join("repos").join(format!("{name}.git")),
            tree: own.join("code"),
            notes: own.join("notes"),
            url,
            number,
        })
    }

    /// Fetches commits `base` and `head` and checks out `head`. Doing it again for another
    /// `head` brings only what changed.
    pub async fn fetch(&self, base: &str, head: &str) -> Result<Checkout, String> {
        if !gh::is_sha(base) || !gh::is_sha(head) {
            return Err("GitHub didn't say which commits it's between.".into());
        }
        for dir in [&self.repo, &self.tree] {
            let parent = dir.parent().unwrap_or(dir);
            crate::secure::private_dir(parent)
                .map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
        }
        if !self.repo.join("HEAD").is_file() {
            let _ = std::fs::remove_dir_all(&self.repo);
            let path = self.repo.to_string_lossy();
            run(None, &["init", "--quiet", "--bare", "--template=", &path]).await?;
        }
        if !(self.has(base).await && self.has(head).await) {
            let fetch = [
                "fetch",
                "--quiet",
                "--depth=1",
                "--no-tags",
                "--no-write-fetch-head",
            ];
            let args: Vec<&str> = fetch.into_iter().chain([&*self.url, base, head]).collect();
            run(Some(&self.repo), &args).await?;
        }
        // Named, so that git's tidying up doesn't take them for leftovers.
        for (name, sha) in [("base", base), ("head", head)] {
            let name = format!("refs/tamale/{}/{name}", self.number);
            run(Some(&self.repo), &["update-ref", &name, sha]).await?;
        }
        if self.tree.join(".git").is_file() {
            run(
                Some(&self.tree),
                &["checkout", "--quiet", "--force", "--detach", head],
            )
            .await?;
        } else {
            let _ = std::fs::remove_dir_all(&self.tree);
            let _ = run(Some(&self.repo), &["worktree", "prune"]).await;
            let tree = self.tree.to_string_lossy();
            let add = [
                "worktree", "add", "--quiet", "--force", "--detach", &tree, head,
            ];
            run(Some(&self.repo), &add).await?;
        }
        Ok(Checkout {
            tree: self.tree.clone(),
            base: base.into(),
            head: head.into(),
        })
    }

    async fn has(&self, sha: &str) -> bool {
        // The commit and all its files: a fetch that was cut short leaves neither.
        let commit = format!("{sha}^{{tree}}");
        run(Some(&self.repo), &["cat-file", "-e", &commit])
            .await
            .is_ok()
    }

    /// Takes what was checked out off the disk. The repository stays, for the next one.
    pub fn remove(&self) {
        if let Some(own) = self.tree.parent() {
            let _ = std::fs::remove_dir_all(own);
        }
    }
}

/// The change as a diff, without colours or anything the user's git would add to it.
pub async fn diff(checkout: &Checkout) -> Result<String, String> {
    let args = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        &checkout.base,
        &checkout.head,
    ];
    let out = run(Some(&checkout.tree), &args).await?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Runs git in `dir`, as [`self`] says: on its own settings, with `gh` to sign in by.
async fn run(dir: Option<&Path>, args: &[&str]) -> Result<Output, String> {
    let mut command = tokio::process::Command::new("git");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    let helper = format!(
        "credential.helper=!'{}' auth git-credential",
        gh::program().display()
    );
    for setting in [
        "core.hooksPath=/dev/null",
        "core.symlinks=false",
        "core.fsmonitor=false",
        "core.longpaths=true",
        "submodule.recurse=false",
        "gc.auto=0",
        // Whatever helper there was first, then gh's alone.
        "credential.helper=",
        &helper,
    ] {
        command.args(["-c", setting]);
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    command
        .args(args)
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // From a session started in a git hook, say: they'd name another repository.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
    ] {
        command.env_remove(name);
    }
    let out = tokio::time::timeout(TIMEOUT, command.output())
        .await
        .map_err(|_| "Fetching it took too long.".to_string())?
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if out.status.success() {
        return Ok(out);
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let line = said
        .lines()
        .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        .or(said.lines().next())
        .unwrap_or("git didn't say what went wrong");
    Err(format!("Couldn't fetch the code: {line}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_two_commits_come_without_history_and_nothing_proposed_runs_or_points_out() {
        let scratch = std::env::temp_dir().join(format!("tamale-prs-{}", crate::session::new_id()));
        let origin = scratch.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&origin)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        // As GitHub does: a commit can be asked for by its hash.
        git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
        std::fs::write(origin.join("a.txt"), "one\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        std::fs::write(origin.join("a.txt"), "two\n").unwrap();
        git(&["commit", "-qam", "second"]);
        let base = git(&["rev-parse", "HEAD"]);
        std::fs::write(origin.join("a.txt"), "three\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", origin.join("link")).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "proposed"]);
        let head = git(&["rev-parse", "HEAD"]);

        let url = format!("file://{}", origin.display());
        let place = Place::new(&scratch.join("prs"), "Acme/api", 7, url).unwrap();
        let checkout = place.fetch(&base, &head).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(checkout.tree.join("a.txt")).unwrap(),
            "three\n"
        );
        // A link out of it is a file with an address in it.
        #[cfg(unix)]
        {
            let link = checkout.tree.join("link");
            assert!(!std::fs::symlink_metadata(&link).unwrap().is_symlink());
            assert_eq!(std::fs::read_to_string(link).unwrap(), "/etc/passwd");
        }
        let diff = diff(&checkout).await.unwrap();
        assert!(diff.contains("-two\n+three"), "{diff}");
        let parent = run(Some(&checkout.tree), &["rev-parse", &format!("{base}^")]).await;
        assert!(parent.is_err(), "the history came too");
        // pullspace reads it as it does a change under review.
        let snapshot = crate::web::pullspace_change(&checkout.tree, &base);
        assert!(snapshot.get("error").is_none(), "{snapshot}");
        assert_eq!(snapshot["body"]["head"]["commit"], head);

        // Moved on, it's checked out again in the same place.
        std::fs::write(origin.join("a.txt"), "four\n").unwrap();
        git(&["commit", "-qam", "again"]);
        let next = git(&["rev-parse", "HEAD"]);
        let checkout = place.fetch(&base, &next).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(checkout.tree.join("a.txt")).unwrap(),
            "four\n"
        );
        place.remove();
        assert!(!checkout.tree.exists());
        // And again after that, though git remembers a worktree that's gone.
        assert!(place.fetch(&base, &head).await.is_ok());
        assert!(place.fetch("main", &head).await.is_err());
        assert!(Place::new(&scratch, "../x", 1, String::new()).is_err());
        std::fs::remove_dir_all(scratch).unwrap();
    }
}
