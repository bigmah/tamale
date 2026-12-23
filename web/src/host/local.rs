//! The sessions on this machine, for the desktop app: tamale's own background sessions,
//! which it reaches by running `tamale` (`ls --json` lists them, `web <id>` asks one to
//! serve the web UI's socket, `web new` starts one, `web factory [<id>]` the factory (as
//! session `<id>` would, on its backend), `kill <id>` ends one). They aren't the app's: closing the window leaves them running, and
//! `tamale attach` picks them up in a terminal. (Those on other machines come through a
//! hub: `hub.rs`.)
//!
//! With a hub key the app also keeps this machine's *standby* running (`web standby`,
//! [`keep_standby`]): what your other machines ask for a session here when nothing else of
//! this machine's is on the hub. It isn't a session, and isn't listed as one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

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

/// The sessions running on this machine, the one that did something last first. The
/// machine's standby is in what tamale lists, marked, and isn't one of them: whether it
/// was there is kept for [`keep_standby`].
pub async fn sessions() -> Result<Vec<Session>, String> {
    let listed = tamale(&["ls", "--json"], None).await?;
    let listed: Vec<Session> = serde_json::from_str(&listed).map_err(|_| {
        "This tamale lists its sessions in a way this app doesn't read. Update one of them."
            .to_string()
    })?;
    let (sessions, standby) = without_standby(listed);
    standing_by().lock().unwrap().seen(standby, Instant::now());
    Ok(sessions)
}

/// What tamale listed, as the sessions there are to show, and whether the machine's standby
/// was among it.
fn without_standby(listed: Vec<Session>) -> (Vec<Session>, bool) {
    let standby = listed.iter().any(|session| session.standby);
    let sessions = listed
        .into_iter()
        .filter(|session| !session.standby)
        .collect();
    (sessions, standby)
}

/// What the app knows of this machine's standby, and of its own tries at starting it.
#[derive(Default)]
struct StandingBy {
    /// Whether tamale's last list had it, and since when it has without a break. `None`
    /// until tamale has listed once.
    up: Option<bool>,
    up_since: Option<Instant>,
    /// The tries at starting it that haven't been followed by its staying up, and when the
    /// last was.
    tries: u32,
    tried: Option<Instant>,
    /// Whether a try is under way.
    starting: bool,
    /// Whether tamale has been asked for the standby since the app opened. It's asked once
    /// even with one running, which may be from before an update: tamale then puts one of
    /// its own in that one's place.
    asked: bool,
    /// Whether why it wouldn't start has been said (once is enough).
    said: bool,
}

/// How long the standby has to stay up for the tries before it to be forgotten.
const STANDBY_SETTLED: Duration = Duration::from_secs(60);

/// How long to leave it after so many tries in a row: a start that fails (a tamale too old
/// to know of standbys, a key the hub has dropped) isn't tried again with every list.
fn standby_wait(tries: u32) -> Duration {
    Duration::from_secs(match tries {
        0 => 0,
        1 => 10,
        2 => 30,
        3 => 120,
        _ => 600,
    })
}

impl StandingBy {
    /// tamale listed: the standby was there, or wasn't.
    fn seen(&mut self, up: bool, now: Instant) {
        self.up = Some(up);
        if !up {
            self.up_since = None;
            return;
        }
        let since = *self.up_since.get_or_insert(now);
        if now.duration_since(since) >= STANDBY_SETTLED {
            self.tries = 0;
        }
    }

    /// Whether to ask tamale for it now: tamale has listed, it wasn't there or hasn't been
    /// asked for yet, no try is under way and the last one was long enough ago.
    fn due(&self, now: Instant) -> bool {
        (self.up == Some(false) || self.up.is_some() && !self.asked)
            && !self.starting
            && self
                .tried
                .is_none_or(|tried| now.duration_since(tried) >= standby_wait(self.tries))
    }
}

fn standing_by() -> &'static Mutex<StandingBy> {
    static STANDING_BY: OnceLock<Mutex<StandingBy>> = OnceLock::new();
    STANDING_BY.get_or_init(Default::default)
}

/// Whether the app keeps this machine's standby running: it does, unless `TAMALE_STANDBY`
/// says `off` (or `0`, `false`, `no`). A window opened only to be checked (`--check…`)
/// leaves the machine as it found it, unless `TAMALE_STANDBY=on` asks it to.
fn standby_wanted(said: Option<&str>, checking: bool) -> bool {
    match said.map(str::trim).unwrap_or_default() {
        "off" | "0" | "false" | "no" => false,
        "on" | "1" | "true" | "yes" => true,
        _ => !checking,
    }
}

/// Makes sure this machine's standby is running, while there's a hub key for it to be
/// reached with: called along with each look at this machine's sessions, whose list says
/// whether it's there. It's started with `tamale web standby`, which finds one that's
/// running already (or replaces it, if an older tamale started it, which is why it's run
/// once whatever the list says), and comes up behind the window, with nothing on screen. An isolated
/// machine keeps its standby too: it leaves the others alone, and they still reach it.
pub async fn keep_standby() {
    if !standing_by().lock().unwrap().due(Instant::now()) {
        return;
    }
    if !super::hub::has_key().await {
        return;
    }
    let checking = std::env::args().any(|arg| arg.starts_with("--check"));
    if !standby_wanted(env_var("TAMALE_STANDBY").as_deref(), checking) {
        return;
    }
    {
        let mut standby = standing_by().lock().unwrap();
        if !standby.due(Instant::now()) {
            return;
        }
        standby.starting = true;
        standby.tries += 1;
        standby.tried = Some(Instant::now());
    }
    let home = home_dir().filter(|home| home.is_dir());
    let started = tamale(&["web", "standby"], home).await;
    let mut standby = standing_by().lock().unwrap();
    standby.starting = false;
    match started {
        // The next list says it's there.
        Ok(_) => {
            standby.said = false;
            standby.asked = true;
        }
        Err(why) if !standby.said => {
            standby.said = true;
            eprintln!("tamale: couldn't start this machine's standby: {why}");
        }
        Err(_) => {}
    }
}

/// Where `session` is, once it serves the web UI's socket.
pub async fn place_of(session: &Session) -> Result<Place, String> {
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

/// Puts this machine's factory (`what` is `factory`) or its pull requests (`prs`) on
/// screen, starting the session first if it isn't running: a machine has one of each, and
/// `tamale web factory` or `tamale web prs` finds it or starts it. Started with a session
/// of this machine's on screen (`from`), it's that session that starts it, so it runs on
/// the backend that session has.
pub async fn start_only(what: &str, from: Option<u32>) -> Result<(), String> {
    let home = home_dir().filter(|home| home.is_dir());
    let from = from.map(|id| id.to_string());
    let mut args = vec!["web", what];
    args.extend(from.as_deref());
    let url = tamale(&args, home.clone()).await?;
    let started = sessions().await.ok().and_then(|listed| {
        listed
            .into_iter()
            .find(|s| if what == "prs" { s.prs } else { s.factory })
    });
    let cwd = started
        .as_ref()
        .map(|s| s.cwd.clone())
        .or(home)
        .unwrap_or_default();
    let mut place = place_at(&url, &cwd).ok_or_else(|| unread(&url))?;
    place.session = started.map(|s| s.id);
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

/// The session the window showed last, if that was on another machine: to open at once,
/// while [`latest`] asks the hub whether it's still there. The two take about as long as
/// each other, and nearly always it is.
pub async fn last_there() -> Option<Place> {
    last_there_in(super::store_get).await
}

/// The same, of what `stored` remembers.
pub(super) async fn last_there_in(
    stored: impl Fn(&str) -> Option<serde_json::Value>,
) -> Option<Place> {
    let (last, project) = (stored(LAST)?, stored(LAST_PROJECT)?);
    super::hub::place_unasked(last.as_str()?, project.as_str()?).await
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
        && let Some(session) = listed
            .iter()
            .find(|s| s.sid == sid && s.online && s.e2e && !s.standby)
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
/// And, for one on another machine, what it was working on: `host:folder`.
pub(super) const LAST_PROJECT: &str = "sessionProject";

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
    fn the_standby_is_in_what_tamale_lists_and_isnt_a_session() {
        let listed: Vec<Session> = serde_json::from_str(
            r#"[
              {"id":7,"cwd":"/Users/me/dev/api","session_id":"a","title":"fix it","state":"Idle","attached":false,"since":5},
              {"id":9,"cwd":"/Users/me","session_id":"b","title":"","state":"Idle","attached":false,"since":9,"standby":true}
            ]"#,
        )
        .unwrap();
        let (sessions, standby) = without_standby(listed.clone());
        assert!(standby);
        assert_eq!(
            sessions.iter().map(|s| s.id).collect::<Vec<_>>(),
            [7],
            "the standby is never a row, the latest session, or one to go to"
        );
        // A tamale with no standby running, or one from before them.
        let (sessions, standby) = without_standby(listed[..1].to_vec());
        assert!(!standby && sessions.len() == 1);
    }

    #[test]
    fn a_standby_that_isnt_running_is_started_and_not_with_every_list() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut standby = StandingBy::default();
        // Until tamale has listed, there's nothing to go by.
        assert!(!standby.due(at(0)));
        // One that's running is asked for once all the same: it may be from before an update.
        standby.seen(true, at(0));
        assert!(standby.due(at(0)));
        standby.asked = true;
        standby.seen(true, at(0));
        assert!(!standby.due(at(1)));
        // Missing: started at once, the first time.
        standby.seen(false, at(2));
        assert!(standby.due(at(2)));
        let mut tried = |standby: &mut StandingBy, secs: u64| {
            standby.tries += 1;
            standby.tried = Some(at(secs));
        };
        standby.starting = true;
        assert!(!standby.due(at(2)), "one try at a time");
        standby.starting = false;
        tried(&mut standby, 2);
        // Still missing at the next list, two seconds on: left a while, longer each time.
        standby.seen(false, at(4));
        assert!(!standby.due(at(4)));
        assert!(standby.due(at(12)));
        tried(&mut standby, 12);
        assert!(!standby.due(at(30)) && standby.due(at(42)));
        tried(&mut standby, 42);
        tried(&mut standby, 162);
        tried(&mut standby, 762);
        assert!(!standby.due(at(1300)) && standby.due(at(1362)));
        assert_eq!(standby_wait(40), Duration::from_secs(600));
        // Up, and staying up: the tries before it are forgotten, so the day it's gone
        // again it's started at once.
        standby.seen(true, at(1400));
        assert!(!standby.due(at(1400)) && standby.tries > 0);
        standby.seen(true, at(1461));
        assert_eq!(standby.tries, 0);
        standby.seen(false, at(1500));
        assert!(standby.due(at(1500)));
        // One that comes up and goes straight down again (the hub refused it) hasn't
        // settled, and its tries still count.
        tried(&mut standby, 1500);
        standby.seen(true, at(1502));
        standby.seen(false, at(1504));
        assert!(standby.tries == 1 && !standby.due(at(1505)));
    }

    #[test]
    fn the_standby_is_kept_unless_its_turned_off_and_a_check_leaves_it_alone() {
        assert!(standby_wanted(None, false));
        assert!(standby_wanted(Some(""), false));
        for off in ["off", "0", "false", " no "] {
            assert!(!standby_wanted(Some(off), false), "{off}");
        }
        // A window that's only being checked starts nothing of its own accord.
        assert!(!standby_wanted(None, true));
        assert!(standby_wanted(Some("on"), true));
        assert!(!standby_wanted(Some("off"), true));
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
