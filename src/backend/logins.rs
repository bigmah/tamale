//! The CLI logins tamale can switch between. Claude Code keeps each login in its own
//! config directory (`CLAUDE_CONFIG_DIR`) and Codex in its own home (`CODEX_HOME`), so a
//! login is a CLI plus a directory (Antigravity has just the one login, in the system
//! keychain):
//!
//! - the default one (the CLI's own default, or the variable from tamale's environment),
//! - `~/.claude` or `~/.codex`, when that isn't the default and is signed in,
//! - directories listed in `backend.claude_config_dirs` and `backend.codex_homes`,
//! - accounts added from the `/backend` picker, kept under
//!   `$XDG_DATA_HOME/tamale/<claude-code|codex>/<id>`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::{Antigravity, Backend, BackendSettings, ClaudeCode, Codex, Kind};

/// Where accounts of `kind` added from the picker are kept.
pub fn added_dir(kind: Kind) -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".local/share")))?;
    Some(data.join("tamale").join(kind.as_str()))
}

/// Whether `login` is an account added from the picker (and can be removed there).
pub fn is_added(login: &Backend) -> bool {
    match (login.login_dir(), added_dir(login.kind())) {
        (Some(dir), Some(root)) => dir.parent() == Some(root.as_path()),
        _ => false,
    }
}

/// A new, signed-out login of `kind` in an empty directory, about to be signed in.
pub fn new_login(kind: Kind, settings: &BackendSettings) -> Result<Backend> {
    let root = added_dir(kind).context("HOME is not set")?;
    let dir = root.join(crate::session::new_id());
    crate::secure::private_dir(&root).with_context(|| format!("creating {}", root.display()))?;
    crate::secure::private_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(match kind {
        Kind::ClaudeCode => Backend::ClaudeCode(
            ClaudeCode::signed_out(settings.claude_path.clone(), Some(dir))
                .with_mcp(&settings.mcp.claude),
        ),
        Kind::Codex => Backend::Codex(Codex::signed_out(settings.codex_path.clone(), Some(dir))),
        Kind::Antigravity => {
            bail!("Antigravity has one login; /login with it selected switches its account")
        }
        Kind::Api | Kind::Compat => bail!("API backends have no logins"),
    })
}

/// Signs out an added account and deletes its directory.
pub async fn remove(login: &Backend) -> Result<()> {
    let dir = login
        .login_dir()
        .filter(|_| is_added(login))
        .map(Path::to_path_buf)
        .context("only accounts added in tamale can be removed here")?;
    if login.signed_in() {
        match login {
            Backend::ClaudeCode(cc) => cc.logout().await?,
            Backend::Codex(codex) => codex.logout().await?,
            Backend::Api(_) | Backend::Compat(_) | Backend::Antigravity(_) | Backend::Unset => {}
        }
    }
    std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
    Ok(())
}

/// The CLIs the picker can update to their latest release.
pub const UPDATABLE: [Kind; 2] = [Kind::ClaudeCode, Kind::Codex];

/// Updates `kind`'s CLI to its latest release with its own `update` command, which goes
/// through the package manager it was installed with (npm, Homebrew, its own installer).
/// A CLI service offers only the models the installed release knows, so an old one hides
/// the new models. Returns its version before and after.
pub async fn update(kind: Kind, settings: &BackendSettings) -> Result<(String, String)> {
    let program = match kind {
        Kind::ClaudeCode => &settings.claude_path,
        Kind::Codex => &settings.codex_path,
        _ => bail!("{} can't be updated from tamale", kind.cli_name()),
    };
    let before = version(program).await?;
    let mut command = tokio::process::Command::new(program);
    command
        .arg("update")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::secure::withhold_secrets(&mut command);
    let output = tokio::time::timeout(std::time::Duration::from_secs(600), command.output())
        .await
        .with_context(|| format!("`{} update` took over ten minutes", program.display()))?
        .with_context(|| format!("couldn't run `{} update`", program.display()))?;
    if !output.status.success() {
        // What it says last is why it failed.
        let said = [&output.stderr[..], &output.stdout[..]]
            .map(|out| String::from_utf8_lossy(out).trim().to_string());
        let said = said
            .iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default();
        let tail: Vec<&str> = said.lines().rev().take(3).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        bail!(
            "`{} update` {}: {}",
            program.display(),
            output.status,
            tail.join(" ")
        );
    }
    let after = version(program).await?;
    Ok((before, after))
}

/// A CLI's version, from `--version` ("codex-cli 0.180.0", "2.1.358 (Claude Code)").
async fn version(program: &Path) -> Result<String> {
    let mut command = tokio::process::Command::new(program);
    command
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::secure::withhold_secrets(&mut command);
    let output = command
        .output()
        .await
        .with_context(|| format!("couldn't run `{} --version`", program.display()))?;
    Ok(version_of(&String::from_utf8_lossy(&output.stdout)))
}

/// The version number in what a CLI's `--version` says, or all of it if there's none.
pub(crate) fn version_of(said: &str) -> String {
    said.split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .unwrap_or(said.trim())
        .to_string()
}

/// The CLIs whose logins [`list`] looks for, in its order.
pub const LISTED: [Kind; 3] = [Kind::ClaudeCode, Kind::Codex, Kind::Antigravity];

/// Every known login of the CLIs with its sign-in state, each CLI's default first.
/// Other logins are listed only when signed in, except added ones (so they can be signed
/// in again or removed). A CLI that isn't installed is left out; other failures to run
/// one are returned alongside the logins that were found.
pub async fn list(settings: &BackendSettings) -> (Vec<Backend>, Vec<String>) {
    let mut found = futures::future::join_all(LISTED.map(|kind| list_of(kind, settings)))
        .await
        .into_iter();
    let (mut logins, mut errors) = (Vec::new(), Vec::new());
    for (of_kind, error) in &mut found {
        logins.extend(of_kind);
        errors.extend(error);
    }
    (logins, errors)
}

/// The logins of one CLI, as [`list`] has them, and why it couldn't be asked if it couldn't.
/// They take very different times to say: Claude Code and Codex a tenth of a second,
/// Antigravity a few seconds.
pub async fn list_of(kind: Kind, settings: &BackendSettings) -> (Vec<Backend>, Option<String>) {
    let result = match kind {
        Kind::ClaudeCode => list_claude_code(settings).await,
        Kind::Codex => list_codex(settings).await,
        Kind::Antigravity => list_antigravity(settings).await,
        Kind::Api | Kind::Compat => Ok(Vec::new()),
    };
    match result {
        Ok(found) => (found, None),
        Err(e) if not_installed(&e) && settings.kind != kind => (Vec::new(), None),
        Err(e) => (Vec::new(), Some(format!("{}: {e:#}", kind.cli_name()))),
    }
}

fn not_installed(error: &anyhow::Error) -> bool {
    error
        .chain()
        .filter_map(|e| e.downcast_ref::<std::io::Error>())
        .any(|e| e.kind() == std::io::ErrorKind::NotFound)
}

async fn list_claude_code(settings: &BackendSettings) -> Result<Vec<Backend>> {
    let program = &settings.claude_path;
    let servers = &settings.mcp.claude;
    let default = ClaudeCode::connect(program.clone(), None)
        .await?
        .with_mcp(servers);
    let default_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".claude")));
    let dirs = candidates(
        Kind::ClaudeCode,
        default_dir,
        home().map(|h| h.join(".claude")),
        &settings.claude_config_dirs,
    );
    let checks = dirs
        .into_iter()
        .map(|dir| ClaudeCode::connect(program.clone(), Some(dir)));
    let others = futures::future::join_all(checks).await;
    Ok(collect(
        Backend::ClaudeCode(default),
        others
            .into_iter()
            .flatten()
            .map(|cc| Backend::ClaudeCode(cc.with_mcp(servers))),
    ))
}

async fn list_codex(settings: &BackendSettings) -> Result<Vec<Backend>> {
    let program = &settings.codex_path;
    let default = Codex::connect(program.clone(), None).await?;
    let default_dir = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".codex")));
    let dirs = candidates(
        Kind::Codex,
        default_dir,
        home().map(|h| h.join(".codex")),
        &settings.codex_homes,
    );
    let checks = dirs
        .into_iter()
        .map(|dir| Codex::connect(program.clone(), Some(dir)));
    let others = futures::future::join_all(checks).await;
    Ok(collect(
        Backend::Codex(default),
        others.into_iter().flatten().map(Backend::Codex),
    ))
}

async fn list_antigravity(settings: &BackendSettings) -> Result<Vec<Backend>> {
    let login = Antigravity::check(settings.antigravity_path.clone()).await?;
    Ok(vec![Backend::Antigravity(login)])
}

/// Directories that may hold other logins of `kind`, besides the default one.
fn candidates(
    kind: Kind,
    default_dir: Option<PathBuf>,
    usual: Option<PathBuf>,
    configured: &[PathBuf],
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    dirs.extend(usual);
    dirs.extend(configured.iter().map(|d| expand(d)));
    let added = added_dir(kind)
        .and_then(|root| std::fs::read_dir(root).ok())
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_dir());
    let mut added: Vec<PathBuf> = added.collect();
    added.sort();
    dirs.extend(added);

    // The same directory can be reached several ways (symlinks, `~`, the default).
    let mut seen: Vec<PathBuf> = default_dir.iter().map(|d| canonical(d)).collect();
    dirs.retain(|dir| {
        let key = canonical(dir);
        let new = dir.is_dir() && !seen.contains(&key);
        seen.push(key);
        new
    });
    dirs
}

/// The default login, then the others worth listing, each account once.
fn collect(default: Backend, others: impl Iterator<Item = Backend>) -> Vec<Backend> {
    let mut logins = vec![default];
    for login in others {
        let keep = login.signed_in() || is_added(&login);
        if keep && !logins.iter().any(|known| known.same_account(&login)) {
            logins.push(login);
        }
    }
    logins
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn expand(path: &Path) -> PathBuf {
    match (path.strip_prefix("~"), home()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
