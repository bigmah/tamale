//! The desktop app: a window onto your tamale sessions, and the web UI in it. It's the same
//! app the browser runs (`ui::Root` and everything under it), built for this machine rather
//! than for WebAssembly, so it runs here and draws in the system's webview (see
//! `host/native.rs` for what that changes).
//!
//! It opens on a list of the sessions running in the background on this machine
//! (`tamale ls`), starts new ones in a folder you pick, and opens one by asking it to serve
//! the web UI's socket (`tamale web <id>`). The sessions are tamale's own: closing the
//! window leaves them running, and `tamale attach` picks them up in a terminal.
//!
//! An address one `/web` printed opens that session instead:
//!
//! ```text
//! tamale-web 'http://127.0.0.1:53124/?t=…'
//! ```

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::OnceLock;

use dioxus::desktop::muda::accelerator::Accelerator;
use dioxus::desktop::muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use dioxus::desktop::{
    Config, LogicalSize, WindowBuilder, use_asset_handler, use_muda_event_handler,
};
use dioxus::prelude::*;
use serde_json::Value;
use tamale_core::local::{State, Status};

use crate::host::{self, Place};

/// The web UI's rules, then those of the components artifacts are drawn with, as tamale's
/// server serves them to the page: kept out of pullspace's box, which has its own.
const STYLE: &str = concat!(
    include_str!("../../src/web/app.css"),
    "\n",
    include_str!("../../openui/dioxus/openui.css")
);
const HOME_STYLE: &str = include_str!("desktop.css");

/// The document the app draws in: the page's, with its rules and the host's script in it
/// rather than fetched.
fn index() -> String {
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#1e2026">
<meta name="color-scheme" content="dark">
<title>tamale</title>
<style>{}</style>
<style>{HOME_STYLE}</style>
<script>{}</script>
</head>
<body>
<div id="main"></div>
</body>
</html>
"##,
        pullspace_embed::css::outside(STYLE),
        host::BRIDGE,
    )
}

/// The menu item that goes back to the list of sessions.
const SESSIONS: &str = "sessions";

/// The app's menu: without an Edit menu, macOS gives a webview no copy and paste keys.
fn menu() -> Menu {
    let menu = Menu::new();
    let app = Submenu::with_items(
        "tamale",
        true,
        &[
            &PredefinedMenuItem::about(None, None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(None),
        ],
    );
    let file = Submenu::with_items(
        "File",
        true,
        &[&MenuItem::with_id(
            SESSIONS,
            "All Sessions",
            true,
            "CmdOrCtrl+O".parse::<Accelerator>().ok(),
        )],
    );
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    );
    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::fullscreen(None),
            &PredefinedMenuItem::close_window(None),
        ],
    );
    for sub in [app, file, edit, window].into_iter().flatten() {
        let _ = menu.append(&sub);
    }
    menu
}

/// Runs the app.
pub fn run() {
    // The sockets' TLS: said here, since more than one provider may be compiled in.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let window = WindowBuilder::new()
        .with_title("tamale")
        .with_inner_size(LogicalSize::new(1280.0, 860.0));
    let config = Config::new()
        .with_window(window)
        .with_menu(menu())
        .with_custom_index(index())
        .with_background_color((23, 24, 29, 255));
    dioxus::LaunchBuilder::desktop()
        .with_cfg(config)
        .launch(Shell);
}

// ---------------------------------------------------------------- tamale itself

/// The `tamale` to run: `TAMALE_BIN`, else the first on the search path or in the usual
/// places to install it (an app opened from the Finder gets a short search path).
fn tamale_bin() -> Option<PathBuf> {
    if let Some(bin) = std::env::var_os("TAMALE_BIN") {
        return Some(bin.into());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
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

/// The sessions running on this machine.
async fn sessions() -> Result<Vec<Status>, String> {
    let listed = tamale(&["ls", "--json"], None).await?;
    serde_json::from_str(&listed).map_err(|_| {
        "This tamale lists its sessions in a way this app doesn't read. Update one of them."
            .to_string()
    })
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `path` with `~` for the home directory, as it's shown.
fn tilde(path: &Path) -> String {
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

/// Asks for a folder with the system's dialog.
fn choose_folder() -> Option<PathBuf> {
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
    (out.status.success() && !path.is_empty()).then(|| PathBuf::from(path))
}

/// Where the session whose page is at `url` (`http://127.0.0.1:53124/?t=…`, as
/// `tamale web` and `/web` print it) is, for the app to talk to it itself. `None` if it
/// isn't such an address: a hub's, say, whose sessions are reached through its own page.
fn place_at(url: &str, project: &Path) -> Option<Place> {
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
    })
}

/// The address given when the app was started: its first argument, or `TAMALE_WEB_URL`.
fn address() -> Option<String> {
    std::env::args()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .or_else(|| std::env::var("TAMALE_WEB_URL").ok())
        .filter(|a| a.starts_with("http://") || a.starts_with("https://"))
}

// ---------------------------------------------------------------- the window

/// What the window shows: the list of sessions, or one of them. Each session opened gets a
/// number, so opening the same one again still draws it afresh.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Screen {
    Home,
    Session(u64),
}

/// Shows the session at `place`.
fn show(mut screen: Signal<Screen>, place: Place) {
    host::set_place(place);
    let next = match *screen.peek() {
        Screen::Session(n) => n + 1,
        Screen::Home => 1,
    };
    screen.set(Screen::Session(next));
}

#[component]
fn Shell() -> Element {
    let mut screen = use_signal(|| Screen::Home);
    // Everything the window tells the app, and the bytes it loads from it.
    use_asset_handler("tamale", host::serve);
    use_hook(|| {
        host::set_home(Rc::new(move || {
            let mut screen = screen;
            if *screen.peek() != Screen::Home {
                screen.set(Screen::Home);
            }
        }));
        if let Some(place) = address().and_then(|url| place_at(&url, Path::new(""))) {
            show(screen, place);
        }
    });
    use_muda_event_handler(move |event| {
        if event.id().0 == SESSIONS {
            host::desktop_home();
        }
    });
    use_effect(move || {
        if screen() == Screen::Home {
            host::set_title("tamale");
        }
    });
    use_hook(|| check(screen));
    match screen() {
        Screen::Home => rsx! { Home { screen } },
        Screen::Session(n) => rsx! { crate::ui::Root { key: "{n}" } },
    }
}

/// `--check` prints what the window shows as JSON after a while and quits: a way to see
/// from a script that the app works. With `--check-open=<id>` it opens that session from
/// the list first. On a session it reports, opens the code view and reports again, then
/// goes back to the list and reports that; `--check-again` then opens the address it was
/// started with once more. `--check-run=<file>` runs that script in the window instead
/// (the body of an async function) and prints what it returns.
fn check(screen: Signal<Screen>) {
    let flag = |name: &str| std::env::args().any(|a| a == name);
    let value = |name: &str| std::env::args().find_map(|a| a.strip_prefix(name).map(String::from));
    let open = value("--check-open=");
    let run = value("--check-run=");
    if !flag("--check") && open.is_none() && run.is_none() {
        return;
    }
    let report = || async {
        let seen = document::eval("return window.tamale.check();").await;
        println!("CHECK {}", seen.unwrap_or(Value::Null));
    };
    let click = |selector: String| {
        let _ = document::eval(&format!(
            "document.querySelector({})?.click();",
            serde_json::to_string(&selector).unwrap_or_default()
        ));
    };
    spawn(async move {
        host::sleep(4000).await;
        if let Some(id) = &open {
            click(format!(".h-row[data-id=\"{id}\"]"));
            host::sleep(6000).await;
        }
        let in_session = *screen.peek() != Screen::Home;
        // A script of the caller's, run in the window: what it returns is printed too.
        if let Some(script) = run
            .as_deref()
            .and_then(|path| std::fs::read_to_string(path).ok())
        {
            let returned = document::eval(&script).await;
            println!("RUN {}", returned.unwrap_or(Value::Null));
            std::process::exit(0);
        }
        if in_session {
            report().await;
            click("#view-split".into());
            host::sleep(8000).await;
        }
        report().await;
        if in_session {
            click("#to-sessions".into());
            host::sleep(3000).await;
            report().await;
        }
        // The same session again, from the list: what the first left behind mustn't matter.
        if flag("--check-again")
            && let Some(place) = address().and_then(|url| place_at(&url, Path::new("")))
        {
            show(screen, place);
            host::sleep(8000).await;
            report().await;
        }
        std::process::exit(0);
    });
}

/// What's known of the sessions on this machine.
#[derive(Clone, PartialEq, Default)]
struct Listing {
    /// `None` until tamale has answered once.
    sessions: Option<Vec<Status>>,
    /// Why there's no list, or why a new session didn't start.
    problem: Option<String>,
    /// Why a session didn't open or end, by its id.
    errors: HashMap<u32, String>,
    /// The sessions being opened or ended.
    busy: HashSet<u32>,
    starting: bool,
}

/// The app's first screen: the sessions running here, a way to start one, and a way to one
/// somewhere else.
#[component]
fn Home(screen: Signal<Screen>) -> Element {
    let mut listing = use_signal(Listing::default);
    let mut typed_folder = use_signal(String::new);
    let mut typed_address = use_signal(String::new);
    let mut address_note = use_signal(String::new);
    let refresh = move || async move {
        let listed = sessions().await;
        let mut listing = listing.write();
        match listed {
            Ok(sessions) => {
                listing.sessions = Some(sessions);
                if !listing.starting {
                    listing.problem = None;
                }
            }
            Err(why) => listing.problem = Some(why),
        }
    };
    // What the sessions are doing is kept current while the window can be seen.
    use_future(move || async move {
        loop {
            refresh().await;
            host::sleep(2000).await;
            while host::page_hidden() {
                host::sleep(500).await;
            }
        }
    });
    let open = move |session: Status| {
        spawn(async move {
            let id = session.id;
            {
                let mut listing = listing.write();
                listing.errors.remove(&id);
                listing.busy.insert(id);
            }
            let served = tamale(&["web", &id.to_string()], None).await;
            listing.write().busy.remove(&id);
            match served.map(|url| place_at(&url, &session.cwd).ok_or(url)) {
                Ok(Ok(place)) => show(screen, place),
                Ok(Err(url)) => {
                    let why =
                        format!("tamale answered with an address this app doesn't read: {url}");
                    listing.write().errors.insert(id, why);
                }
                Err(why) => {
                    listing.write().errors.insert(id, why);
                }
            }
        });
    };
    let end = move |id: u32| {
        spawn(async move {
            listing.write().busy.insert(id);
            let ended = tamale(&["kill", &id.to_string()], None).await;
            if let Err(why) = ended {
                listing.write().errors.insert(id, why);
            }
            refresh().await;
            listing.write().busy.remove(&id);
        });
    };
    let start = move || {
        let typed = typed_folder.peek().trim().to_string();
        if typed.is_empty() {
            return host::focus("folder");
        }
        spawn(async move {
            {
                let mut listing = listing.write();
                listing.starting = true;
                listing.problem = None;
            }
            let started = match folder(&typed) {
                Ok(dir) => tamale(&["web", "new"], Some(dir.clone()))
                    .await
                    .map(|url| (url, dir)),
                Err(why) => Err(why),
            };
            match started.map(|(url, dir)| place_at(&url, &dir).ok_or(url)) {
                Ok(Ok(place)) => show(screen, place),
                Ok(Err(url)) => {
                    let why =
                        format!("tamale answered with an address this app doesn't read: {url}");
                    listing.write().problem = Some(why);
                }
                Err(why) => listing.write().problem = Some(why),
            }
            listing.write().starting = false;
        });
    };
    let choose = move |_| {
        spawn(async move {
            let chosen = tokio::task::spawn_blocking(choose_folder).await;
            if let Ok(Some(path)) = chosen {
                typed_folder.set(tilde(&path));
            }
        });
    };
    let mut go = move || {
        let url = typed_address.peek().trim().to_string();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return address_note.set("An address starts with http:// or https://.".into());
        }
        match place_at(&url, Path::new("")) {
            Some(place) => show(screen, place),
            // A hub lists its sessions in a page of its own, with the key that page holds.
            None => {
                host::open_outside(&url);
                address_note
                    .set("Opened it in your browser: a hub shows its sessions there.".into());
            }
        }
    };

    let listing_now = listing.read().clone();
    let folders: Vec<String> = {
        let mut seen = Vec::new();
        for session in listing_now.sessions.iter().flatten() {
            let shown = tilde(&session.cwd);
            if !session.chef && !seen.contains(&shown) {
                seen.push(shown);
            }
        }
        seen
    };
    rsx! {
        div { class: "home",
            main {
                header {
                    span { class: "h-mark", "🫔" }
                    h1 { "tamale" }
                }
                if let Some(problem) = &listing_now.problem {
                    div { class: "h-problem", id: "home-problem", "{problem}" }
                }
                h2 { "Running sessions" }
                div { id: "sessions",
                    match &listing_now.sessions {
                        None if listing_now.problem.is_none() => rsx! { div { class: "h-empty", "Looking for sessions…" } },
                        None => rsx! {},
                        Some(sessions) if sessions.is_empty() => rsx! { div { class: "h-empty", "No sessions are running. Start one below." } },
                        Some(sessions) => rsx! {
                            for session in sessions.iter().cloned() {
                                Row {
                                    key: "{session.id}",
                                    busy: listing_now.busy.contains(&session.id),
                                    error: listing_now.errors.get(&session.id).cloned(),
                                    session: session.clone(),
                                    onopen: move |_| open(session.clone()),
                                    onend: end,
                                }
                            }
                        },
                    }
                }
                h2 { "New session" }
                form {
                    onsubmit: move |ev| {
                        ev.prevent_default();
                        start();
                    },
                    input {
                        id: "folder",
                        placeholder: "Folder to work in",
                        spellcheck: "false",
                        autocomplete: "off",
                        value: "{typed_folder}",
                        oninput: move |ev| typed_folder.set(ev.value()),
                    }
                    button { r#type: "button", class: "h-quiet", id: "choose", onclick: choose, "Choose…" }
                    button { class: "h-primary", id: "start", disabled: listing_now.starting,
                        if listing_now.starting { "Starting…" } else { "Start" }
                    }
                }
                div { class: "h-folders", id: "folders",
                    for shown in folders {
                        button {
                            key: "{shown}",
                            r#type: "button",
                            onclick: move |_| {
                                typed_folder.set(shown.clone());
                                host::focus("folder");
                            },
                            "{shown}"
                        }
                    }
                }
                h2 { "Somewhere else" }
                form {
                    onsubmit: move |ev| {
                        ev.prevent_default();
                        go();
                    },
                    input {
                        id: "address",
                        placeholder: "An address /web printed, or a hub's",
                        spellcheck: "false",
                        autocomplete: "off",
                        value: "{typed_address}",
                        oninput: move |ev| {
                            typed_address.set(ev.value());
                            address_note.set(String::new());
                        },
                    }
                    button { class: "h-quiet", "Open" }
                }
                if !address_note.read().is_empty() {
                    div { class: "h-note", "{address_note}" }
                }
                div { class: "h-note",
                    "Sessions keep running when you close this window; "
                    code { "tamale attach" }
                    " picks them up in a terminal."
                }
            }
        }
    }
}

/// One session in the list.
#[component]
fn Row(
    session: Status,
    busy: bool,
    error: Option<String>,
    onopen: EventHandler<()>,
    onend: EventHandler<u32>,
) -> Element {
    let name = if session.chef {
        "tamale chef".to_string()
    } else {
        session
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| session.cwd.display().to_string())
    };
    let (state, label) = match session.state {
        State::Running => ("h-state running", "working"),
        State::NeedsApproval => ("h-state needs", "needs you"),
        State::Idle => ("h-state", "idle"),
    };
    let id = session.id;
    rsx! {
        div {
            class: if busy { "h-row busy" } else { "h-row" },
            "data-id": "{id}",
            onclick: move |_| onopen.call(()),
            div { class: "h-what",
                div { class: "h-top",
                    span { class: "h-name", "{name}" }
                    span { class: "h-path", "{tilde(&session.cwd)}" }
                }
                if session.title.is_empty() {
                    div { class: "h-title new", "New session" }
                } else {
                    div { class: "h-title", "{session.title}" }
                }
                if let Some(error) = error {
                    div { class: "h-err", "{error}" }
                }
            }
            span {
                class: "{state}",
                title: if session.attached { "Also open in a terminal" },
                "{label}"
            }
            button {
                class: "h-end",
                title: "End this session (it stays saved)",
                onclick: move |ev| {
                    ev.stop_propagation();
                    onend.call(id);
                },
                "End"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_found_at_the_address_tamale_prints() {
        let place = place_at("http://127.0.0.1:53124/?t=abc123", Path::new("/Users/me/x")).unwrap();
        assert_eq!(place.base, "http://127.0.0.1:53124");
        assert_eq!(place.ws_url, "ws://127.0.0.1:53124/ws?t=abc123");
        assert_eq!(place.project, "/Users/me/x");
        assert!(place.hub.is_none() && place.e2e.is_none());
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
