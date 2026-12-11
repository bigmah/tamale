//! The sessions on this machine, for the desktop app: tamale's own background sessions,
//! which it reaches by running `tamale` (`ls --json` lists them, `web <id>` asks one to
//! serve the web UI's socket, `web new` starts one, `web factory [<id>]` the factory (as
//! session `<id>` would, on its backend), `kill <id>` ends one). They aren't the app's: closing the window leaves them running, and
//! `tamale attach` picks them up in a terminal. (Those on other machines come through a
//! hub: `hub.rs`.)

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use super::{Place, Session};

/// The `tamale` to run: `TAMALE_BIN`, else the one beside the app (`macos/package.sh` puts
/// it in the bundle), else the first on the search path or in the usual places to install
/// it (an app opened from the Finder gets a short search path).
fn tamale_bin() -> Option<PathBuf> {
    if let Some(bin) = std::env::var_os("TAMALE_BIN") {
        return Some(bin.into());
    }
    let beside = std::env::current_exe()
        .ok()
        .and_then(|me| me.parent().map(|dir| dir.join("tamale")))
        .filter(|bin| bin.is_file());
    if beside.is_some() {
        return beside;
    }
    let home = home_dir();
    let path = shell_env()
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    std::env::split_paths(&path)
        .chain(
            home.iter()
                .flat_map(|h| [h.join(".cargo/bin"), h.join(".local/bin")]),
        )
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .map(|dir| dir.join("tamale"))
        .find(|bin| bin.is_file())
}

/// The environment of the user's login shell. An app opened from the Finder doesn't get it,
/// and the sessions it starts need it: the search path that finds `claude` and the like, and
/// keys in the environment. Empty when started from a terminal, which already has it.
fn shell_env() -> &'static [(String, String)] {
    static ENV: OnceLock<Vec<(String, String)>> = OnceLock::new();
    ENV.get_or_init(|| {
        if std::env::var_os("TERM").is_some() {
            return Vec::new();
        }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        const MARK: &str = "__TAMALE_ENV__";
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let out = Command::new(shell)
                .args(["-l", "-i", "-c", &format!("printf {MARK}; env -0")])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output();
            let _ = tx.send(out);
        });
        let Ok(Ok(out)) = rx.recv_timeout(std::time::Duration::from_secs(10)) else {
            return Vec::new();
        };
        let out = String::from_utf8_lossy(&out.stdout);
        let Some((_, vars)) = out.split_once(MARK) else {
            return Vec::new();
        };
        vars.split('\0')
            .filter_map(|pair| pair.split_once('='))
            .filter(|(k, _)| !k.is_empty() && !matches!(*k, "_" | "SHLVL" | "PWD" | "OLDPWD"))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    })
}

/// A variable of your environment, as tamale would find it set: this process's, or else
/// the login shell's. Like the shell's, it can take a moment the first time.
pub(super) fn env_var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .or_else(|| {
            shell_env()
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        })
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Runs `tamale args…` (in `dir`) for what it prints, or what went wrong. tamale can take a
/// moment to answer, so this is run away from the window's thread (see [`tamale`]).
fn tamale_blocking(args: &[String], dir: Option<&Path>) -> Result<String, String> {
    let bin = tamale_bin().ok_or(
        "Couldn't find tamale. Install it (cargo install --path . in its repository), or \
         set TAMALE_BIN to where it is.",
    )?;
    let mut command = Command::new(&bin);
    command
        .args(args)
        .envs(shell_env().iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null());
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let out = command
        .output()
        .map_err(|e| format!("Couldn't run {}: {e}", bin.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        Err(err.strip_prefix("Error: ").unwrap_or(err).to_string())
    }
}

async fn tamale(args: &[&str], dir: Option<PathBuf>) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    tokio::task::spawn_blocking(move || tamale_blocking(&args, dir.as_deref()))
        .await
        .unwrap_or_else(|e| Err(format!("Couldn't run tamale: {e}")))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `path` with `~` for the home directory, as it's shown.
pub fn tilde(path: &Path) -> String {
    match home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The folder a person typed, with `~` for their home.
fn folder(typed: &str) -> Result<PathBuf, String> {
    let path = match (typed.strip_prefix('~'), home_dir()) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(typed),
    };
    if path.is_dir() {
        Ok(path)
    } else {
        Err(format!("There's no folder {typed}."))
    }
}

/// Where the session whose page is at `url` (`http://127.0.0.1:53124/?t=…`, as
/// `tamale web` and `/web` print it) is, for the app to talk to it itself. `None` if it
/// isn't such an address: a hub's, say, whose sessions are reached through its own page.
pub fn place_at(url: &str, project: &Path) -> Option<Place> {
    let (scheme, rest) = url.split_once("://")?;
    let socket = match scheme {
        "http" => "ws",
        "https" => "wss",
        _ => return None,
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let query = path.split_once('?').map_or("", |(_, q)| q);
    let token = query
        .split('#')
        .next()
        .unwrap_or_default()
        .split('&')
        .find_map(|pair| pair.strip_prefix("t="))?;
    if host.is_empty() || token.is_empty() {
        return None;
    }
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    Some(Place {
        base: format!("{scheme}://{host}"),
        ws_url: format!("{socket}://{host}/ws?t={token}"),
        sid: name.split('.').next().unwrap_or_default().to_string(),
        hub: None,
        e2e: None,
        project: project.display().to_string(),
        session: None,
    })
}

/// What tamale printed where an address was due.
fn unread(url: &str) -> String {
    format!("tamale answered with an address this app doesn't read: {url}")
}

/// The sessions running on this machine, the one that did something last first.
pub async fn sessions() -> Result<Vec<Session>, String> {
    let listed = tamale(&["ls", "--json"], None).await?;
    serde_json::from_str(&listed).map_err(|_| {
        "This tamale lists its sessions in a way this app doesn't read. Update one of them."
            .to_string()
    })
}

/// Where `session` is, once it serves the web UI's socket.
async fn place_of(session: &Session) -> Result<Place, String> {
    let url = tamale(&["web", &session.id.to_string()], None).await?;
    let mut place = place_at(&url, &session.cwd).ok_or_else(|| unread(&url))?;
    place.session = Some(session.id);
    Ok(place)
}

/// Puts `session` on screen.
pub async fn open_session(session: &Session) -> Result<(), String> {
    super::show(place_of(session).await?);
    Ok(())
}

/// Puts session `id` of this machine's on screen: one the session that was there started
/// or went to.
pub async fn go_to(id: u32) -> Result<(), String> {
    let listed = sessions().await?;
    let session = listed
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("Session {id} isn't running any more."))?;
    open_session(session).await
}

/// Starts a session in the folder typed and puts it on screen. A `remote` one is on your
/// hub from the start, for your other machines to open (`tamale web new --remote`).
pub async fn start_session(typed: &str, remote: bool) -> Result<(), String> {
    let dir = folder(typed.trim())?;
    let ids = |listed: Result<Vec<Session>, String>| -> Vec<u32> {
        listed.unwrap_or_default().iter().map(|s| s.id).collect()
    };
    let before = ids(sessions().await);
    let args: &[&str] = if remote {
        &["web", "new", "--remote"]
    } else {
        &["web", "new"]
    };
    let url = tamale(args, Some(dir.clone())).await?;
    let mut place = place_at(&url, &dir).ok_or_else(|| unread(&url))?;
    // Which of them it is: the one that wasn't there before.
    place.session = ids(sessions().await)
        .into_iter()
        .find(|id| !before.contains(id));
    super::show(place);
    Ok(())
}

/// Puts this machine's factory on screen, starting it first if it isn't running: a
/// machine has one, and `tamale web factory` finds it or starts it. Started with a session
/// of this machine's on screen (`from`), it's that session that starts it, so the factory
/// runs on the backend that session has.
pub async fn start_factory(from: Option<u32>) -> Result<(), String> {
    let home = home_dir().filter(|home| home.is_dir());
    let from = from.map(|id| id.to_string());
    let mut args = vec!["web", "factory"];
    args.extend(from.as_deref());
    let url = tamale(&args, home.clone()).await?;
    let factory = sessions()
        .await
        .ok()
        .and_then(|listed| listed.into_iter().find(|s| s.factory));
    let cwd = factory
        .as_ref()
        .map(|s| s.cwd.clone())
        .or(home)
        .unwrap_or_default();
    let mut place = place_at(&url, &cwd).ok_or_else(|| unread(&url))?;
    place.session = factory.map(|s| s.id);
    super::show(place);
    Ok(())
}

/// Ends a session; it stays saved, for `tamale --continue`.
pub async fn end_session(id: u32) -> Result<(), String> {
    tamale(&["kill", &id.to_string()], None).await.map(drop)
}

/// Asks for a folder with the system's dialog: the one picked, as it's shown.
pub async fn choose_folder() -> Option<String> {
    tokio::task::spawn_blocking(|| {
        let out = if cfg!(target_os = "macos") {
            Command::new("osascript")
                .args([
                    "-e",
                    "POSIX path of (choose folder with prompt \"Folder for the new session\")",
                ])
                .output()
        } else {
            Command::new("zenity")
                .args(["--file-selection", "--directory"])
                .output()
        }
        .ok()?;
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let path = path.trim_end_matches('/');
        (out.status.success() && !path.is_empty()).then(|| tilde(Path::new(path)))
    })
    .await
    .ok()
    .flatten()
}

/// Goes to the address typed. One `/web` printed is a session, which goes on screen
/// (`true`); anything else is taken for a hub's, which lists its sessions in a page of its
/// own, with the key that page holds, so it opens in the browser.
pub fn open_address(url: &str) -> Result<bool, String> {
    match place_at(url, Path::new("")) {
        Some(place) => {
            super::show(place);
            Ok(true)
        }
        None if super::open_outside(url) => Ok(false),
        None => Err(format!("Couldn't open {url} in your browser.")),
    }
}

/// The session the window starts on: the one it showed last if that's still running, here
/// or on another machine, else the one here that did something last. `None` if none is
/// running, or it can't be reached.
pub async fn latest() -> Option<Place> {
    let last = super::store_get(LAST);
    // One on another machine is shown through the hub again, if it's still up there. A hub
    // that's slow to say so doesn't hold the window up: this machine's are here already.
    if let Some(sid) = last.as_ref().and_then(|v| v.as_str())
        && let Ok(Ok(Some(listed))) =
            tokio::time::timeout(HUB_WAIT, super::hub::hub_sessions()).await
        && let Some(session) = listed.iter().find(|s| s.sid == sid && s.online && s.e2e)
    {
        return super::hub::hub_place(session);
    }
    let running = sessions().await.ok()?;
    let last = last.and_then(|v| v.as_u64());
    let session = running
        .iter()
        .find(|s| Some(u64::from(s.id)) == last)
        .or_else(|| running.first())?;
    place_of(session).await.ok()
}

/// How long the window waits for a hub before it starts on one of this machine's sessions.
const HUB_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Where the app keeps which session it showed last: its number, for one of this
/// machine's, or its id on the hub, for one on another.
pub(super) const LAST: &str = "session";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_found_at_the_address_tamale_prints() {
        let place = place_at("http://127.0.0.1:53124/?t=abc123", Path::new("/Users/me/x")).unwrap();
        assert_eq!(place.base, "http://127.0.0.1:53124");
        assert_eq!(place.ws_url, "ws://127.0.0.1:53124/ws?t=abc123");
        assert_eq!(place.project, "/Users/me/x");
        assert!(place.hub.is_none() && place.e2e.is_none() && place.session.is_none());
        let lan = place_at("https://laptop.local:8443/?x=1&t=tok#frag", Path::new("")).unwrap();
        assert_eq!(lan.ws_url, "wss://laptop.local:8443/ws?t=tok");
        assert_eq!(lan.sid, "laptop");
        // A hub's own address has no session's token in it.
        assert_eq!(
            place_at("https://tamale-hub.com", Path::new("")).map(|p| p.base),
            None
        );
        assert_eq!(
            place_at("https://tamale-hub.com/?t=", Path::new("")).map(|p| p.base),
            None
        );
        assert_eq!(
            place_at("file:///etc/passwd?t=x", Path::new("")).map(|p| p.base),
            None
        );
    }

    #[test]
    fn folders_are_shown_and_read_with_a_tilde() {
        let Some(home) = home_dir() else { return };
        assert_eq!(tilde(&home), "~");
        assert_eq!(tilde(&home.join("dev/tamale")), "~/dev/tamale");
        assert_eq!(tilde(Path::new("/opt/x")), "/opt/x");
        assert_eq!(folder("~").unwrap(), home);
        assert!(folder("~/no/such/folder/here").is_err());
    }
}
