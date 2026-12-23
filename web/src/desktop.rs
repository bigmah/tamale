//! The desktop app: the web UI in a window of its own. It's the same app the browser runs
//! (`ui::Root` and everything under it), built for this machine rather than for
//! WebAssembly, so it runs here and draws in the system's webview (see `host/native.rs` for
//! what that changes).
//!
//! Around the session is what a tamale-hub's page puts around one (`rail.rs`): the list of
//! sessions beside the one showing. They're this machine's, tamale's own, running in the
//! background (`host/local.rs`), and with `TAMALE_HUB_KEY` set those on your other
//! machines too, through the hub (`host/hub.rs`). The window starts on the one it showed
//! last if that's still running, else on the one here that did something last.
//!
//! An address one `/web` printed opens that session instead:
//!
//! ```text
//! tamale-web 'http://127.0.0.1:53124/?t=…'
//! ```

use std::path::Path;

use dioxus::desktop::muda::accelerator::Accelerator;
use dioxus::desktop::muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use dioxus::desktop::{
    Config, LogicalSize, WindowBuilder, use_asset_handler, use_muda_event_handler,
};
use dioxus::prelude::*;
use serde_json::Value;

use crate::host;
use crate::rail::{self, Rail};

/// The web UI's rules, then those of the components artifacts are drawn with, as tamale's
/// server serves them to the page: kept out of pullspace's box, which has its own.
const STYLE: &str = concat!(
    include_str!("../../src/web/app.css"),
    "\n",
    include_str!("../../openui/dioxus/openui.css")
);

/// The rules of what's around the session (`rail.rs`), and of the remote Macs shown in a
/// session's place (`macs.rs`).
const AROUND: &str = concat!(include_str!("rail.css"), "\n", include_str!("macs.css"));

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
<style>{}</style>
<script>{}</script>
</head>
<body>
<div id="main"></div>
</body>
</html>
"##,
        pullspace_embed::css::outside(STYLE),
        pullspace_embed::css::outside(AROUND),
        host::BRIDGE,
    )
}

/// The menu items that start a session, go to the factory or the pull requests (starting
/// either if need be), show the list of them or put it away, and ask for the list again now.
const NEW: &str = "new";
const FACTORY: &str = "factory";
const PRS: &str = "prs";
const SESSIONS: &str = "sessions";
const REFRESH: &str = "refresh";
#[cfg(target_os = "macos")]
const MACS: &str = "macs";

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
        &[
            &MenuItem::with_id(
                NEW,
                "New Session…",
                true,
                "CmdOrCtrl+N".parse::<Accelerator>().ok(),
            ),
            &MenuItem::with_id(
                FACTORY,
                "Open Factory",
                true,
                "CmdOrCtrl+Shift+F".parse::<Accelerator>().ok(),
            ),
            &MenuItem::with_id(
                PRS,
                "Open Pull Requests",
                true,
                "CmdOrCtrl+Shift+P".parse::<Accelerator>().ok(),
            ),
            #[cfg(target_os = "macos")]
            &MenuItem::with_id(
                MACS,
                "Remote Macs",
                true,
                "CmdOrCtrl+Shift+M".parse::<Accelerator>().ok(),
            ),
            &MenuItem::with_id(
                SESSIONS,
                "Show or Hide Sessions",
                true,
                "CmdOrCtrl+O".parse::<Accelerator>().ok(),
            ),
            &MenuItem::with_id(
                REFRESH,
                "Refresh Sessions",
                true,
                "CmdOrCtrl+R".parse::<Accelerator>().ok(),
            ),
        ],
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
        .with_inner_size(LogicalSize::new(1440.0, 880.0));
    let config = Config::new()
        .with_window(window)
        .with_menu(menu())
        .with_custom_index(index())
        .with_background_color((23, 24, 29, 255));
    // The runtime the window would make for itself, made here so that what the window will
    // want can be asked for while it's being made, which takes about as long.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio's runtime");
    runtime.block_on(tokio::task::unconstrained(async move {
        host::look_ahead(address().is_some());
        dioxus::LaunchBuilder::desktop()
            .with_cfg(config)
            .launch(Window);
    }));
}

/// The address given when the app was started: its first argument, or `TAMALE_WEB_URL`.
fn address() -> Option<String> {
    std::env::args()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .or_else(|| std::env::var("TAMALE_WEB_URL").ok())
        .filter(|a| a.starts_with("http://") || a.starts_with("https://"))
}

/// Has the page go on as if it were in sight while its window isn't. A window started from
/// a script is often on another desktop than the one in front, or under what is, and WebKit
/// neither draws such a page nor runs its timers on time: a check would wait on it for good.
/// WebKit's own test runner asks this of it by the same name, which isn't a published one,
/// so a WebKit without it leaves a check as it was.
#[cfg(target_os = "macos")]
fn run_unseen() {
    use dioxus::desktop::wry::WebViewExtMacOS;
    use objc2::runtime::NSObjectProtocol;
    use objc2::{msg_send, sel};
    let page = dioxus::desktop::window().webview.webview();
    if page.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
        // SAFETY: WKWebView's own setter, which takes a BOOL and returns nothing.
        let _: () = unsafe { msg_send![&*page, _setWindowOcclusionDetectionEnabled: false] };
    }
}

/// The session at the address the app was started with.
fn given() -> Option<host::Place> {
    address().and_then(|url| host::place_at(&url, Path::new("")))
}

// ---------------------------------------------------------------- the window

/// The window: what's around the session (`rail::Shell`), wired to the app's menu and to
/// what the document tells the app.
#[component]
fn Window() -> Element {
    // Everything the window tells the app, and the bytes it loads from it.
    use_asset_handler("tamale", host::serve);
    // Before the list, which has the way to them.
    #[cfg(target_os = "macos")]
    use_hook(crate::macs::Macs::new);
    let rail = use_hook(|| {
        let rail = Rail::new();
        rail.start(given());
        rail
    });
    use_muda_event_handler(move |event| match event.id().0.as_str() {
        NEW => rail.ask_new(),
        FACTORY => rail.open_factory(),
        PRS => rail.open_prs(),
        #[cfg(target_os = "macos")]
        MACS => rail.open_macs(),
        SESSIONS => rail.toggle(),
        REFRESH => rail.refresh(),
        _ => {}
    });
    use_hook(check);
    rsx! { rail::Shell {} }
}

/// `--check` prints what the window shows as JSON after a while and quits: a way to see
/// from a script that the app works. On a session it reports, opens the code view and
/// reports again; `--check-again` then shows the address it was started with once more.
/// With `--check-open=<id>` it goes to that session from the list first: one of this
/// machine's by its number, one on another machine by its id on the hub.
/// `--check-run=<file>` runs that script in the window instead (the body of an async
/// function) and prints what it returns; with `--check-again` the address is then shown
/// once more and the script run a second time. `--check-size=<width>x<height>` makes the
/// window that size.
fn check() {
    let flag = |name: &str| std::env::args().any(|a| a == name);
    let value = |name: &str| std::env::args().find_map(|a| a.strip_prefix(name).map(String::from));
    let open = value("--check-open=");
    let run = value("--check-run=");
    if !flag("--check") && open.is_none() && run.is_none() {
        return;
    }
    if let Some((width, height)) = value("--check-size=").and_then(|size| {
        let (width, height) = size.split_once('x')?;
        Some((width.parse::<f64>().ok()?, height.parse::<f64>().ok()?))
    }) {
        dioxus::desktop::window()
            .window
            .set_inner_size(LogicalSize::new(width, height));
    }
    #[cfg(target_os = "macos")]
    run_unseen();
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
            click(format!(
                "#sessions [data-id=\"{id}\"], #sessions [data-sid=\"{id}\"]"
            ));
            host::sleep(6000).await;
        }
        // A script of the caller's, run in the window: what it returns is printed too.
        if let Some(script) = run
            .as_deref()
            .and_then(|path| std::fs::read_to_string(path).ok())
        {
            let returned = document::eval(&script).await;
            println!("RUN {}", returned.unwrap_or(Value::Null));
            // The same session again, and the script again: the document is the one the
            // first run left, so what it set up there has seen the session come back.
            if flag("--check-again")
                && let Some(place) = given()
            {
                host::show(place);
                host::sleep(3000).await;
                let returned = document::eval(&script).await;
                println!("RUN {}", returned.unwrap_or(Value::Null));
            }
            std::process::exit(0);
        }
        // With no session there's only the list to report.
        if !host::place().ws_url.is_empty() {
            report().await;
            click("#view-split".into());
            host::sleep(8000).await;
        }
        report().await;
        // The same session again: what the first left behind mustn't matter.
        if flag("--check-again")
            && let Some(place) = given()
        {
            host::show(place);
            host::sleep(8000).await;
            report().await;
        }
        std::process::exit(0);
    });
}
