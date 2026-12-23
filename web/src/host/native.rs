//! The app's host when it's the desktop app: this machine. The app runs here, natively, and
//! draws in a webview, so what a page does itself is done from outside: sockets, the clock,
//! storage, the clipboard and downloads are this process's own, and the document is reached
//! through `bridge.js`, a small script in the window that keeps the app told of what it
//! would otherwise read there and does what it's asked.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use dioxus::desktop::AssetRequest;
use dioxus::desktop::wry::RequestAsyncResponder;
use dioxus::desktop::wry::http::Response;
use dioxus::prelude::*;
use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures_channel::oneshot;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use super::{HostEvent, Key, KeyHandler, Place, SocketEvent, hub, local};

/// The script in the window (see the module's note).
pub const BRIDGE: &str = include_str!("bridge.js");

/// What the app last heard of its document.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
struct Seen {
    focus: bool,
    hidden: bool,
    width: f64,
    height: f64,
    /// How far ahead of UTC its clock is, in minutes.
    zone: f64,
    /// The boxes the app measures, by id: left, top, width, height.
    boxes: HashMap<String, (f64, f64, f64, f64)>,
    /// How far each scroller is from its end, by id.
    gaps: HashMap<String, f64>,
    /// How far each is from its start.
    tops: HashMap<String, f64>,
    /// The prompt's selection, in UTF-16 units.
    selection: (usize, usize),
}

impl Default for Seen {
    fn default() -> Self {
        Seen {
            focus: true,
            hidden: false,
            width: 1280.0,
            height: 860.0,
            zone: 0.0,
            boxes: HashMap::new(),
            gaps: HashMap::new(),
            tops: HashMap::new(),
            selection: (0, 0),
        }
    }
}

#[derive(Default)]
struct State {
    place: Place,
    seen: Seen,
    keys: Option<KeyHandler>,
    events: Option<UnboundedSender<HostEvent>>,
    /// Draws the session at `place` (see [`set_show`]).
    show: Option<Rc<dyn Fn()>>,
    /// Goes to another of this machine's sessions (see [`set_go_to`]).
    go_to: Option<Rc<dyn Fn(u32)>>,
    around: Option<AroundKeys>,
    /// Told where the boxes for remote Macs' pictures are (see [`set_mac_boxes`]).
    mac_boxes: Option<MacBoxes>,
    /// What `blob_url` handed out, by number.
    blobs: HashMap<u64, (Rc<Vec<u8>>, String)>,
    next_blob: u64,
    /// What's remembered between runs, once read.
    store: Option<Map<String, Value>>,
    /// What sessions' pages left for the next time they're shown (see [`keep`]), each with
    /// when it was last asked for or left.
    kept: HashMap<String, (u64, Rc<dyn Any>)>,
    kept_at: u64,
    /// Whether the socket of the session on screen is open.
    live: Arc<AtomicBool>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// Runs `script` in the window.
fn run(script: String) {
    let _ = document::eval(&script);
}

/// `text` as a JavaScript string.
fn lit(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

// ---------------------------------------------------------------- the session

/// The session to show next, set before it's drawn.
pub fn set_place(place: Place) {
    if let Ok(mut looked) = LOOKED.lock() {
        looked.session = place.session;
        looked.sid = place.sid.clone();
    }
    state(|s| s.place = place);
}

/// Which session the window shows and whether it's being looked at, where what runs off
/// the window's thread can read it (everything else here is that thread's alone).
struct Looked {
    /// The window can be seen and has the focus.
    focus: bool,
    session: Option<u32>,
    sid: String,
}

static LOOKED: std::sync::Mutex<Looked> = std::sync::Mutex::new(Looked {
    focus: false,
    session: None,
    sid: String::new(),
});

/// The session being looked at, if the window has the focus: its number among this
/// machine's if it's one of them, and its id on a hub. Safe to ask from any thread.
pub fn looked_at() -> Option<(Option<u32>, String)> {
    let looked = LOOKED.lock().ok()?;
    looked.focus.then(|| (looked.session, looked.sid.clone()))
}

pub fn place() -> Place {
    state(|s| s.place.clone())
}

/// A page keeps the key it came with for its tab's reloads; this has none to forget.
pub fn forget_key() {}

/// What draws the session at [`place`] in the window, in place of the one that's there:
/// the window's own to say (see `desktop.rs`).
pub fn set_show(show: Rc<dyn Fn()>) {
    state(|s| s.show = Some(show));
}

/// What goes to another of this machine's sessions, by its server's id: the window's own
/// to say (see `rail.rs`), since it keeps the list of them.
pub fn set_go_to(go_to: Rc<dyn Fn(u32)>) {
    state(|s| s.go_to = Some(go_to));
}

/// Puts another of this machine's sessions (server `id`) in place of the one on screen:
/// the one it just started or went to (`/factory`, `/dev`, `/chef`), as a terminal would
/// switch to it. `false` when the session on screen is another machine's, whose ids mean
/// nothing here.
pub fn go_to_session(id: u32) -> bool {
    if place().session.is_none() {
        return false;
    }
    match state(|s| s.go_to.clone()) {
        Some(go_to) => {
            go_to(id);
            true
        }
        None => false,
    }
}

/// Puts the session at `place` on screen, and remembers which it is for the next start.
pub fn show(place: Place) {
    if let Some(id) = place.session {
        store_set(local::LAST, &json!(id));
    } else if place.hub.is_some() {
        store_set(local::LAST, &json!(place.sid));
        store_set(local::LAST_PROJECT, &json!(place.project));
    }
    set_place(place);
    if let Some(show) = state(|s| s.show.clone()) {
        show();
    }
}

pub use tamale_core::hub::UNKNOWN_START;

pub use super::hub::{
    HubSession, dirs_through, done_browsing, end_hub_session, forget_hub_sessions, has_hub,
    host_name, hub_sessions, isolated, old_host_name, open_hub_session, ready_to_ask, set_isolated,
    start_through,
};
pub use super::local::{
    choose_folder, end_session, go_to, keep_standby, last_there, latest, open_address, place_at,
    place_of, sessions, start_only, start_session, tilde,
};
pub use super::notify::{keep_listening, notify};

/// Keys the window answers before the session on screen does: what's around the session
/// (see `rail.rs`) takes those that go between sessions, and all of them while it asks
/// something. `None` leaves the key to the session.
pub type AroundKeys = Rc<dyn Fn(&Key) -> Option<bool>>;

pub fn set_around_keys(keys: AroundKeys) {
    state(|s| s.around = Some(keys));
}

/// Where the page's boxes for remote Macs' pictures are, by the Mac each is for: left, top,
/// width and height, in the window (see `bridge.js`, "Remote Macs"). One that isn't told of
/// has no box to be drawn in now.
pub type MacBoxes = Rc<dyn Fn(HashMap<String, (f64, f64, f64, f64)>, Option<(f64, f64)>)>;

/// Has `told` told of those boxes, whenever they change while they're watched.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn set_mac_boxes(told: MacBoxes) {
    state(|s| s.mac_boxes = Some(told));
}

/// Starts watching those boxes, or stops (which says there are none).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn watch_mac_boxes(on: bool) {
    run(format!("window.tamale.macs({on});"));
}

/// Tells the session on screen what happened in the window around it.
fn tell(event: HostEvent) {
    if let Some(events) = state(|s| s.events.clone()) {
        let _ = events.unbounded_send(event);
    }
}

// ---------------------------------------------------------------- sockets

/// Whether `url` is the session's socket (`own`), with or without saying how much of the
/// conversation to start with.
fn own_socket(own: &str, url: &str) -> bool {
    url.strip_prefix(own)
        .is_some_and(|ask| ask.is_empty() || ask.starts_with("&tail=") || ask.starts_with("?tail="))
}

/// A WebSocket. Its events come on the receiver `connect` returns, in order.
pub struct Socket {
    out: tokio::sync::mpsc::UnboundedSender<String>,
    open: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

/// A socket opened ahead of being asked for, with what it has said meanwhile.
struct Ahead {
    url: String,
    since: std::time::Instant,
    socket: Socket,
    events: UnboundedReceiver<SocketEvent>,
}

/// Those opened ahead: any thread's to open, the window's to use.
static AHEAD: std::sync::Mutex<Vec<Ahead>> = std::sync::Mutex::new(Vec::new());

/// How long a socket opened ahead is held for the press it was opened for, and how many
/// are at once: the ones opened last.
pub const AHEAD_FOR: std::time::Duration = std::time::Duration::from_secs(20);
const AHEAD_MOST: usize = 2;

/// Opens the socket of a session on another machine before it's asked for, as the pointer
/// comes to it in the list: reaching it takes several trips to the hub and on, and all but
/// the last are over by the press. It says nothing: the session waits to be told who's
/// there, and shows no one anything until then.
pub fn open_ahead(session: &HubSession) {
    let place = hub::hub_place(session).filter(|_| session.e2e && session.online);
    if let Some(place) = place
        && state(|s| s.place.ws_url != place.ws_url)
    {
        dial_ahead(place.ws_url);
    }
}

/// Opens the socket at `url`, a session's on another machine, unless it has been.
fn dial_ahead(url: String) {
    close_ahead();
    let mut ahead = AHEAD.lock().unwrap();
    if ahead.iter().any(|ahead| ahead.url == url) {
        return;
    }
    let said = hub::bearer().map(|bearer| ("Authorization", bearer));
    if let Ok((socket, events)) = Socket::dial(&url, said) {
        if ahead.len() >= AHEAD_MOST {
            ahead.remove(0);
        }
        ahead.push(Ahead {
            url,
            since: std::time::Instant::now(),
            socket,
            events,
        });
    }
}

/// Closes those opened ahead that nothing came of.
pub fn close_ahead() {
    let mut ahead = AHEAD.lock().unwrap();
    ahead.retain(|ahead| ahead.since.elapsed() < AHEAD_FOR);
}

/// Does what the window will want, while it's being made: finds out your login shell's
/// environment and the hub, asks the hub for its sessions, and, unless the app was `given`
/// a session to show, opens the socket of the one it showed last if that's on another
/// machine. Called on tokio's runtime, before there's a window.
pub fn look_ahead(given: bool) {
    tokio::spawn(async move {
        if !hub::has_key().await || hub::isolated() {
            return;
        }
        hub::list_first();
        let stored = tokio::task::spawn_blocking(read_store).await;
        if let (false, Ok(stored)) = (given, stored)
            && let Some(place) = local::last_there_in(|key| stored.get(key).cloned()).await
        {
            dial_ahead(place.ws_url);
        }
    });
}

/// Whether the session on screen is connected.
pub fn connected() -> bool {
    state(|s| s.live.load(Ordering::SeqCst))
}

impl Socket {
    pub fn connect(url: &str) -> Result<(Socket, UnboundedReceiver<SocketEvent>), String> {
        // One opened ahead, if it hasn't been lost since.
        close_ahead();
        let ahead = {
            let mut all = AHEAD.lock().unwrap();
            let at = all.iter().position(|ahead| ahead.url == url);
            at.map(|at| all.remove(at))
        };
        if let Some(ahead) = ahead.filter(|ahead| !ahead.socket.task.is_finished()) {
            ahead.socket.watched(url);
            return Ok((ahead.socket, ahead.events));
        }
        // tamale only takes its own page's socket: one from the address the page is at.
        // This is that page, drawn here instead. A hub takes the key's word for it, as it
        // does from tamale's terminal: a native client has no cookie to show.
        let session = state(|s| {
            own_socket(&s.place.ws_url, url).then(|| (s.place.base.clone(), s.place.hub.is_some()))
        });
        let said = match session {
            Some((_, true)) => hub::bearer().map(|bearer| ("Authorization", bearer)),
            Some((origin, false)) => Some(("Origin", origin)),
            None => None,
        };
        let (socket, events) = Self::dial(url, said)?;
        socket.watched(url);
        Ok((socket, events))
    }

    /// If `url` is the session's on screen, this is what [`connected`] is about.
    fn watched(&self, url: &str) {
        state(|s| {
            if s.place.ws_url == url {
                s.live = self.open.clone();
            }
        });
    }

    /// Opens a socket to `url`, saying `said` (a header and its value) with the request.
    fn dial(
        url: &str,
        said: Option<(&'static str, String)>,
    ) -> Result<(Socket, UnboundedReceiver<SocketEvent>), String> {
        let (tx, rx) = unbounded();
        let (out, mut outgoing) = tokio::sync::mpsc::unbounded_channel::<String>();
        let open = Arc::new(AtomicBool::new(false));
        let mut request = url.into_client_request().map_err(|e| e.to_string())?;
        if let Some((name, value)) = said
            && let Ok(value) = value.parse()
        {
            request.headers_mut().insert(name, value);
        }
        let is_open = open.clone();
        let task = tokio::spawn(async move {
            // A long session's history comes as one message.
            let config = WebSocketConfig::default()
                .max_message_size(Some(256 << 20))
                .max_frame_size(Some(256 << 20));
            let closed = |code: u16, reason: String| SocketEvent::Closed { code, reason };
            let mut socket =
                // Small messages go as they're said, not with the receipt for the last one.
                match tokio_tungstenite::connect_async_with_config(request, Some(config), true)
                    .await
                {
                    Ok((socket, _)) => socket,
                    Err(e) => {
                        let _ = tx.unbounded_send(closed(1006, e.to_string()));
                        return;
                    }
                };
            is_open.store(true, Ordering::SeqCst);
            let _ = tx.unbounded_send(SocketEvent::Open);
            let end = loop {
                tokio::select! {
                    incoming = socket.next() => match incoming {
                        Some(Ok(Message::Text(text))) => {
                            let _ = tx.unbounded_send(SocketEvent::Text(text.to_string()));
                        }
                        Some(Ok(Message::Binary(bytes))) => {
                            let text = String::from_utf8_lossy(&bytes).into_owned();
                            let _ = tx.unbounded_send(SocketEvent::Text(text));
                        }
                        Some(Ok(Message::Close(frame))) => {
                            break frame.map_or_else(
                                || closed(1005, String::new()),
                                |f| closed(f.code.into(), f.reason.to_string()),
                            );
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => break closed(1006, e.to_string()),
                        None => break closed(1006, String::new()),
                    },
                    message = outgoing.recv() => match message {
                        Some(text) => {
                            if let Err(e) = socket.send(Message::text(text)).await {
                                break closed(1006, e.to_string());
                            }
                        }
                        // The socket was dropped.
                        None => {
                            let _ = socket.close(None).await;
                            return;
                        }
                    },
                }
            };
            is_open.store(false, Ordering::SeqCst);
            let _ = tx.unbounded_send(end);
        });
        Ok((Socket { out, open, task }, rx))
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }

    pub fn send(&self, text: &str) -> bool {
        self.is_open() && self.out.send(text.to_string()).is_ok()
    }

    /// Closes it without a word to the receiver.
    pub fn close(&self) {
        self.open.store(false, Ordering::SeqCst);
        self.task.abort();
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.close();
    }
}

// ---------------------------------------------------------------- time and storage

pub fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// How far ahead of UTC the clock here is now, in minutes, as the window has it.
pub fn zone() -> f64 {
    state(|s| s.seen.zone)
}

pub async fn sleep(ms: u64) {
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
}

/// The next frame, once it's painted. The app's changes are in the document by the time a
/// task of its carries on, so one frame is enough.
pub async fn next_frame() {
    let _ = document::eval("return await window.tamale.nextFrame();").await;
}

/// tamale's own data directory: the app is part of it.
fn data_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|dir| dir.join("tamale"))
}

fn store_file() -> Option<PathBuf> {
    Some(data_dir()?.join("app.json"))
}

/// Where the app keeps a file of its own by this name, beside what it remembers.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn data_file(name: &str) -> Option<PathBuf> {
    Some(data_dir()?.join(name))
}

/// What a page keeps per session (its storage is its address's) is kept per project here.
fn store_key(key: &str) -> String {
    match key {
        "history" => format!("history:{}", state(|s| s.place.project.clone())),
        key => key.to_string(),
    }
}

fn with_store<T>(f: impl FnOnce(&mut Map<String, Value>) -> T) -> T {
    state(|s| f(s.store.get_or_insert_with(read_store)))
}

/// What was remembered, as it's kept on disk.
fn read_store() -> Map<String, Value> {
    store_file()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn store_get(key: &str) -> Option<Value> {
    let key = store_key(key);
    with_store(|store| store.get(&key).cloned())
}

pub fn store_set(key: &str, value: &Value) {
    let key = store_key(key);
    let text = with_store(|store| {
        store.insert(key, value.clone());
        serde_json::to_string_pretty(store).unwrap_or_default()
    });
    if let Some(path) = store_file() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Written beside it and moved over it, so a crash can't leave half a file.
        let draft = path.with_extension("json.new");
        if std::fs::write(&draft, text).is_ok() {
            let _ = std::fs::rename(&draft, &path);
        }
    }
}

/// A date without the time, as `Nov 27, 2026` (in UTC: it's for what's a month old or more).
pub fn local_date(secs: f64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // Days since the epoch to a civil date (Howard Hinnant's algorithm).
    let days = (secs / 86400.0).floor() as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{} {day}, {year}", MONTHS[(month - 1) as usize])
}

// ---------------------------------------------------------------- the document

pub fn set_title(title: &str) {
    dioxus::desktop::window().set_title(title);
}

pub fn body_class(name: &str, on: bool) {
    run(format!("window.tamale.bodyClass({}, {on});", lit(name)));
}

pub fn theme_color(color: &str) {
    run(format!("window.tamale.themeColor({});", lit(color)));
}

pub fn has_focus() -> bool {
    state(|s| s.seen.focus)
}

pub fn page_hidden() -> bool {
    state(|s| s.seen.hidden)
}

/// Whether the window matches a media query, of the kinds the app asks: a width, or what
/// points at it (a mouse, here).
pub fn matches(query: &str) -> bool {
    let query = query.trim();
    if let Some(px) = query
        .strip_prefix("(max-width:")
        .and_then(|rest| rest.trim().strip_suffix("px)"))
        .and_then(|n| n.trim().parse::<f64>().ok())
    {
        return state(|s| s.seen.width) <= px;
    }
    query == "(pointer: fine)"
}

/// A phone or tablet: not this.
pub fn touch() -> bool {
    false
}

/// Phones resize the page around their keyboard; a window doesn't.
pub fn fit_viewport() -> bool {
    false
}

pub fn focus(id: &str) {
    run(format!("window.tamale.focus({});", lit(id)));
}

pub fn blur(id: &str) {
    run(format!("window.tamale.blur({});", lit(id)));
}

/// Sets (or with `None` removes) a style property of the element with `id`.
pub fn set_style(id: &str, property: &str, value: Option<&str>) {
    let value = value.map_or_else(|| "null".to_string(), lit);
    run(format!(
        "window.tamale.setStyle({}, {}, {value});",
        lit(id),
        lit(property)
    ));
}

/// Takes the focus from whatever has it.
pub fn blur_active() {
    run("window.tamale.blurActive();".into());
}

/// Scrolls the first match for `selector` to the top of its scroller, smoothly.
pub fn scroll_selector_into_view(selector: &str) {
    run(format!(
        "window.tamale.scrollSelectorIntoView({});",
        lit(selector)
    ));
}

/// Focuses pullspace, so keys go to it.
pub fn focus_code() {
    run("window.tamale.focusCode();".into());
}

pub fn near_bottom(id: &str, within: f64) -> bool {
    state(|s| s.seen.gaps.get(id).is_none_or(|gap| *gap < within))
}

/// Whether the scroller `id` is within `within` of its start, as of its last scroll.
pub fn near_top(id: &str, within: f64) -> bool {
    state(|s| s.seen.tops.get(id).is_some_and(|top| *top < within))
}

/// Keeps what's showing in the scroller `id` where it is while what's above it grows:
/// called just before the app puts more there.
pub fn keep_place(id: &str) {
    run(format!("window.tamale.keepPlace({});", lit(id)));
}

/// How many sessions' pages are kept for: the ones gone to most lately.
const KEPT_SESSIONS: usize = 24;

/// What the page of the session kept as `key` left for the next time the window shows that
/// session, if it has been shown since the app started: the window goes between sessions,
/// and each one's page starts from this rather than from nothing.
pub fn kept<T: 'static>(key: &str) -> Option<Rc<T>> {
    state(|s| {
        s.kept_at += 1;
        let at = s.kept_at;
        let (used, value) = s.kept.get_mut(key)?;
        *used = at;
        value.clone().downcast::<T>().ok()
    })
}

/// Leaves `value` for the next page of the session kept as `key`. Only so many are kept:
/// the one that's been left alone longest goes first.
pub fn keep<T: 'static>(key: &str, value: Rc<T>) {
    if key.is_empty() {
        return;
    }
    state(|s| {
        s.kept_at += 1;
        s.kept.insert(key.to_string(), (s.kept_at, value));
        while s.kept.len() > KEPT_SESSIONS {
            let oldest = s
                .kept
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => s.kept.remove(&key),
                None => break,
            };
        }
    });
}

pub fn scroll_to_bottom(id: &str, smooth: bool) {
    run(format!(
        "window.tamale.scrollToBottom({}, {smooth});",
        lit(id)
    ));
}

/// Scrolls the element with `id` into view: `start` puts it at the top, else as little as
/// will do.
pub fn scroll_into_view(id: &str, start: bool) {
    run(format!(
        "window.tamale.scrollIntoView({}, {start});",
        lit(id)
    ));
}

/// The element's box: left, top, width, height.
pub fn rect(id: &str) -> Option<(f64, f64, f64, f64)> {
    state(|s| s.seen.boxes.get(id).copied())
}

/// Grows the prompt with what's typed, up to 40% of the window.
pub fn autosize(id: &str) {
    run(format!("window.tamale.autosize({});", lit(id)));
}

/// Where the prompt's selection starts and ends, in UTF-16 units.
pub fn selection(_id: &str) -> (usize, usize) {
    state(|s| s.seen.selection)
}

/// Puts the caret at the end of the prompt (or `at`, in UTF-16 units), and the end in view.
pub fn set_caret(id: &str, at: Option<usize>) {
    let at = at.map_or_else(|| "null".to_string(), |at| at.to_string());
    run(format!("window.tamale.setCaret({}, {at});", lit(id)));
}

/// Sets the text field's value directly, for when it must change before the next render.
pub fn set_value(id: &str, value: &str) {
    run(format!(
        "window.tamale.setValue({}, {});",
        lit(id),
        lit(value)
    ));
}

/// Resolves once the element with `id` comes within 600px of the screen.
pub async fn visible(id: &str) {
    let _ = document::eval(&format!("return await window.tamale.visible({});", lit(id))).await;
}

/// A window has no Back button; `Esc` closes its overlays.
pub fn sync_history(_layers: usize) {}

/// Only a page in a hub's frame has someone to tell.
pub fn shown() {}

// ---------------------------------------------------------------- the machine

/// The programs that take text for the clipboard, in the order to try them.
fn clipboard_commands() -> Vec<(&'static str, &'static [&'static str])> {
    if cfg!(target_os = "macos") {
        vec![("pbcopy", &[])]
    } else if cfg!(windows) {
        vec![("clip", &[])]
    } else {
        vec![
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    }
}

pub async fn copy_text(text: &str) -> bool {
    use tokio::io::AsyncWriteExt;
    for (program, args) in clipboard_commands() {
        let child = tokio::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn();
        let Ok(mut child) = child else { continue };
        let Some(mut stdin) = child.stdin.take() else {
            continue;
        };
        let copied = async {
            stdin.write_all(text.as_bytes()).await.ok()?;
            drop(stdin);
            child.wait().await.ok().filter(|status| status.success())
        };
        let done = tokio::time::timeout(std::time::Duration::from_secs(3), copied).await;
        if matches!(done, Ok(Some(_))) {
            return true;
        }
    }
    false
}

/// Opens `url` in the system's browser.
pub fn open_outside(url: &str) -> bool {
    let (program, args): (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        ("cmd", vec!["/c", "start", "", url])
    } else {
        ("xdg-open", vec![url])
    };
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// A tab is the browser's: an artifact's own page opens there.
pub fn open_tab(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://")) && open_outside(url)
}

/// An address the window can load `bytes` from (see [`serve`]).
pub fn blob_url(bytes: &[u8], mime: &str) -> Option<String> {
    let id = state(|s| {
        s.next_blob += 1;
        s.blobs
            .insert(s.next_blob, (Rc::new(bytes.to_vec()), mime.to_string()));
        s.next_blob
    });
    Some(format!("/tamale/blob/{id}"))
}

fn downloads() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join("Downloads"))
}

/// A free name for `file` in `dir`.
fn free_path(dir: &std::path::Path, file: &str) -> PathBuf {
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    let mut path = dir.join(file);
    let mut n = 1;
    while path.exists() {
        path = dir.join(if ext.is_empty() {
            format!("{stem} ({n})")
        } else {
            format!("{stem} ({n}).{ext}")
        });
        n += 1;
    }
    path
}

/// Saves what's at `url` (one `blob_url` gave) as `name` in the Downloads folder.
pub fn save_url(url: &str, name: &str) {
    let found = url
        .strip_prefix("/tamale/blob/")
        .and_then(|id| id.parse::<u64>().ok())
        .and_then(|id| state(|s| s.blobs.get(&id).cloned()));
    if let Some((bytes, mime)) = found {
        download(name, &bytes, &mime);
    }
}

/// Saves `bytes` as `name` in the Downloads folder, and says so.
pub fn download(name: &str, bytes: &[u8], _mime: &str) {
    // Only a file's name: what it's called comes from an artifact's title.
    let name: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '\0') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let saved = downloads().and_then(|dir| {
        let path = free_path(&dir, &name);
        std::fs::write(&path, bytes).ok()?;
        Some(path)
    });
    let note = match saved {
        Some(path) => format!(
            "Saved `{}` in Downloads.",
            path.file_name().unwrap_or_default().to_string_lossy()
        ),
        None => "Couldn't save it in Downloads.".to_string(),
    };
    tell(HostEvent::Notice(note));
}

// ---------------------------------------------------------------- events

/// Takes keys and the window's events for the session on screen: keys go to `keys` as
/// they're pressed, everything else to `events`.
pub fn install(keys: KeyHandler, events: UnboundedSender<HostEvent>, _prompt: &'static str) {
    state(|s| {
        s.keys = Some(keys);
        s.events = Some(events);
    });
    run("window.tamale.refresh();".into());
}

/// The session has left the screen: its keys, its events and what it loaded go with it.
pub fn uninstall() {
    state(|s| {
        s.keys = None;
        s.events = None;
        s.blobs.clear();
    });
    for class in ["chef", "artifact-open"] {
        body_class(class, false);
    }
    theme_color("#1e2026");
}

/// Answers the window: what `bridge.js` tells the app, and the bytes of what `blob_url`
/// handed out. The app registers it as the handler of everything under `/tamale/`.
pub fn serve(request: AssetRequest, responder: RequestAsyncResponder) {
    let path = request.uri().path().trim_start_matches("/tamale/");
    if let Some(id) = path.strip_prefix("blob/") {
        return responder.respond(blob(id, request.headers().get("range")));
    }
    let told: Option<Value> = request
        .headers()
        .get("tamale-data")
        .and_then(|data| STANDARD.decode(data.as_bytes()).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let answer = match (path, told) {
        ("snapshot", Some(told)) => {
            if let Ok(seen) = serde_json::from_value::<Seen>(told) {
                if let Ok(mut looked) = LOOKED.lock() {
                    looked.focus = seen.focus && !seen.hidden;
                }
                state(|s| s.seen = seen);
            }
            json!({})
        }
        ("key", Some(told)) => {
            // Not held while they run: what they do asks the host things too.
            let (around, keys) = state(|s| (s.around.clone(), s.keys.clone()));
            let handled = serde_json::from_value::<Key>(told).is_ok_and(|key| {
                match around.and_then(|around| around(&key)) {
                    Some(handled) => handled,
                    None => keys.is_some_and(|keys| keys(&key)),
                }
            });
            json!({ "handled": handled })
        }
        ("macs", Some(told)) => {
            let boxes = serde_json::from_value(told["boxes"].clone()).unwrap_or_default();
            // The width and height of the room those boxes are laid out in, while there is one.
            let room = serde_json::from_value(told["room"].clone()).ok().flatten();
            // Not held while it runs, as with the keys.
            if let Some(tell) = state(|s| s.mac_boxes.clone()) {
                tell(boxes, room);
            }
            json!({})
        }
        ("event", Some(told)) => {
            let event = match told["t"].as_str().unwrap_or_default() {
                "focus" => Some(HostEvent::Focus),
                "wake" => Some(HostEvent::Wake),
                "media" => Some(HostEvent::Media),
                "path" => Some(HostEvent::OpenPath {
                    path: told["path"].as_str().unwrap_or_default().to_string(),
                    diff: false,
                }),
                _ => None,
            };
            if let (Some(event), Some(events)) = (event, state(|s| s.events.clone())) {
                let _ = events.unbounded_send(event);
            }
            json!({})
        }
        _ => json!({}),
    };
    let response = Response::builder()
        .header("Content-Type", "application/json")
        .header("Cache-Control", "no-store")
        .body(answer.to_string().into_bytes())
        .expect("a response");
    responder.respond(response);
}

/// The bytes behind a `blob_url`, or the part of them `range` asks for: a video is read in
/// pieces.
fn blob(id: &str, range: Option<&dioxus::desktop::wry::http::HeaderValue>) -> Response<Vec<u8>> {
    let found = id
        .parse::<u64>()
        .ok()
        .and_then(|id| state(|s| s.blobs.get(&id).cloned()));
    let Some((bytes, mime)) = found else {
        return Response::builder()
            .status(404)
            .body(Vec::new())
            .expect("a response");
    };
    let len = bytes.len();
    let asked = range
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|span| span.split_once('-'))
        .and_then(|(from, to)| {
            let last = len.checked_sub(1)?;
            match (
                from.trim().parse::<usize>().ok(),
                to.trim().parse::<usize>().ok(),
            ) {
                (Some(from), to) if from <= last => Some((from, to.unwrap_or(last).min(last))),
                // `-n`: the last n bytes.
                (None, Some(n)) if n > 0 => Some((len.saturating_sub(n), last)),
                _ => None,
            }
        })
        .filter(|(from, to)| from <= to);
    let builder = Response::builder()
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes");
    match asked {
        Some((from, to)) => builder
            .status(206)
            .header("Content-Range", format!("bytes {from}-{to}/{len}"))
            .body(bytes[from..=to].to_vec()),
        None => builder.body(bytes.to_vec()),
    }
    .expect("a response")
}

// ---------------------------------------------------------------- fetch

/// GETs `url` with `headers`, and reads the answer as JSON: its status and body.
pub async fn fetch_json(url: &str, headers: &[(&str, &str)]) -> Result<(u16, Value), String> {
    let mut request = reqwest::Client::new()
        .get(url)
        .timeout(std::time::Duration::from_secs(30));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    // On tokio's own threads: its I/O belongs there.
    let done = tokio::spawn(async move {
        let response = request.send().await?;
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        Ok::<_, reqwest::Error>((status, body))
    })
    .await;
    match done {
        Ok(Ok((status, body))) => Ok((status, serde_json::from_str(&body).unwrap_or(Value::Null))),
        _ => Err("Couldn't reach Gemini. Check the network.".into()),
    }
}

/// Why a conversation can't start without audio.
pub const NO_AUDIO: &str = "The app can't play audio here.";

/// Why there's no microphone outside the app's bundle.
const UNBUNDLED: &str = "The app has no microphone here: run it from its bundle (web/bundle-desktop.sh), which may ask for one. Type instead.";

/// Whether the app runs from a macOS app bundle, whose Info.plist can say what it wants the
/// microphone for. A bare executable that touches the microphone is stopped by macOS.
fn bundled() -> bool {
    !cfg!(target_os = "macos")
        || std::env::current_exe()
            .is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
}

// ---------------------------------------------------------------- audio

/// What the window is asked to do with its audio (see `bridge.js`).
const AUDIO: &str = r#"
const audio = window.tamale.audio((message) => dioxus.send(message));
while (audio) {
    const m = await dioxus.recv();
    if (m.t === "mic") audio.mic();
    else if (m.t === "play") audio.play(m.data, m.rate);
    else if (m.t === "interrupt") audio.interrupt();
    else if (m.t === "close") { audio.close(); break; }
}
"#;

/// What takes the microphone's samples: a block of them, and the rate they were sampled at.
type Samples = Box<dyn Fn(Vec<f32>, f64)>;

/// The microphone and the speaker, for the voice conversation: the microphone's samples
/// as they come, and 16-bit PCM played back to back. They're the window's, as a page's are.
pub struct Audio {
    window: document::Eval,
    samples: RefCell<Option<Samples>>,
    mic: RefCell<Option<oneshot::Sender<Result<(), String>>>>,
    ended: RefCell<Option<Rc<dyn Fn()>>>,
    rate: Cell<f64>,
    playing: Cell<bool>,
    closed: Cell<bool>,
}

impl Audio {
    pub fn new() -> Option<Rc<Audio>> {
        // In the session's scope, not the button's that was clicked: it outlives that.
        let runtime = dioxus::core::Runtime::current();
        let window = runtime.in_scope(crate::app::session_scope(), || document::eval(AUDIO));
        let audio = Rc::new(Audio {
            window,
            samples: RefCell::new(None),
            mic: RefCell::new(None),
            ended: RefCell::new(None),
            rate: Cell::new(48000.0),
            playing: Cell::new(false),
            closed: Cell::new(false),
        });
        let heard = Rc::downgrade(&audio);
        let mut window = window;
        crate::app::spawn_session(async move {
            while let Ok(message) = window.recv::<Value>().await {
                let Some(audio) = Weak::upgrade(&heard) else {
                    return;
                };
                audio.heard(&message);
            }
        });
        Some(audio)
    }

    fn heard(&self, message: &Value) {
        match message["t"].as_str().unwrap_or_default() {
            "rate" => {
                if let Some(rate) = message["rate"].as_f64() {
                    self.rate.set(rate);
                }
            }
            "none" => {
                if let Some(mic) = self.mic.borrow_mut().take() {
                    let _ = mic.send(Err(NO_AUDIO.into()));
                }
            }
            "mic" => {
                let started = match message["error"].as_str() {
                    None => Ok(()),
                    Some("unavailable") => Err(UNBUNDLED.to_string()),
                    Some("denied") => Err(
                        "The microphone isn't allowed; allow it for tamale in System Settings, or type instead."
                            .to_string(),
                    ),
                    Some(why) => Err(format!("No microphone ({why}). Type instead.")),
                };
                if let Some(mic) = self.mic.borrow_mut().take() {
                    let _ = mic.send(started);
                }
            }
            "samples" => {
                let Some(bytes) = message["data"]
                    .as_str()
                    .and_then(|data| STANDARD.decode(data).ok())
                else {
                    return;
                };
                let samples: Vec<f32> = bytes
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect();
                if let Some(take) = self.samples.borrow().as_ref() {
                    take(samples, self.rate.get());
                }
            }
            "ended" => {
                self.playing.set(false);
                let ended = self.ended.borrow().clone();
                if let Some(ended) = ended {
                    ended();
                }
            }
            _ => {}
        }
    }

    fn ask(&self, message: Value) -> bool {
        !self.closed.get() && self.window.send(message).is_ok()
    }

    /// Starts the microphone: `samples` gets each block of it and the rate it was sampled
    /// at. An error says why there's none, in words for the user.
    pub async fn start_mic(self: &Rc<Self>, samples: Samples) -> Result<(), String> {
        if !bundled() {
            return Err(UNBUNDLED.into());
        }
        let (tx, rx) = oneshot::channel();
        *self.samples.borrow_mut() = Some(samples);
        *self.mic.borrow_mut() = Some(tx);
        if !self.ask(json!({ "t": "mic" })) {
            return Err(NO_AUDIO.into());
        }
        rx.await.unwrap_or_else(|_| Err(NO_AUDIO.into()))
    }

    /// Plays 16-bit little-endian PCM at `rate` after what's already queued. `ended` runs
    /// when the last queued piece has played.
    pub fn play(self: &Rc<Self>, pcm: &[u8], rate: f32, ended: Rc<dyn Fn()>) -> bool {
        if pcm.len() < 2 {
            return false;
        }
        *self.ended.borrow_mut() = Some(ended);
        let asked = self.ask(json!({ "t": "play", "data": STANDARD.encode(pcm), "rate": rate }));
        if asked {
            self.playing.set(true);
        }
        asked
    }

    pub fn playing(&self) -> bool {
        self.playing.get()
    }

    /// Whatever was playing stops now.
    pub fn interrupt(&self) {
        self.playing.set(false);
        self.ask(json!({ "t": "interrupt" }));
    }

    pub fn close(&self) {
        self.playing.set(false);
        self.ask(json!({ "t": "close" }));
        self.closed.set(true);
        self.samples.borrow_mut().take();
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        if !self.closed.get() {
            self.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_queries_are_answered_from_the_window() {
        state(|s| s.seen.width = 900.0);
        assert!(matches("(max-width: 980px)"));
        assert!(!matches("(max-width: 760px)"));
        assert!(matches("(pointer: fine)"));
        assert!(!matches("(hover: none) and (pointer: coarse)"));
        assert!(!touch());
    }

    #[test]
    fn dates_are_civil_dates() {
        assert_eq!(local_date(0.0), "Jan 1, 1970");
        assert_eq!(local_date(951_782_400.0), "Feb 29, 2000");
        assert_eq!(local_date(1_795_737_600.0), "Nov 27, 2026");
        assert_eq!(local_date(1_798_761_599.0), "Dec 31, 2026");
    }

    #[test]
    fn a_blob_is_served_whole_or_in_the_part_asked_for() {
        use dioxus::desktop::wry::http::HeaderValue;
        let url = blob_url(b"0123456789", "video/mp4").unwrap();
        let id = url.trim_start_matches("/tamale/blob/");
        let whole = blob(id, None);
        assert_eq!(
            (whole.status().as_u16(), whole.body().as_slice()),
            (200, &b"0123456789"[..])
        );
        let part = |range: &'static str| blob(id, Some(&HeaderValue::from_static(range)));
        let middle = part("bytes=2-5");
        assert_eq!(
            (middle.status().as_u16(), middle.body().as_slice()),
            (206, &b"2345"[..])
        );
        assert_eq!(middle.headers()["content-range"], "bytes 2-5/10");
        assert_eq!(part("bytes=7-").body().as_slice(), b"789");
        assert_eq!(part("bytes=-3").body().as_slice(), b"789");
        assert_eq!(part("bytes=4-400").body().as_slice(), b"456789");
        // A range past the end isn't one: the whole of it.
        assert_eq!(part("bytes=40-50").status().as_u16(), 200);
        assert_eq!(blob("nope", None).status().as_u16(), 404);
        uninstall_state();
        assert_eq!(blob(id, None).status().as_u16(), 404);
    }

    /// What `uninstall` does to the state, without the window it also tidies.
    fn uninstall_state() {
        state(|s| s.blobs.clear());
    }

    #[test]
    fn the_sessions_socket_is_its_own_whatever_it_asks_to_start_with() {
        let own = "ws://127.0.0.1:53124/ws?t=abc123";
        assert!(own_socket(own, own));
        assert!(own_socket(own, "ws://127.0.0.1:53124/ws?t=abc123&tail=100"));
        assert!(own_socket(
            "wss://sid.hub.example/ws",
            "wss://sid.hub.example/ws?tail=100"
        ));
        // Another address, or another token, isn't.
        assert!(!own_socket(own, "ws://127.0.0.1:53124/ws?t=abc1234"));
        assert!(!own_socket(own, "ws://127.0.0.1:53124/ws?t=abc123&other=1"));
        assert!(!own_socket(own, "ws://127.0.0.1:9/ws?t=abc123"));
    }

    #[test]
    fn what_a_sessions_page_leaves_is_there_for_its_next_and_only_so_many_are_kept() {
        let key = |n: usize| format!("ws://127.0.0.1:{n}/ws");
        assert!(kept::<String>(&key(0)).is_none());
        keep(&key(0), Rc::new("first".to_string()));
        assert_eq!(
            kept::<String>(&key(0)).as_deref().map(String::as_str),
            Some("first")
        );
        // It's what was left, not something else by the same name; and nothing's kept
        // for no session at all.
        assert!(kept::<u32>(&key(0)).is_none());
        keep("", Rc::new(1u32));
        assert!(kept::<u32>("").is_none());
        // Past the limit, the one left alone longest goes: not the one just asked for.
        for n in 1..KEPT_SESSIONS {
            keep(&key(n), Rc::new(n.to_string()));
        }
        assert!(kept::<String>(&key(0)).is_some());
        keep(&key(KEPT_SESSIONS), Rc::new("last".to_string()));
        assert!(kept::<String>(&key(1)).is_none());
        assert!(kept::<String>(&key(0)).is_some());
        assert!(kept::<String>(&key(KEPT_SESSIONS)).is_some());
    }

    #[test]
    fn downloads_get_a_free_name() {
        let dir = std::env::temp_dir().join(format!("tamale-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_path(&dir, "a.openui"), dir.join("a.openui"));
        std::fs::write(dir.join("a.openui"), "").unwrap();
        assert_eq!(free_path(&dir, "a.openui"), dir.join("a (1).openui"));
        std::fs::write(dir.join("notes"), "").unwrap();
        assert_eq!(free_path(&dir, "notes"), dir.join("notes (1)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
