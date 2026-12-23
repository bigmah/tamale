//! The app's state, and what it does with it: everything the page knows about the session,
//! as signals the components read, and the actions that change it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dioxus::prelude::*;
use futures_channel::oneshot;
use serde_json::{Value, json};

use crate::board::BoardUi;
use crate::calendar::{CalendarUi, CalendarsUi};
use crate::host::{self, Place};
use crate::html;
use crate::voice::Voice;
use crate::wire::{
    self, Approval, BackendRow, Dev, Entry, Factory, Kitchen, Model, Questions, SavedSession,
    Status,
};

thread_local! {
    /// The scope the session on screen lives in (see [`spawn_session`]), and which session
    /// that is, counting from the first.
    static SESSION: std::cell::Cell<Option<(ScopeId, u64)>> = const { std::cell::Cell::new(None) };
    static SESSIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The scope of the session on screen, for what has to outlive the component that made it.
pub fn session_scope() -> ScopeId {
    SESSION.get().map_or(ScopeId::ROOT, |(scope, _)| scope)
}

/// Runs `task` for as long as the session is on screen, whichever component started it: a
/// dialog that closes doesn't take its timers with it, and a session that's left takes all
/// of its own. In the page that's for good; the desktop app goes from one session to
/// another in the same window. With no session on screen there's nothing for it to do.
pub fn spawn_session(task: impl Future<Output = ()> + 'static) {
    if let Some((scope, _)) = SESSION.get() {
        // Spawned as that scope's own, which is what ends it with the scope.
        dioxus::core::Runtime::current().in_scope(scope, || {
            spawn(task);
        });
    }
}

/// The prompt's element id.
pub const PROMPT: &str = "input";
/// The chat's scrolling box.
pub const SCROLLER: &str = "scroller";

/// One entry, shared: components compare them by identity, so an update only redraws the
/// entries it replaced.
#[derive(Clone, Debug)]
pub struct Item(pub Rc<Entry>);

/// How much of a conversation's end a page starts with. What's before comes a page at a
/// time as it's scrolled back to (see [`App::load_older`]), so a long conversation opens
/// as fast as a short one.
pub const TAIL: usize = 100;

/// How near its start the chat is scrolled before the page before is asked for.
pub const FETCH_WITHIN: f64 = 1600.0;

/// How much of a conversation is kept for the next time its session is shown.
const KEPT: usize = 2 * TAIL;

/// What a session's page had when it was last on screen, where the host keeps such things
/// (the desktop app, which goes between sessions): the end of the conversation, to draw at
/// once while the connection is made, and the artifacts it had fetched.
#[derive(Default)]
pub struct Kept {
    /// Which entry of the conversation `entries` starts at.
    pub base: usize,
    pub entries: Vec<Item>,
    /// The document at each artifact URL.
    pub artifacts: HashMap<String, String>,
}

/// Where what's held and what came join. `from` is where the entries that came start in
/// the conversation, `count` how many there are, `base` and `held` the same of what's
/// here; `first` if they're a connection's first. `Some(at)`: they replace what's held
/// from `at` on. `None`: they don't join up (the history before them was rewritten, or
/// much happened while away), so what's held is no longer known to be right and they
/// replace all of it.
pub fn joins(from: usize, count: usize, base: usize, held: usize, first: bool) -> Option<usize> {
    let end = base + held;
    if from < base || from > end || (first && from + count < end) {
        None
    } else {
        Some(from - base)
    }
}

impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// What's on screen: the chat, the code, or both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Chat,
    Split,
    Code,
}

impl View {
    pub fn name(mut self) -> &'static str {
        match self {
            View::Chat => "chat",
            View::Split => "split",
            View::Code => "code",
        }
    }
}

/// The connection dot in the top bar: its class and what it says.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct ConnView {
    pub kind: &'static str,
    pub title: String,
}

/// The page can't show this session, and why.
#[derive(Clone, PartialEq, Debug)]
pub struct Lock {
    pub title: String,
    pub text: String,
    /// The hub's page for this session, as a way on.
    pub link: Option<String>,
}

/// An answer being put together for one of the agent's questions.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Draft {
    pub chosen: Vec<String>,
    pub other: String,
}

impl Draft {
    pub fn answered(&self) -> bool {
        !self.chosen.is_empty() || !self.other.trim().is_empty()
    }
}

/// The layout's media queries.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Media {
    /// A phone or tablet.
    pub touch: bool,
    /// Too narrow for side-by-side panes.
    pub narrow: bool,
    /// Too narrow for the chat and the code at once.
    pub tight: bool,
}

impl Media {
    pub fn now() -> Self {
        Media {
            touch: host::touch(),
            narrow: host::matches("(max-width: 760px)"),
            tight: host::matches("(max-width: 980px)"),
        }
    }
}

/// How much has changed in the working tree, for the code button.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Changes {
    pub files: u64,
    pub added: u64,
    pub removed: u64,
}

/// The code view, as the page shows it.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct ReviewView {
    /// Whether pullspace has been drawn: it's made the first time the code is shown.
    pub loaded: bool,
    /// Whether it has something to show.
    pub shown: bool,
    pub note: String,
    /// What the bar over it has picked: the working tree, a commit, two branches.
    pub picked: crate::review::Picked,
}

/// The artifacts gallery.
/// The commands palette the button beside the prompt opens.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Palette {
    pub open: bool,
    pub filter: String,
    /// The row the arrows are on, among those the filter leaves.
    pub at: usize,
}

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Gallery {
    pub open: bool,
    pub loading: bool,
    pub sessions: Vec<SavedSession>,
    pub query: String,
    /// The row shown, by its artifact's URL.
    pub at: Option<String>,
    /// On a phone, the artifact is shown instead of the list.
    pub viewing: bool,
}

/// One of the gallery's rows.
#[derive(Clone, PartialEq, Debug)]
pub enum GalleryRow {
    Group {
        name: String,
        when: String,
    },
    Item {
        url: String,
        title: String,
        file: String,
        modified: f64,
        current: bool,
    },
}

/// The model picker.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Picker {
    pub open: bool,
    pub loaded: bool,
    pub models: Vec<Model>,
    pub current: String,
    pub error: Option<String>,
    pub query: String,
    pub at: usize,
}

/// The backend picker: where the session's inference comes from. Opened by `/backend`
/// and the footer, and shown in a card above the prompt while there's none.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Backends {
    pub open: bool,
    /// The list has been asked for, and isn't to be asked for again until it's stale.
    pub requested: bool,
    pub loaded: bool,
    /// Some of the CLIs haven't said yet who's signed in: more rows may come.
    pub checking: bool,
    pub rows: Vec<BackendRow>,
    /// CLIs that couldn't be listed, and why.
    pub errors: Vec<String>,
}

/// `/mcp`: the Claude Code login's MCP servers, each on or off for tamale's runs.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct McpPanel {
    pub open: bool,
    pub loaded: bool,
    /// Whether the backend is Claude Code, the only one that uses MCP servers.
    pub available: bool,
    pub login: String,
    pub servers: Vec<McpRow>,
    /// `claude mcp list` is still connecting to them.
    pub checking: bool,
    /// Why there are no statuses.
    pub problem: Option<String>,
    /// What the last toggle did.
    pub note: Option<String>,
    pub error: Option<String>,
    /// The request that opened it, whose statuses come in a second reply.
    pub opened: Option<u64>,
}

/// One server in `/mcp`.
#[derive(Clone, PartialEq, Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct McpRow {
    pub name: String,
    pub scope: Option<String>,
    pub status: Option<String>,
    pub used: bool,
}

impl McpRow {
    /// Whether tamale can turn it on or off: the login has it, or it's listed.
    pub fn toggleable(&self) -> bool {
        self.scope.is_some() || self.used
    }
}

/// One row of the picker: a listed model, or an id typed that isn't listed.
#[derive(Clone, PartialEq, Debug)]
pub struct PickerRow {
    pub id: String,
    pub name: String,
    pub typed: bool,
}

/// Closing the session.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Ending {
    pub open: bool,
    /// Asked for while not connected: sent once there is a connection.
    pub due: bool,
    pub sent: bool,
}

/// Overlays the browser's Back button closes, innermost last.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layer {
    FullArtifact,
    Gallery,
    GalleryPane,
    Models,
    Backends,
    Kitchen,
    Mcp,
    /// A factory's dialogs: a ticket open for review, one being written, and its devs.
    Ticket,
    TicketEditor,
    /// The repository picker, over a ticket being written.
    RepoPicker,
    Devs,
    /// The factory's trash: tickets taken off the board.
    Trash,
    /// The calendars a factory's page shows meetings of.
    Calendars,
    /// A pull request, open over the inbox.
    Pull,
}

/// The connection's own state, which nothing draws.
#[derive(Default)]
pub struct ConnState {
    pub socket: Option<Rc<host::Socket>>,
    /// Counts connections, so a late event from an old one is known for what it is.
    pub generation: u64,
    pub handshake: Option<tamale_core::e2e::Handshake>,
    pub channel: Option<tamale_core::e2e::Channel>,
    pub retry: u32,
    /// The next attempt, while one is waiting: its number, to cancel it by.
    pub retry_due: Option<u64>,
    pub timers: u64,
    /// Shows a dropped connection, if it's still down by then: a blip shouldn't flash.
    pub down_due: Option<u64>,
    pub connected_at: f64,
    pub last_heard: f64,
    pub locked: bool,
    pub seq: u64,
    pub awaited: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    pub latest: HashMap<&'static str, u64>,
}

/// What the page remembers without drawing it.
#[derive(Default)]
pub struct Mem {
    pub history: Vec<String>,
    pub history_at: usize,
    pub draft: String,
    pub approval_at: f64,
    pub question_at: f64,
    pub run_since: Option<u64>,
    /// The view the code was last shown in, for ⌘B and /review to come back to.
    pub review_last: Option<View>,
    /// pullspace, once the code has been shown (see `review`).
    pub review_link: Option<pullspace::Link>,
    /// pullspace's questions waiting for a connection to ask them over.
    pub review_held: Vec<oneshot::Sender<()>>,
    /// When what's asked ahead of a press was last asked for, by what it is.
    pub asked: HashMap<&'static str, f64>,
    /// Files may have changed while the code was out of sight.
    pub review_stale: bool,
    /// The bar over the code picked something else to show, and its first changed file is
    /// still to open (see `review::Code::snapshot`).
    pub review_picked: bool,
    pub refresh: u64,
    pub toast: u64,
    /// The document at each artifact URL, once it came.
    pub artifact_sources: HashMap<String, String>,
    /// What's waiting for each artifact id.
    pub artifacts_due: HashMap<String, Vec<oneshot::Sender<String>>>,
    /// Each video's blob URL and type, by path, once it came.
    pub videos: HashMap<String, (String, String)>,
    pub kitchen_seen: HashMap<String, String>,
    pub layers: Vec<Layer>,
    pub chef_ready: bool,
    pub factory_ready: bool,
    /// Where each of a factory's tickets was when the board was last drawn.
    pub tickets_seen: HashMap<String, String>,
    /// The next entries to come are a connection's first.
    pub welcome: bool,
    /// What the host keeps of this session for the next time it's shown.
    pub kept: Option<Rc<RefCell<Kept>>>,
}

/// Everything the page knows about the session. It's `Copy`: every handle is a signal.
#[derive(Clone, Copy)]
pub struct App {
    /// Which session this is, of those the window has shown (see [`App::on_screen`]).
    session: u64,
    pub place: CopyValue<Place>,
    pub conn: CopyValue<ConnState>,
    pub mem: CopyValue<Mem>,
    pub host_events: CopyValue<Option<futures_channel::mpsc::UnboundedSender<host::HostEvent>>>,

    pub entries: Signal<Vec<Item>>,
    /// Which entry of the conversation `entries` starts at: what's before hasn't been
    /// asked for.
    pub base: Signal<usize>,
    /// The page before `base` has been asked for and isn't here yet.
    pub older: Signal<bool>,
    pub status: Signal<Option<Status>>,
    pub approval: Signal<Option<Approval>>,
    pub question: Signal<Option<Questions>>,
    pub answers: Signal<Vec<Draft>>,
    pub asking: Signal<usize>,
    pub kitchen: Signal<Option<Kitchen>>,
    pub chef: Signal<bool>,
    pub kitchen_open: Signal<bool>,
    pub kitchen_drawer: Signal<bool>,
    pub kitchen_changed: Signal<HashSet<String>>,
    /// A factory's board, and whether this session is one.
    pub factory: Signal<Option<Factory>>,
    pub is_factory: Signal<bool>,
    /// This machine's pull requests, whether this session keeps them, and what's open
    /// over them.
    pub prs: Signal<Option<wire::Prs>>,
    pub is_prs: Signal<bool>,
    pub inbox: Signal<crate::prs::InboxUi>,
    /// What's open over the board, and the tickets that just moved.
    pub board: Signal<BoardUi>,
    pub tickets_changed: Signal<HashSet<String>>,
    /// The board's tickets by their days, with the meetings beside them; and the calendars
    /// those are from, while they're open.
    pub calendar: Signal<CalendarUi>,
    pub calendars: Signal<Option<CalendarsUi>>,
    /// Where a dev is with its ticket, in a dev.
    pub dev: Signal<Option<Dev>>,
    pub conn_view: Signal<ConnView>,
    pub lock: Signal<Option<Lock>>,
    pub toast: Signal<Option<String>>,
    pub input: Signal<String>,
    pub slash_at: Signal<usize>,
    pub slash_hidden: Signal<bool>,
    /// The commands palette beside the prompt: open, what it's filtered by, and the row on.
    pub palette: Signal<Palette>,
    pub view: Signal<View>,
    pub review: Signal<ReviewView>,
    pub changes: Signal<Changes>,
    pub jump: Signal<bool>,
    /// Ticks each second while the agent works, for the elapsed times.
    pub tick: Signal<u64>,
    pub media: Signal<Media>,
    pub gallery: Signal<Gallery>,
    pub picker: Signal<Picker>,
    pub backends: Signal<Backends>,
    pub mcp: Signal<McpPanel>,
    pub ending: Signal<Ending>,
    pub help: Signal<bool>,
    /// The box open under the top bar, if one is.
    pub pop: Signal<Option<Pop>>,
    /// The artifact shown full screen, by its box's key.
    pub full: Signal<Option<String>>,
    /// A long run finished out of sight, and a card waits on the user out of sight.
    pub done_unseen: Signal<bool>,
    pub warn: Signal<bool>,
    pub chat_share: Signal<Option<f64>>,
    pub kitchen_width: Signal<Option<f64>>,
    pub art_width: Signal<Option<f64>>,
    /// In a factory's open ticket: the review's share of the width, beside the change.
    pub review_share: Signal<Option<f64>>,
    pub voice: Voice,
    /// The approval's reason box is open.
    pub denying: Signal<bool>,
    /// The seam being dragged.
    pub dragging: Signal<Option<Seam>>,
}

/// A small box that hangs under one of the top bar's controls. One at a time; Esc or a
/// press outside shuts it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pop {
    /// The effort levels, and the row the keys are on.
    Effort(usize),
    /// The session and your hub.
    Remote,
}

/// What the top bar's remote button says of a session, and what it offers.
#[derive(Clone, PartialEq, Debug)]
pub struct RemoteControl {
    /// `off`, `connecting` or `on`.
    pub state: &'static str,
    /// Whether the session has a hub key to connect with.
    pub key: bool,
    /// The hub, as it's named: `tamale-hub.com`. And its site, where keys are made.
    pub hub: String,
    pub site: String,
    /// The link that opens the session through the hub, while it's there.
    pub link: String,
    /// Whether this page itself is looking at the session through the hub: from there it's
    /// on, and can't be turned off, which would take the page away with it.
    pub through: bool,
    /// Why it stays on, for a session that others reach through the hub; else empty.
    pub stays: &'static str,
}

impl RemoteControl {
    pub fn on(&self) -> bool {
        self.state == "on"
    }

    /// Whether a press does it all: there's a key, and nothing to ask or show first.
    pub fn connects_at_once(&self) -> bool {
        self.state == "off" && self.key
    }

    pub fn title(&self) -> String {
        match self.state {
            "on" if self.through => format!("On your hub ({}): you're looking at it there", self.hub),
            "on" => format!("On your hub ({}): your other machines and phone can open it  /remote", self.hub),
            "connecting" => format!("Connecting to your hub ({})…", self.hub),
            _ if self.key => "Put this session on your hub, for your other machines and phone  /remote".into(),
            _ => "Remote: open this session from your other machines and phone (needs a hub key)  /remote".into(),
        }
    }
}

/// The remote button for a session saying `status`, looked at from a page whose hub is
/// `hub` and whose session id is `sid` (see [`Place`]). None where there's nothing to
/// show: the session is an older tamale, which doesn't say how it stands with a hub.
pub fn remote_control(status: &Status, hub: Option<&str>, sid: &str) -> Option<RemoteControl> {
    let name = |site: &str| {
        site.split_once("://")
            .map_or(site, |(_, rest)| rest)
            .trim_end_matches('/')
            .to_string()
    };
    if let Some(hub) = hub {
        let link = status
            .remote
            .as_ref()
            .map(|r| r.url.clone())
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| format!("{}/open/{sid}", hub.trim_end_matches('/')));
        return Some(RemoteControl {
            state: "on",
            key: true,
            hub: name(hub),
            site: hub.to_string(),
            link,
            through: true,
            stays: "",
        });
    }
    let remote = status.remote.as_ref()?;
    Some(RemoteControl {
        state: if remote.on() {
            "on"
        } else if remote.connecting() {
            "connecting"
        } else {
            "off"
        },
        key: remote.key,
        hub: name(&remote.site),
        site: remote.site.clone(),
        link: remote.url.clone(),
        through: false,
        stays: if status.chef {
            "A chef reaches your sessions through the hub, so it stays on it."
        } else if status.factory {
            "A factory reaches its devs on other machines through the hub, so it stays on it."
        } else if status.prs {
            "Your pull requests are there to be opened from your phone too, so they stay on your hub."
        } else if status.dev {
            "A dev's factory may reach it through the hub, so it stays on it."
        } else {
            ""
        },
    })
}

/// The row of `count` effort levels that `by` moves to from `at`, stopping at the ends.
pub fn effort_step(at: usize, by: isize, count: usize) -> usize {
    (at as isize + by).clamp(0, count.saturating_sub(1) as isize) as usize
}

/// The seams between panes, which drag to resize them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seam {
    /// Between the chat and the code: the chat's share of the width.
    Chat,
    /// Before a chef's kitchen: its width.
    Kitchen,
    /// In the artifacts gallery, between the list and the artifact: the list's width.
    Art,
    /// In a factory's open ticket, between the review and the change: the review's share
    /// of the width.
    Review,
}

impl App {
    /// The session's state, owned by the component that calls this: what it starts, and
    /// every signal here, goes when that component does.
    pub fn new() -> App {
        let session = SESSIONS.get() + 1;
        SESSIONS.set(session);
        SESSION.set(Some((dioxus::core::current_scope_id(), session)));
        let place = host::place();
        let mut mem = Mem::default();
        mem.history = host::store_get("history")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        mem.history_at = mem.history.len();
        let review_full = host::store_get("reviewFull")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        mem.review_last = Some(if review_full { View::Code } else { View::Split });
        // What this session showed the last time it was on screen, to start from.
        let kept = host::kept::<RefCell<Kept>>(&place.ws_url).unwrap_or_else(|| {
            let kept = Rc::new(RefCell::new(Kept::default()));
            host::keep(&place.ws_url, kept.clone());
            kept
        });
        let (base, entries) = {
            let kept = kept.borrow();
            mem.artifact_sources = kept.artifacts.clone();
            (kept.base, kept.entries.clone())
        };
        mem.kept = Some(kept);
        let share = |key| host::store_get(key).and_then(|v| v.as_f64());
        App {
            session,
            place: CopyValue::new(place),
            conn: CopyValue::new(ConnState::default()),
            mem: CopyValue::new(mem),
            host_events: CopyValue::new(None),
            entries: Signal::new(entries),
            base: Signal::new(base),
            older: Signal::new(false),
            status: Signal::new(None),
            approval: Signal::new(None),
            question: Signal::new(None),
            answers: Signal::new(Vec::new()),
            asking: Signal::new(0),
            kitchen: Signal::new(None),
            chef: Signal::new(false),
            kitchen_open: Signal::new(false),
            kitchen_drawer: Signal::new(false),
            kitchen_changed: Signal::new(HashSet::new()),
            factory: Signal::new(None),
            is_factory: Signal::new(false),
            prs: Signal::new(None),
            is_prs: Signal::new(false),
            inbox: Signal::new(Default::default()),
            board: Signal::new(BoardUi::default()),
            tickets_changed: Signal::new(HashSet::new()),
            calendar: Signal::new(CalendarUi::default()),
            calendars: Signal::new(None),
            dev: Signal::new(None),
            conn_view: Signal::new(ConnView {
                kind: "",
                title: "Connecting…".into(),
            }),
            lock: Signal::new(None),
            toast: Signal::new(None),
            input: Signal::new(String::new()),
            slash_at: Signal::new(0),
            slash_hidden: Signal::new(false),
            palette: Signal::new(Palette::default()),
            view: Signal::new(View::Chat),
            review: Signal::new(ReviewView {
                note: "Opening the code…".into(),
                ..Default::default()
            }),
            changes: Signal::new(Changes::default()),
            jump: Signal::new(false),
            tick: Signal::new(0),
            media: Signal::new(Media::now()),
            gallery: Signal::new(Gallery::default()),
            picker: Signal::new(Picker::default()),
            backends: Signal::new(Backends::default()),
            mcp: Signal::new(McpPanel::default()),
            ending: Signal::new(Ending::default()),
            help: Signal::new(false),
            pop: Signal::new(None),
            full: Signal::new(None),
            done_unseen: Signal::new(false),
            warn: Signal::new(false),
            chat_share: Signal::new(share("chatShare")),
            kitchen_width: Signal::new(share("kitchenWidth")),
            art_width: Signal::new(share("artListWidth")),
            review_share: Signal::new(share("reviewShare")),
            voice: Voice::new(),
            denying: Signal::new(false),
            dragging: Signal::new(None),
        }
    }

    /// The session is leaving the screen (in the desktop app, for its list of sessions):
    /// nothing of it is to run after this.
    pub fn leave(mut self) {
        self.voice.close();
        self.conn.write().locked = true;
        if self.on_screen() {
            SESSION.set(None);
        }
    }

    /// Whether this is still the session on screen. What outlives a session's own tasks
    /// and holds this (pullspace keeps reading for a while after its view has gone) asks
    /// before touching anything here: once the session has left, its state is gone.
    pub fn on_screen(&self) -> bool {
        SESSION
            .get()
            .is_some_and(|(_, session)| session == self.session)
    }

    pub fn e2e(&self) -> bool {
        self.place.read().e2e.is_some()
    }

    pub fn is_chef(&self) -> bool {
        *self.chef.peek()
    }

    pub fn is_factory(&self) -> bool {
        *self.is_factory.peek()
    }

    pub fn is_prs(&self) -> bool {
        *self.is_prs.peek()
    }

    /// Whether the session works in a repository, whose code the page can show: a chef
    /// looks after sessions, a factory after tickets, and an inbox after pull requests.
    pub fn has_code(&self) -> bool {
        !self.is_chef() && !self.is_factory() && !self.is_prs()
    }

    pub fn running(&self) -> bool {
        self.status.peek().as_ref().is_some_and(|s| s.running)
    }

    // ------------------------------------------------------------ toasts and the title

    /// Says `text` for a while: above the prompt, and over the code when that has the page.
    pub fn toast(mut self, text: impl Into<String>, ms: u64) {
        let generation = {
            let mut mem = self.mem.write();
            mem.toast += 1;
            mem.toast
        };
        self.toast.set(Some(text.into()));
        spawn_session(async move {
            host::sleep(ms).await;
            if self.mem.read().toast == generation {
                self.toast.set(None);
            }
        });
    }

    pub fn copy(mut self, text: String, what: &'static str) {
        spawn_session(async move {
            if host::copy_text(&text).await {
                self.toast(what, 1800);
            } else {
                self.toast("The browser blocked the clipboard.", 5000);
            }
        });
    }

    /// The tab's title: the project (or chef), marked while the agent works, when a long run
    /// finished out of sight, and when a card waits out of sight.
    pub fn update_title(&self) {
        let status = self.status.peek();
        let name = match status.as_ref() {
            Some(s) if s.chef => "chef".to_string(),
            Some(s) if s.factory => "factory".to_string(),
            Some(s) if s.prs => "pull requests".to_string(),
            Some(s) => s.project.clone(),
            None => String::new(),
        };
        let running = status.as_ref().is_some_and(|s| s.running);
        let mark = if *self.warn.peek() {
            "⚠ "
        } else if running {
            "● "
        } else if *self.done_unseen.peek() {
            "✓ "
        } else {
            ""
        };
        host::set_title(&if name.is_empty() {
            "tamale".to_string()
        } else {
            format!("{mark}{name} · tamale")
        });
    }

    // ------------------------------------------------------------ messages

    pub fn on_message(mut self, m: Value) {
        // The welcome's first message: drawn by the time it's painted.
        host::shown();
        let seq = m.get("seq").and_then(Value::as_u64);
        if let Some(seq) = seq {
            let waiting = self.conn.write().awaited.remove(&seq);
            if let Some(done) = waiting {
                let _ = done.send(Ok(m));
                return;
            }
        }
        let latest = |kind: &str| self.conn.read().latest.get(kind).copied();
        match m.get("t").and_then(Value::as_str).unwrap_or("") {
            "entries" => {
                let from = m.get("from").and_then(Value::as_u64).unwrap_or(0) as usize;
                self.apply_entries(from, wire::entries(m.get("items")));
            }
            "older" => {
                let at = |key: &str| m.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
                self.apply_older(at("before"), at("from"), wire::entries(m.get("items")));
            }
            "status" => {
                if let Some(status) = wire::read_opt(m.get("status")) {
                    self.apply_status(status);
                }
            }
            "approval" => self.apply_approval(wire::read_opt(m.get("approval"))),
            "question" => self.apply_question(wire::read_opt(m.get("question"))),
            "roots" => {
                self.ask_changes();
                self.review_changed();
            }
            // `/factory`, `/dev` or `/chef` typed here led to another session, which a
            // terminal would switch to: so does a window that shows more than one.
            "goto" => {
                let id = m["id"].as_u64().unwrap_or(0) as u32;
                if id > 0 && !host::go_to_session(id) {
                    self.toast(
                        format!("That's session {id} on its machine: `tamale web {id}` there prints its page's address, and your hub lists it."),
                        9000,
                    );
                }
            }
            "diff_stat" => {
                if seq.is_some() && seq == latest("diff_stat") {
                    let n = |k: &str| m.get(k).and_then(Value::as_u64).unwrap_or(0);
                    self.changes.set(Changes {
                        files: n("files"),
                        added: n("added"),
                        removed: n("removed"),
                    });
                }
            }
            "artifacts" => {
                if seq.is_some() && seq == latest("artifacts") {
                    let sessions: Vec<SavedSession> = wire::read(m.get("sessions"));
                    self.apply_gallery(sessions);
                }
            }
            "artifact" => self.on_artifact(&m),
            "kitchen" => {
                if let Some(kitchen) = wire::read_opt::<Kitchen>(m.get("kitchen")) {
                    self.apply_kitchen(kitchen);
                }
            }
            "factory" => {
                if let Some(factory) = wire::read_opt::<Factory>(m.get("factory")) {
                    self.apply_factory(factory);
                }
            }
            "prs" => {
                if let Some(prs) = wire::read_opt::<wire::Prs>(m.get("prs")) {
                    self.apply_prs(prs);
                }
            }
            "dev" => {
                if let Some(dev) = wire::read_opt::<Dev>(m.get("dev")) {
                    self.apply_dev(dev);
                }
            }
            "mcp" => self.on_mcp(&m, seq, latest("mcp")),
            "backends" => {
                if seq.is_some() && seq == latest("backends") {
                    let mut backends = self.backends.write();
                    backends.rows = wire::read(m.get("rows"));
                    backends.errors = wire::read(m.get("errors"));
                    backends.checking = m["checking"].as_bool().unwrap_or(false);
                    backends.loaded = true;
                }
            }
            "models" => {
                if seq.is_some() && seq == latest("models") {
                    self.apply_models(&m);
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ the chat

    pub fn near_bottom(&self) -> bool {
        host::near_bottom(SCROLLER, 80.0)
    }

    /// Scrolls to the end once what's changing is drawn, if `stick`.
    pub fn stick(mut self, stick: bool) {
        if !stick {
            return;
        }
        spawn_session(async move {
            host::next_frame().await;
            host::scroll_to_bottom(SCROLLER, false);
        });
    }

    pub fn scroll_to_bottom(mut self, smooth: bool) {
        spawn_session(async move {
            host::next_frame().await;
            host::scroll_to_bottom(SCROLLER, smooth);
        });
    }

    fn apply_entries(mut self, from: usize, items: Vec<Entry>) {
        let stick = self.near_bottom();
        let tool_done = items.iter().any(|e| {
            matches!(
                e,
                Entry::Tool {
                    output: Some(_),
                    ..
                }
            )
        });
        let first = std::mem::take(&mut self.mem.write().welcome);
        let (base, held) = (*self.base.peek(), self.entries.peek().len());
        let joined = joins(from, items.len(), base, held, first);
        if joined.is_none() {
            // What's here isn't the history any more: this is, from where it starts.
            self.entries.write().clear();
            self.base.set(from);
            self.older.set(false);
        }
        let from = joined.unwrap_or(0);
        {
            let mut entries = self.entries.write();
            // Entries that are the same as before stay the same: only what changed redraws.
            let mut kept = from;
            let fresh: Vec<Item> = items
                .into_iter()
                .enumerate()
                .map(|(k, e)| match entries.get(from + k) {
                    Some(old) if *old.0 == e && kept == from + k => {
                        kept += 1;
                        old.clone()
                    }
                    _ => Item(Rc::new(e)),
                })
                .collect();
            entries.truncate(from);
            entries.extend(fresh);
        }
        self.keep();
        // A history that's new here starts at its end.
        self.stick(stick || joined.is_none());
        if tool_done {
            self.after_tool_result();
        }
    }

    /// Asks for the page of the conversation before what's here: it's scrolled back to, or
    /// asked for. One at a time; nothing while there's no connection to ask over.
    pub fn load_older(mut self) {
        let base = *self.base.peek();
        if base == 0 || *self.older.peek() {
            return;
        }
        if self.send(json!({ "t": "older", "before": base }), true) {
            self.older.set(true);
        }
    }

    /// The page before what's here came. It says which `before` it answers: one for a
    /// history that has since been replaced is dropped.
    fn apply_older(mut self, before: usize, from: usize, items: Vec<Entry>) {
        if before != *self.base.peek() {
            return;
        }
        self.older.set(false);
        if items.is_empty() || from >= before {
            return;
        }
        // What's on screen stays where it is while this goes in above it.
        host::keep_place(SCROLLER);
        {
            let mut entries = self.entries.write();
            let mut all: Vec<Item> = items.into_iter().map(|e| Item(Rc::new(e))).collect();
            all.append(&mut entries);
            *entries = all;
        }
        self.base.set(from);
        self.keep();
    }

    /// Leaves the end of the conversation where the host keeps it for the next time this
    /// session is shown.
    fn keep(&self) {
        let Some(kept) = self.mem.read().kept.clone() else {
            return;
        };
        let entries = self.entries.peek();
        let skip = entries.len().saturating_sub(KEPT);
        let mut kept = kept.borrow_mut();
        kept.base = *self.base.peek() + skip;
        kept.entries = entries[skip..].to_vec();
    }

    fn apply_status(mut self, s: Status) {
        let was_running = self.running();
        if s.chef {
            self.set_up_chef();
        }
        if s.factory {
            self.set_up_factory();
        }
        if s.prs {
            self.set_up_prs();
        }
        if s.dev {
            host::body_class("dev", true);
        }
        let now = host::now_ms() / 1000.0;
        let run_since = self.mem.read().run_since;
        // A long run that finished while you were away says so in the tab until you look.
        let ran_long =
            was_running && !s.running && run_since.is_some_and(|since| now - since as f64 >= 60.0);
        if ran_long && !host::has_focus() {
            self.done_unseen.set(true);
        }
        if s.running {
            self.done_unseen.set(false);
        }
        self.mem.write().run_since = if s.running { s.since } else { None };
        let stick = self.near_bottom();
        let running = s.running;
        self.status.set(Some(s));
        self.update_title();
        self.stick(stick);
        // The agent may have changed files while it ran.
        if was_running && !running {
            self.after_tool_result();
            self.voice.turn_ended(self);
        }
    }

    fn apply_approval(mut self, a: Option<Approval>) {
        let had = self.approval.peek().is_some();
        let stick = self.near_bottom();
        match &a {
            None => {
                if had {
                    self.warn.set(false);
                    self.voice.answered(self, "approval");
                }
            }
            Some(a) => {
                self.mem.write().approval_at = host::now_ms();
                if !had {
                    self.show_chat();
                    self.voice.approval(self, a);
                }
                if !host::has_focus() {
                    self.warn.set(true);
                }
            }
        }
        self.approval.set(a);
        self.update_title();
        self.stick(stick);
    }

    fn apply_question(mut self, q: Option<Questions>) {
        let had = self.question.peek().clone();
        // A resync sends the same questions again; keep what's been picked.
        if q.is_some() && had.is_some() && q == had {
            return;
        }
        let stick = self.near_bottom();
        match &q {
            None => {
                if had.is_some() {
                    self.warn.set(false);
                    self.voice.answered(self, "question");
                }
            }
            Some(q) => {
                self.voice.questions(self, q);
                self.mem.write().question_at = host::now_ms();
                self.show_chat();
                self.answers.set(vec![Draft::default(); q.questions.len()]);
                self.asking.set(0);
                if !host::has_focus() {
                    self.warn.set(true);
                }
            }
        }
        self.question.set(q);
        self.update_title();
        self.stick(stick);
    }

    /// The window got the focus: what happened out of sight has been seen.
    pub fn focused(mut self) {
        if *self.done_unseen.peek() {
            self.done_unseen.set(false);
        }
        if *self.warn.peek() {
            self.warn.set(false);
        }
        self.update_title();
    }

    pub fn approve(mut self, choice: &str, reason: Option<String>) {
        let mut message = json!({ "t": "approve", "choice": choice });
        if let Some(reason) = reason.filter(|r| !r.trim().is_empty()) {
            message["reason"] = json!(reason);
        }
        self.send(message, false);
    }

    pub fn choose_option(mut self, row: usize) {
        let Some(set) = self.question.peek().clone() else {
            return;
        };
        let at = *self.asking.peek();
        let Some(q) = set.questions.get(at) else {
            return;
        };
        let Some(label) = q.options.get(row).map(|o| o.label.clone()) else {
            return;
        };
        let mut answers = self.answers.write();
        let Some(a) = answers.get_mut(at) else { return };
        if q.multi_select {
            if a.chosen.contains(&label) {
                a.chosen.retain(|l| l != &label);
            } else {
                a.chosen.push(label);
            }
            // Keep the options' order.
            let order: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
            a.chosen.sort_by_key(|l| order.iter().position(|o| o == l));
        } else {
            a.chosen = vec![label];
            a.other.clear();
        }
    }

    pub fn go_question(mut self, i: isize) {
        let count = self
            .question
            .peek()
            .as_ref()
            .map_or(0, |q| q.questions.len());
        if count == 0 {
            return;
        }
        self.asking.set(i.clamp(0, count as isize - 1) as usize);
    }

    /// Moves on once the shown question is answered; from the last, sends them all.
    pub fn next_question(mut self) {
        let Some(set) = self.question.peek().clone() else {
            return;
        };
        let at = *self.asking.peek();
        let answers = self.answers.peek().clone();
        if !answers.get(at).is_some_and(Draft::answered) {
            return;
        }
        if at + 1 < set.questions.len() {
            return self.go_question(at as isize + 1);
        }
        if let Some(missing) = answers.iter().position(|a| !a.answered()) {
            return self.go_question(missing as isize);
        }
        let answers: Vec<wire::Answer> = answers
            .into_iter()
            .map(|a| wire::Answer {
                chosen: a.chosen,
                other: Some(a.other.trim().to_string()).filter(|o| !o.is_empty()),
            })
            .collect();
        self.send(json!({ "t": "answer", "answers": answers }), false);
    }

    // ------------------------------------------------------------ the composer

    /// Sets the prompt to `text`, the caret at its end, ready to type.
    pub fn set_input(mut self, text: impl Into<String>) {
        let text = text.into();
        host::set_value(PROMPT, &text);
        self.input.set(text);
        self.slash_at.set(0);
        self.slash_hidden.set(false);
        host::autosize(PROMPT);
        host::focus(PROMPT);
        host::set_caret(PROMPT, None);
    }

    /// Focuses the prompt, except on touch screens, where that would pop up the keyboard.
    pub fn focus_prompt(&self) {
        if !self.media.peek().touch {
            host::focus(PROMPT);
        }
    }

    pub fn submit(mut self) {
        let text = self.input.peek().trim().to_string();
        if text.is_empty() {
            return;
        }
        {
            let mut mem = self.mem.write();
            if mem.history.last() != Some(&text) {
                mem.history.push(text.clone());
                if mem.history.len() > 200 {
                    mem.history.remove(0);
                }
                host::store_set("history", &json!(mem.history));
            }
            mem.history_at = mem.history.len();
            mem.draft.clear();
        }
        if text.starts_with('/') && self.run_local(&text) {
            self.set_input("");
            return;
        }
        if self.send(json!({ "t": "send", "text": text }), false) {
            self.set_input("");
            // Put the keyboard away so the reply has the screen.
            if self.media.peek().touch {
                host::blur(PROMPT);
            }
            self.scroll_to_bottom(true);
        }
    }

    /// Sends `text` as a prompt straight away, as if typed and sent.
    pub fn ask(mut self, text: &str) {
        self.set_input(text);
        self.submit();
    }

    /// Adds `text` to the prompt on a paragraph of its own, ready for a question.
    pub fn append_to_input(mut self, text: &str) {
        let mut value = self.input.peek().clone();
        if !value.trim().is_empty() && !value.ends_with("\n\n") {
            value.push_str(if value.ends_with('\n') { "\n" } else { "\n\n" });
        }
        value.push_str(text);
        self.set_input(value);
    }

    /// An earlier prompt (`back`) or a later one, as ↑ and ↓ recall them.
    pub fn recall(mut self, back: bool) -> bool {
        let value = self.input.peek().clone();
        let text = {
            let mut mem = self.mem.write();
            if back {
                if mem.history_at == 0 {
                    return false;
                }
                if mem.history_at == mem.history.len() {
                    mem.draft = value;
                }
                mem.history_at -= 1;
                mem.history[mem.history_at].clone()
            } else {
                if mem.history_at >= mem.history.len() {
                    return false;
                }
                mem.history_at += 1;
                if mem.history_at == mem.history.len() {
                    mem.draft.clone()
                } else {
                    mem.history[mem.history_at].clone()
                }
            }
        };
        self.set_input(text);
        true
    }

    /// Commands that run in the page. True if `text` was one.
    pub fn run_local(mut self, text: &str) -> bool {
        let name = text.split_whitespace().next().unwrap_or("");
        let arg = text[name.len()..].trim();
        match name {
            // pullspace is the page's code browser and diff viewer, so these open it too.
            "/review" | "/code" | "/browse" | "/diff" | "/files" => {
                if arg.is_empty() {
                    self.toggle_review();
                } else {
                    let (path, line) = html::file_path(arg).unwrap_or((arg.to_string(), None));
                    self.open_in_code(&path, line, false);
                }
                true
            }
            "/help" => {
                let mut help = self.help;
                help.set(true);
                true
            }
            "/quit" | "/exit" => {
                self.open_end_dialog();
                true
            }
            "/artifacts" => {
                self.open_gallery();
                true
            }
            "/learn" | "/lesson" | "/teach" => {
                let text = if arg.is_empty() {
                    LESSON_PROMPT.to_string()
                } else {
                    format!(
                        "Teach me this from the ground up, as a lesson I can check my understanding in: {arg}"
                    )
                };
                if self.send(json!({ "t": "send", "text": text }), false) {
                    self.scroll_to_bottom(true);
                }
                true
            }
            "/video" | "/manim" => {
                let text = if arg.is_empty() {
                    VIDEO_PROMPT.to_string()
                } else {
                    format!("Make an animated video with Manim of: {arg}")
                };
                if self.send(json!({ "t": "send", "text": text }), false) {
                    self.scroll_to_bottom(true);
                }
                true
            }
            "/voice" | "/gemini" => {
                self.voice.start(self, None, host::Audio::new());
                true
            }
            "/model" | "/models" if arg.is_empty() => {
                self.open_models();
                true
            }
            "/backend" | "/backends" if arg.is_empty() => {
                self.open_backends();
                true
            }
            "/mcp" => {
                self.open_mcp();
                true
            }
            // Alone, it's a directory to browse for, as the terminal's does.
            "/add-dir" if arg.is_empty() => {
                self.open_scope_picker();
                true
            }
            _ => {
                let always = ["/rewind", "/login", "/paste", "/browser"].contains(&name);
                match terminal_only(name) {
                    Some(note) if arg.is_empty() || always => {
                        self.toast(note, 7000);
                        true
                    }
                    _ => false,
                }
            }
        }
    }

    /// After the agent ran a tool: files may have changed.
    pub fn after_tool_result(mut self) {
        let generation = {
            let mut mem = self.mem.write();
            mem.refresh += 1;
            mem.refresh
        };
        spawn_session(async move {
            host::sleep(400).await;
            if self.mem.read().refresh == generation {
                self.ask_changes();
                self.review_changed();
            }
        });
    }

    // ------------------------------------------------------------ the chef

    fn set_up_chef(mut self) {
        if self.mem.read().chef_ready {
            return;
        }
        self.mem.write().chef_ready = true;
        self.chef.set(true);
        host::body_class("chef", true);
        // A chef has sessions to look after, not a repository to read.
        self.set_view(View::Chat, false);
        host::theme_color("#1f1a12");
        self.kitchen_open.set(!self.media.peek().narrow);
    }

    fn apply_kitchen(mut self, k: Kitchen) {
        let mut seen = HashMap::new();
        let mut changed = HashSet::new();
        {
            let mem = self.mem.read();
            for s in &k.sessions {
                // A factory's card flashes, too, when a ticket comes up for review.
                let review = s.factory.as_ref().map_or(0, |f| f.review);
                seen.insert(s.id.clone(), format!("{}/{review}", s.state));
                if !mem.kitchen_seen.is_empty() && mem.kitchen_seen.get(&s.id) != seen.get(&s.id) {
                    changed.insert(s.id.clone());
                }
            }
        }
        if !k.sessions.is_empty() {
            self.mem.write().kitchen_seen = seen;
        }
        self.kitchen_changed.set(changed);
        self.kitchen.set(Some(k));
    }

    pub fn toggle_kitchen(mut self) {
        if !self.media.peek().narrow {
            // Wide enough to sit beside the chat: the button shows or hides it.
            let open = *self.kitchen_open.peek();
            self.kitchen_open.set(!open);
        } else if !*self.kitchen_open.peek() {
            self.kitchen_open.set(true);
            self.kitchen_drawer.set(true);
            self.push_layer(Layer::Kitchen);
        } else {
            self.close_kitchen();
        }
    }

    pub fn close_kitchen(mut self) {
        self.kitchen_open.set(false);
        self.kitchen_drawer.set(false);
        self.drop_layer(Layer::Kitchen);
    }

    // ------------------------------------------------------------ layers

    pub fn push_layer(mut self, layer: Layer) {
        self.mem.write().layers.push(layer);
        self.sync_history();
    }

    /// Forgets `layer` when its overlay is closed some other way, rewinding its entry.
    pub fn drop_layer(mut self, layer: Layer) {
        let dropped = {
            let mut mem = self.mem.write();
            match mem.layers.iter().rposition(|l| *l == layer) {
                Some(at) => {
                    mem.layers.remove(at);
                    true
                }
                None => false,
            }
        };
        if dropped {
            self.sync_history();
        }
    }

    /// Brings the history entries in line with the open layers once the current change is
    /// done, so closing one overlay and opening another reuses the entry rather than racing
    /// Back (which is asynchronous) against a push.
    fn sync_history(mut self) {
        spawn_session(async move {
            let n = self.mem.read().layers.len();
            host::sync_history(n);
        });
    }

    /// The browser's Back: closes the innermost overlay.
    pub fn back(mut self) {
        let layer = self.mem.write().layers.pop();
        match layer {
            Some(Layer::FullArtifact) => self.close_full(),
            Some(Layer::Gallery) => self.close_gallery(),
            Some(Layer::GalleryPane) => self.close_gallery_pane(),
            Some(Layer::Models) => self.close_models(),
            Some(Layer::Backends) => self.close_backends(),
            Some(Layer::Kitchen) => self.close_kitchen(),
            Some(Layer::Mcp) => self.close_mcp(),
            Some(Layer::Ticket) => self.close_ticket(),
            Some(Layer::TicketEditor) => self.close_editor(),
            Some(Layer::RepoPicker) => self.close_repo_picker(),
            Some(Layer::Devs) => self.close_devs(),
            Some(Layer::Trash) => self.close_trash(),
            Some(Layer::Calendars) => self.close_calendars(),
            Some(Layer::Pull) => self.close_pull(),
            None => {}
        }
    }

    // ------------------------------------------------------------ artifacts

    pub fn open_full(mut self, key: String) {
        if self.full.peek().as_deref() == Some(&key) {
            return;
        }
        self.close_full();
        self.full.set(Some(key));
        host::body_class("artifact-open", true);
        self.push_layer(Layer::FullArtifact);
    }

    pub fn close_full(mut self) {
        if self.full.peek().is_none() {
            return;
        }
        self.full.set(None);
        host::body_class("artifact-open", false);
        self.drop_layer(Layer::FullArtifact);
    }

    /// Whether the artifact at `url` is in the conversation on screen.
    pub fn artifact_in_chat(&self, url: &str) -> bool {
        let marked = format!("data-src=\"{url}\"");
        self.entries
            .peek()
            .iter()
            .any(|item| matches!(&*item.0, Entry::Assistant { html, .. } if html.contains(&marked)))
    }

    /// Whether an artifact can be opened at its own URL: not through a hub on an encrypted
    /// session, which won't pass it.
    pub fn artifact_urls(&self) -> bool {
        !self.e2e()
    }

    /// The document of the artifact at `url` (`/artifact/<id>`), asked of tamale over the
    /// socket.
    pub async fn artifact_source(mut self, url: String) -> String {
        if let Some(source) = self.mem.read().artifact_sources.get(&url) {
            return source.clone();
        }
        let id = url.trim_start_matches("/artifact/").to_string();
        let (tx, rx) = oneshot::channel();
        let first = {
            let mut mem = self.mem.write();
            let due = mem.artifacts_due.entry(id.clone()).or_default();
            due.push(tx);
            due.len() == 1
        };
        if first {
            // The document alone: this page draws it (no `html` page for a web view).
            self.send(json!({ "t": "artifact", "id": id, "page": false }), true);
        }
        rx.await.unwrap_or_default()
    }

    fn on_artifact(mut self, m: &Value) {
        let id = m
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let source = m.get("source").and_then(Value::as_str).map(str::to_string);
        let url = format!("/artifact/{id}");
        let got = source.clone().unwrap_or_else(|| {
            "root = Callout(\"neutral\", \"No such artifact\", \"It may be from an earlier run.\")"
                .into()
        });
        let waiting = {
            let mut mem = self.mem.write();
            if source.is_some() {
                if let Some(kept) = &mem.kept {
                    kept.borrow_mut().artifacts.insert(url.clone(), got.clone());
                }
                mem.artifact_sources.insert(url, got.clone());
            }
            mem.artifacts_due.remove(&id).unwrap_or_default()
        };
        for tx in waiting {
            let _ = tx.send(got.clone());
        }
    }

    pub fn open_artifact_tab(self, url: &str) {
        let base = self.place.read().base.clone();
        if !host::open_tab(&format!("{base}{url}")) {
            self.toast("The browser blocked opening a new tab.", 5000);
        }
    }

    /// Saves the artifact's document, as written.
    pub fn save_artifact(self, url: String, title: String) {
        spawn_session(async move {
            let source = self.artifact_source(url).await;
            host::download(
                &format!("{}.openui", html::slug(&title)),
                source.as_bytes(),
                "text/plain",
            );
        });
    }

    /// A video's blob URL and type, asked of tamale once.
    pub async fn video(self, path: String) -> Result<(String, String), String> {
        self.file("video", path).await
    }

    /// The same for what an artifact shows, which may be a screenshot.
    pub async fn media(self, path: String) -> Result<(String, String), String> {
        self.file("media", path).await
    }

    /// The file at `path` on the session's machine, as a blob URL and its type: asked of
    /// tamale once, as a `video` or as `media` (which a picture is too).
    async fn file(mut self, kind: &'static str, path: String) -> Result<(String, String), String> {
        if let Some(got) = self.mem.read().videos.get(&path) {
            return Ok(got.clone());
        }
        let m = self
            .request_reply(kind, json!({ "path": path }), 180_000)
            .await?;
        if let Some(error) = m.get("error").and_then(Value::as_str) {
            return Err(error.to_string());
        }
        let mime = m
            .get("mime")
            .and_then(Value::as_str)
            .unwrap_or("video/mp4")
            .to_string();
        let data = m
            .get("data")
            .and_then(Value::as_str)
            .and_then(tamale_core::e2e::decode)
            .unwrap_or_default();
        let url = host::blob_url(&data, &mime).ok_or("Couldn't show that here.")?;
        self.mem
            .write()
            .videos
            .insert(path, (url.clone(), mime.clone()));
        Ok((url, mime))
    }

    // ------------------------------------------------------------ the gallery

    pub fn open_gallery(mut self) {
        if self.gallery.peek().open {
            return;
        }
        self.close_full();
        {
            let mut g = self.gallery.write();
            g.open = true;
            // What it listed the last time stays while it's asked again.
            g.loading = g.sessions.is_empty();
            g.query.clear();
            g.viewing = false;
        }
        self.request("artifacts", json!({}), "artifacts");
        if !self.media.peek().touch {
            spawn_session(async move {
                host::next_frame().await;
                host::focus("art-find");
            });
        }
        self.push_layer(Layer::Gallery);
    }

    pub fn close_gallery(mut self) {
        if !self.gallery.peek().open {
            return;
        }
        // Back from an artifact on a phone returns to the list first.
        if self.gallery.peek().viewing {
            self.drop_layer(Layer::GalleryPane);
        }
        {
            let mut g = self.gallery.write();
            g.open = false;
            g.viewing = false;
            g.at = None;
        }
        self.drop_layer(Layer::Gallery);
        self.focus_prompt();
    }

    pub fn close_gallery_pane(mut self) {
        if !self.gallery.peek().viewing {
            return;
        }
        self.gallery.write().viewing = false;
        self.drop_layer(Layer::GalleryPane);
    }

    fn apply_gallery(mut self, sessions: Vec<SavedSession>) {
        {
            let mut g = self.gallery.write();
            g.sessions = sessions;
            g.loading = false;
        }
        self.reselect_gallery();
    }

    /// After the list or its filter changed: the artifact shown, if it's still listed, else
    /// the first (except on a phone, which shows the list first).
    pub fn reselect_gallery(mut self) {
        let rows = gallery_rows(&self.gallery.peek());
        let items: Vec<&GalleryRow> = rows
            .iter()
            .filter(|r| matches!(r, GalleryRow::Item { .. }))
            .collect();
        let at = self.gallery.peek().at.clone();
        let still = at.as_ref().is_some_and(|at| {
            items
                .iter()
                .any(|r| matches!(r, GalleryRow::Item { url, .. } if url == at))
        });
        if !still {
            let first = items.first().and_then(|r| match r {
                GalleryRow::Item { url, .. } => Some(url.clone()),
                _ => None,
            });
            self.gallery.write().at = if self.media.peek().narrow {
                None
            } else {
                first
            };
        }
    }

    pub fn select_gallery(mut self, url: String, tapped: bool) {
        self.gallery.write().at = Some(url.clone());
        host::scroll_into_view(&format!("art-{}", html::hash(&url)), false);
        if tapped && self.media.peek().narrow && !self.gallery.peek().viewing {
            self.gallery.write().viewing = true;
            self.push_layer(Layer::GalleryPane);
        }
    }

    pub fn step_gallery(mut self, by: isize) {
        let rows = gallery_rows(&self.gallery.peek());
        let urls: Vec<String> = rows
            .into_iter()
            .filter_map(|r| match r {
                GalleryRow::Item { url, .. } => Some(url),
                _ => None,
            })
            .collect();
        if urls.is_empty() {
            return;
        }
        let at = self.gallery.peek().at.clone();
        let now = at
            .and_then(|at| urls.iter().position(|u| *u == at))
            .map_or(-1, |i| i as isize);
        let next = (now + by).clamp(0, urls.len() as isize - 1) as usize;
        self.select_gallery(urls[next].clone(), false);
    }

    // ------------------------------------------------------------ /mcp

    pub fn open_mcp(mut self) {
        if self.mcp.peek().open {
            return;
        }
        let seq = self.request("mcp", json!({}), "mcp");
        self.mcp.set(McpPanel {
            open: true,
            opened: Some(seq),
            ..McpPanel::default()
        });
        self.push_layer(Layer::Mcp);
    }

    pub fn close_mcp(mut self) {
        if !self.mcp.peek().open {
            return;
        }
        self.mcp.write().open = false;
        self.drop_layer(Layer::Mcp);
        self.focus_prompt();
    }

    /// Turns a server on or off for tamale's runs; tamale saves it and replies with the rows.
    pub fn toggle_mcp(self, name: String) {
        self.request("mcp", json!({ "toggle": name }), "mcp");
    }

    /// The servers. The newest request's reply replaces the rows; the statuses from the
    /// check `open_mcp` started may come after a toggle's, and then only fill in statuses.
    fn on_mcp(mut self, m: &Value, seq: Option<u64>, latest: Option<u64>) {
        let mut panel = self.mcp.write();
        let fresh = seq.is_some() && seq == latest;
        let checked = seq.is_some() && seq == panel.opened;
        if !panel.open || !(fresh || checked) {
            return;
        }
        let servers: Vec<McpRow> = wire::read(m.get("servers"));
        let checking = m.get("checking").and_then(Value::as_bool).unwrap_or(false);
        let text = |key: &str| m.get(key).and_then(Value::as_str).map(str::to_string);
        if fresh {
            let known = std::mem::take(&mut panel.servers);
            panel.servers = servers
                .into_iter()
                .map(|mut row| {
                    if row.status.is_none() {
                        row.status = known
                            .iter()
                            .find(|k| k.name == row.name)
                            .and_then(|k| k.status.clone());
                    }
                    row
                })
                .collect();
            panel.available = m.get("available").and_then(Value::as_bool).unwrap_or(false);
            panel.login = text("login").unwrap_or_default();
            panel.note = text("note");
            panel.error = text("error");
            panel.loaded = true;
        } else {
            for row in servers {
                match panel.servers.iter_mut().find(|k| k.name == row.name) {
                    Some(known) => known.status = row.status,
                    None if !row.toggleable() => panel.servers.push(row),
                    None => {}
                }
            }
        }
        if checked {
            panel.checking = checking;
            panel.problem = text("problem");
        }
    }

    // ------------------------------------------------------------ the model picker

    pub fn open_models(mut self) {
        if self.picker.peek().open {
            return;
        }
        // The list it had the last time, on any session with this backend, until it's
        // answered: what a backend lists seldom changes, and asking it takes a while.
        let mut picker = self.picker.peek().clone();
        if !picker.loaded
            && let Some(key) = self.models_key()
            && let Some(kept) = host::store_get(&key)
            && let Ok(models) = serde_json::from_value::<Vec<Model>>(kept)
            && !models.is_empty()
        {
            picker.models = models;
            picker.loaded = true;
        }
        picker.query.clear();
        picker.at = at_current(&picker);
        picker.open = true;
        self.picker.set(picker);
        self.scroll_model_into_view();
        self.ready_models();
        // After whatever opened it is done: sending `/model` from the prompt clears and
        // focuses it.
        if !self.media.peek().touch {
            spawn_session(async move {
                host::next_frame().await;
                if self.picker.peek().open {
                    host::focus("model-find");
                }
            });
        }
        self.push_layer(Layer::Models);
    }

    /// Asks for the models, unless that was just done: as the pointer comes to what opens
    /// the picker, so the list is on its way by the press, and as it opens.
    pub fn ready_models(self) {
        if self.is_ready() && self.asks_again("models", 2_000.0) {
            self.request("models", json!({}), "models");
        }
    }

    /// Where the list of models this session's backend gave is kept.
    fn models_key(&self) -> Option<String> {
        let status = self.status.peek();
        let backend = status.as_ref()?.backend.as_str();
        (!backend.is_empty()).then(|| format!("models:{backend}"))
    }

    /// The models came: the row that's on stays on its model, or, on a list that has just
    /// been opened, is the one in use.
    fn apply_models(mut self, m: &Value) {
        let models: Vec<Model> = wire::read(m.get("models"));
        let error = m.get("error").and_then(Value::as_str).map(str::to_string);
        if error.is_none()
            && !models.is_empty()
            && let Some(key) = self.models_key()
        {
            let kept = json!(models);
            if host::store_get(&key).as_ref() != Some(&kept) {
                host::store_set(&key, &kept);
            }
        }
        let mut picker = self.picker.peek().clone();
        // Moved to by hand, or typed for: that row, wherever it is now.
        let on = picker_rows(&picker)
            .into_iter()
            .nth(picker.at)
            .filter(|_| picker.at != at_current(&picker))
            .map(|row| row.id);
        picker.current = m["current"].as_str().unwrap_or("").to_string();
        picker.models = models;
        picker.error = error;
        picker.loaded = true;
        picker.at = on
            .and_then(|id| picker_rows(&picker).iter().position(|row| row.id == id))
            .unwrap_or_else(|| at_current(&picker));
        if *self.picker.peek() != picker {
            let open = picker.open;
            self.picker.set(picker);
            if open {
                self.scroll_model_into_view();
            }
        }
    }

    /// Whether it's `ms` or longer since this last said so of `what`: for what's asked ahead
    /// of a press, and by the press.
    fn asks_again(mut self, what: &'static str, ms: f64) -> bool {
        let now = host::now_ms();
        let mut mem = self.mem.write();
        let again = mem.asked.get(what).is_none_or(|at| now - at >= ms);
        if again {
            mem.asked.insert(what, now);
        }
        again
    }

    // ------------------------------------------------------------ effort and remote

    /// The effort pill: opens its levels on the one in use, or shuts them.
    pub fn toggle_effort(mut self) {
        if matches!(*self.pop.peek(), Some(Pop::Effort(_))) {
            return self.close_pop();
        }
        let at = self.status.peek().as_ref().map_or(0, |status| {
            let current = status.effort_level();
            status
                .effort_choices()
                .iter()
                .position(|(level, ..)| *level == current)
                .unwrap_or(0)
        });
        self.pop.set(Some(Pop::Effort(at)));
    }

    pub fn close_pop(mut self) {
        if self.pop.peek().is_some() {
            self.pop.set(None);
        }
    }

    /// Sets the effort, as `/effort <level>` does, unless it's the one in use.
    pub fn set_effort(self, level: &str) {
        let current = self
            .status
            .peek()
            .as_ref()
            .map(|status| status.effort_level().to_string());
        if current.as_deref() != Some(level) {
            self.send(
                json!({ "t": "send", "text": format!("/effort {level}") }),
                false,
            );
        }
    }

    /// The row `i` of the effort levels open under the pill: sets it, and shuts them.
    pub fn choose_effort(self, i: usize) {
        let level = self
            .status
            .peek()
            .as_ref()
            .and_then(|status| status.effort_choices().get(i).map(|choice| choice.0));
        self.close_pop();
        if let Some(level) = level {
            self.set_effort(level);
        }
    }

    /// The keys of the effort levels, while they're open. True if it took the key.
    pub fn effort_key(mut self, key: &str) -> bool {
        let Some(Pop::Effort(at)) = *self.pop.peek() else {
            return false;
        };
        let count = self
            .status
            .peek()
            .as_ref()
            .map_or(0, |status| status.effort_choices().len());
        let to = match key {
            "ArrowDown" => effort_step(at, 1, count),
            "ArrowUp" => effort_step(at, -1, count),
            "Home" => 0,
            "End" => count.saturating_sub(1),
            "Enter" | " " => {
                self.choose_effort(at);
                return true;
            }
            digit if digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit() => {
                let i = (digit.as_bytes()[0] - b'0') as usize;
                if (1..=count).contains(&i) {
                    self.choose_effort(i - 1);
                }
                return true;
            }
            _ => return false,
        };
        self.pop.set(Some(Pop::Effort(to)));
        true
    }

    /// What the remote button shows now (see [`remote_control`]).
    pub fn remote_control(&self) -> Option<RemoteControl> {
        let place = self.place.read();
        let status = self.status.read();
        remote_control(status.as_ref()?, place.hub.as_deref(), &place.sid)
    }

    /// The remote button. With a key and off, it puts the session on the hub; any other
    /// way there's something to show first: where it is and its link, or what a key is.
    pub fn press_remote(mut self) {
        if *self.pop.peek() == Some(Pop::Remote) {
            return self.close_pop();
        }
        match self.remote_control() {
            Some(control) if control.connects_at_once() => self.remote(true, ""),
            Some(_) => self.pop.set(Some(Pop::Remote)),
            None => {}
        }
    }

    /// Asks the session onto the hub (with `key`, where it has none of its own), or off it.
    /// The session says how it went, in the conversation.
    pub fn remote(self, on: bool, key: &str) {
        let mut message = json!({ "t": "remote", "on": on });
        if !key.is_empty() {
            message["key"] = json!(key);
        }
        if self.send(message, false) {
            self.toast(
                if on {
                    "Connecting to your hub…"
                } else {
                    "Taking it off your hub…"
                },
                1800,
            );
        }
    }

    pub fn close_models(mut self) {
        if !self.picker.peek().open {
            return;
        }
        self.picker.write().open = false;
        self.drop_layer(Layer::Models);
        self.focus_prompt();
    }

    pub fn choose_model(mut self, i: usize) {
        let (rows, current) = {
            let p = self.picker.peek();
            (picker_rows(&p), p.current.clone())
        };
        let Some(model) = rows.get(i) else { return };
        self.close_models();
        if model.id != current {
            self.picker.write().current = model.id.clone();
            self.send(
                json!({ "t": "send", "text": format!("/model {}", model.id) }),
                false,
            );
        }
    }

    pub fn step_model(mut self, by: isize) {
        let count = picker_rows(&self.picker.peek()).len();
        if count == 0 {
            return;
        }
        let at = self.picker.peek().at as isize;
        self.picker.write().at = (at + by).clamp(0, count as isize - 1) as usize;
        self.scroll_model_into_view();
    }

    fn scroll_model_into_view(mut self) {
        spawn_session(async move {
            host::next_frame().await;
            let at = self.picker.peek().at;
            host::scroll_into_view(&format!("model-{at}"), false);
        });
    }

    // ------------------------------------------------------------ the backend picker

    pub fn open_backends(mut self) {
        if self.backends.peek().open {
            return;
        }
        self.backends.write().open = true;
        self.load_backends();
        self.push_layer(Layer::Backends);
    }

    /// Asks for the list afresh: the logins may have changed since.
    pub fn load_backends(mut self) {
        {
            // Those from before stay while it's asked: it says what it knows at once, and
            // the rest as the CLIs answer.
            let mut backends = self.backends.write();
            backends.requested = true;
            backends.checking = true;
        }
        self.request("backends", json!({}), "backends");
    }

    pub fn close_backends(mut self) {
        if !self.backends.peek().open {
            return;
        }
        self.backends.write().open = false;
        self.drop_layer(Layer::Backends);
        self.focus_prompt();
    }

    /// Uses the backend of row `id`. A login that isn't signed in starts signing in, which
    /// the sign-in card takes the user through.
    pub fn choose_backend(mut self, id: String) {
        self.close_backends();
        {
            // What it's chosen from is out of date now.
            let mut backends = self.backends.write();
            backends.requested = false;
            let ready = |row: &BackendRow| row.id == id && row.ready;
            if backends.rows.iter().any(ready) {
                for row in &mut backends.rows {
                    row.current = row.id == id;
                }
            }
        }
        self.send(json!({ "t": "backend", "id": id }), false);
    }

    // ------------------------------------------------------------ closing the session

    pub fn open_end_dialog(mut self) {
        if self.ending.peek().sent {
            return;
        }
        self.ending.write().open = true;
        spawn_session(async move {
            host::next_frame().await;
            host::focus("end-go");
        });
    }

    /// Sends the close, now if connected, or as soon as it is.
    pub fn end_session(mut self) {
        if self.ending.peek().sent {
            return;
        }
        if !self.is_ready() {
            self.ending.write().due = true;
            return;
        }
        {
            let mut e = self.ending.write();
            e.due = false;
            e.sent = true;
        }
        self.send(json!({ "t": "close" }), false);
        self.set_conn("down", "Closing…");
        let chef = self.is_chef();
        self.toast(
            if chef {
                "Stopping the chef…"
            } else {
                "Closing the session…"
            },
            1_000_000_000,
        );
    }
}

/// What the video button and `/video` send: the backend knows how from the artifact guide.
pub const VIDEO_PROMPT: &str = "Can you make an animated video of this with Manim?";
/// The iOS app's artifact button sends the same words.
pub const ARTIFACT_PROMPT: &str = "Can you generate an artifact for this?";
/// What the lesson button and `/learn` send: the artifact guide's Lessons section says how.
pub const LESSON_PROMPT: &str =
    "Can you teach me this from the ground up, as a lesson I can check my understanding in?";

/// Commands that open a picker or screen in the terminal when given no arguments.
fn terminal_only(name: &str) -> Option<&'static str> {
    Some(match name {
        "/effort" => "Set it with `/effort <level>`: low, medium, high, xhigh, max or default.",
        "/resume" | "/continue" => {
            "Resume with `/resume <n|id>` here, or `/resume` in the terminal for the list."
        }
        "/rewind" => "`/rewind` picks a turn in the terminal; `/undo` works here.",
        "/login" => "Sign-in runs in the terminal tamale is running in.",
        "/paste" => "Paste with ⌘V here.",
        "/mouse" => "`/mouse` only affects the terminal.",
        "/browser" => "`/browser` mirrors the terminal; you are already in the web UI.",
        _ => return None,
    })
}

/// The gallery's rows for its filter: each session's matching artifacts under its name.
pub fn gallery_rows(g: &Gallery) -> Vec<GalleryRow> {
    let query = g.query.trim().to_lowercase();
    let mut rows = Vec::new();
    for session in &g.sessions {
        let items: Vec<_> = session
            .items
            .iter()
            .filter(|a| query.is_empty() || a.title.to_lowercase().contains(&query))
            .collect();
        if items.is_empty() {
            continue;
        }
        let name = if session.current {
            "This session".to_string()
        } else if session.title.is_empty() {
            "Untitled session".to_string()
        } else {
            session.title.clone()
        };
        rows.push(GalleryRow::Group {
            name,
            when: if session.current {
                String::new()
            } else {
                ago(session.updated)
            },
        });
        for item in items {
            rows.push(GalleryRow::Item {
                url: item.url.clone(),
                title: item.title.clone(),
                file: item.file.clone(),
                modified: item.modified,
                current: session.current,
            });
        }
    }
    rows
}

/// The row of the model in use, or the first.
fn at_current(p: &Picker) -> usize {
    picker_rows(p)
        .iter()
        .position(|row| row.id == p.current)
        .unwrap_or(0)
}

/// The picker's rows for its filter: each word somewhere in a model's id or name, and an id
/// that isn't listed, which `/model <id>` would still take.
pub fn picker_rows(p: &Picker) -> Vec<PickerRow> {
    let query = p.query.trim();
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let mut rows: Vec<PickerRow> = p
        .models
        .iter()
        .filter(|m| {
            let hay = format!("{} {}", m.id, m.name).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .map(|m| PickerRow {
            id: m.id.clone(),
            name: m.name.clone(),
            typed: false,
        })
        .collect();
    if !query.is_empty()
        && !query.contains(char::is_whitespace)
        && rows.is_empty()
        && !p.models.is_empty()
    {
        rows.push(PickerRow {
            id: query.to_string(),
            name: format!("Use “{query}”"),
            typed: true,
        });
    }
    rows
}

/// How long ago `secs` (since the epoch) was, in a word or two.
pub fn ago(secs: f64) -> String {
    let d = (host::now_ms() / 1000.0 - secs).max(0.0);
    if d < 60.0 {
        "just now".into()
    } else if d < 3600.0 {
        format!("{}m ago", (d / 60.0) as u64)
    } else if d < 86400.0 {
        format!("{}h ago", (d / 3600.0) as u64)
    } else if d < 86400.0 * 30.0 {
        format!("{}d ago", (d / 86400.0) as u64)
    } else {
        host::date(secs)
    }
}

pub fn fmt_tokens(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.*}k", if n < 10_000 { 1 } else { 0 }, n as f64 / 1000.0)
    } else {
        format!("{:.1}M", n as f64 / 1e6)
    }
}

pub fn fmt_elapsed(s: u64) -> String {
    if s < 60 {
        return format!("{s}s");
    }
    let m = s / 60;
    if m < 60 {
        format!("{m}m {}s", s % 60)
    } else {
        format!("{}h {}m", m / 60, m % 60)
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_button_says_where_a_session_stands_and_what_can_be_done_from_here() {
        use tamale_core::wire::Remote;
        let with = |state: &str, key: bool| Status {
            remote: Some(Remote {
                state: state.into(),
                key,
                site: "https://tamale-hub.com".into(),
                url: if state == "off" {
                    String::new()
                } else {
                    "https://tamale-hub.com/open/ab12".into()
                },
            }),
            ..Status::default()
        };
        // An older session doesn't say, and its page has no button.
        assert_eq!(remote_control(&Status::default(), None, ""), None);
        // No key: a press has something to explain first, and a key to ask for.
        let none = remote_control(&with("off", false), None, "").unwrap();
        assert_eq!((none.state, none.key, none.on()), ("off", false, false));
        assert!(!none.connects_at_once());
        assert_eq!(
            (none.hub.as_str(), none.site.as_str()),
            ("tamale-hub.com", "https://tamale-hub.com")
        );
        assert!(none.title().contains("needs a hub key"));
        // A key and off: a press connects.
        let off = remote_control(&with("off", true), None, "").unwrap();
        assert!(off.connects_at_once() && off.link.is_empty());
        // Connecting and on: lit once it's on, with its link, and it can be turned off.
        let connecting = remote_control(&with("connecting", true), None, "").unwrap();
        assert_eq!((connecting.state, connecting.on()), ("connecting", false));
        let on = remote_control(&with("on", true), None, "").unwrap();
        assert!(on.on() && !on.connects_at_once() && !on.through && on.stays.is_empty());
        assert_eq!(on.link, "https://tamale-hub.com/open/ab12");
        // A chef, a factory and a dev are reached through the hub, so they stay on it.
        for kind in ["chef", "factory", "dev"] {
            let mut status = with("on", true);
            match kind {
                "chef" => status.chef = true,
                "factory" => status.factory = true,
                _ => status.dev = true,
            }
            let control = remote_control(&status, None, "").unwrap();
            assert!(control.stays.contains(kind), "{kind}");
        }
        // Looked at through the hub it's on, whatever the session says or doesn't, and
        // the link is the hub's for it.
        let through =
            remote_control(&Status::default(), Some("https://hub.example/"), "cd34").unwrap();
        assert!(through.on() && through.through);
        assert_eq!(through.link, "https://hub.example/open/cd34");
        assert_eq!(through.hub, "hub.example");
        let through = remote_control(&with("on", true), Some("https://tamale-hub.com"), "ab12");
        assert_eq!(through.unwrap().link, "https://tamale-hub.com/open/ab12");
    }

    #[test]
    fn the_effort_levels_keys_stop_at_the_ends() {
        assert_eq!(effort_step(0, -1, 6), 0);
        assert_eq!(effort_step(0, 1, 6), 1);
        assert_eq!(effort_step(5, 1, 6), 5);
        assert_eq!(effort_step(2, 1, 0), 0);
    }

    #[test]
    fn what_comes_joins_what_is_held_or_replaces_it() {
        // Held: entries 900..1000 of the conversation.
        let (base, held) = (900, 100);
        // An update from where something changed, and what's new after the end.
        assert_eq!(joins(990, 12, base, held, false), Some(90));
        assert_eq!(joins(1000, 3, base, held, false), Some(100));
        // A rewind into what's held: it's cut there.
        assert_eq!(joins(950, 0, base, held, false), Some(50));
        // The history before what's held was rewritten, or there's a gap after it.
        assert_eq!(joins(0, 40, base, held, false), None);
        assert_eq!(joins(899, 101, base, held, false), None);
        assert_eq!(joins(1001, 5, base, held, false), None);

        // A connection's first: the end as it is now. It joins when it reaches at least
        // as far as what's held (nothing new, or more since), the earlier pages staying.
        assert_eq!(joins(900, 100, base, held, true), Some(0));
        assert_eq!(joins(950, 100, base, held, true), Some(50));
        assert_eq!(joins(1000, 100, base, held, true), Some(100));
        // Shorter than what's held, the conversation was cut back while away; past its
        // end, too much happened to join up.
        assert_eq!(joins(900, 60, base, held, true), None);
        assert_eq!(joins(1200, 100, base, held, true), None);
        // Nothing held: whatever comes is the conversation.
        assert_eq!(joins(0, 5, 0, 0, true), Some(0));
        assert_eq!(joins(400, 100, 0, 0, true), None);
    }
}
