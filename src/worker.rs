//! Workers: sessions that another session starts to carry out a spec on their own.
//!
//! The `worker` tool makes a git worktree on a new branch (`tamale/<name>`, in
//! `.tamale/worktrees/<name>` under the repository), starts a background session there
//! (`tamale --server --worker <job>`) with the spec as its first prompt, and waits. A worker
//! has its own instructions: no questions, work until done, commit to its branch, end with a
//! summary. When its turn ends it writes that summary to the job's `result.json` and exits.
//! The tool returns the summary with the branch's commits and diff stat, so the session that
//! started it can review the worktree and merge.
//!
//! A worker starts from `HEAD`, or from the `base` the call names: an earlier worker's
//! branch, say, when a dev (see [`crate::dev`]) sends its work back for another round.
//!
//! Workers can't start workers, and a turn's tool calls run one at a time, so one runs at a
//! time. A worker is an ordinary background session meanwhile: `/sessions` or `tamale
//! attach` shows it, and answers its approval prompts if its permission mode asks.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rig_core::completion::ToolDefinition;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::workspace::Workspace;

pub const TOOL: &str = "worker";

/// Where worktrees go, from the repository's root.
const WORKTREES: &str = ".tamale/worktrees";
const BRANCH_PREFIX: &str = "tamale/";
const MAX_NAME: usize = 40;

/// The repository a worker's worktree is in, by where worktrees are put. It doesn't have to
/// be there still.
pub fn repository_of(worktree: &Path) -> Option<&Path> {
    let dir = worktree.parent()?;
    dir.ends_with(WORKTREES)
        .then(|| {
            dir.ancestors()
                .nth(Path::new(WORKTREES).components().count())
        })
        .flatten()
}

/// Where the change in `worktree` begins now, if that's later than `base`, the commit its
/// work began at: what `repo` has checked out has moved on since, and the worktree's branch
/// has that in it (merged in, rebased onto it, or started over from it). Counted from
/// `base`, everything that came in that way would read as part of the change.
pub fn begins_at(repo: &Path, worktree: &Path, base: &str) -> Option<String> {
    let git = |dir: &Path, args: &[&str]| {
        let output = crate::diff::git_command(dir).args(args).output().ok()?;
        (output.status.success())
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    if base.is_empty() {
        return None;
    }
    let head = git(repo, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    let tip = git(worktree, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    let met = git(worktree, &["merge-base", &head, &tip])?;
    // Where it has all been merged already, there's no change to count from there.
    (met != base
        && met != tip
        && git(worktree, &["merge-base", "--is-ancestor", base, &met]).is_some())
    .then_some(met)
}

/// What a worker is started with: `job.json` in its job directory.
#[derive(Debug, Serialize, Deserialize)]
pub struct Job {
    pub spec: String,
    /// The permission mode of the session that started it.
    pub mode: String,
    pub branch: String,
    /// The session that started it, by its `sid` (see `web::sid`): what the worker says
    /// it's under, in the lists that show them both.
    #[serde(default)]
    pub parent: String,
}

/// What a worker leaves when it's done: `result.json` in its job directory.
#[derive(Debug, Serialize, Deserialize)]
pub struct Outcome {
    pub summary: String,
    pub error: bool,
}

pub fn definition() -> ToolDefinition {
    ToolDefinition {
        name: TOOL.into(),
        description: "Start a worker: a separate tamale session that carries out a spec on its \
            own, in a new git worktree on a branch of its own, and returns its summary when it's \
            done. Use it for a well-specified, self-contained change to do in isolation (a \
            feature, a refactor, a fix) that you'll review and merge afterwards; not for \
            questions or searches (use agent) or small edits you can make directly. The worker \
            starts from the last commit (HEAD, or `base`), without uncommitted changes, and \
            sees none of this conversation, so the spec must stand alone: the goal, the \
            relevant files and context, constraints, and how to verify it. It can't ask questions, and it commits \
            its work to its branch. The result names the branch and worktree, with its commits \
            and diff stat: review them (git diff, or read the files in the worktree), then merge \
            with git if it's right. The call waits until the worker finishes."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "spec": {
                    "type": "string",
                    "description": "The complete spec: what to build or change, the context it needs, constraints, and how to verify it"
                },
                "name": {
                    "type": "string",
                    "description": "Short name for the branch and worktree, e.g. fix-login-redirect"
                },
                "base": {
                    "type": "string",
                    "description": "A branch or commit to start from instead of HEAD, e.g. an earlier worker's branch, to build on its work"
                }
            },
            "required": ["spec"]
        }),
    }
}

/// A worker's system prompt: the coding agent's, without questions, and how to work alone.
pub fn system_prompt(workspace: &Workspace) -> String {
    let mut prompt = crate::agent::system_prompt_for(workspace, false, false);
    prompt.push_str(
        "\n# Working as a worker\n\n\
Another tamale session started you as a worker, to carry out the spec in the first message on \
your own. You're in a git worktree of your own, on a branch made for this work.\n\
- No one is watching to answer questions. Make reasonable assumptions and note them.\n\
- Work until the spec is done, and verify it (build, tests) as far as practical. Stay within \
the spec.\n\
- Stay in this worktree: don't change files outside it, switch branches, push, or touch other \
worktrees.\n\
- Screenshots and recordings the spec asks for aren't part of the change: save them in a \
scratch directory from `mktemp -d`, outside the worktree, so they aren't committed, and give \
their absolute paths in your summary. Take them of the finished work, with what the project \
already has; if nothing here can take them, say so rather than installing something.\n\
- When you're done, commit all your work to the current branch (`git add -A`, then `git commit` \
with a clear message; several commits are fine). Leave nothing uncommitted.\n\
- Your last message is all the session that started you sees: a concise summary of what you \
changed (files and key decisions), how you verified it, the assumptions you made, and anything \
left undone or risky.\n",
    );
    prompt
}

pub fn read_job(dir: &Path) -> Result<Job> {
    let path = dir.join("job.json");
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("reading {}", path.display()))
}

pub fn write_outcome(dir: &Path, outcome: &Outcome) -> Result<()> {
    let bytes = serde_json::to_vec(outcome)?;
    // Written whole, then moved into place, so the waiting session never reads half of it.
    let tmp = dir.join("result.json.tmp");
    crate::secure::write_private(&tmp, bytes)?;
    std::fs::rename(&tmp, dir.join("result.json"))?;
    Ok(())
}

fn read_outcome(dir: &Path) -> Option<Outcome> {
    serde_json::from_slice(&std::fs::read(dir.join("result.json")).ok()?).ok()
}

/// A branch- and directory-safe name: `name`, or else the spec's first words.
fn slug(name: &str, spec: &str) -> String {
    let source = if name.trim().is_empty() { spec } else { name };
    let mut out = String::new();
    for c in source.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= MAX_NAME {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "worker".into() } else { out }
}

#[cfg(unix)]
pub use running::run;

#[cfg(not(unix))]
pub async fn run(
    _args: &Value,
    _subagent: &crate::backend::Subagent,
    _mode: crate::permissions::Mode,
    _workspace: &Workspace,
    _tx: &tokio::sync::mpsc::UnboundedSender<crate::agent::AgentEvent>,
) -> (String, bool) {
    (
        "Error: workers aren't available on this platform.".into(),
        true,
    )
}

#[cfg(unix)]
mod running {
    use std::ffi::OsString;
    use std::time::Duration;

    use anyhow::bail;
    use tokio::sync::mpsc;

    use super::*;
    use crate::agent::AgentEvent;
    use crate::backend::{Backend, Kind, Subagent};
    use crate::background::{self, State};
    use crate::permissions::Mode;

    /// How often to look at the worker.
    const POLL: Duration = Duration::from_millis(500);

    /// Runs the `worker` tool: the output, and whether it's an error.
    pub async fn run(
        args: &Value,
        subagent: &Subagent,
        mode: Mode,
        workspace: &Workspace,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        match start_and_wait(args, subagent, mode, workspace, tx).await {
            Ok(report) => (report, false),
            Err(e) => (format!("Error: {e:#}"), true),
        }
    }

    /// Stops the worker if the call is dropped before it finishes (the turn was interrupted).
    struct Running {
        id: u32,
        finished: bool,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            if self.finished {
                return;
            }
            let id = self.id;
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    let _ = background::client::stop(id).await;
                });
            }
        }
    }

    /// Shows a line in the caller's transcript, as a step of the call, like a subagent's.
    fn note(tx: &mpsc::UnboundedSender<AgentEvent>, description: String, summary: String) {
        let _ = tx.send(AgentEvent::ToolCall {
            name: TOOL.into(),
            summary,
            description: format!("↳ {description}"),
        });
        let _ = tx.send(AgentEvent::ToolResult {
            output: String::new(),
            is_error: false,
        });
    }

    async fn start_and_wait(
        args: &Value,
        subagent: &Subagent,
        mode: Mode,
        workspace: &Workspace,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> Result<String> {
        let spec = args
            .get("spec")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if spec.is_empty() {
            bail!("`spec` must describe the work.");
        }
        let name = args.get("name").and_then(Value::as_str).unwrap_or("");
        let cwd = &workspace.cwd;
        let root = PathBuf::from(
            git(cwd, &["rev-parse", "--show-toplevel"])
                .await
                .context("a worker needs a git repository")?,
        );
        let prefix = git(cwd, &["rev-parse", "--show-prefix"]).await?;
        let base = match args.get("base").and_then(Value::as_str).map(str::trim) {
            Some(from) if !from.is_empty() => git(
                cwd,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "--end-of-options",
                    &format!("{from}^{{commit}}"),
                ],
            )
            .await
            .with_context(|| format!("`{from}` isn't a branch or commit to start from"))?,
            _ => git(cwd, &["rev-parse", "HEAD"])
                .await
                .context("a worker starts from a commit, and this repository has none yet")?,
        };
        exclude_worktrees(cwd).await?;

        let wanted = slug(name, spec);
        let mut name = wanted.clone();
        let mut n = 1;
        while root.join(WORKTREES).join(&name).exists()
            || git(
                cwd,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{BRANCH_PREFIX}{name}"),
                ],
            )
            .await
            .is_ok()
        {
            n += 1;
            name = format!("{wanted}-{n}");
        }
        let branch = format!("{BRANCH_PREFIX}{name}");
        let relative = format!("{WORKTREES}/{name}");
        let worktree = root.join(&relative);
        git(&root, &["worktree", "add", "-b", &branch, &relative, &base])
            .await
            .context("couldn't make the worktree")?;

        let job_dir = crate::session::dir()
            .context("couldn't find a data directory (HOME isn't set)")?
            .join("workers")
            .join(format!("{name}-{}", crate::session::new_id()));
        crate::secure::private_dir(&job_dir)?;
        let job = Job {
            spec: spec.to_string(),
            mode: mode.as_str().to_string(),
            branch: branch.clone(),
            parent: crate::web::sid().to_string(),
        };
        crate::secure::write_private(&job_dir.join("job.json"), serde_json::to_vec(&job)?)?;

        let (backend, envs) = backend_args(&subagent.backend)?;
        let mut server_args: Vec<OsString> = vec![
            "--worker".into(),
            job_dir.clone().into(),
            "--backend".into(),
            backend.into(),
        ];
        if !subagent.model.is_empty() {
            server_args.extend(["--model".into(), subagent.model.clone().into()]);
        }
        // The caller's reasoning settings, which may differ from the configured ones.
        let reasoning = subagent.config.reasoning;
        server_args.extend([
            "--thinking".into(),
            reasoning.thinking.as_str().into(),
            "--effort".into(),
            reasoning.effort.map_or("default", |e| e.as_str()).into(),
        ]);
        // A session your other machines can open has its workers there too, under it.
        if crate::web::on_hub() {
            server_args.push("--remote".into());
        }
        // The same place in the worktree as the caller is in the repository, if it's there.
        let worker_cwd = Some(worktree.join(&prefix))
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(|| worktree.clone());
        let envs: Vec<(&str, OsString)> = envs.iter().map(|(k, v)| (*k, v.clone())).collect();
        let id = background::client::start_server_in(server_args, Some(&worker_cwd), &envs)
            .await
            .context("couldn't start the worker")?;
        let mut running = Running {
            id,
            finished: false,
        };
        let _ = tx.send(AgentEvent::WorkerStarted {
            branch: branch.clone(),
            worktree: worktree.clone(),
            base: base.clone(),
        });
        note(
            tx,
            format!("Worker {id} is working on `{branch}` in `{relative}`"),
            format!("tamale attach {id}"),
        );

        let mut asked = false;
        let outcome = loop {
            if let Some(outcome) = read_outcome(&job_dir) {
                break outcome;
            }
            match background::status_of(id) {
                Some(status) => {
                    let waiting = status.state == State::NeedsApproval;
                    if waiting && !asked {
                        note(
                            tx,
                            format!("Worker {id} is waiting for approval (/sessions to answer)"),
                            format!("tamale attach {id}"),
                        );
                    }
                    asked = waiting;
                }
                None => {
                    // It may have written its result just before exiting.
                    if let Some(outcome) = read_outcome(&job_dir) {
                        break outcome;
                    }
                    running.finished = true;
                    bail!(
                        "the worker stopped without finishing. Its worktree is `{}` (branch \
                         `{branch}`).{}",
                        worktree.display(),
                        background::client::log_tail(id)
                    );
                }
            }
            tokio::time::sleep(POLL).await;
        };
        running.finished = true;
        let _ = std::fs::remove_dir_all(&job_dir);
        Ok(report(id, &outcome, &worktree, &relative, &branch, &base).await)
    }

    /// The backend to start the worker on, by name, and the variables that pick its login.
    fn backend_args(backend: &Backend) -> Result<(String, Vec<(&'static str, OsString)>)> {
        let name = match backend {
            Backend::Unset => bail!("there's no backend to start a worker with"),
            Backend::Compat(compat) => compat.name.clone(),
            other => other.kind().as_str().to_string(),
        };
        let mut envs = Vec::new();
        if let Some(dir) = backend.login_dir() {
            let var = match backend.kind() {
                Kind::Codex => "CODEX_HOME",
                _ => "CLAUDE_CONFIG_DIR",
            };
            envs.push((var, dir.as_os_str().to_owned()));
        }
        Ok((name, envs))
    }

    /// What the caller gets back: the worker's summary and what's on its branch.
    async fn report(
        id: u32,
        outcome: &Outcome,
        worktree: &Path,
        relative: &str,
        branch: &str,
        base: &str,
    ) -> String {
        let short = &base[..base.len().min(10)];
        let commits = git(
            worktree,
            &[
                "log",
                "--oneline",
                "--no-decorate",
                &format!("{base}..HEAD"),
            ],
        )
        .await
        .unwrap_or_default();
        let status = git(worktree, &["status", "--short"])
            .await
            .unwrap_or_default();
        let stat = git(worktree, &["diff", "--stat", base])
            .await
            .unwrap_or_default();
        let or_none = |s: &str| {
            if s.is_empty() {
                "(none)".to_string()
            } else {
                s.to_string()
            }
        };
        let verdict = if outcome.error {
            "The worker didn't finish cleanly"
        } else {
            "The worker finished"
        };
        format!(
            "{verdict} (session {id}).\n\
             Branch: {branch} (from {short})\n\
             Worktree: {} ({relative} under the repository root)\n\n\
             Commits on the branch:\n{}\n\n\
             Uncommitted in the worktree:\n{}\n\n\
             Changes from {short} (committed and not):\n{}\n\n\
             The worker's summary:\n{}\n\n\
             Review with `git diff {short}...{branch}` or by reading files in the worktree. To \
             take it: `git merge {branch}`. To drop it: `git worktree remove --force {relative} \
             && git branch -D {branch}`.",
            worktree.display(),
            or_none(&commits),
            or_none(&status),
            or_none(&stat),
            or_none(outcome.summary.trim()),
        )
    }

    /// Keeps worktrees out of the repository's `git status`, through `info/exclude`.
    async fn exclude_worktrees(cwd: &Path) -> Result<()> {
        let common = PathBuf::from(git(cwd, &["rev-parse", "--git-common-dir"]).await?);
        let common = if common.is_absolute() {
            common
        } else {
            cwd.join(common)
        };
        let info = common.join("info");
        std::fs::create_dir_all(&info)?;
        let path = info.join("exclude");
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let line = format!("/{WORKTREES}/");
        if !existing.lines().any(|l| l.trim() == line) {
            let mut text = existing;
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&line);
            text.push('\n');
            std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
        }
        Ok(())
    }

    /// Runs git in `dir`: its trimmed output, or its error.
    async fn git(dir: &Path, args: &[&str]) -> Result<String> {
        let output = tokio::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .context("couldn't run git")?;
        if !output.status.success() {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_for_branches_and_directories() {
        assert_eq!(slug("Fix login redirect!", ""), "fix-login-redirect");
        assert_eq!(
            slug("", "  Add a --json flag to `tamale ls`."),
            "add-a-json-flag-to-tamale-ls"
        );
        assert_eq!(slug("", "!!!"), "worker");
        assert!(slug("", &"word ".repeat(40)).len() <= MAX_NAME);
        assert!(!slug("", &"ab ".repeat(40)).ends_with('-'));
    }

    #[test]
    fn a_worktree_says_which_repository_its_in() {
        let of = |path: &str| repository_of(Path::new(path)).map(|p| p.display().to_string());
        assert_eq!(
            of("/home/me/api/.tamale/worktrees/rate-limits").as_deref(),
            Some("/home/me/api")
        );
        assert_eq!(of("/home/me/api"), None);
        assert_eq!(of(""), None);
    }

    #[test]
    fn a_change_begins_where_it_last_met_what_the_repository_is_on() {
        let repo = std::env::temp_dir().join(format!("tamale-begins-{}", crate::session::new_id()));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let done = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(done.status.success(), "git {args:?}: {done:?}");
            String::from_utf8_lossy(&done.stdout).trim().to_string()
        };
        let commit = |dir: &Path, name: &str| {
            std::fs::write(dir.join(name), name).unwrap();
            git(dir, &["add", "."]);
            git(dir, &["commit", "-qm", name]);
            git(dir, &["rev-parse", "HEAD"])
        };
        git(&repo, &["init", "-q", "-b", "main"]);
        let base = commit(&repo, "one");
        let worktree = repo.join(WORKTREES).join("work");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "tamale/work",
                worktree.to_str().unwrap(),
            ],
        );
        commit(&worktree, "work");
        // Nothing else has happened; and then it has, but not to this branch.
        assert_eq!(begins_at(&repo, &worktree, &base), None);
        let moved = commit(&repo, "two");
        assert_eq!(begins_at(&repo, &worktree, &base), None);
        // Merged in, it's no part of the change.
        git(&worktree, &["merge", "-q", "--no-edit", "main"]);
        assert_eq!(begins_at(&repo, &worktree, &base), Some(moved.clone()));
        assert_eq!(begins_at(&repo, &worktree, &moved), None);
        // Once the change itself is merged, it's still counted from where it began.
        git(&repo, &["merge", "-q", "--ff-only", "tamale/work"]);
        assert_eq!(begins_at(&repo, &worktree, &base), None);
        assert_eq!(begins_at(&repo, Path::new("/nowhere"), &base), None);
        assert_eq!(begins_at(&repo, &worktree, ""), None);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn a_worker_is_told_not_to_ask_and_to_commit() {
        let workspace = Workspace {
            cwd: std::env::temp_dir(),
            additional_dirs: Vec::new(),
        };
        let prompt = system_prompt(&workspace);
        assert!(!prompt.contains("ask_user"));
        assert!(prompt.contains("git commit"));
        assert!(crate::agent::system_prompt(&workspace, false).contains("ask_user"));
    }
}
