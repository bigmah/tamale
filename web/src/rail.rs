//! Around the session in the desktop app, as a tamale-hub's page has it around a session's
//! frame: the list of sessions beside the one showing, the line between them that drags to
//! resize the list or put it away, what's there when no session is, and the two things the
//! list asks (where to start a session, whether to end one).
//!
//! The hub draws these itself, in its own page (`hub/static`), for the sessions on your
//! keys. Here they're this machine's (`host/local.rs`), which tamale lists itself, and
//! then those on your other machines, which a hub lists for `TAMALE_HUB_KEY`
//! (`host/hub.rs`). The list says what each is as the hub's page does (`hub/static/seal.js`,
//! "the list"): a chef first, then each machine under its name, this one first. A machine is
//! where the work of one place gets done, with a factory of its own: under its name, which
//! says whether it's connected and what runs there, come its factory, its devs, then its
//! other sessions. The app draws them: the same markup, with the
//! hub's rules (`rail.css`) and its keys (`Alt+↑`/`↓` and `Alt+1`–`9` go between sessions). The session itself is `ui::Root`, the page a frame
//! would hold, and nothing here reaches into it.
//!
//! Where the app goes past the hub's page is the machines. Each is one card ([`Machine`],
//! `MachineCard`): what it's called (a name of your own, if you gave it one), whether it's
//! connected, its sessions with each dev's workers under the dev, and what can be done
//! there: start a session or the factory on it, which for another machine is asked of a
//! session that's connected there (`host::start_through`; the folder it starts in can be
//! picked by looking through that machine's folders, `host::dirs_through`), or of its *standby*, which the
//! app keeps on the hub for the machine it runs on so that there's always something to ask
//! (`host::keep_standby`; a standby is never a row, only what makes a card's **+** work);
//! and, for a Mac whose screen the
//! app can show (`macs.rs`), its picture on the card, which opens up where the session is.
//! This machine's card has the lock that isolates it (`host::isolated`).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use dioxus::prelude::*;
use serde_json::json;

use crate::board::RepoPicker;
use crate::host::{self, HubSession, Place, Session, SessionState};
use crate::icons::{I, icon};
use crate::ui::factory::FolderPicker;

/// The list's width when it hasn't been dragged, and how far it drags: narrower than `OFF`
/// puts it away.
const WIDTH: f64 = 320.0;
const LEAST: f64 = 240.0;
const MOST: f64 = 640.0;
const OFF: f64 = 140.0;

/// What the session's side of the window shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage {
    /// Finding the session to start on.
    Opening,
    /// No session: none is running, or the one that was here has ended.
    Empty,
    /// A session, by its number among those the window has shown.
    Session(u64),
    /// Your other Macs' screens (`macs.rs`), which a Mac shows in a session's place.
    #[cfg(target_os = "macos")]
    Macs,
}

/// One of the list's sessions: this machine's, or one on another machine, as the hub
/// lists it.
#[derive(Clone, PartialEq, Debug)]
enum Listed {
    Here(Session),
    There(HubSession),
}

/// Which session: this machine's by the number tamale gives it, another's by its id on the
/// hub.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Which {
    Here(u32),
    There(String),
}

/// What a session is up to, as its dot says it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Doing {
    /// Its tamale isn't connected to the hub: gone, or for now.
    Offline,
    /// It waits for the user: an approval, a verdict on a dev's work, a sign-in.
    Approval,
    Busy,
    Idle,
}

/// What kind of session one is, which decides where the list puts it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    /// Looks after every other session: first, above the machines.
    Chef,
    /// Keeps its machine's pull requests: first there, so that what calls for the user in
    /// them is seen.
    Prs,
    /// Hands tickets to devs: before its devs.
    Factory,
    Dev,
    /// One another session started to carry out a spec: among its machine's.
    Worker,
    /// An ordinary one, in a project.
    Session,
}

impl Kind {
    fn class(self) -> &'static str {
        match self {
            Kind::Chef => "chef",
            Kind::Prs => "prs",
            Kind::Factory => "factory",
            Kind::Dev => "dev",
            Kind::Worker => "worker",
            Kind::Session => "",
        }
    }

    /// Where it goes among its machine's: the pull requests, the factory, its devs, then
    /// the rest.
    fn rank(self) -> u8 {
        match self {
            Kind::Chef | Kind::Prs => 0,
            Kind::Factory => 1,
            Kind::Dev => 2,
            Kind::Worker | Kind::Session => 3,
        }
    }
}

/// A machine, over its sessions in the list: its name, whether it's connected, and what
/// runs there.
#[derive(Clone, PartialEq, Debug)]
struct Group {
    name: String,
    /// Whether it's the machine the app runs on.
    this: bool,
    /// Whether any of its sessions is connected (this machine always is).
    online: bool,
    prs: bool,
    factory: bool,
    devs: usize,
    /// Its other sessions, workers among them.
    sessions: usize,
    /// How many of all of those wait for the user.
    waiting: usize,
}

impl Group {
    /// What runs there, in a few words: "factory · 2 devs · 3 sessions".
    fn summary(&self) -> String {
        let count = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        [
            self.prs.then(|| "pull requests".to_string()),
            self.factory.then(|| "factory".to_string()),
            count(self.devs, "dev", "devs"),
            count(self.sessions, "session", "sessions"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

/// A Mac whose screen the app can show (`macs.rs`), as the pane has it on its machine's
/// card.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Screen {
    pub id: String,
    pub name: String,
    /// Every name it goes by: here, on the network and to itself, and its address.
    pub known: Vec<String>,
    /// The machine it was said to be, by that machine's key, once it has been.
    pub machine: String,
    /// `live`, `busy` or `off`; and when it isn't live, what's in the way of a picture.
    pub state: &'static str,
    pub says: String,
    /// Whether what's in the way is its access key.
    pub wants_key: bool,
    /// Whether it's connected, or being connected to.
    pub connected: bool,
    /// Its picture's width and height.
    pub picture: Option<(u16, u16)>,
    /// Whether its picture is on its card.
    pub peeked: bool,
}

/// One machine in the pane: everything of one place.
#[derive(Clone, PartialEq, Debug)]
struct Machine {
    /// What it's kept by, here: its host name made plain ([`plain`]), so that the names it
    /// goes by come to the same; or `mac:` and a Mac's id, for one that runs no session.
    key: String,
    /// What its sessions call it. Empty for a Mac that runs none.
    host: String,
    /// What over its sessions says: whether it's connected and what runs there.
    group: Group,
    /// Its sessions in the list's order, and whether each is under the one before it that
    /// started it (a dev's worker).
    rows: Vec<(Listed, bool)>,
    /// Its screen, if it's a Mac the app can show.
    screen: Option<Screen>,
}

impl Machine {
    /// What it's called: the name it was given here, or its screen's, or its own.
    fn name(&self, names: &HashMap<String, String>) -> String {
        if let Some(name) = names.get(&self.key).filter(|name| !name.is_empty()) {
            return name.clone();
        }
        match (&self.screen, self.host.is_empty()) {
            (Some(screen), true) => screen.name.clone(),
            _ => self.group.name.clone(),
        }
    }

    /// The sessions of its that are gone, by their ids on the hub.
    fn offline(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|(row, _)| match row {
                Listed::There(session) if !session.online => Some(session.sid.clone()),
                _ => None,
            })
            .collect()
    }
}

/// A machine's name made plain, for telling whether two names are one machine's: what a Mac
/// is called ("Tony's Mac mini"), what its sessions call it (`Tonys-Mac-mini.local`) and
/// where it is on the network (`tonys-mac-mini.lan:5900`) all come to `tonysmacmini`. A
/// letter with an accent comes to the letter, as a Mac makes it when it names itself on the
/// network ("José's iMac" is `Joses-iMac.local`). An address in numbers is only ever itself.
/// Nothing is left out that tells two machines apart: "Tony's Mac mini 2" is another Mac.
fn plain(name: &str) -> String {
    let name = name.trim().to_lowercase();
    let host = match name.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => &name,
    };
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host.to_string();
    }
    let first = host.split('.').next().unwrap_or_default();
    first
        .chars()
        .map(unaccented)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// A lowercase Latin letter without its accent; any other character as it is.
fn unaccented(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' | 'į' | 'ı' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'š' | 'ś' => 's',
        'ž' | 'ź' | 'ż' => 'z',
        c => c,
    }
}

/// Whether `name` is one of the names the machine kept by `key` goes by.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn same_machine(name: &str, key: &str) -> bool {
    !key.is_empty() && plain(name) == key
}

/// Whether two names are one machine's.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn same_name(one: &str, other: &str) -> bool {
    same_machine(one, &plain(other))
}

/// The session that started the one whose `parent` this is, if it's listed and can be
/// gone to: where a worker's ending leaves whoever was watching it.
fn starter(parent: &str, rows: &[Listed]) -> Option<Listed> {
    if parent.is_empty() {
        return None;
    }
    rows.iter()
        .find(|row| {
            row.sid() == parent
                && match row {
                    Listed::Here(_) => true,
                    Listed::There(there) => there.online,
                }
        })
        .cloned()
}

/// The screen that is the machine kept by `key`: the one said to be, or else one that goes
/// by its name and hasn't been said to be another. `keys` are the machines there are: a
/// screen said to be one that isn't among them (it was said so under a name the machine no
/// longer goes by, as a Mac's host name was before it went by its own) is found by its
/// names again, rather than left on a card of its own beside its machine's.
fn screen_of<'a>(key: &str, screens: &'a [Screen], keys: &[&str]) -> Option<&'a Screen> {
    let named = |screen: &&Screen| {
        let free = screen.machine.is_empty() || !keys.contains(&screen.machine.as_str());
        free && screen.known.iter().any(|name| plain(name) == key)
    };
    screens
        .iter()
        .find(|screen| screen.machine == key)
        .or_else(|| screens.iter().find(named))
}

/// The pane's cards for `rows`, which are in the list's order: a chef's rows stand above
/// them and are left out. This machine has one whether or not anything runs here, since
/// it's where to start something; then each of the others, with the Mac that is its screen
/// if `screens` has one; then the Macs that run nothing, each a card of its own.
///
/// A machine whose standby is connected (`there` is the hub's list, standbys and all) has a
/// card too, with no rows if nothing runs on it: it's there to be asked, which is what a
/// card's **+** takes. It counts as connected for as long as its standby is.
fn machines(rows: &[Listed], this: &str, screens: &[Screen], there: &[HubSession]) -> Vec<Machine> {
    let nested = under(rows);
    let mut cards: Vec<Machine> = Vec::new();
    for ((row, group), nested) in rows.iter().zip(groups(rows, this)).zip(nested) {
        if row.chef() {
            continue;
        }
        if let Some(group) = group {
            let host = row.host(this);
            cards.push(Machine {
                key: plain(&host),
                host,
                group,
                rows: Vec::new(),
                screen: None,
            });
        }
        if let Some(card) = cards.last_mut() {
            card.rows.push((row.clone(), nested));
        }
    }
    if !cards.iter().any(|card| card.group.this) {
        cards.insert(
            0,
            Machine {
                key: plain(this),
                host: this.to_string(),
                group: Group {
                    name: this.to_string(),
                    this: true,
                    online: true,
                    prs: false,
                    factory: false,
                    devs: 0,
                    sessions: 0,
                    waiting: 0,
                },
                rows: Vec::new(),
                screen: None,
            },
        );
    }
    let mut standing_by: Vec<&str> = there
        .iter()
        .filter(|session| session.standby && session.online && !session.host.is_empty())
        .map(|session| session.host.as_str())
        .collect();
    standing_by.sort_unstable();
    standing_by.dedup();
    for host in standing_by {
        let key = plain(host);
        if let Some(card) = cards.iter_mut().find(|card| card.key == key) {
            card.group.online = true;
            continue;
        }
        // Among the others by name, as its sessions will be once it has some.
        let at = cards
            .iter()
            .position(|card| !card.group.this && card.host.as_str() > host)
            .unwrap_or(cards.len());
        cards.insert(
            at,
            Machine {
                key,
                host: host.to_string(),
                group: Group {
                    name: host.to_string(),
                    this: false,
                    online: true,
                    prs: false,
                    factory: false,
                    devs: 0,
                    sessions: 0,
                    waiting: 0,
                },
                rows: Vec::new(),
                screen: None,
            },
        );
    }
    let keys: Vec<String> = cards.iter().map(|card| card.key.clone()).collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let mut taken: HashSet<String> = HashSet::new();
    // What a screen was said to be comes before what it's only called: a machine's own
    // screen isn't taken by one before it that goes by the same name.
    for card in cards.iter_mut().filter(|card| !card.group.this) {
        if let Some(screen) = screens.iter().find(|screen| screen.machine == card.key) {
            taken.insert(screen.id.clone());
            card.screen = Some(screen.clone());
        }
    }
    for card in cards
        .iter_mut()
        .filter(|card| !card.group.this && card.screen.is_none())
    {
        // One a machine before this one has is that machine's.
        let free: Vec<Screen> = screens
            .iter()
            .filter(|screen| !taken.contains(&screen.id))
            .cloned()
            .collect();
        if let Some(screen) = screen_of(&card.key, &free, &keys) {
            taken.insert(screen.id.clone());
            card.screen = Some(screen.clone());
        }
    }
    for screen in screens.iter().filter(|screen| !taken.contains(&screen.id)) {
        cards.push(Machine {
            key: format!("mac:{}", screen.id),
            host: String::new(),
            group: Group {
                name: screen.name.clone(),
                this: false,
                online: screen.state == "live",
                prs: false,
                factory: false,
                devs: 0,
                sessions: 0,
                waiting: 0,
            },
            rows: Vec::new(),
            screen: Some(screen.clone()),
        });
    }
    cards
}

/// Whether each of `rows` is under the session that started it: a worker whose dev (or
/// whichever session asked for it) is in the list too.
fn under(rows: &[Listed]) -> Vec<bool> {
    let sids: HashSet<&str> = rows
        .iter()
        .map(Listed::sid)
        .filter(|sid| !sid.is_empty())
        .collect();
    rows.iter()
        .map(|row| !row.parent().is_empty() && sids.contains(row.parent()))
        .collect()
}

impl Doing {
    fn class(self) -> &'static str {
        match self {
            Doing::Offline => "offline",
            Doing::Approval => "approval",
            Doing::Busy => "busy",
            Doing::Idle => "idle",
        }
    }
}

impl Listed {
    fn which(&self) -> Which {
        match self {
            Listed::Here(session) => Which::Here(session.id),
            Listed::There(session) => Which::There(session.sid.clone()),
        }
    }

    fn chef(&self) -> bool {
        self.kind() == Kind::Chef
    }

    /// What it goes by on a hub, which it has whether or not it's on one.
    fn sid(&self) -> &str {
        match self {
            Listed::Here(session) => &session.sid,
            Listed::There(session) => &session.sid,
        }
    }

    /// The session that started it, by that one's [`Listed::sid`]: a worker's. Empty for
    /// one nobody started but you.
    fn parent(&self) -> &str {
        match self {
            Listed::Here(session) => &session.parent,
            Listed::There(session) => &session.parent,
        }
    }

    fn kind(&self) -> Kind {
        let (chef, prs, factory, dev, worker) = match self {
            Listed::Here(s) => (s.chef, s.prs, s.factory, s.dev, s.worker),
            Listed::There(s) => (s.chef, s.prs, s.factory, s.dev, s.worker),
        };
        if chef {
            Kind::Chef
        } else if prs {
            Kind::Prs
        } else if factory {
            Kind::Factory
        } else if dev {
            Kind::Dev
        } else if worker {
            Kind::Worker
        } else {
            Kind::Session
        }
    }

    /// Where it stands beyond busy or idle, in a few words ("T-3 · working"), and whether
    /// that's waiting for the user.
    fn standing(&self) -> (&str, bool) {
        match self {
            Listed::Here(session) => (&session.note, session.needs),
            Listed::There(session) => (&session.note, session.needs),
        }
    }

    /// Whether a tool call of its waits to be allowed.
    fn asks(&self) -> bool {
        match self {
            Listed::Here(session) => session.state == SessionState::NeedsApproval,
            Listed::There(session) => session.approval,
        }
    }

    /// What it waits for the user to do, if it's waiting: in a few words.
    fn waits_for(&self) -> Option<String> {
        if self.asks() {
            return Some("Waiting for you to allow a step".into());
        }
        match self.standing() {
            (_, false) => None,
            ("", true) => Some("Waiting for you".into()),
            (note, true) => Some(note.to_string()),
        }
    }

    /// Its folder, as its machine shows it.
    fn cwd(&self) -> String {
        match self {
            Listed::Here(session) => host::tilde(&session.cwd),
            Listed::There(session) => session.cwd.clone(),
        }
    }

    /// The machine it's on: `this` one, or the one the hub names.
    fn host(&self, this: &str) -> String {
        match self {
            Listed::Here(_) => this.to_string(),
            Listed::There(session) => session.host.clone(),
        }
    }

    fn doing(&self) -> Doing {
        let waits = self.asks() || self.standing().1;
        match self {
            Listed::There(session) if !session.online => Doing::Offline,
            _ if waits => Doing::Approval,
            Listed::Here(session) if session.state == SessionState::Running => Doing::Busy,
            Listed::There(session) if session.busy => Doing::Busy,
            _ => Doing::Idle,
        }
    }

    /// What it's called: a chef, the factory and the pull requests by what they are, any other by what it
    /// was first asked (a dev, the ticket it has), or else its folder.
    fn title(&self) -> String {
        let title = match self {
            Listed::Here(session) => &session.title,
            Listed::There(session) => &session.title,
        };
        match self.kind() {
            Kind::Chef => return "tamale chef".into(),
            Kind::Factory => return "tamale factory".into(),
            Kind::Prs => return "Pull requests".into(),
            _ => {}
        }
        if !title.is_empty() {
            return title.clone();
        }
        match folder(&self.cwd()) {
            "" => "New session".into(),
            folder => folder.to_string(),
        }
    }

    /// The line under its title: what it's doing or where it stands, then where it is. It's
    /// under its machine's name, so that isn't said again. A dev is called by its ticket, so
    /// the line says which project it's in; one with no ticket is called by its project
    /// already, and the factory and the pull requests by what they are.
    fn meta(&self) -> String {
        let line = |parts: &[&str]| {
            let said: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
            said.join(" · ")
        };
        let kind = self.kind();
        let under = matches!(kind, Kind::Prs | Kind::Factory | Kind::Dev);
        let path = short_path(&self.cwd());
        let ticket = match self {
            Listed::Here(session) => !session.title.is_empty(),
            Listed::There(session) => !session.title.is_empty(),
        };
        let place = match under {
            true if kind == Kind::Dev && ticket => folder(&path).to_string(),
            true => String::new(),
            false => path,
        };
        let doing = self.doing();
        let (note, _) = self.standing();
        match self {
            _ if doing == Doing::Offline => line(&["Offline", &place]),
            _ if self.asks() => line(&["Needs approval", if under { &place } else { "" }]),
            _ if !note.is_empty() => line(&[note, &place]),
            _ if kind == Kind::Factory => {
                let what = match doing {
                    Doing::Busy => "Working",
                    _ => "The board and its devs",
                };
                line(&[what, &place])
            }
            _ if kind == Kind::Prs && doing == Doing::Idle => "None need you".into(),
            _ if doing == Doing::Busy => line(&["Working", &place]),
            // What one on another machine runs, as the hub's page says.
            Listed::There(there) => line(&[&place, &there.model]),
            Listed::Here(_) => place,
        }
    }
}

/// What's asked over the window.
#[derive(Clone, PartialEq, Debug)]
enum Ask {
    /// Where to start a session.
    New,
    /// Whether to end this one.
    End(Listed),
    /// Whether to take these, which are offline, off the hub's list.
    Clear(Vec<String>),
    /// Whether to isolate this machine (`true`), or to stop.
    Isolate(bool),
}

/// The box a session is started from.
#[derive(Clone, PartialEq, Default, Debug)]
struct New {
    /// The machine it starts on, where that's another one: what its sessions call it, and
    /// what the pane does.
    there: Option<(String, String)>,
    /// Whether it's on your hub from the start, for your other machines to open. One
    /// started on another machine always is: that's how it's reached from here.
    remote: bool,
    typed: String,
    at: usize,
    /// What's being done about the row that was picked, while it is.
    busy: Option<&'static str>,
    problem: Option<String>,
    /// What it did instead of what was asked.
    note: Option<String>,
    /// Another machine's folders, while they're looked through for one to start in.
    browse: Option<RepoPicker>,
}

/// One of that box's rows.
#[derive(Clone, PartialEq, Debug)]
enum NewRow {
    /// In this folder: the one typed, or one a session already runs in.
    Start(String),
    /// In a folder picked: with the system's dialog on this machine, and on another by
    /// looking through its folders.
    Choose,
    /// The session at the address typed, or a hub's page.
    Address(String),
}

/// The seam being dragged: where the pointer went down, and the width to go back to if the
/// drag puts the list away.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Drag {
    start: f64,
    before: Option<f64>,
    moved: bool,
}

/// A switch a key asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Move {
    Up,
    Down,
    /// The nth in the list, from 1.
    To(usize),
}

/// Everything around the session. It's `Copy`: every handle is a signal, owned by the
/// window's component, so it outlives the sessions that come and go beside it.
#[derive(Clone, Copy)]
pub struct Rail {
    /// The window's own scope, which what's started here runs in.
    scope: ScopeId,
    stage: Signal<Stage>,
    /// Those running on this machine, in the list's order; `None` until tamale has
    /// answered once.
    sessions: Signal<Option<Vec<Session>>>,
    /// Those the hub lists for the key, on every machine that uses it; `None` until it has
    /// answered once, and for good without a key.
    there: Signal<Option<Vec<HubSession>>>,
    /// Why there's no list, or why a session didn't open or end.
    problem: Signal<Option<String>>,
    /// Why the hub's sessions aren't listed, or are as they were a while ago.
    hub_problem: Signal<Option<String>>,
    /// Sessions being ended.
    ending: Signal<HashSet<Which>>,
    asking: Signal<Option<Ask>>,
    new: Signal<New>,
    /// Whether this machine's factory, or the session that keeps its pull requests, is
    /// being started.
    starting_here: Signal<Option<Kind>>,
    /// The list's width, if it was dragged, and whether it's put away.
    width: Signal<Option<f64>>,
    off: Signal<bool>,
    drag: Signal<Option<Drag>>,
    /// The time, for how long each has been idle: kept with the list.
    now: Signal<u64>,
    /// The session on its way to the screen, which isn't asked for again meanwhile.
    opening: Signal<Option<Which>>,
    /// The session of another machine's that the pointer is on.
    over: Signal<Option<String>>,
    /// Bumped to have both lists asked for again now, rather than when they're next due.
    kick: Signal<u64>,
    /// What each machine is called here, where it was given a name: by its key.
    names: Signal<HashMap<String, String>>,
    /// The machines whose sessions are folded away, by their keys.
    folded: Signal<Vec<String>>,
    /// The machine whose menu is open, by its key.
    menu: Signal<Option<String>>,
    /// The machine being named, by its key, and what's typed so far.
    naming: Signal<Option<(String, String)>>,
    /// The machines being asked for a session or their factory, by what their sessions
    /// call them.
    starting: Signal<HashSet<String>>,
    /// Whether this machine keeps to itself (`host::isolated`).
    isolated: Signal<bool>,
    /// The session the Macs' screens took the place of, to go back to when they're put away.
    #[cfg(target_os = "macos")]
    before_macs: Signal<Option<Which>>,
}

impl Rail {
    /// Made by the window's component, which it then belongs to.
    pub fn new() -> Rail {
        let rail = Rail {
            scope: dioxus::core::current_scope_id(),
            stage: Signal::new(Stage::Opening),
            sessions: Signal::new(None),
            there: Signal::new(None),
            problem: Signal::new(None),
            hub_problem: Signal::new(None),
            ending: Signal::new(HashSet::new()),
            asking: Signal::new(None),
            new: Signal::new(New::default()),
            starting_here: Signal::new(None),
            width: Signal::new(host::store_get("rail").and_then(|v| v.as_f64())),
            off: Signal::new(host::store_get("railOff").and_then(|v| v.as_bool()) == Some(true)),
            drag: Signal::new(None),
            now: Signal::new(now()),
            opening: Signal::new(None),
            over: Signal::new(None),
            kick: Signal::new(0),
            names: Signal::new(kept_names()),
            folded: Signal::new(kept_folded()),
            menu: Signal::new(None),
            naming: Signal::new(None),
            starting: Signal::new(HashSet::new()),
            isolated: Signal::new(host::isolated()),
            #[cfg(target_os = "macos")]
            before_macs: Signal::new(None),
        };
        host::set_show(Rc::new(move || rail.shown()));
        let runtime = dioxus::core::Runtime::current();
        // The session on screen led to another (`/factory`, `/dev`, `/chef` typed in it).
        let in_rail = runtime.clone();
        host::set_go_to(Rc::new(move |id| {
            let _guard = dioxus::core::RuntimeGuard::new(in_rail.clone());
            in_rail.in_scope(rail.scope, || rail.go_to(id))
        }));
        host::set_around_keys(Rc::new(move |key: &host::Key| {
            let _guard = dioxus::core::RuntimeGuard::new(runtime.clone());
            runtime.in_scope(rail.scope, || rail.key(key))
        }));
        provide_context(rail);
        rail
    }

    /// Runs `task` as the window's own, whichever component started it: a dialog that
    /// closes doesn't take what it set off with it.
    fn run(self, task: impl Future<Output = ()> + 'static) {
        dioxus::core::Runtime::current().in_scope(self.scope, || {
            spawn(task);
        });
    }

    /// Starts on the session `given`, or else the one the window showed last if that's
    /// still running, or the one that did something last; and keeps the list current:
    /// this machine's sessions as tamale lists them, the others as the hub does.
    pub fn start(self, given: Option<Place>) {
        match given {
            Some(place) => host::show(place),
            None => self.run(async move {
                // One on another machine is on its way while the hub is asked about it.
                let guess = host::last_there().await;
                if let Some(place) = &guess {
                    host::show(place.clone());
                }
                let latest = host::latest().await;
                if let Some(guess) = guess {
                    let still = latest.as_ref().is_some_and(|l| l.ws_url == guess.ws_url);
                    // It's there, or it has answered for itself, or you've gone elsewhere.
                    if still || host::connected() || host::place().ws_url != guess.ws_url {
                        return;
                    }
                }
                match latest {
                    Some(place) => host::show(place),
                    None => self.leave(),
                }
            }),
        }
        self.run(async move {
            loop {
                self.list().await;
                // What tamale just listed says whether this machine's standby is running:
                // with a hub key it's kept so, for your other machines to ask (cheap, and
                // behind the window: `host::keep_standby`).
                tokio::spawn(host::keep_standby());
                self.pause(2000).await;
            }
        });
        self.run(async move {
            // Without a key there's no hub to ask, now or later.
            while self.list_there().await {
                self.pause(3000).await;
            }
        });
        watch_waiting();
    }

    /// Waits until a list is due again: after `ms`, or `HIDDEN` while the window can't be
    /// seen; and at once when it's asked for ([`Rail::refresh`]) or the window gets the
    /// focus back, so what changed meanwhile is there when it's looked at. A window that
    /// can't be seen is still asked for now and then, in case it was told so wrongly.
    async fn pause(self, ms: u64) {
        const TICK: u64 = 250;
        const HIDDEN: u64 = 30_000;
        let kick = *self.kick.peek();
        let mut focused = host::has_focus();
        let mut waited = 0;
        loop {
            host::sleep(TICK).await;
            waited += TICK;
            let focus = host::has_focus();
            if *self.kick.peek() != kick || focus && !focused {
                return;
            }
            focused = focus;
            if waited >= if host::page_hidden() { HIDDEN } else { ms } {
                return;
            }
        }
    }

    /// Asks for both lists again now: the button over the list, and the menu's.
    pub fn refresh(mut self) {
        *self.kick.write() += 1;
    }

    /// The host has a session to show (`host::place`): draws it, afresh.
    fn shown(mut self) {
        let next = match *self.stage.peek() {
            Stage::Session(n) => n + 1,
            _ => 1,
        };
        self.stage.set(Stage::Session(next));
        // A page's prompt has the focus from its loading; here it's given it, once drawn.
        self.run(async move {
            host::next_frame().await;
            if self.asking.peek().is_none() {
                host::focus(crate::app::PROMPT);
            }
        });
    }

    /// The session on screen, if it's one of the list's.
    fn on_screen(self) -> Option<Which> {
        if !matches!(*self.stage.peek(), Stage::Session(_)) {
            return None;
        }
        let place = host::place();
        match place.session {
            Some(id) => Some(Which::Here(id)),
            None => place.hub.is_some().then_some(Which::There(place.sid)),
        }
    }

    /// The list, in its order.
    fn rows(self) -> Vec<Listed> {
        listed(
            self.sessions.peek().as_deref().unwrap_or_default(),
            self.there.peek().as_deref().unwrap_or_default(),
            &host::host_name(),
        )
    }

    /// Leaves the session on screen for none.
    fn leave(mut self) {
        host::set_place(Place::default());
        self.stage.set(Stage::Empty);
        host::set_title("tamale");
    }

    /// Leaves a session that has ended: for the one that started it, if one did and it's
    /// among `rows` (the list as it is now), and for none otherwise. A worker that was being
    /// watched is done, and what it did is that session's to read.
    fn left(self, parent: &str, rows: &[Listed]) {
        self.leave();
        if let Some(starter) = starter(parent, rows) {
            self.open(starter);
        }
    }

    /// Asks tamale which sessions are running on this machine.
    async fn list(mut self) {
        let before = self.sessions.peek().clone();
        let on_screen = match self.on_screen() {
            Some(Which::Here(id)) => Some(id),
            _ => None,
        };
        match host::sessions().await {
            Ok(mut running) => {
                order(&mut running);
                // The one on screen was running and no longer is: it has ended, and there's
                // nothing left of it to show. (One that isn't listed yet has just started.)
                let was = |list: &[Session], id: u32| {
                    list.iter()
                        .find(|session| session.id == id)
                        .map(|session| session.parent.clone())
                };
                if let Some(id) = on_screen
                    && self.on_screen() == Some(Which::Here(id))
                    && let Some(parent) = before.as_deref().and_then(|before| was(before, id))
                    && was(&running, id).is_none()
                {
                    let there = self.there.peek().clone().unwrap_or_default();
                    self.left(&parent, &listed(&running, &there, &host::host_name()));
                }
                if before.as_ref() != Some(&running) {
                    self.sessions.set(Some(running));
                }
                if before.is_none() {
                    self.problem.set(None);
                }
            }
            // One that was listed before stays as it was: tamale may answer the next time.
            Err(why) => {
                if before.is_none() {
                    self.problem.set(Some(why));
                }
            }
        }
        // How long they've been idle is said in minutes at the least: moved on only so
        // often, it doesn't redraw the list each time it's asked for.
        let now = now() / 15 * 15;
        if *self.now.peek() != now {
            self.now.set(now);
        }
    }

    /// Asks the hub which sessions the key has, on every machine. `false` if there's no
    /// key to ask with.
    async fn list_there(mut self) -> bool {
        let before = self.there.peek().clone();
        let on_screen = match self.on_screen() {
            Some(Which::There(sid)) => Some(sid),
            _ => None,
        };
        let problem = match host::hub_sessions().await {
            Ok(None) => return false,
            Ok(Some(there)) => {
                // The one on screen was listed and no longer is: it has ended, and the hub
                // has dropped it. (One that's only offline stays listed, and its page goes
                // on trying.)
                let was = |list: &[HubSession], sid: &str| {
                    list.iter()
                        .find(|session| session.sid == sid)
                        .map(|session| session.parent.clone())
                };
                if let Some(sid) = on_screen
                    && self.on_screen() == Some(Which::There(sid.clone()))
                    && let Some(parent) = before.as_deref().and_then(|before| was(before, &sid))
                    && was(&there, &sid).is_none()
                {
                    let here = self.sessions.peek().clone().unwrap_or_default();
                    self.left(&parent, &listed(&here, &there, &host::host_name()));
                }
                if before.as_ref() != Some(&there) {
                    self.there.set(Some(there));
                }
                None
            }
            // What was listed before stays as it was: the hub may answer the next time.
            Err(why) => Some(why),
        };
        if *self.hub_problem.peek() != problem {
            self.hub_problem.set(problem);
        }
        true
    }

    /// Goes to `session`.
    fn open(mut self, session: Listed) {
        let which = Some(session.which());
        if self.on_screen() == which || *self.opening.peek() == which {
            return;
        }
        self.problem.set(None);
        // Another one opened meanwhile is where you're going now.
        self.opening.set(None);
        match session {
            Listed::Here(session) => {
                self.opening.set(which.clone());
                self.run(async move {
                    let place = host::place_of(&session).await;
                    if *self.opening.peek() != which {
                        return;
                    }
                    self.opening.set(None);
                    match place {
                        Ok(place) => host::show(place),
                        Err(why) => self.problem.set(Some(why)),
                    }
                });
            }
            Listed::There(session) => match host::open_hub_session(&session) {
                Ok(true) => {}
                Ok(false) => self.problem.set(Some(
                    "That session isn't encrypted ([hub] e2e = false on its machine), so it \
                     opened in your browser."
                        .into(),
                )),
                Err(why) => self.problem.set(Some(why)),
            },
        }
    }

    /// The pointer is on `session`, or has left it: resting there a moment, its connection is
    /// made, to be there by the press.
    fn over(mut self, session: Option<&HubSession>) {
        let sid = session.map(|session| session.sid.clone());
        self.over.set(sid.clone());
        let Some(session) = session.cloned() else {
            return;
        };
        self.run(async move {
            host::sleep(60).await;
            if *self.over.peek() != sid
                || self.on_screen() == Some(Which::There(session.sid.clone()))
            {
                return;
            }
            host::open_ahead(&session);
            // One nothing comes of is closed again.
            tokio::time::sleep(host::AHEAD_FOR).await;
            host::close_ahead();
        });
    }

    /// Goes to session `id` of this machine's, which the one on screen started or went to:
    /// it may not be in the list yet.
    fn go_to(mut self, id: u32) {
        if self.on_screen() == Some(Which::Here(id)) {
            return;
        }
        self.problem.set(None);
        self.run(async move {
            let went = host::go_to(id).await;
            self.list().await;
            if let Err(why) = went {
                self.problem.set(Some(why));
            }
        });
    }

    /// Shows your other Macs' screens where the session is: the menu's, and the button under
    /// the list. The session that was there is left, as it is for another session.
    #[cfg(target_os = "macos")]
    pub fn open_macs(mut self) {
        if *self.stage.peek() == Stage::Macs {
            return;
        }
        if *self.isolated.peek() {
            self.problem.set(Some(
                "This machine is isolated: it doesn't look at your other Macs. The lock by \
                 its name lets it again."
                    .into(),
            ));
            return;
        }
        self.problem.set(None);
        let before = self.on_screen();
        self.before_macs.set(before);
        host::set_place(Place::default());
        self.stage.set(Stage::Macs);
        host::set_title("Remote Macs");
        if let Some(macs) = try_consume_context::<crate::macs::Macs>() {
            macs.show();
        }
    }

    /// The button at the head of the pane: shows your other Macs' screens, or, while they're
    /// shown, puts them away for the session they took the place of, if it's still listed.
    #[cfg(target_os = "macos")]
    fn toggle_macs(mut self) {
        if *self.stage.peek() != Stage::Macs {
            return self.open_macs();
        }
        let before = self.before_macs.take();
        self.leave();
        if let Some(session) =
            before.and_then(|before| self.rows().into_iter().find(|s| s.which() == before))
        {
            self.open(session);
        }
    }

    /// Goes to the session before or after the one on screen, around the ends, or to the
    /// nth: the hub's `Alt+↑`/`↓` and `Alt+1`–`9`.
    fn switch_by(self, to: Move) {
        let list = self.rows();
        if list.is_empty() {
            return;
        }
        let at = self
            .on_screen()
            .and_then(|which| list.iter().position(|s| s.which() == which));
        let next = match (to, at) {
            (Move::Up, Some(0) | None) => list.len() - 1,
            (Move::Up, Some(at)) => at - 1,
            (Move::Down, at) => at.map_or(0, |at| (at + 1) % list.len()),
            (Move::To(n), _) => n - 1,
        };
        if let Some(session) = list.get(next) {
            self.open(session.clone());
        }
    }

    /// A key pressed anywhere in the window, before the session on screen hears of it.
    /// `None` leaves it to the session; `Some` says whether it was acted on.
    fn key(mut self, key: &host::Key) -> Option<bool> {
        // What's asked over the window has the keys to itself.
        if self.asking.peek().is_some() {
            let close = key.key == "Escape" && !key.composing;
            // From another machine's folders it's back to the box they were opened from.
            if close && self.new.peek().browse.is_some() {
                self.close_browse();
            } else if close {
                self.asking.set(None);
            }
            return Some(close);
        }
        // A machine's menu, or its name being typed, is put away with Escape; the name's
        // other keys are its own.
        if self.menu.peek().is_some() || self.naming.peek().is_some() {
            let close = key.key == "Escape" && !key.composing;
            if close {
                self.menu.set(None);
                self.naming.set(None);
            }
            return if close { Some(true) } else { None };
        }
        // What the Macs ask comes first wherever it was asked from, and while they're
        // shown, so does the one that's opened up.
        #[cfg(target_os = "macos")]
        if let Some(handled) =
            try_consume_context::<crate::macs::Macs>().and_then(|macs| macs.key(key))
        {
            return Some(handled);
        }
        if !key.alt || key.ctrl || key.meta {
            return None;
        }
        let to = match key.key.as_str() {
            "ArrowUp" => Move::Up,
            "ArrowDown" => Move::Down,
            // The key's place on the keyboard, since Alt+1 types a character on a Mac.
            _ => match key.code.strip_prefix("Digit")?.parse::<usize>() {
                Ok(n @ 1..=9) => Move::To(n),
                _ => return None,
            },
        };
        self.switch_by(to);
        Some(true)
    }

    // ------------------------------------------------------------ the seam

    /// Sets the list's width (or `None` for the stylesheet's) and whether it's put away.
    fn set_rail(mut self, width: Option<f64>, off: bool, keep: bool) {
        let width = width.map(|w| w.clamp(LEAST, MOST));
        if *self.width.peek() != width {
            self.width.set(width);
        }
        if *self.off.peek() != off {
            self.off.set(off);
        }
        if keep {
            host::store_set("rail", &json!(width));
            host::store_set("railOff", &json!(off));
        }
    }

    /// Shows the list, or puts it away: the menu's.
    pub fn toggle(self) {
        let (width, off) = (*self.width.peek(), *self.off.peek());
        self.set_rail(width, !off, true);
    }

    // ------------------------------------------------------------ a new session

    /// Asks where to start a session on this machine: the menu's, and its card's button.
    pub fn ask_new(self) {
        self.ask_new_on(None);
    }

    /// Asks where to start a session: on this machine, or on another one (what its
    /// sessions call it, and what the pane does).
    fn ask_new_on(mut self, there: Option<(String, String)>) {
        self.menu.set(None);
        // The one that will be asked to start it, to be there once a folder is picked.
        if let Some(asked) = there
            .as_ref()
            .and_then(|(host, _)| self.asked_on(host).into_iter().next())
        {
            host::ready_to_ask(&asked.sid);
        }
        self.new.set(New {
            // As it was left the last time, on this machine; always, on another.
            remote: there.is_some()
                || host::has_hub()
                    && host::store_get("newRemote").and_then(|kept| kept.as_bool()) == Some(true),
            there,
            ..New::default()
        });
        self.asking.set(Some(Ask::New));
        self.run(async move {
            host::next_frame().await;
            if *self.asking.peek() == Some(Ask::New) {
                host::focus("new-find");
            }
        });
    }

    /// The folders sessions run in now, as they're shown: somewhere to start another. On
    /// this machine, or on the one the box is asking about.
    fn folders(self) -> Vec<String> {
        let mut folders = Vec::new();
        match self.new.peek().there.clone() {
            None => {
                for session in self.sessions.peek().iter().flatten() {
                    let shown = host::tilde(&session.cwd);
                    if !session.chef && !folders.contains(&shown) {
                        folders.push(shown);
                    }
                }
            }
            Some((host, _)) => {
                for session in self.there.peek().iter().flatten() {
                    // A worker's is a worktree of its own, and a factory's is the board's;
                    // a standby's is the home folder it waits in, which is no project.
                    let project = !(session.chef
                        || session.worker
                        || session.factory
                        || session.prs
                        || session.standby);
                    let whole = session.cwd.starts_with(['~', '/']);
                    if session.host == host && project && whole && !folders.contains(&session.cwd) {
                        folders.push(session.cwd.clone());
                    }
                }
            }
        }
        folders
    }

    /// The box's rows, as they are now.
    fn new_rows(self) -> Vec<NewRow> {
        let new = self.new.peek();
        new_rows(&new.typed, &self.folders(), new.there.is_some())
    }

    fn step_new(mut self, by: isize) {
        let count = self.new_rows().len() as isize;
        let at = self.new.peek().at as isize;
        self.new.write().at = (at + by).clamp(0, (count - 1).max(0)) as usize;
    }

    /// Whether what the box starts is on the hub from the start: its switch.
    fn set_new_remote(mut self, remote: bool) {
        if self.new.peek().there.is_some() {
            return;
        }
        host::store_set("newRemote", &json!(remote));
        self.new.write().remote = remote;
    }

    /// Does what the row is for.
    fn choose_new(mut self, i: usize) {
        if self.new.peek().busy.is_some() {
            return;
        }
        let Some(row) = self.new_rows().get(i).cloned() else {
            return;
        };
        let there = self.new.peek().there.clone();
        match row {
            NewRow::Start(folder) => match there {
                Some((host, _)) => {
                    {
                        let mut new = self.new.write();
                        new.busy = Some("Starting it there…");
                        new.problem = None;
                    }
                    self.start_there(host, "session", folder);
                }
                None => self.start_in(Some(folder)),
            },
            NewRow::Choose => match there {
                Some(_) => self.browse(),
                None => self.start_in(None),
            },
            NewRow::Address(url) => match host::open_address(&url) {
                // It's on its way to the screen.
                Ok(true) => self.asking.set(None),
                Ok(false) => {
                    self.new.set(New {
                        note: Some(
                            "Opened it in your browser: a hub lists its sessions there.".into(),
                        ),
                        ..New::default()
                    });
                }
                Err(why) => self.new.write().problem = Some(why),
            },
        }
    }

    /// Starts a session in `folder`, or in one picked with the system's dialog, and goes
    /// to it.
    fn start_in(mut self, folder: Option<String>) {
        {
            let mut new = self.new.write();
            new.busy = Some(if folder.is_some() {
                "Starting…"
            } else {
                "Choosing a folder…"
            });
            new.problem = None;
            new.note = None;
        }
        self.run(async move {
            let folder = match folder {
                Some(folder) => Some(folder),
                None => host::choose_folder().await,
            };
            let started = match folder {
                Some(folder) => {
                    self.new.write().busy = Some("Starting…");
                    let remote = self.new.peek().remote;
                    host::start_session(&folder, remote).await
                }
                // The dialog was put away: back to the box as it was.
                None => {
                    self.new.write().busy = None;
                    return;
                }
            };
            self.new.write().busy = None;
            match started {
                Ok(()) => {
                    self.asking.set(None);
                    self.list().await;
                }
                Err(why) => self.new.write().problem = Some(why),
            }
        });
    }

    // ------------------------------------------------------------ another machine's folders

    /// Looks through the folders of the machine the box is asking about, for one to start
    /// in: what the system's dialog is on this machine. It opens near what's typed, or
    /// beside a folder a session already runs in there, where the other projects are.
    fn browse(mut self) {
        if self.new.peek().there.is_none() {
            return;
        }
        let typed = self.new.peek().typed.trim().to_string();
        let near = if typed.starts_with(['~', '/']) {
            typed
        } else {
            self.folders().into_iter().next().unwrap_or_default()
        };
        {
            let mut new = self.new.write();
            new.problem = None;
            new.note = None;
            new.browse = Some(RepoPicker::default());
        }
        self.browse_to(near, true);
    }

    /// Shows the folder `path` there (with `start`, where the picker opens for it): asked
    /// of a session that's connected on that machine, as starting one is.
    fn browse_to(mut self, path: String, start: bool) {
        let Some((host, _)) = self.new.peek().there.clone() else {
            return;
        };
        let asked = {
            let mut new = self.new.write();
            let Some(picker) = new.browse.as_mut() else {
                return;
            };
            picker.asked += 1;
            picker.loading = true;
            picker.asked
        };
        let through = browsed_among(self.there.peek().as_deref().unwrap_or_default(), &host);
        self.run(async move {
            let listed = match through {
                Some(through) => host::dirs_through(&through.sid, &path, start).await,
                None => Err(format!(
                    "Nothing of tamale's is connected on {host} to ask. Open the app there, \
                     with the same hub key (or run `tamale standby` on it)."
                )),
            };
            {
                let mut new = self.new.write();
                // The answer for a folder already left, or for a picker that's closed.
                let Some(picker) = new.browse.as_mut().filter(|p| p.asked == asked) else {
                    return;
                };
                picker.took(listed);
            }
            host::next_frame().await;
            host::focus("new-dir-find");
        });
    }

    fn browse_up(self) {
        let parent = self
            .new
            .peek()
            .browse
            .as_ref()
            .and_then(|p| p.parent.clone());
        if let Some(parent) = parent {
            self.browse_to(parent, false);
        }
    }

    fn browse_into(self, name: &str) {
        let into = self.new.peek().browse.as_ref().and_then(|p| p.child(name));
        if let Some(into) = into {
            self.browse_to(into, false);
        }
    }

    /// Puts the folders away, for the box they were opened from.
    fn close_browse(mut self) {
        if self.new.write().browse.take().is_none() {
            return;
        }
        host::done_browsing();
        self.run(async move {
            host::next_frame().await;
            if *self.asking.peek() == Some(Ask::New) {
                host::focus("new-find");
            }
        });
    }

    /// Starts a session in the folder that's shown, on the machine it's on.
    fn start_browsed(mut self) {
        let (Some((host, _)), Some(picker)) = (
            self.new.peek().there.clone(),
            self.new.peek().browse.clone(),
        ) else {
            return;
        };
        if picker.loading || picker.path.is_empty() || picker.error.is_some() {
            return;
        }
        // As it's written from that machine's home folder, which is how it's said there.
        let folder = picker.shown.clone();
        {
            // The box again, saying what it's doing, as for a folder that was typed.
            let mut new = self.new.write();
            new.browse = None;
            new.typed = folder.clone();
            new.at = 0;
            new.busy = Some("Starting it there…");
            new.problem = None;
        }
        host::done_browsing();
        self.start_there(host, "session", folder);
    }

    // ------------------------------------------------------------ on another machine

    /// The sessions on `host` that can be asked for another (see [`asked_among`]).
    fn asked_on(self, host: &str) -> Vec<HubSession> {
        asked_among(self.there.peek().as_deref().unwrap_or_default(), host)
    }

    /// Starts a session on another machine (`what` is `session`, in `dir` there), its
    /// factory (`factory`) or the one with its pull requests (`prs`), and goes to it once the hub lists it.
    fn start_there(mut self, host: String, what: &'static str, dir: String) {
        // What went wrong is said where it was asked: in the box, or over the list.
        let mut say = move |why: String| {
            if *self.asking.peek() == Some(Ask::New) {
                let mut new = self.new.write();
                new.busy = None;
                new.problem = Some(why);
            } else {
                self.problem.set(Some(why));
            }
        };
        if self.starting.peek().contains(&host) {
            return;
        }
        let able = self.asked_on(&host);
        if able.is_empty() {
            return say(format!(
                "Nothing of tamale's is connected on {host} to ask. Open the app there, \
                 with the same hub key (or run `tamale standby` on it, or put a session \
                 of its on your hub), and it can start things from here."
            ));
        }
        self.problem.set(None);
        self.starting.write().insert(host.clone());
        self.run(async move {
            let mut started = Err(String::new());
            for through in &able {
                started = host::start_through(&through.sid, what, &dir).await;
                // One that's been running since before an update doesn't know what's new,
                // and has started nothing: another there may be from after it.
                if !matches!(&started, Err(why) if why == host::UNKNOWN_START) {
                    break;
                }
            }
            let started = started.map_err(|why| match why.as_str() {
                host::UNKNOWN_START => all_too_old(&host),
                _ => why,
            });
            let found = match started {
                Ok(sid) => {
                    // It connects to the hub once it's up, and is listed once it has.
                    let mut found = None;
                    for look in 0..60 {
                        self.list_there().await;
                        found = self
                            .there
                            .peek()
                            .iter()
                            .flatten()
                            .find(|session| session.sid == sid)
                            .cloned();
                        if found.as_ref().is_some_and(|session| session.online) {
                            break;
                        }
                        // Most are there within the first second or two.
                        host::sleep(if look < 25 { 120 } else { 500 }).await;
                    }
                    found.filter(|session| session.online).ok_or_else(|| {
                        format!(
                            "It started on {host}, but hasn't reached your hub yet. It'll be \
                             in the list once it has."
                        )
                    })
                }
                Err(why) => Err(why),
            };
            self.starting.write().remove(&host);
            match found {
                Ok(session) => {
                    if *self.asking.peek() == Some(Ask::New) {
                        self.asking.set(None);
                    }
                    self.open(Listed::There(session));
                }
                Err(why) => say(why),
            }
        });
    }

    /// Goes to another machine's factory, or to its pull requests (`kind`), having the
    /// session started if it isn't running.
    fn open_only_on(mut self, host: String, kind: Kind) {
        self.menu.set(None);
        let running = self
            .there
            .peek()
            .iter()
            .flatten()
            .filter(|session| session.host == host && session.online)
            .map(|session| Listed::There(session.clone()))
            .find(|session| session.kind() == kind);
        match running {
            Some(session) => self.open(session),
            None => self.start_there(host, kind.class(), String::new()),
        }
    }

    // ------------------------------------------------------------ a machine's card

    /// Folds a machine's sessions away, or brings them back.
    fn fold(mut self, key: &str) {
        {
            let mut folded = self.folded.write();
            match folded.iter().position(|kept| kept == key) {
                Some(at) => {
                    folded.remove(at);
                }
                None => folded.push(key.to_string()),
            }
        }
        host::store_set("machinesFolded", &json!(*self.folded.peek()));
    }

    /// Starts naming the machine kept by `key`, which is called `now`.
    fn name(mut self, key: &str, now: &str) {
        self.menu.set(None);
        self.naming.set(Some((key.to_string(), now.to_string())));
        self.run(async move {
            host::next_frame().await;
            if self.naming.peek().is_some() {
                host::focus("machine-name");
                host::set_caret("machine-name", None);
            }
        });
    }

    /// Calls the machine being named what was typed: nothing typed is its own name again.
    /// `screen` is the Mac that is its screen, which goes by the same name from then on.
    fn named(mut self, screen: Option<String>) {
        let Some((key, typed)) = self.naming.take() else {
            return;
        };
        let typed = typed.trim().to_string();
        // A Mac that runs no session has only the name its screen is saved under.
        if !key.starts_with("mac:") {
            {
                let mut names = self.names.write();
                if typed.is_empty() {
                    names.remove(&key);
                } else {
                    names.insert(key.clone(), typed.clone());
                }
            }
            host::store_set("machineNames", &json!(*self.names.peek()));
        }
        #[cfg(target_os = "macos")]
        if let (Some(id), Some(macs)) = (screen, try_consume_context::<crate::macs::Macs>()) {
            let machine = if key.starts_with("mac:") { "" } else { &key };
            macs.rename(&id, &typed, machine);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = screen;
    }

    /// Asks whether to isolate this machine, or to stop: its card's lock.
    fn ask_isolate(mut self) {
        self.menu.set(None);
        let on = !*self.isolated.peek();
        self.asking.set(Some(Ask::Isolate(on)));
        self.run(async move {
            host::next_frame().await;
            host::focus("end-listed-go");
        });
    }

    /// Isolates this machine, or lets it see the others again.
    fn isolate(mut self, on: bool) {
        self.asking.set(None);
        if let Err(why) = host::set_isolated(on) {
            return self.problem.set(Some(why));
        }
        self.problem.set(None);
        self.isolated.set(on);
        if on {
            // What it was looking at of the others goes: their sessions, and their screens.
            if matches!(self.on_screen(), Some(Which::There(_))) {
                self.leave();
            }
            #[cfg(target_os = "macos")]
            {
                if *self.stage.peek() == Stage::Macs {
                    self.leave();
                }
                if let Some(macs) = try_consume_context::<crate::macs::Macs>() {
                    macs.isolate();
                }
            }
        }
        self.run(async move {
            self.list_there().await;
        });
    }

    /// The Macs whose screens the app can show, for their machines' cards: none on an
    /// isolated machine, which doesn't look at the others.
    fn screens(self) -> Vec<Screen> {
        #[cfg(target_os = "macos")]
        if !*self.isolated.read()
            && let Some(macs) = try_consume_context::<crate::macs::Macs>()
        {
            return macs.screens();
        }
        Vec::new()
    }

    /// Opens a Mac's screen up where the session is, to work on it: a click on its
    /// picture on its machine's card.
    #[cfg(target_os = "macos")]
    fn open_screen(mut self, id: &str) {
        self.menu.set(None);
        self.open_macs();
        if *self.stage.peek() == Stage::Macs
            && let Some(macs) = try_consume_context::<crate::macs::Macs>()
        {
            macs.open_up(id);
        }
    }

    // ------------------------------------------------------------ the factory, the pull requests

    pub fn open_factory(self) {
        self.open_only(Kind::Factory);
    }

    pub fn open_prs(self) {
        self.open_only(Kind::Prs);
    }

    /// Goes to the one session of its `kind` this machine has (its factory, its pull
    /// requests), starting it if it isn't running: the menu's, and the buttons on its card.
    fn open_only(mut self, kind: Kind) {
        self.menu.set(None);
        if self.starting_here.peek().is_some() {
            return;
        }
        let running = self
            .sessions
            .peek()
            .iter()
            .flatten()
            .map(|session| Listed::Here(session.clone()))
            .find(|session| session.kind() == kind);
        if let Some(session) = running {
            return self.open(session);
        }
        self.problem.set(None);
        self.starting_here.set(Some(kind));
        // Started from a session of this machine's, it runs on that session's backend.
        let from = match self.on_screen() {
            Some(Which::Here(id)) => Some(id),
            _ => None,
        };
        self.run(async move {
            let started = host::start_only(kind.class(), from).await;
            // Listed before the button says it's running.
            self.list().await;
            self.starting_here.set(None);
            if let Err(why) = started {
                self.problem.set(Some(why));
            }
        });
    }

    // ------------------------------------------------------------ ending one

    /// Ends `session`, which was asked about first. It stays saved, on its machine.
    fn end(mut self, session: Listed) {
        let which = session.which();
        self.asking.set(None);
        self.problem.set(None);
        self.ending.write().insert(which.clone());
        self.run(async move {
            let ended = match &session {
                Listed::Here(here) => {
                    let ended = host::end_session(here.id).await;
                    self.list().await;
                    ended
                }
                Listed::There(there) => {
                    let ended = host::end_hub_session(&there.sid).await;
                    self.list_there().await;
                    ended.map_err(|why| format!("Couldn't close “{}”: {why}", session.title()))
                }
            };
            self.ending.write().remove(&which);
            if let Err(why) = ended {
                self.problem.set(Some(why));
            }
        });
    }

    /// Takes offline sessions off the hub's list. One whose tamale comes back is listed
    /// again.
    fn forget(mut self, sids: Vec<String>) {
        self.asking.set(None);
        self.problem.set(None);
        self.run(async move {
            let forgotten = host::forget_hub_sessions(&sids).await;
            self.list_there().await;
            if let Err(why) = forgotten {
                self.problem.set(Some(why));
            }
        });
    }
}

/// What's said when nothing connected on `host` knows how to start what it was asked for.
/// Its tamale may well be up to date: what's running there is what was asked.
fn all_too_old(host: &str) -> String {
    format!(
        "Everything of tamale's that's running on {host} was started by a version that can't \
         do that yet, and goes on as that version after an update. On {host}, run `tamale \
         update`, then `tamale standby off` and `tamale standby`, and try again."
    )
}

/// Which of `there`, the hub's list, to ask for a session on `host`, in the order to ask
/// them (the next only when one is too old to know the question): those that are connected,
/// and encrypted, so that what's asked is its own key's to ask. The factory or a session
/// of your own first, since what's started takes the backend of the one that's asked; then
/// the machine's standby, which is there for this and starts things on the backend its
/// machine is set up with; a worker last, which may be done before it has answered.
fn asked_among(there: &[HubSession], host: &str) -> Vec<HubSession> {
    let mut able: Vec<&HubSession> = there
        .iter()
        .filter(|session| session.host == host && session.online && session.e2e)
        .collect();
    able.sort_by_key(|session| {
        let rank = match (session.worker, session.standby) {
            (true, _) => 2,
            (false, true) => 1,
            (false, false) => 0,
        };
        (rank, !session.factory, session.chef, &session.sid)
    });
    able.into_iter().cloned().collect()
}

/// Which of `there` to ask what's in a folder on `host`: any that's connected and
/// encrypted knows its machine's folders, so the standby first, which has the least to say
/// of itself to whoever connects, and a worker last, as for starting a session.
fn browsed_among(there: &[HubSession], host: &str) -> Option<HubSession> {
    let mut able: Vec<&HubSession> = there
        .iter()
        .filter(|session| session.host == host && session.online && session.e2e)
        .collect();
    able.sort_by_key(|session| (!session.standby, session.worker, &session.sid));
    able.first().map(|session| (*session).clone())
}

/// What the app kept under the key this machine had before (`old`) put under the one it
/// has now (`new`): a name it was given here, where the new key has none yet. Whether
/// anything moved.
fn carried_over(names: &mut HashMap<String, String>, old: &str, new: &str) -> bool {
    if old.is_empty() || old == new || names.contains_key(new) {
        return false;
    }
    match names.remove(old) {
        Some(name) => {
            names.insert(new.to_string(), name);
            true
        }
        None => false,
    }
}

/// This machine's key in the pane, and the one it had under the name it went by before
/// (see `host::old_host_name`), where that's another.
fn own_keys() -> (String, Option<String>) {
    let now = plain(&host::host_name());
    let before = host::old_host_name()
        .map(|name| plain(&name))
        .filter(|before| !before.is_empty() && *before != now);
    (now, before)
}

/// What each machine is called here, as it was kept; with this machine's, if it was named
/// under the key it had before, under the one it has now.
fn kept_names() -> HashMap<String, String> {
    let mut names: HashMap<String, String> = host::store_get("machineNames")
        .and_then(|kept| serde_json::from_value(kept).ok())
        .unwrap_or_default();
    let (now, before) = own_keys();
    if let Some(before) = before
        && carried_over(&mut names, &before, &now)
    {
        host::store_set("machineNames", &json!(names));
    }
    names
}

/// The machines that were folded away, as that was kept; this machine's, likewise, under
/// the key it has now.
fn kept_folded() -> Vec<String> {
    let mut folded: Vec<String> = host::store_get("machinesFolded")
        .and_then(|kept| serde_json::from_value(kept).ok())
        .unwrap_or_default();
    let (now, before) = own_keys();
    if let Some(before) = before
        && let Some(at) = folded.iter().position(|key| *key == before)
    {
        if folded.contains(&now) {
            folded.remove(at);
        } else {
            folded[at] = now;
        }
        host::store_set("machinesFolded", &json!(folded));
    }
    folded
}

fn now() -> u64 {
    (host::now_ms() / 1000.0) as u64
}

/// The list's order, which only depends on where sessions are: rows that moved when one
/// got busy would be under the pointer one moment and gone the next, and would change what
/// `Alt+1` means. The dots say what's going on. A chef, which looks after the others,
/// comes first.
fn order(sessions: &mut [Session]) {
    sessions.sort_by(|a, b| (!a.chef, &a.cwd, a.id).cmp(&(!b.chef, &b.cwd, b.id)));
}

/// The list, in the hub page's order: chefs, which stand above the machines; then this
/// machine's sessions; then each of the key's other machines', by name. On each machine its
/// pull requests come first, then its factory, its devs, then the rest by folder, those that are gone last.
/// One of this machine's that the hub lists too is reached directly, so it's listed once,
/// as this machine's; what this machine runs that tamale doesn't list (a session kept to
/// its terminal) goes with the rest of this machine's.
///
/// A standby is in neither: it's what a machine keeps on the hub to be asked for sessions,
/// and isn't one. So it's no row, isn't counted on its machine's card, waits for nobody,
/// is never the session the window starts on and isn't one `Alt+↑`/`↓` comes to; what it
/// does for its machine is in [`machines`] and [`Rail::asked_on`].
fn listed(here: &[Session], there: &[HubSession], this: &str) -> Vec<Listed> {
    let mut there: Vec<&HubSession> = there
        .iter()
        .filter(|h| !h.standby && !here.iter().any(|s| s.sid == h.sid))
        .collect();
    there.sort_by_key(|h| &h.sid);
    let here = here
        .iter()
        .filter(|session| !session.standby)
        .cloned()
        .map(Listed::Here);
    let there = there.into_iter().cloned().map(Listed::There);
    let mut rows: Vec<Listed> = here.chain(there).collect();
    // Stable: this machine's stay in the order tamale's are kept in.
    rows.sort_by_cached_key(|row| {
        let chef = row.chef();
        let host = if chef { String::new() } else { row.host(this) };
        let gone = row.doing() == Doing::Offline;
        (
            !chef,
            host != this,
            host,
            row.kind().rank(),
            matches!(row, Listed::There(_)),
            gone,
            row.cwd(),
        )
    });
    after_their_own(rows)
}

/// `rows` with each session that another started right after that one: a dev's workers
/// under the dev, in the order they were in. One whose starter isn't listed stays where it
/// was.
fn after_their_own(rows: Vec<Listed>) -> Vec<Listed> {
    let nested = under(&rows);
    if !nested.contains(&true) {
        return rows;
    }
    let (started, own): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .zip(nested)
        .partition(|(_, nested)| *nested);
    let mut started: Vec<Option<Listed>> = started.into_iter().map(|(row, _)| Some(row)).collect();
    fn place(row: Listed, started: &mut [Option<Listed>], out: &mut Vec<Listed>) {
        let sid = row.sid().to_string();
        out.push(row);
        if sid.is_empty() {
            return;
        }
        for at in 0..started.len() {
            if started[at]
                .as_ref()
                .is_some_and(|child| child.parent() == sid)
                && let Some(child) = started[at].take()
            {
                place(child, started, out);
            }
        }
    }
    let mut out = Vec::new();
    for (row, _) in own {
        place(row, &mut started, &mut out);
    }
    // Two that name each other have no one to come after: they're listed all the same.
    out.extend(started.into_iter().flatten());
    out
}

/// A session that has come to wait for the user, as the desktop is told of it.
#[derive(Clone, PartialEq, Debug)]
struct Notice {
    which: Which,
    /// What the session is called.
    title: String,
    /// What it waits for, and where it is if that's another machine.
    body: String,
}

impl Notice {
    /// What the notification is known by, so a session has one at a time.
    fn id(&self) -> String {
        match &self.which {
            Which::Here(id) => format!("session-{id}"),
            Which::There(sid) => format!("session-{sid}"),
        }
    }
}

/// Those of `rows` that wait for the user and didn't when the lists were last looked
/// through (`waited`), in the list's order. A factory with work up for a verdict says
/// nothing while a dev on its machine waits: it's that dev's work, and the dev says so.
fn newly_waiting(rows: &[Listed], waited: &HashSet<Which>, this: &str) -> Vec<Notice> {
    let dev_waits = |host: &str| {
        rows.iter().any(|row| {
            row.kind() == Kind::Dev && row.host(this) == host && row.waits_for().is_some()
        })
    };
    rows.iter()
        .filter(|row| row.doing() != Doing::Offline && !waited.contains(&row.which()))
        .filter_map(|row| {
            let what = row.waits_for()?;
            let host = row.host(this);
            let devs = row.kind() == Kind::Factory && what.contains("for your verdict");
            if devs && dev_waits(&host) {
                return None;
            }
            Some(Notice {
                which: row.which(),
                title: row.title(),
                body: if host == this {
                    what
                } else {
                    format!("{what} · on {host}")
                },
            })
        })
        .collect()
}

/// How often the sessions are looked through for one that has come to wait: this
/// machine's each time, the hub's every few.
const WATCH: std::time::Duration = std::time::Duration::from_secs(5);
const WATCH_HUB_EVERY: u32 = 3;

/// Notifies of each session that comes to wait for the user: a tool call to allow, work up
/// for a verdict, a sign-in. For as long as the app runs, and on its own rather than from
/// the list the window keeps: what the window draws from only runs on once each change
/// has been drawn, which a window out of sight doesn't do, and out of sight is when a
/// notification is the only way to hear of it. What already waits the first time is how
/// things are, not news; nor is the session being looked at, which says so itself.
fn watch_waiting() {
    host::keep_listening();
    tokio::spawn(async {
        let this = host::host_name();
        let mut here: Vec<Session> = Vec::new();
        let mut there: Option<Vec<HubSession>> = None;
        let mut waited: Option<HashSet<Which>> = None;
        let mut pass = 0u32;
        loop {
            if let Ok(running) = host::sessions().await {
                here = running;
            }
            // This goes on with the window out of sight, where the list's own looks are
            // few: the machine's standby is kept up from here as well.
            tokio::spawn(host::keep_standby());
            // The hub's first answer is how things are there, too.
            let mut hub_is_new = false;
            if pass.is_multiple_of(WATCH_HUB_EVERY)
                && let Ok(Some(listed)) = host::hub_sessions().await
            {
                hub_is_new = there.is_none();
                there = Some(listed);
            }
            pass = pass.wrapping_add(1);
            let rows = listed(&here, there.as_deref().unwrap_or_default(), &this);
            if let Some(waited) = &waited {
                let looking = match host::looked_at() {
                    Some((Some(id), _)) => Some(Which::Here(id)),
                    Some((None, sid)) => Some(Which::There(sid)),
                    None => None,
                };
                for notice in newly_waiting(&rows, waited, &this) {
                    let known = hub_is_new && matches!(notice.which, Which::There(_));
                    if !known && Some(&notice.which) != looking.as_ref() {
                        host::notify(&notice.id(), &notice.title, &notice.body);
                    }
                }
            }
            waited = Some(
                rows.iter()
                    .filter(|row| row.waits_for().is_some())
                    .map(Listed::which)
                    .collect(),
            );
            tokio::time::sleep(WATCH).await;
        }
    });
}

/// What to put above each of `rows`, where a machine's start: its name, whether it's
/// connected, and what runs there. A chef stands above them all, so it's under nothing.
fn groups(rows: &[Listed], this: &str) -> Vec<Option<Group>> {
    let machine = |row: &Listed| (!row.chef()).then(|| row.host(this));
    let mut last: Option<String> = None;
    rows.iter()
        .map(|row| {
            let host = machine(row)?;
            if last.as_ref() == Some(&host) {
                return None;
            }
            last = Some(host.clone());
            let on: Vec<&Listed> = rows
                .iter()
                .filter(|r| machine(r).as_ref() == Some(&host))
                .collect();
            let kinds = |kind: &[Kind]| on.iter().filter(|r| kind.contains(&r.kind())).count();
            Some(Group {
                this: host == this,
                online: host == this || on.iter().any(|r| r.doing() != Doing::Offline),
                prs: kinds(&[Kind::Prs]) > 0,
                factory: kinds(&[Kind::Factory]) > 0,
                devs: kinds(&[Kind::Dev]),
                sessions: kinds(&[Kind::Worker, Kind::Session]),
                waiting: on.iter().filter(|r| r.doing() == Doing::Approval).count(),
                name: if host.is_empty() {
                    "Another machine".into()
                } else {
                    host
                },
            })
        })
        .collect()
}

/// A path's last part: the project's folder.
fn folder(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

/// The last two parts of a path: enough to tell projects apart in a narrow list.
fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() > 2 {
        parts[parts.len() - 2..].join("/")
    } else {
        path.to_string()
    }
}

/// How long ago, in a letter: nothing under a minute.
fn ago(secs: u64) -> String {
    match secs {
        0..60 => String::new(),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

/// The new session box's rows for what's typed: an address is somewhere to go, what starts
/// like a path is a folder to start in, and there's always the system's dialog. With
/// nothing typed, the folders sessions already run in are offered too.
///
/// On another machine (`there`) it's the same, but for the address, which is this
/// machine's to open: a folder typed, one picked by looking through that machine's folders
/// (this machine's dialog can't), or one of those its sessions run in.
fn new_rows(typed: &str, folders: &[String], there: bool) -> Vec<NewRow> {
    let typed = typed.trim();
    let mut rows = Vec::new();
    if !there && (typed.starts_with("http://") || typed.starts_with("https://")) {
        rows.push(NewRow::Address(typed.to_string()));
    } else if typed.starts_with(['~', '/']) {
        rows.push(NewRow::Start(typed.to_string()));
    }
    rows.push(NewRow::Choose);
    if typed.is_empty() {
        rows.extend(folders.iter().cloned().map(NewRow::Start));
    }
    rows
}

// ---------------------------------------------------------------- the window

/// The window: the list of sessions, the seam, and the session beside them.
#[component]
pub fn Shell() -> Element {
    let rail = use_context::<Rail>();
    let stage = *rail.stage.read();
    let off = *rail.off.read();
    let width = *rail.width.read();
    let drag = *rail.drag.read();
    let style = format!("--rail: {}px", width.unwrap_or(WIDTH).round());
    let session = match stage {
        Stage::Session(n) => Some(n),
        _ => None,
    };
    let mut rail_drag = rail.drag;
    let finish = move |_| {
        // A click on the put-away list's seam opens it again.
        let opened = rail_drag.peek().is_some_and(|drag| !drag.moved) && *rail.off.peek();
        rail_drag.set(None);
        rail.set_rail(*rail.width.peek(), *rail.off.peek() && !opened, true);
    };
    rsx! {
        div { class: if off { "shell rail-off" } else { "shell" }, id: "shell", style: "{style}",
            // The sessions: always beside the one showing.
            aside { class: "rail", id: "rail", List {} }
            // Only while the list is put away: a plain way to get it back.
            button {
                r#type: "button",
                class: "rail-show",
                id: "rail-show",
                "aria-label": "Show the sessions",
                title: "Show the sessions",
                onclick: move |_| rail.set_rail(width, false, true),
                {icon(I::Chev)}
            }
            // Drag to resize the list, or all the way left to put it away; a click brings
            // it back.
            div {
                class: if drag.is_some() { "rail-seam on" } else { "rail-seam" },
                id: "rail-seam",
                role: "separator",
                "aria-orientation": "vertical",
                "aria-label": "Resize the list of machines",
                tabindex: "0",
                title: if off { "Show the sessions" } else { "Drag to resize · drag left to hide · double-click to reset" },
                onpointerdown: move |ev| {
                    if ev.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) {
                        return;
                    }
                    ev.prevent_default();
                    rail_drag.set(Some(Drag { start: ev.client_coordinates().x, before: width, moved: false }));
                },
                ondoubleclick: move |_| rail.set_rail(None, false, true),
                onkeydown: move |ev| {
                    let by = match ev.key() {
                        Key::Enter => return rail.toggle(),
                        Key::Character(c) if c == " " => return rail.toggle(),
                        Key::ArrowLeft => -24.0,
                        Key::ArrowRight => 24.0,
                        _ => return,
                    };
                    ev.prevent_default();
                    let next = if off { 0.0 } else { width.unwrap_or(WIDTH) } + by;
                    rail.set_rail(if next < OFF { width } else { Some(next) }, next < OFF, true);
                },
            }
            // The session's page, as a hub's frame holds it: its own name is on the list.
            div { class: "stage framed", id: "stage",
                match stage {
                    Stage::Opening => rsx! { p { class: "frames-note", id: "frames-note", "Opening the session…" } },
                    Stage::Empty => rsx! { Placeholder {} },
                    Stage::Session(_) => rsx! {},
                    #[cfg(target_os = "macos")]
                    Stage::Macs => rsx! { crate::macs::Panel {} },
                }
                // One of a list, by its number: a new number is a new one, not the old one
                // updated.
                for n in session {
                    crate::ui::Root { key: "{n}" }
                }
            }
            NewDialog {}
            EndDialog {}
            {macs_asked()}
            // Over everything while the seam is dragged, so the pointer stays the drag's.
            if let Some(drag) = drag {
                div {
                    class: "dragmask",
                    onpointermove: move |ev| {
                        let x = ev.client_coordinates().x;
                        let moved = drag.moved || (x - drag.start).abs() > 3.0;
                        if !moved {
                            return;
                        }
                        if !drag.moved {
                            rail_drag.set(Some(Drag { moved, ..drag }));
                        }
                        // The list starts at the window's edge, so the pointer is its width.
                        rail.set_rail(if x < OFF { drag.before } else { Some(x) }, x < OFF, false);
                    },
                    onpointerup: finish,
                    onpointercancel: finish,
                }
            }
        }
    }
}

/// The pane: a chef if there is one, then a card for each machine.
#[component]
fn List() -> Element {
    let mut rail = use_context::<Rail>();
    // Read here so the list follows both of the lists it's made of.
    let answered = rail.sessions.read().is_some();
    let _ = rail.there.read();
    let problem = rail.problem.read().clone();
    let hub_problem = rail.hub_problem.read().clone();
    let ending = rail.ending.read().clone();
    let now = *rail.now.read();
    // Read here so the row that's marked follows the session on screen.
    let stage = *rail.stage.read();
    let on_screen = rail.on_screen();
    let isolated = *rail.isolated.read();
    let rows = rail.rows();
    let this = host::host_name();
    let screens = rail.screens();
    let cards = machines(
        &rows,
        &this,
        &screens,
        rail.there.peek().as_deref().unwrap_or_default(),
    );
    let chefs: Vec<Listed> = rows.iter().filter(|row| row.chef()).cloned().collect();
    let none = answered && rows.is_empty();
    let offline: Vec<String> = rows
        .iter()
        .filter_map(|row| match row {
            Listed::There(session) if !session.online => Some(session.sid.clone()),
            _ => None,
        })
        .collect();
    let menu_open = rail.menu.read().is_some();
    rsx! {
        div { class: "brand",
            span { class: "mark", "🫔" }
            span { class: "name", "tamale" }
            if isolated {
                span { class: "brand-isolated", id: "isolated", title: "This machine is isolated: it leaves your other machines alone",
                    {icon(I::Lock)}
                    "isolated"
                }
            }
            span { class: "grow" }
            {macs_button(rail, stage)}
            button {
                r#type: "button",
                class: "rail-refresh",
                id: "refresh-sessions",
                title: "Check for sessions now  ⌘R",
                "aria-label": "Check for sessions now",
                onclick: move |_| rail.refresh(),
                {icon(I::Reload)}
            }
        }
        // A Mac's picture on its card is the app's to draw, over the page: only while all of
        // its box is in here, which is what scrolls.
        nav { class: "rail-list", "aria-label": "Machines", "data-mac-within": "",
            if let Some(problem) = problem {
                p { class: "empty problem", id: "rail-problem", "{problem}" }
            }
            div { id: "sessions",
                for session in chefs {
                    Row {
                        key: "{session.which():?}",
                        active: on_screen == Some(session.which()),
                        closing: ending.contains(&session.which()),
                        now,
                        nested: false,
                        session,
                    }
                }
                for card in cards {
                    MachineCard {
                        key: "{card.key}",
                        none: none && card.group.this,
                        card,
                        on_screen: on_screen.clone(),
                        ending: ending.clone(),
                        now,
                    }
                }
            }
            if let Some(problem) = hub_problem {
                p { class: "empty problem", id: "hub-problem", "{problem}" }
            }
            // Under a machine's menu, over everything else: a press outside it puts it away.
            if menu_open {
                div { class: "menu-shade", id: "menu-shade", onclick: move |_| rail.menu.set(None) }
            }
        }
        if !offline.is_empty() {
            button {
                r#type: "button",
                class: "rail-clear",
                id: "clear-offline",
                onclick: move |_| {
                    rail.asking.set(Some(Ask::Clear(offline.clone())));
                    rail.run(async move {
                        host::next_frame().await;
                        host::focus("end-listed-go");
                    });
                },
                "Clear {offline.len()} offline"
            }
        }
    }
}

/// The way to all your other Macs' screens side by side, at the head of the pane: on a
/// Mac, which is what shows them. Each one's own way in is on its machine's card.
#[cfg(target_os = "macos")]
fn macs_button(rail: Rail, stage: Stage) -> Element {
    let on = stage == Stage::Macs;
    if *rail.isolated.read() {
        return rsx! {};
    }
    rsx! {
        button {
            r#type: "button",
            class: if on { "rail-refresh on" } else { "rail-refresh" },
            id: "remote-macs",
            title: if on {
                "Put your other Macs' screens away"
            } else {
                "All your other Macs' screens side by side, and the way to add one  ⇧⌘M"
            },
            "aria-label": "Remote Macs",
            "aria-pressed": if on { "true" } else { "false" },
            onclick: move |_| rail.toggle_macs(),
            {icon(I::Screens)}
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn macs_button(_rail: Rail, _stage: Stage) -> Element {
    rsx! {}
}

/// What the Macs ask (a Mac to save, an access key, this Mac's own sharing): over the
/// window, wherever it was asked from.
#[cfg(target_os = "macos")]
fn macs_asked() -> Element {
    rsx! { crate::macs::Asked {} }
}

#[cfg(not(target_os = "macos"))]
fn macs_asked() -> Element {
    rsx! {}
}

/// What one of a machine's menu rows does.
#[derive(Clone, PartialEq, Debug)]
enum Chosen {
    Name,
    /// Another machine's pull requests: this one's have a button.
    Prs,
    Isolate,
    ClearOffline,
    #[cfg(target_os = "macos")]
    Screen(crate::macs::ScreenAsk),
    #[cfg(target_os = "macos")]
    AddScreen,
    #[cfg(target_os = "macos")]
    Share,
}

/// One machine: what it's called and whether it's connected, what can be started there,
/// its screen if it's a Mac the app can show, and its sessions.
#[component]
fn MachineCard(
    card: Machine,
    none: bool,
    on_screen: Option<Which>,
    ending: HashSet<Which>,
    now: u64,
) -> Element {
    let mut rail = use_context::<Rail>();
    let names = rail.names.read().clone();
    let name = card.name(&names);
    let group = card.group.clone();
    let this = group.this;
    let key = card.key.clone();
    let folded = rail.folded.read().contains(&key);
    let menu = rail.menu.read().as_deref() == Some(key.as_str());
    let naming = rail
        .naming
        .read()
        .clone()
        .filter(|(named, _)| *named == key)
        .map(|(_, typed)| typed);
    let isolated = *rail.isolated.read();
    let stage = *rail.stage.read();
    let starting = !card.host.is_empty() && rail.starting.read().contains(&card.host);
    let starting_here = rail.starting_here.read().filter(|_| this);
    let starting_factory = starting_here == Some(Kind::Factory);
    let starting_prs = starting_here == Some(Kind::Prs);
    // Read here so what can be asked of it follows the hub's list.
    let _ = rail.there.read();
    // Something there is connected to ask for a session: always so here.
    let reach = this || (!card.host.is_empty() && !rail.asked_on(&card.host).is_empty());
    let (has_factory, has_prs) = (group.factory, group.prs);
    let summary = group.summary();
    // Under its name: what its sessions call it, where that isn't what it's called here,
    // and what runs there.
    let own = match card.host.as_str() {
        "" => String::new(),
        host if host != name => host.to_string(),
        _ => String::new(),
    };
    let sub = [own.as_str(), summary.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let state = if group.online { "online" } else { "offline" };
    let title = format!(
        "{}{}: {}{}",
        if card.host.is_empty() {
            &name
        } else {
            &card.host
        },
        if this { " (this machine)" } else { "" },
        if group.online {
            "connected"
        } else {
            "not connected"
        },
        if summary.is_empty() {
            String::new()
        } else {
            format!(" · {summary}")
        },
    );
    let screen = card.screen.clone();
    let peeked = screen.as_ref().is_some_and(|screen| screen.peeked);
    let offline = card.offline();
    let class = format!(
        "machine-card {state}{}{}{}",
        if this { " this" } else { "" },
        if folded { " folded" } else { "" },
        if menu { " menu-open" } else { "" },
    );
    // What's missing where nothing there can be asked: its standby, which the app keeps
    // up wherever it runs with the key, or any session of its on the hub.
    let unreachable = format!(
        "tamale on {name} isn't on your hub to ask. Open the app there, with the same hub key (or run `tamale standby` on it, or put a session of its on your hub), and this starts things there"
    );
    let (fold_key, name_key, menu_key) = (key.clone(), key.clone(), key.clone());
    let (new_host, factory_host, prs_host) =
        (card.host.clone(), card.host.clone(), card.host.clone());
    let (new_name, shown_name) = (name.clone(), name.clone());
    let screen_id = screen.as_ref().map(|screen| screen.id.clone());
    let named_screen = screen_id.clone();
    let named_on_blur = screen_id.clone();
    let chosen_screen = screen_id.clone();
    let chosen_key = key.clone();
    let chosen_name = name.clone();
    let chosen_offline = offline.clone();
    let choose = move |chosen: Chosen| {
        rail.menu.set(None);
        match chosen {
            Chosen::Name => rail.name(&chosen_key, &chosen_name),
            Chosen::Prs => rail.open_only_on(prs_host.clone(), Kind::Prs),
            Chosen::Isolate => rail.ask_isolate(),
            Chosen::ClearOffline => {
                rail.asking.set(Some(Ask::Clear(chosen_offline.clone())));
                rail.run(async move {
                    host::next_frame().await;
                    host::focus("end-listed-go");
                });
            }
            #[cfg(target_os = "macos")]
            Chosen::Screen(ask) => {
                if let (Some(id), Some(macs)) = (
                    chosen_screen.clone(),
                    try_consume_context::<crate::macs::Macs>(),
                ) {
                    if ask == crate::macs::ScreenAsk::Open {
                        rail.open_screen(&id);
                    } else {
                        macs.screen_ask(&id, ask);
                    }
                }
            }
            #[cfg(target_os = "macos")]
            Chosen::AddScreen => {
                if let Some(macs) = try_consume_context::<crate::macs::Macs>() {
                    macs.ask_add_for(&chosen_key, &chosen_name);
                }
            }
            #[cfg(target_os = "macos")]
            Chosen::Share => {
                if let Some(macs) = try_consume_context::<crate::macs::Macs>() {
                    macs.ask_share();
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = &chosen_screen;
    };
    let rows = card.rows.clone();
    rsx! {
        section { class: "{class}", "data-machine": "{name}", "data-host": "{card.host}", "data-key": "{key}",
            header { class: "group machine {state}", title: "{title}",
                button {
                    r#type: "button",
                    class: "machine-fold",
                    title: if folded { "Show what runs there" } else { "Fold it away" },
                    "aria-label": if folded { "Show {name}'s sessions" } else { "Fold {name}'s sessions away" },
                    "aria-expanded": if folded { "false" } else { "true" },
                    onclick: move |_| rail.fold(&fold_key),
                    {icon(I::Chev)}
                }
                span { class: "machine-dot" }
                div { class: "machine-id",
                    if let Some(typed) = naming {
                        input {
                            class: "machine-naming",
                            id: "machine-name",
                            "aria-label": "What to call this machine",
                            placeholder: "{group.name}",
                            spellcheck: "false",
                            autocomplete: "off",
                            value: "{typed}",
                            oninput: move |ev| {
                                if let Some((_, typed)) = rail.naming.write().as_mut() {
                                    *typed = ev.value();
                                }
                            },
                            onkeydown: move |ev| {
                                if ev.key() == Key::Enter {
                                    ev.prevent_default();
                                    rail.named(named_screen.clone());
                                }
                            },
                            onblur: move |_| rail.named(named_on_blur.clone()),
                        }
                    } else {
                        span {
                            class: "machine-name",
                            title: "Double-click to call it something else",
                            ondoubleclick: move |_| rail.name(&name_key, &shown_name),
                            "{name}"
                        }
                    }
                    if this || !sub.is_empty() || !group.online {
                        span { class: "machine-what",
                            if this {
                                span { class: "here", "this machine" }
                            } else if !group.online && !card.host.is_empty() {
                                span { class: "here", "offline" }
                            }
                            "{sub}"
                        }
                    }
                }
                if group.waiting > 0 {
                    span { class: "machine-waiting", title: "{group.waiting} waiting for you", "{group.waiting}" }
                }
                div { class: "machine-tools",
                    if let Some(screen) = &screen {
                        {screen_tool(rail, screen, &name)}
                    }
                    // On every card, a Mac known only by its screen too: dim there, and
                    // saying what it takes.
                    button {
                        r#type: "button",
                        class: "machine-tool",
                        id: if this { "new-session" },
                        "data-new": "{card.host}",
                        disabled: !reach || starting,
                        title: if !reach { "{unreachable}" } else if this { "Start a session in a folder  ⌘N" } else { "Start a session on {name}" },
                        "aria-label": "New session on {name}",
                        onclick: move |_| {
                            if this {
                                rail.ask_new();
                            } else {
                                rail.ask_new_on(Some((new_host.clone(), new_name.clone())));
                            }
                        },
                        {icon(I::Plus)}
                    }
                    button {
                        r#type: "button",
                        class: if has_factory { "machine-tool factory on" } else { "machine-tool factory" },
                        id: if this { "start-factory" },
                        "data-factory": "{card.host}",
                        disabled: !reach || starting || starting_factory,
                        "aria-busy": if starting || starting_factory { "true" } else { "false" },
                        title: if !reach {
                            "{unreachable}"
                        } else if starting || starting_factory {
                            "Starting…"
                        } else if has_factory {
                            "Open its factory: the board of tickets and the devs that work them"
                        } else {
                            "Start its factory: a board of tickets and the devs that work them"
                        },
                        "aria-label": if has_factory { "Open the factory on {name}" } else { "Start the factory on {name}" },
                        onclick: move |_| {
                            if this {
                                rail.open_factory();
                            } else {
                                rail.open_only_on(factory_host.clone(), Kind::Factory);
                            }
                        },
                        {icon(I::Board)}
                    }
                    if this {
                        button {
                            r#type: "button",
                            class: if has_prs { "machine-tool prs on" } else { "machine-tool prs" },
                            id: "start-prs",
                            disabled: starting_here.is_some(),
                            "aria-busy": if starting_prs { "true" } else { "false" },
                            title: if starting_prs { "Starting…" } else { "Your pull requests: what needs you, what's new, and a reviewer for each  ⇧⌘P" },
                            "aria-label": "Your pull requests",
                            onclick: move |_| rail.open_prs(),
                            {icon(I::Pull)}
                        }
                        button {
                            r#type: "button",
                            class: if isolated { "machine-tool lock on" } else { "machine-tool lock" },
                            id: "isolate",
                            title: if isolated { "Isolated: this machine leaves your other machines alone. Click to let it see them again" } else { "Isolate this machine: have it leave your other machines alone" },
                            "aria-label": if isolated { "Stop isolating this machine" } else { "Isolate this machine" },
                            "aria-pressed": if isolated { "true" } else { "false" },
                            onclick: move |_| rail.ask_isolate(),
                            {icon(if isolated { I::Lock } else { I::Unlock })}
                        }
                    }
                    button {
                        r#type: "button",
                        class: if menu { "machine-tool more on" } else { "machine-tool more" },
                        "data-menu": "{key}",
                        title: "Rename, and the rest",
                        "aria-label": "More for {name}",
                        "aria-haspopup": "menu",
                        "aria-expanded": if menu { "true" } else { "false" },
                        onclick: move |_| {
                            let open = rail.menu.peek().as_deref() == Some(menu_key.as_str());
                            rail.menu.set((!open).then(|| menu_key.clone()));
                        },
                        {icon(I::More)}
                    }
                }
                if menu {
                    div { class: "machine-menu", role: "menu", "aria-label": "{name}",
                        MenuRow { label: "Rename…", onchoose: { let mut choose = choose.clone(); move |_| choose(Chosen::Name) } }
                        if !this && reach {
                            MenuRow { label: "Its pull requests", onchoose: { let mut choose = choose.clone(); move |_| choose(Chosen::Prs) } }
                        }
                        {screen_rows(&card, isolated, choose.clone())}
                        if this {
                            MenuRow {
                                label: if isolated { "Stop isolating this machine…" } else { "Isolate this machine…" },
                                onchoose: { let mut choose = choose.clone(); move |_| choose(Chosen::Isolate) },
                            }
                        }
                        if !offline.is_empty() {
                            MenuRow {
                                label: "Clear {offline.len()} offline",
                                danger: true,
                                onchoose: { let mut choose = choose.clone(); move |_| choose(Chosen::ClearOffline) },
                            }
                        }
                    }
                }
            }
            if peeked && let Some(screen) = &screen {
                {screen_shot(rail, screen, stage, menu)}
            }
            if !folded {
                div { class: "machine-rows",
                    for (session, nested) in rows {
                        Row {
                            key: "{session.which():?}",
                            active: on_screen == Some(session.which()),
                            closing: ending.contains(&session.which()),
                            now,
                            nested,
                            session,
                        }
                    }
                    if card.rows.is_empty() {
                        p { class: "machine-none", id: if none { "empty" },
                            if this {
                                "Nothing is running here. "
                                b { "+" }
                                " starts a session in a folder you pick, the board beside it the tamale factory."
                            } else if card.host.is_empty() {
                                "tamale on this Mac isn't on your hub: open the app there with the same hub key, and "
                                b { "+" }
                                " starts sessions on it from here. Its screen is a click away."
                            } else if reach {
                                "Nothing is running there. "
                                b { "+" }
                                " starts a session on it, the board beside it its factory."
                            } else {
                                "Nothing is running there."
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One of a machine's menu rows.
#[component]
fn MenuRow(label: String, #[props(default)] danger: bool, onchoose: EventHandler<()>) -> Element {
    rsx! {
        button {
            r#type: "button",
            class: if danger { "machine-menu-row danger" } else { "machine-menu-row" },
            role: "menuitem",
            onclick: move |_| onchoose.call(()),
            "{label}"
        }
    }
}

/// The small picture of a screen on its machine's card: whether its Mac is connected, and
/// a click for its picture, there on the card.
#[cfg(target_os = "macos")]
fn screen_tool(rail: Rail, screen: &Screen, name: &str) -> Element {
    let _ = rail;
    let (id, peeked) = (screen.id.clone(), screen.peeked);
    let title = match (peeked, screen.state) {
        (true, _) => format!("Put {name}'s screen away"),
        (false, "live") => format!("Show {name}'s screen here"),
        (false, _) => format!("Connect to {name}'s screen and show it here"),
    };
    rsx! {
        button {
            r#type: "button",
            class: if peeked { "machine-tool screen on" } else { "machine-tool screen" },
            "data-screen": "{screen.id}",
            "data-state": "{screen.state}",
            title: "{title}",
            "aria-label": "{title}",
            "aria-pressed": if peeked { "true" } else { "false" },
            onclick: move |_| {
                if let Some(macs) = try_consume_context::<crate::macs::Macs>() {
                    macs.peek(&id, !peeked);
                }
            },
            {icon(I::Machine)}
            span { class: "screen-dot {screen.state}" }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn screen_tool(_rail: Rail, _screen: &Screen, _name: &str) -> Element {
    rsx! {}
}

/// A Mac's screen on its machine's card: its picture, which the app draws over this box
/// as it does over a tile's (`macs.rs`), or what's in the way of one. A click opens it up
/// where the session is, to work on it.
#[cfg(target_os = "macos")]
fn screen_shot(rail: Rail, screen: &Screen, stage: Stage, under_menu: bool) -> Element {
    let live = screen.state == "live";
    // While the Macs are where the session is, its picture is there.
    let staged = stage == Stage::Macs;
    let shape = match screen
        .picture
        .filter(|(width, height)| live && *width > 0 && *height > 0)
    {
        Some((width, height)) => format!("aspect-ratio: {width} / {height}"),
        None => String::new(),
    };
    let (open_id, key_id, again_id) = (screen.id.clone(), screen.id.clone(), screen.id.clone());
    let act = move |id: &str, ask: crate::macs::ScreenAsk| {
        if let Some(macs) = try_consume_context::<crate::macs::Macs>() {
            macs.screen_ask(id, ask);
        }
    };
    rsx! {
        div { class: "machine-screen", "data-screen-of": "{screen.id}", "data-state": "{screen.state}",
            div {
                class: if live && staged { "machine-shot aside" } else if live { "machine-shot live" } else { "machine-shot" },
                style: if !staged { "{shape}" },
                role: if live { "button" },
                tabindex: if live { "0" },
                title: if live { "Open it up, to work on it" },
                "aria-label": if live { "Open {screen.name}'s screen" },
                // Only a live one has a picture to be put here, and not while its card's
                // menu is open: nothing of the page can be drawn over a picture.
                "data-mac": if live && !staged && !under_menu { "{screen.id}" },
                onclick: move |_| {
                    if live {
                        rail.open_screen(&open_id);
                    }
                },
                if live && staged {
                    p { "Its screen is open beside this." }
                } else if !live {
                    p { "{screen.says}" }
                    if screen.wants_key {
                        button { r#type: "button", class: "btn sm", onclick: move |ev| { ev.stop_propagation(); act(&key_id, crate::macs::ScreenAsk::Key) }, "Enter its access key…" }
                    } else if !screen.connected {
                        button { r#type: "button", class: "btn sm", onclick: move |ev| { ev.stop_propagation(); act(&again_id, crate::macs::ScreenAsk::Connect) }, "Connect" }
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn screen_shot(_rail: Rail, _screen: &Screen, _stage: Stage, _under_menu: bool) -> Element {
    rsx! {}
}

/// A machine's menu rows about its screen: what can be done with the Mac that is one, or
/// the way to say which Mac is; and on this Mac, the way to share its own.
#[cfg(target_os = "macos")]
fn screen_rows(
    card: &Machine,
    isolated: bool,
    choose: impl FnMut(Chosen) + Clone + 'static,
) -> Element {
    use crate::macs::ScreenAsk;
    let row = |label: &str, chosen: Chosen, danger: bool| {
        let mut choose = choose.clone();
        rsx! {
            MenuRow { label: "{label}", danger, onchoose: move |_| choose(chosen.clone()) }
        }
    };
    if card.group.this {
        return row("Share this Mac's screen…", Chosen::Share, false);
    }
    if isolated {
        return rsx! {};
    }
    match &card.screen {
        Some(screen) => rsx! {
            if screen.state == "live" {
                {row("Open its screen", Chosen::Screen(ScreenAsk::Open), false)}
            }
            if screen.wants_key {
                {row("Enter its screen's access key…", Chosen::Screen(ScreenAsk::Key), false)}
            } else if screen.connected {
                {row("Disconnect its screen", Chosen::Screen(ScreenAsk::Disconnect), false)}
            } else {
                {row("Connect its screen", Chosen::Screen(ScreenAsk::Connect), false)}
            }
            {row("Forget its screen…", Chosen::Screen(ScreenAsk::Forget), true)}
        },
        None => row("Add its screen…", Chosen::AddScreen, false),
    }
}

#[cfg(not(target_os = "macos"))]
fn screen_rows(
    _card: &Machine,
    _isolated: bool,
    _choose: impl FnMut(Chosen) + Clone + 'static,
) -> Element {
    rsx! {}
}

/// One session in the list: what it's called and what it's up to, and its close button.
/// A `nested` one is under the session before it that started it.
#[component]
fn Row(session: Listed, nested: bool, active: bool, closing: bool, now: u64) -> Element {
    let mut rail = use_context::<Rail>();
    let chef = session.chef();
    let kind = session.kind();
    let doing = session.doing();
    let state = doing.class();
    let title = session.title();
    let (when, details) = match &session {
        Listed::Here(here) => (
            ago(now.saturating_sub(here.since)),
            format!(
                "{}{}",
                here.cwd.display(),
                if here.attached {
                    "\nAlso open in a terminal"
                } else {
                    ""
                }
            ),
        ),
        Listed::There(there) => {
            let viewing = match there.viewers {
                0 => String::new(),
                n => format!("{n} viewing"),
            };
            (
                ago(there.idle),
                [&there.host, &there.cwd, &there.model, &viewing]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .cloned()
                    .collect::<Vec<String>>()
                    .join("\n"),
            )
        }
    };
    // Which machine a chef on another one is on, as the hub's page says.
    let around = match &session {
        Listed::Here(_) => String::new(),
        Listed::There(there) => format!(" · {}", there.host),
    };
    let meta = match (closing, chef, doing) {
        (true, true, _) => "Stopping…".to_string(),
        (true, false, _) => "Closing…".to_string(),
        (_, true, Doing::Offline) => format!("Offline{around}"),
        (_, true, Doing::Busy) => "Asking around…".to_string(),
        (_, true, _) => format!("Looks after every session{around}"),
        _ => session.meta(),
    };
    // A dev or a worker says so: its title is the work it has, as any session's is.
    let tagged = matches!(kind, Kind::Dev | Kind::Worker);
    let when = if doing == Doing::Idle {
        when
    } else {
        String::new()
    };
    // Only the hub says whether one of its sessions is encrypted, and it's said when not.
    let plain = matches!(&session, Listed::There(there) if !there.e2e);
    let gone = doing == Doing::Offline;
    let on = !gone && !closing;
    let (id, sid) = match session.which() {
        Which::Here(id) => (Some(id.to_string()), None),
        Which::There(sid) => (None, Some(sid)),
    };
    let what = if gone {
        "Remove from the list"
    } else if chef {
        "Stop the chef"
    } else {
        "Close this session"
    };
    let class = format!(
        "session{}{}{}{}",
        if gone { " offline" } else { "" },
        if kind == Kind::Session { "" } else { " " },
        kind.class(),
        if active { " active" } else { "" }
    );
    let labelled = chef && !gone;
    let (clicked, entered, asked) = (session.clone(), session.clone(), session.clone());
    let pressed = session.clone();
    let pointed = match &session {
        Listed::There(there) => Some(there.clone()),
        Listed::Here(_) => None,
    };
    rsx! {
        div { class: if chef { "session-row chef" } else if nested { "session-row nested" } else { "session-row" },
            div {
                class: "{class}",
                role: "link",
                tabindex: "0",
                "data-id": id.clone(),
                "data-sid": sid.clone(),
                title: "{details}",
                onpointerenter: move |_| if pointed.is_some() { rail.over(pointed.as_ref()) },
                onpointerleave: move |_| if rail.over.peek().is_some() { rail.over(None) },
                // A mouse's press is enough: it goes there as the button goes down.
                onpointerdown: move |ev| {
                    let primary = ev.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary);
                    // One that opens in the browser waits for the click, or it would twice.
                    if primary && !plain && ev.pointer_type() == "mouse" && ev.modifiers().is_empty() {
                        rail.open(pressed.clone());
                    }
                },
                onclick: move |_| rail.open(clicked.clone()),
                onkeydown: move |ev| if ev.key() == Key::Enter { rail.open(entered.clone()) },
                if chef {
                    span { class: "chef-mark", "🫔" }
                } else {
                    span { class: "dot {state}" }
                }
                span { class: "title", "{title}" }
                if chef {
                    span { class: if on { "switch on" } else { "switch off" }, if on { "On" } else { "Off" } }
                } else {
                    span { class: "when", "{when}" }
                }
                span { class: "meta {state}",
                    if tagged {
                        span { class: "kind", "{kind.class()}" }
                        " "
                    }
                    "{meta}"
                    if plain {
                        " "
                        span { class: "tag", "not encrypted" }
                    }
                }
            }
            // What a session's own page does with its ⏻ button, from here: it's asked first.
            // One that's gone can only leave the list, and comes back if its tamale does.
            button {
                r#type: "button",
                class: if labelled { "row-end labelled" } else { "row-end" },
                "data-end": if gone { None } else { id.or(sid.clone()) },
                "data-forget": if gone { sid } else { None },
                disabled: closing,
                title: "{what}",
                "aria-label": "{what}: {title}",
                onclick: move |ev| {
                    ev.stop_propagation();
                    if let (true, Listed::There(there)) = (gone, &asked) {
                        return rail.forget(vec![there.sid.clone()]);
                    }
                    rail.asking.set(Some(Ask::End(asked.clone())));
                    rail.run(async move {
                        host::next_frame().await;
                        host::focus("end-listed-go");
                    });
                },
                {icon(if labelled { I::Power } else { I::Cross })}
                if labelled {
                    span { if closing { "Stopping" } else { "Stop" } }
                }
            }
        }
    }
}

/// What the session's side shows when there's no session.
#[component]
fn Placeholder() -> Element {
    let rail = use_context::<Rail>();
    // Read here so it follows both lists.
    let answered = rail.sessions.read().is_some();
    let _ = rail.there.read();
    let none = answered && rail.rows().is_empty();
    rsx! {
        div { class: "placeholder", id: "placeholder",
            span { class: "placeholder-mark", "🫔" }
            if none {
                p { "No sessions are running." }
                p { class: "keys-hint", "On this machine's card, + starts a session in a folder you pick, and the board beside it the tamale factory." }
            } else {
                p { "Pick a session." }
                p { class: "keys-hint",
                    kbd { "Alt" } " " kbd { "↑" } " " kbd { "↓" } " moves between them, "
                    kbd { "Alt" } " " kbd { "1" } "–" kbd { "9" } " jumps."
                }
            }
        }
    }
}

// ---------------------------------------------------------------- what the list asks

/// Where to start a session: a folder typed or picked, or an address to go to instead. It's
/// the web UI's own kind of box (the model picker's), since the session's page isn't the
/// one asking.
#[component]
fn NewDialog() -> Element {
    let mut rail = use_context::<Rail>();
    if *rail.asking.read() != Some(Ask::New) {
        return rsx! {};
    }
    let new = rail.new.read().clone();
    // Read here so the folders offered follow the lists.
    let _ = rail.sessions.read();
    let _ = rail.there.read();
    let there = new.there.clone();
    // Another machine's folders, in the box's place while they're looked through.
    if let (Some(picker), Some((_, name))) = (new.browse.clone(), there.clone()) {
        let mut state = rail.new;
        return rsx! {
            FolderPicker {
                id: "new-dir",
                picker,
                called: "Choose a folder on {name}",
                choose: "Start a session here",
                starts: true,
                machine: name,
                on_up: move |_| rail.browse_up(),
                on_into: move |folder: String| rail.browse_into(&folder),
                on_filter: move |typed: String| {
                    if let Some(picker) = state.write().browse.as_mut() {
                        picker.filter = typed;
                    }
                },
                on_choose: move |_| rail.start_browsed(),
                on_close: move |_| rail.close_browse(),
            }
        };
    }
    let rows = new_rows(&new.typed, &rail.folders(), there.is_some());
    let at = new.at.min(rows.len().saturating_sub(1));
    let typed = new.typed.trim();
    let unread = !typed.is_empty() && !typed.starts_with(['~', '/', 'h']);
    let busy = new.busy.is_some();
    let heading = match &there {
        Some((_, name)) => format!("Start a session on {name}"),
        None => "Start a session".to_string(),
    };
    let placeholder = match &there {
        Some((_, name)) => format!("A folder on {name} to work in (~/… or /…)"),
        None => "A folder to work in (~/… or /…), or an address /web printed".to_string(),
    };
    // Only with a hub is there anywhere for it to be reached from.
    let hub = host::has_hub();
    let remote = new.remote;
    rsx! {
        div {
            class: "pickmask",
            id: "new",
            onmousedown: move |_| rail.asking.set(None),
            div { class: "pickbox modelbox", role: "dialog", "aria-label": "New session",
                onmousedown: move |ev| ev.stop_propagation(),
                div { class: "art-hdr",
                    input {
                        class: "pickinput",
                        id: "new-find",
                        placeholder: "{placeholder}",
                        spellcheck: "false",
                        autocomplete: "off",
                        autocapitalize: "off",
                        role: "combobox",
                        "aria-controls": "new-list",
                        "aria-expanded": "true",
                        "aria-activedescendant": "new-{at}",
                        value: "{new.typed}",
                        oninput: move |ev| {
                            let mut new = rail.new.write();
                            new.typed = ev.value();
                            new.at = 0;
                            new.problem = None;
                            new.note = None;
                        },
                        onkeydown: move |ev| match ev.key() {
                            Key::ArrowDown => { ev.prevent_default(); rail.step_new(1) }
                            Key::ArrowUp => { ev.prevent_default(); rail.step_new(-1) }
                            Key::Enter => {
                                ev.prevent_default();
                                let at = rail.new.peek().at;
                                rail.choose_new(at);
                            }
                            _ => {}
                        },
                    }
                    button { class: "iconbtn sm", id: "new-close", title: "Close (esc)", onclick: move |_| rail.asking.set(None), {icon(I::Close)} }
                }
                if let Some(problem) = &new.problem {
                    div { class: "model-note mcp-error", id: "new-problem", "{problem}" }
                } else if let Some(note) = &new.note {
                    div { class: "model-note", id: "new-note", "{note}" }
                } else if unread {
                    div { class: "model-note", id: "new-note",
                        if there.is_some() { "A folder starts with ~ or /." } else { "A folder starts with ~ or /, an address with http." }
                    }
                }
                // Whether your other machines can open it: always so for one started on
                // another machine, which is how it's reached from here.
                if hub {
                    label { class: if there.is_some() { "new-remote fixed" } else { "new-remote" }, id: "new-remote-row",
                        title: if there.is_some() { "A session started on another machine is on your hub, which is how it's reached from here" } else { "Put it on your hub from the start, so your other machines and your phone can open it" },
                        input {
                            r#type: "checkbox",
                            id: "new-remote",
                            checked: remote,
                            disabled: there.is_some() || busy,
                            onchange: move |ev| rail.set_new_remote(ev.checked()),
                        }
                        {icon(I::Plug)}
                        span { class: "new-remote-what", "Remote" }
                        span { class: "new-remote-why",
                            if there.is_some() { "on your hub, to be reached from here" } else if remote { "on your hub from the start: your other machines can open it" } else { "only this machine, until it's connected with /web hub" }
                        }
                    }
                }
                div { class: "model-list", id: "new-list", role: "listbox", "aria-label": "New session",
                    div { class: "model-count", id: "new-count", "{new.busy.unwrap_or(&heading)}" }
                    for (i, row) in rows.into_iter().enumerate() {
                        button {
                            key: "{i}",
                            class: if i == at { "model-row on" } else { "model-row" },
                            role: "option",
                            id: "new-{i}",
                            "aria-selected": if i == at { "true" } else { "false" },
                            disabled: busy,
                            onclick: move |_| rail.choose_new(i),
                            span { class: "tick",
                                {icon(if matches!(row, NewRow::Address(_)) { I::Open } else { I::Folder })}
                            }
                            span { class: "names",
                                span { class: "n",
                                    match &row {
                                        NewRow::Start(folder) => rsx! { "In {folder}" },
                                        NewRow::Choose => match &there {
                                            Some((_, name)) => rsx! { "In a folder you choose on {name}…" },
                                            None => rsx! { "In a folder you choose…" },
                                        },
                                        NewRow::Address(url) => rsx! { "Open {url}" },
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Whether to end a session from the list, or to take the offline ones off it, in the
/// words the hub's page asks it in and the box the session's own page does.
#[component]
fn EndDialog() -> Element {
    let mut rail = use_context::<Rail>();
    let asking = rail.asking.read().clone();
    let (heading, busy, text, go) = match &asking {
        Some(Ask::End(session)) => {
            let chef = session.chef();
            // Where it is, said of one that isn't here.
            let (there, on) = match session {
                Listed::There(there) if !there.host.is_empty() => {
                    (true, format!(" on {}", there.host))
                }
                Listed::There(_) => (true, String::new()),
                Listed::Here(_) => (false, String::new()),
            };
            let busy = match (session.doing(), chef, there) {
                (Doing::Idle | Doing::Offline, _, _) => "",
                (_, true, false) => "It's asking around, and stops mid-turn. ",
                _ => "It's working, and stops mid-turn. ",
            };
            let go = if chef {
                "Stop chef"
            } else if busy.is_empty() {
                "Close session"
            } else {
                "Stop and close"
            };
            let heading = if chef {
                format!("Stop the tamale chef{on}?")
            } else {
                format!("Close “{}”{on}?", session.title())
            };
            let text = if chef {
                rsx! { "It stays saved, and your other sessions keep running. " code { "tamale chef" } " or " code { "/chef" } " starts it again." }
            } else if there {
                rsx! { "tamale ends it there, where it stays saved: " code { "tamale --continue" } " picks it back up." }
            } else {
                rsx! { "tamale ends it on this machine, where it stays saved: " code { "tamale --continue" } " picks it back up." }
            };
            (heading, busy, text, go)
        }
        Some(Ask::Clear(sids)) => (
            format!(
                "Remove {} offline session{} from the list?",
                sids.len(),
                if sids.len() == 1 { "" } else { "s" }
            ),
            "",
            rsx! { "Any that reconnect show up again." },
            "Remove",
        ),
        Some(Ask::Isolate(true)) => (
            "Isolate this machine?".to_string(),
            "",
            rsx! {
                "tamale here then leaves your other machines alone: this app and the sessions on this machine don't list them, open their sessions, start anything on them or look at their screens, and this machine's factory hands tickets only to devs here. Your other machines still see this one's sessions, and its screen if it's shared. "
                "It's this machine's own promise, kept in a file here, not a wall: it still holds your hub key, which is what reaches the rest."
            },
            "Isolate",
        ),
        Some(Ask::Isolate(false)) => (
            "Let this machine see your others again?".to_string(),
            "",
            rsx! { "It lists your other machines' sessions and screens again, and can open them and start things there." },
            "Stop isolating",
        ),
        _ => return rsx! {},
    };
    rsx! {
        div {
            class: "pickmask",
            id: "ending-listed",
            onmousedown: move |_| rail.asking.set(None),
            div { class: "pickbox endbox", role: "alertdialog", "aria-modal": "true", "aria-labelledby": "end-listed-title", "aria-describedby": "end-listed-text",
                onmousedown: move |ev| ev.stop_propagation(),
                h2 { id: "end-listed-title", "{heading}" }
                p { id: "end-listed-text",
                    "{busy}"
                    {text}
                }
                div { class: "end-actions",
                    button { class: "btn", id: "end-listed-cancel", onclick: move |_| rail.asking.set(None), "Cancel" }
                    button {
                        class: "btn end-go",
                        id: "end-listed-go",
                        onclick: move |_| match asking.clone() {
                            Some(Ask::End(session)) => rail.end(session),
                            Some(Ask::Clear(sids)) => rail.forget(sids),
                            Some(Ask::Isolate(on)) => rail.isolate(on),
                            _ => {}
                        },
                        "{go}"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running(id: u32, cwd: &str, title: &str, chef: bool) -> Session {
        Session {
            id,
            cwd: cwd.into(),
            session_id: String::new(),
            title: title.into(),
            state: SessionState::Idle,
            attached: false,
            since: 0,
            sid: String::new(),
            chef,
            dev: false,
            factory: false,
            prs: false,
            worker: false,
            note: String::new(),
            needs: false,
            parent: String::new(),
            standby: false,
            version: String::new(),
        }
    }

    #[test]
    fn a_session_that_comes_to_wait_for_the_user_is_said_once() {
        let this = "laptop";
        let mut dev = running(3, "/work/api", "Rate limit the export endpoint", false);
        dev.dev = true;
        let mut factory = running(1, "/home", "", false);
        factory.factory = true;
        let plain = running(5, "/work/site", "Fix the header", false);
        let rows = |here: &[&Session], there: &[HubSession]| {
            let here: Vec<Session> = here.iter().map(|s| (*s).clone()).collect();
            listed(&here, there, this)
        };
        let said = |rows: &[Listed], waited: &HashSet<Which>| -> Vec<(String, String)> {
            newly_waiting(rows, waited, this)
                .into_iter()
                .map(|n| (n.title, n.body))
                .collect()
        };
        let none = HashSet::new();

        // Nobody waits: nothing to say.
        assert!(said(&rows(&[&factory, &dev, &plain], &[]), &none).is_empty());

        // A dev's work comes up for a verdict, and the factory's board says so too: the
        // dev says it, by its ticket.
        let mut reviewed = dev.clone();
        reviewed.note = "Your verdict · T-2".into();
        reviewed.needs = true;
        let mut board = factory.clone();
        board.note = "1 for your verdict · 2 working".into();
        board.needs = true;
        let now = rows(&[&board, &reviewed, &plain], &[]);
        assert_eq!(
            said(&now, &none),
            [(
                "Rate limit the export endpoint".to_string(),
                "Your verdict · T-2".to_string()
            )]
        );
        // Still waiting the next time: not said again.
        let waited: HashSet<Which> = [Which::Here(3), Which::Here(1)].into();
        assert!(said(&now, &waited).is_empty());

        // A factory whose devs aren't here says it itself.
        assert_eq!(
            said(&rows(&[&board, &plain], &[]), &none),
            [(
                "tamale factory".to_string(),
                "1 for your verdict · 2 working".to_string()
            )]
        );

        // A tool call to allow, in any session.
        let mut asking = plain.clone();
        asking.state = SessionState::NeedsApproval;
        assert_eq!(
            said(&rows(&[&factory, &dev, &asking], &[]), &none),
            [(
                "Fix the header".to_string(),
                "Waiting for you to allow a step".to_string()
            )]
        );

        // One on another machine says where; one that's offline is as it was left, which
        // isn't news.
        let mut far = elsewhere("abc", "desktop", "~/dev/api", true);
        far.title = "Port the importer".into();
        far.approval = true;
        let mut gone = elsewhere("def", "desktop", "~/dev/old", false);
        gone.approval = true;
        assert_eq!(
            said(&rows(&[&plain], &[far, gone]), &none),
            [(
                "Port the importer".to_string(),
                "Waiting for you to allow a step · on desktop".to_string()
            )]
        );
    }

    #[test]
    fn the_list_is_in_an_order_that_only_depends_on_where_sessions_are() {
        let mut list = vec![
            running(9, "/work/tamale", "", false),
            running(3, "/work/pullspace", "", false),
            running(7, "/work/tamale", "", false),
            running(8, "/home/me", "", true),
        ];
        order(&mut list);
        let ids: Vec<u32> = list.iter().map(|s| s.id).collect();
        // The chef, then by folder, then by which started first.
        assert_eq!(ids, [8, 3, 7, 9]);
    }

    /// One the hub lists, on `host`.
    fn elsewhere(sid: &str, host: &str, cwd: &str, online: bool) -> HubSession {
        HubSession {
            sid: sid.into(),
            host: host.into(),
            cwd: cwd.into(),
            e2e: true,
            online,
            ..HubSession::default()
        }
    }

    #[test]
    fn a_session_is_called_what_it_was_asked_or_else_its_folder() {
        let title_of = |session: Session| Listed::Here(session).title();
        assert_eq!(
            title_of(running(1, "/work/tamale", "Fix the login bug", false)),
            "Fix the login bug"
        );
        assert_eq!(title_of(running(1, "/work/tamale", "", false)), "tamale");
        assert_eq!(title_of(running(1, "/", "", false)), "New session");
        assert_eq!(title_of(running(1, "/work/x", "hi", true)), "tamale chef");
        // One on another machine, whose folder comes as that machine shows it.
        let there = |title: &str, chef: bool| {
            Listed::There(HubSession {
                title: title.into(),
                chef,
                ..elsewhere("a", "vps", "~/dev/api", true)
            })
        };
        assert_eq!(there("Ship it", false).title(), "Ship it");
        assert_eq!(there("", false).title(), "api");
        assert_eq!(there("hi", true).title(), "tamale chef");
        assert_eq!(short_path("~/dev/tamale"), "dev/tamale");
        assert_eq!(short_path("/work/tamale"), "/work/tamale");
        assert_eq!(short_path("/a/b/c/d"), "c/d");
        assert_eq!(
            (ago(59), ago(60), ago(7200), ago(200_000)),
            ("".into(), "1m".into(), "2h".into(), "2d".into())
        );
    }

    #[test]
    fn the_hubs_sessions_follow_this_machines_under_each_machines_name() {
        let mut here = vec![
            running(9, "/work/tamale", "", false),
            running(3, "/work/pullspace", "", false),
        ];
        // One of this machine's is on the hub too.
        here[0].sid = "s9".into();
        order(&mut here);
        let there = vec![
            elsewhere("b2", "vps", "~/api", false),
            elsewhere("s9", "laptop", "/work/tamale", true),
            elsewhere("b1", "vps", "~/web", true),
            elsewhere("a1", "box", "~/x", true),
            // One this machine runs in a terminal of its own, which tamale doesn't list.
            elsewhere("l1", "laptop", "~/notes", true),
            HubSession {
                chef: true,
                ..elsewhere("c1", "vps", "~", true)
            },
        ];
        let rows = listed(&here, &there, "laptop");
        let which: Vec<Which> = rows.iter().map(Listed::which).collect();
        let there = |sid: &str| Which::There(sid.into());
        // The chef; this machine's, the one on the hub listed once and reached directly;
        // then each other machine's, those that are gone last.
        assert_eq!(
            which,
            [
                there("c1"),
                Which::Here(3),
                Which::Here(9),
                there("l1"),
                there("a1"),
                there("b1"),
                there("b2"),
            ]
        );
        // Each machine's are under its name, and the app knows which one it's on.
        assert_eq!(
            named(&rows, "laptop"),
            ["", "laptop (this)", "", "", "box", "vps", ""]
        );
        // With one machine it's still named: what's listed is on it.
        let alone = listed(&here, &[], "laptop");
        assert_eq!(named(&alone, "laptop"), ["laptop (this)", ""]);
        // A machine whose sessions are all gone isn't connected; this one always is.
        let heads: Vec<Group> = groups(&rows, "laptop").into_iter().flatten().collect();
        let online: Vec<(&str, bool)> = heads.iter().map(|g| (g.name.as_str(), g.online)).collect();
        assert_eq!(online, [("laptop", true), ("box", true), ("vps", true)]);
        let gone = [Listed::There(elsewhere("z", "nas", "~", false))];
        assert!(!groups(&gone, "laptop")[0].as_ref().unwrap().online);
    }

    /// What's put above each of `rows` (nothing is ""), marked where it's this machine.
    fn named(rows: &[Listed], this: &str) -> Vec<String> {
        let groups = groups(rows, this).into_iter();
        groups
            .map(|group| match group {
                Some(Group {
                    name, this: true, ..
                }) => format!("{name} (this)"),
                Some(Group {
                    name, this: false, ..
                }) => name,
                None => String::new(),
            })
            .collect()
    }

    // The hub's page has these cases too (`hub/static/seal.test.mjs`): the two lists say
    // the same of the same sessions.
    #[test]
    fn each_machine_has_its_factory_then_its_devs_then_the_rest_and_says_what_runs_there() {
        let there = |sid: &str, host: &str, cwd: &str, change: &dyn Fn(&mut HubSession)| {
            let mut session = HubSession {
                model: "m".into(),
                ..elsewhere(sid, host, cwd, true)
            };
            change(&mut session);
            session
        };
        let sessions = [
            there("s3", "studio", "~/dev/notes", &|_| {}),
            there("d2", "studio", "~/dev/web", &|s| {
                s.dev = true;
                s.note = "Free".into();
            }),
            there("s1", "laptop", "~/dev/tamale", &|s| {
                s.title = "Fix the login bug".into();
                s.busy = true;
            }),
            there("w1", "laptop", "~/wt/rate-limits", &|s| {
                s.worker = true;
                s.title = "Limit each client".into();
                s.busy = true;
            }),
            there("f1", "laptop", "~", &|s| {
                s.factory = true;
                s.title = "what needs me?".into();
                s.note = "1 for your verdict · 1 working".into();
                s.needs = true;
            }),
            there("s2", "laptop", "~/dev/gone", &|s| s.online = false),
            there("c1", "studio", "~", &|s| s.chef = true),
            there("d1", "laptop", "~/dev/api", &|s| {
                s.dev = true;
                s.title = "Rate limits on search".into();
                s.note = "Your verdict · T-1".into();
                s.needs = true;
            }),
        ];
        // Seen from a third machine, so every one of them is the hub's.
        let rows = listed(&[], &sessions, "desk");
        let sids: Vec<String> = rows
            .iter()
            .map(|row| match row.which() {
                Which::There(sid) => sid,
                Which::Here(id) => id.to_string(),
            })
            .collect();
        assert_eq!(sids, ["c1", "f1", "d1", "s1", "w1", "s2", "d2", "s3"]);
        assert_eq!(
            named(&rows, "desk"),
            ["", "laptop", "", "", "", "", "studio", ""]
        );
        let kinds: Vec<&str> = rows.iter().map(|row| row.kind().class()).collect();
        assert_eq!(
            kinds,
            ["chef", "factory", "dev", "", "worker", "", "dev", ""]
        );
        // Each machine says what runs there, and how much of it waits for the user.
        let heads: Vec<Group> = groups(&rows, "desk").into_iter().flatten().collect();
        let said: Vec<(String, usize)> = heads.iter().map(|g| (g.summary(), g.waiting)).collect();
        assert_eq!(
            said,
            [
                ("factory · 1 dev · 3 sessions".to_string(), 2),
                ("1 dev · 1 session".to_string(), 0)
            ]
        );
        let titles: Vec<String> = rows.iter().map(Listed::title).collect();
        assert_eq!(
            titles,
            [
                "tamale chef",
                "tamale factory",
                "Rate limits on search",
                "Fix the login bug",
                "Limit each client",
                "gone",
                "web",
                "notes"
            ]
        );
        // Waiting for the user is one thing to see: an approval, a verdict, a sign-in.
        let doing: Vec<Doing> = rows.iter().map(Listed::doing).collect();
        assert_eq!(
            doing,
            [
                Doing::Idle,
                Doing::Approval,
                Doing::Approval,
                Doing::Busy,
                Doing::Busy,
                Doing::Offline,
                Doing::Idle,
                Doing::Idle
            ]
        );
        // Under its machine's name, a row doesn't say it again.
        let metas: Vec<String> = rows[1..].iter().map(Listed::meta).collect();
        assert_eq!(
            metas,
            [
                "1 for your verdict · 1 working",
                "Your verdict · T-1 · api",
                "Working · dev/tamale",
                "Working · wt/rate-limits",
                "Offline · dev/gone",
                "Free",
                "dev/notes · m"
            ]
        );
        // Devs with no factory are still under their machine.
        let only = [rows[2].clone()];
        assert_eq!(named(&only, "desk"), ["laptop"]);
        let meta_of = |change: &dyn Fn(&mut HubSession)| {
            Listed::There(there("x", "laptop", "~/dev/x", change)).meta()
        };
        assert_eq!(meta_of(&|s| s.factory = true), "The board and its devs");
        // The pull requests a machine keeps come before its factory, and say what needs you.
        assert_eq!(meta_of(&|s| s.prs = true), "None need you");
        let mut with = sessions.to_vec();
        with.push(there("p1", "laptop", "~", &|s| {
            s.prs = true;
            s.title = "what needs me?".into();
            s.note = "2 need you · 1 new".into();
            s.needs = true;
        }));
        let with = listed(&[], &with, "desk");
        let kinds: Vec<&str> = with[..3].iter().map(|row| row.kind().class()).collect();
        assert_eq!(kinds, ["chef", "prs", "factory"]);
        let pulls = (with[1].title(), with[1].meta(), with[1].doing());
        let said = ("Pull requests".into(), "2 need you · 1 new".into());
        assert_eq!(pulls, (said.0, said.1, Doing::Approval));
        assert_eq!(
            groups(&with, "desk")[1].as_ref().unwrap().summary(),
            "pull requests · factory · 1 dev · 3 sessions"
        );
        assert_eq!(
            meta_of(&|s| {
                s.approval = true;
                s.busy = true;
            }),
            "Needs approval"
        );
        assert_eq!(
            meta_of(&|s| {
                s.note = "Needs sign-in".into();
                s.needs = true;
            }),
            "Needs sign-in · dev/x"
        );

        // This machine's own say the same, in the app's own words for where they are.
        let mut dev = running(4, "/work/api", "Rate limits on search", false);
        dev.dev = true;
        dev.note = "T-1 · working".into();
        dev.state = SessionState::Running;
        let mut factory = running(2, "/home/me", "hi", false);
        factory.factory = true;
        let mut here = vec![running(9, "/work/tamale", "", false), dev, factory];
        order(&mut here);
        let rows = listed(&here, &[], "laptop");
        let ids: Vec<Which> = rows.iter().map(Listed::which).collect();
        assert_eq!(ids, [Which::Here(2), Which::Here(4), Which::Here(9)]);
        assert_eq!(named(&rows, "laptop"), ["laptop (this)", "", ""]);
        assert_eq!(rows[1].meta(), "T-1 · working · api");
        assert_eq!(rows[1].doing(), Doing::Busy);
        assert_eq!(rows[2].meta(), "/work/tamale");
    }

    #[test]
    fn a_dot_says_what_a_session_is_up_to_wherever_it_is() {
        let mut here = running(1, "/x", "", false);
        assert_eq!(Listed::Here(here.clone()).doing(), Doing::Idle);
        here.state = SessionState::NeedsApproval;
        assert_eq!(Listed::Here(here).doing(), Doing::Approval);
        let there = |online, busy, approval| {
            Listed::There(HubSession {
                busy,
                approval,
                ..elsewhere("a", "vps", "~", online)
            })
            .doing()
        };
        assert_eq!(there(true, false, false), Doing::Idle);
        assert_eq!(there(true, true, false), Doing::Busy);
        assert_eq!(there(true, true, true), Doing::Approval);
        // Whatever it was doing when its tamale went.
        assert_eq!(there(false, true, true), Doing::Offline);
    }

    #[test]
    fn a_new_session_starts_in_a_folder_typed_or_chosen_or_one_already_in_use() {
        let folders = ["~/dev/tamale".to_string()];
        // Nothing typed: the system's dialog, then where sessions already run.
        assert_eq!(
            new_rows("", &folders, false),
            [NewRow::Choose, NewRow::Start("~/dev/tamale".into())]
        );
        // What starts like a path is a folder; what starts like an address is one.
        assert_eq!(
            new_rows(" ~/dev/new ", &folders, false),
            [NewRow::Start("~/dev/new".into()), NewRow::Choose]
        );
        assert_eq!(
            new_rows("/srv/app", &[], false),
            [NewRow::Start("/srv/app".into()), NewRow::Choose]
        );
        assert_eq!(
            new_rows("http://127.0.0.1:53124/?t=abc", &folders, false),
            [
                NewRow::Address("http://127.0.0.1:53124/?t=abc".into()),
                NewRow::Choose
            ]
        );
        // Anything else is neither: only the dialog is left.
        assert_eq!(new_rows("dev/new", &folders, false), [NewRow::Choose]);
    }

    #[test]
    fn a_session_on_another_machine_starts_in_a_folder_typed_picked_or_in_use_there() {
        let folders = ["~/dev/api".to_string()];
        // As on this machine, with that machine's folders to look through where this one
        // has the system's dialog; an address is this machine's to open, so it's no row.
        assert_eq!(
            new_rows("", &folders, true),
            [NewRow::Choose, NewRow::Start("~/dev/api".into())]
        );
        assert_eq!(
            new_rows("~/dev/new", &folders, true),
            [NewRow::Start("~/dev/new".into()), NewRow::Choose]
        );
        assert_eq!(
            new_rows("http://127.0.0.1:53124/?t=abc", &folders, true),
            [NewRow::Choose]
        );
        // A machine with nothing running in a folder still has its folders to pick from.
        assert_eq!(new_rows("", &[], true), [NewRow::Choose]);
    }

    #[test]
    fn a_machines_folders_are_asked_of_its_standby_before_a_session_of_its_own() {
        let on = |sid: &str, host: &str, standby: bool, worker: bool, online: bool| HubSession {
            sid: sid.into(),
            host: host.into(),
            standby,
            worker,
            online,
            e2e: true,
            ..HubSession::default()
        };
        let there = [
            on("aa", "mini", false, false, true),
            on("bb", "mini", true, false, true),
            on("cc", "mini", false, true, true),
            on("dd", "studio", false, true, true),
            on("ee", "studio", false, false, false),
        ];
        assert_eq!(browsed_among(&there, "mini").unwrap().sid, "bb");
        // With no standby, a session; a worker only if it's all there is. One that's
        // offline, or on another machine, can't say.
        assert_eq!(browsed_among(&there[..1], "mini").unwrap().sid, "aa");
        assert_eq!(browsed_among(&there, "studio").unwrap().sid, "dd");
        assert!(browsed_among(&there, "elsewhere").is_none());
        let plain = HubSession {
            e2e: false,
            ..on("ff", "vps", true, false, true)
        };
        assert!(browsed_among(&[plain], "vps").is_none());
    }

    #[test]
    fn the_names_a_machine_goes_by_come_to_the_same() {
        for name in [
            "Tony's Mac mini",
            "Tonys-Mac-mini.local",
            "tonys-mac-mini.lan:5900",
            " TONYS-MAC-MINI ",
        ] {
            assert_eq!(plain(name), "tonysmacmini", "{name}");
        }
        // An address in numbers is only itself, with or without a port.
        assert_eq!(plain("192.168.1.20"), "192.168.1.20");
        assert_eq!(plain("192.168.1.20:5900"), "192.168.1.20");
        assert_ne!(plain("192.168.1.20"), plain("192.168.1.2"));
        assert!(same_machine(
            "Tony's Mac mini",
            &plain("Tonys-Mac-mini.local")
        ));
        assert!(!same_machine("", ""));
    }

    fn worker(sid: &str, host: &str, parent: &str) -> HubSession {
        HubSession {
            worker: true,
            parent: parent.into(),
            title: format!("work for {parent}"),
            ..elsewhere(sid, host, "~/api/.tamale/worktrees/w", true)
        }
    }

    #[test]
    fn a_devs_workers_are_under_the_dev() {
        let dev = HubSession {
            dev: true,
            title: "T-3 limits".into(),
            ..elsewhere("d1", "mini", "~/api", true)
        };
        let other = HubSession {
            dev: true,
            title: "T-4 docs".into(),
            ..elsewhere("d2", "mini", "~/docs", true)
        };
        let there = [
            elsewhere("s1", "mini", "~/notes", true),
            worker("w2", "mini", "d1"),
            other,
            worker("w1", "mini", "d1"),
            dev,
            // Its starter isn't on the hub: it's listed among its machine's own.
            worker("w9", "mini", "gone"),
        ];
        let rows = listed(&[], &there, "laptop");
        let sids: Vec<&str> = rows.iter().map(Listed::sid).collect();
        assert_eq!(sids, ["d1", "w1", "w2", "d2", "w9", "s1"]);
        assert_eq!(under(&rows), [false, true, true, false, false, false]);
        // This machine's too, which tamale lists: a worker says who started it there as well.
        let mut dev = running(4, "/home/me/api", "T-3 limits", false);
        dev.dev = true;
        dev.sid = "aa".into();
        let mut work = running(5, "/home/me/api/.tamale/worktrees/w", "the limits", false);
        work.worker = true;
        work.sid = "bb".into();
        work.parent = "aa".into();
        let plain = running(2, "/home/me/a", "", false);
        let rows = listed(&[plain, work, dev], &[], "laptop");
        let ids: Vec<Which> = rows.iter().map(Listed::which).collect();
        assert_eq!(ids, [Which::Here(4), Which::Here(5), Which::Here(2)]);
        assert_eq!(under(&rows), [false, true, false]);

        // A worker that was being watched ends: its starter is where to go, if it's there
        // to go to.
        assert_eq!(
            starter("aa", &rows).map(|row| row.which()),
            Some(Which::Here(4))
        );
        assert_eq!(starter("gone", &rows), None);
        assert_eq!(starter("", &rows), None);
        let away = HubSession {
            dev: true,
            ..elsewhere("d1", "mini", "~/api", false)
        };
        let rows = listed(&[], &[away], "laptop");
        assert_eq!(starter("d1", &rows), None);
    }

    fn screen(id: &str, name: &str, known: &[&str], machine: &str) -> Screen {
        Screen {
            id: id.into(),
            name: name.into(),
            known: known.iter().map(|name| name.to_string()).collect(),
            machine: machine.into(),
            state: "off",
            ..Screen::default()
        }
    }

    #[test]
    fn each_machine_is_one_card_with_its_sessions_and_its_screen() {
        let dev = HubSession {
            dev: true,
            title: "T-3 limits".into(),
            ..elsewhere("d1", "Tonys-Mac-mini.local", "~/api", true)
        };
        let there = [
            dev,
            worker("w1", "Tonys-Mac-mini.local", "d1"),
            elsewhere("s2", "studio", "~/site", false),
        ];
        let chef = running(1, "/home/me", "", true);
        let rows = listed(&[chef], &there, "laptop");
        let screens = [
            // Known by what the Mac calls itself, which is what its sessions' host comes to.
            screen("m1", "Mini", &["Mini", "Tony's Mac mini"], ""),
            // One that runs no session: a card of its own.
            screen("m2", "Old iMac", &["Old iMac", "10.0.0.9"], ""),
        ];
        let cards = machines(&rows, "laptop", &screens, &there);
        let said: Vec<(&str, &str, usize, Option<&str>)> = cards
            .iter()
            .map(|card| {
                (
                    card.key.as_str(),
                    card.host.as_str(),
                    card.rows.len(),
                    card.screen.as_ref().map(|screen| screen.id.as_str()),
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                // This machine has a card with nothing running on it: it's where to start.
                ("laptop", "laptop", 0, None),
                ("tonysmacmini", "Tonys-Mac-mini.local", 2, Some("m1")),
                ("studio", "studio", 1, None),
                ("mac:m2", "", 0, Some("m2")),
            ]
        );
        // A chef stands above them all, on no card.
        assert!(
            cards
                .iter()
                .all(|card| card.rows.iter().all(|(row, _)| !row.chef()))
        );
        assert!(cards[0].group.this && cards[0].group.online);
        assert_eq!(
            cards[1]
                .rows
                .iter()
                .map(|(_, nested)| *nested)
                .collect::<Vec<_>>(),
            [false, true]
        );
        assert!(!cards[2].group.online && cards[2].offline() == ["s2"]);

        // What it's called: the name it was given here, or its screen's where it runs no
        // session, or what its sessions call it.
        let mut names = HashMap::new();
        assert_eq!(cards[1].name(&names), "Tonys-Mac-mini.local");
        assert_eq!(cards[3].name(&names), "Old iMac");
        names.insert("tonysmacmini".to_string(), "Build box".to_string());
        assert_eq!(cards[1].name(&names), "Build box");

        // Said to be a machine, a screen is that machine's whatever it's called, and no
        // other's by its name.
        let pinned = [
            screen("m1", "Build box", &["Build box"], "studio"),
            screen("m3", "studio", &["studio"], ""),
        ];
        let cards = machines(&rows, "laptop", &pinned, &there);
        let of = |key: &str| {
            cards
                .iter()
                .find(|card| card.key == key)
                .and_then(|card| card.screen.as_ref().map(|screen| screen.id.clone()))
        };
        assert_eq!(of("studio").as_deref(), Some("m1"));
        assert_eq!(of("tonysmacmini"), None);
        assert_eq!(of("mac:m3").as_deref(), Some("m3"));
    }

    /// A machine's standby, as the hub lists it for whoever asks for standbys.
    fn standby(sid: &str, host: &str, online: bool) -> HubSession {
        HubSession {
            standby: true,
            ..elsewhere(sid, host, "~", online)
        }
    }

    #[test]
    fn a_mac_is_the_same_machine_by_its_own_names_and_never_by_its_networks() {
        // What a Mac is called in its settings, what it goes by on its network (which its
        // sessions give the hub now) and what Remote Macs announces come to one key.
        for name in [
            "tony mbp m4",
            "tony-mbp-m4.local",
            "Tony-MBP-M4",
            "tony-mbp-m4.lan:5900",
        ] {
            assert_eq!(plain(name), "tonymbpm4", "{name}");
        }
        // With the apostrophe a Mac puts in its name, which its network name leaves out.
        for name in ["Tony’s Mac mini", "Tony's Mac mini", "Tonys-Mac-mini.local"] {
            assert_eq!(plain(name), "tonysmacmini", "{name}");
        }
        assert_eq!(plain("tonyradtke’s Mac Mini"), "tonyradtkesmacmini");
        assert_eq!(plain("tonyradtkes-Mac-Mini.local"), "tonyradtkesmacmini");
        // And a letter's accent, which it leaves out too.
        assert_eq!(plain("José’s iMac"), plain("Joses-iMac.local"));
        // A second Mac called nearly the same is another Mac, whichever way it's written.
        assert_eq!(plain("Tony’s Mac mini 2"), "tonysmacmini2");
        assert_eq!(plain("Tonys-Mac-mini-2.local"), "tonysmacmini2");
        assert_ne!(plain("Tony’s Mac mini 2"), plain("Tony’s Mac mini"));
        assert_ne!(plain("tonyradtke’s Mac Mini"), plain("Tony’s Mac mini"));
        // What a network called a Mac before it went by its own name is like none of them:
        // nothing here could have put its sessions with its screen.
        assert_eq!(plain("Mac-735.lan"), "mac735");
        assert_ne!(plain("Mac-735.lan"), plain("tony mbp m4"));
        assert_ne!(plain("Mac-735.lan"), plain("Mac-719.lan"));

        // The owner's Macs: a session put on the hub over ssh is under the Mac whose screen
        // is shown, now that its tamale names it as the Mac names itself; the other mini,
        // and the one that's a different person's, keep to their own cards.
        let there = [
            elsewhere("s1", "Tonys-Mac-mini.local", "~/api", true),
            elsewhere("s2", "Tonys-Mac-mini-2.local", "~/site", true),
            // One whose tamale is older still goes by what its network called it.
            elsewhere("s3", "Mac-719.lan", "~/old", true),
        ];
        let rows = listed(&[], &there, "tony-mbp-m4.local");
        let screens = [
            screen("m1", "Tony’s Mac mini", &["Tony’s Mac mini"], ""),
            screen("m2", "Tony’s Mac mini 2", &["Tony’s Mac mini 2"], ""),
            screen(
                "m3",
                "tonyradtke’s Mac Mini",
                &["tonyradtke’s Mac Mini"],
                "",
            ),
        ];
        let cards = machines(&rows, "tony-mbp-m4.local", &screens, &there);
        let said: Vec<(&str, usize, Option<&str>)> = cards
            .iter()
            .map(|card| {
                (
                    card.key.as_str(),
                    card.rows.len(),
                    card.screen.as_ref().map(|screen| screen.id.as_str()),
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                ("tonymbpm4", 0, None),
                ("mac719", 1, None),
                ("tonysmacmini2", 1, Some("m2")),
                ("tonysmacmini", 1, Some("m1")),
                ("mac:m3", 0, Some("m3")),
            ]
        );
    }

    #[test]
    fn a_screen_said_to_be_a_machine_under_a_name_it_no_longer_has_is_found_by_its_names() {
        // Said to be the machine its sessions were under while that Mac went by what its
        // network called it; the Mac goes by its own name now, and no machine has that key.
        let there = [elsewhere("s1", "Tonys-Mac-mini.local", "~/api", true)];
        let rows = listed(&[], &there, "laptop");
        let stale = [screen(
            "m1",
            "Tony’s Mac mini",
            &["Tony’s Mac mini"],
            "mac719",
        )];
        let cards = machines(&rows, "laptop", &stale, &there);
        let mini = cards
            .iter()
            .find(|card| card.key == "tonysmacmini")
            .unwrap();
        assert_eq!(mini.screen.as_ref().map(|s| s.id.as_str()), Some("m1"));
        assert_eq!(cards.len(), 2, "one card for the Mac, not two");
        // While the machine it was said to be is there, it's that one's and no other's.
        let there = [
            elsewhere("s1", "Tonys-Mac-mini.local", "~/api", true),
            elsewhere("s2", "Mac-719.lan", "~/old", true),
        ];
        let rows = listed(&[], &there, "laptop");
        let cards = machines(&rows, "laptop", &stale, &there);
        let of = |key: &str| {
            cards
                .iter()
                .find(|card| card.key == key)
                .and_then(|card| card.screen.as_ref().map(|screen| screen.id.as_str()))
        };
        assert_eq!((of("mac719"), of("tonysmacmini")), (Some("m1"), None));
        // A machine's own screen isn't taken by a machine before it that shares its name.
        let two = [
            screen("m1", "Mini", &["Mini"], "zeta"),
            screen("m2", "zeta", &["zeta"], ""),
        ];
        let there = [
            elsewhere("s1", "mini", "~/a", true),
            elsewhere("s2", "zeta", "~/b", true),
        ];
        let rows = listed(&[], &there, "laptop");
        let cards = machines(&rows, "laptop", &two, &there);
        let of = |key: &str| {
            cards
                .iter()
                .find(|card| card.key == key)
                .and_then(|card| card.screen.as_ref().map(|screen| screen.id.as_str()))
        };
        assert_eq!(of("zeta"), Some("m1"));
    }

    #[test]
    fn a_machine_with_only_a_standby_is_a_card_with_no_rows_that_can_be_asked() {
        let this = "laptop";
        let there = [
            standby("b1", "Tonys-Mac-mini.local", true),
            // One that's gone is nothing: no card, and nothing to ask.
            standby("b2", "nas", false),
            // This machine's own, which the hub lists like any other.
            standby("b3", this, true),
            elsewhere("s1", "studio", "~/site", false),
            standby("b4", "studio", true),
        ];
        let mut here_standby = running(9, "/home/me", "", false);
        here_standby.standby = true;
        let here = [running(3, "/work/api", "fix it", false), here_standby];
        let rows = listed(&here, &there, this);
        // Standbys are no rows, here or there: nothing lists them, nothing goes to them
        // with Alt+↑/↓ or Alt+1–9, which walk these rows.
        let shown: Vec<Which> = rows.iter().map(Listed::which).collect();
        assert_eq!(shown, [Which::Here(3), Which::There("s1".into())]);
        // A Mac known by its screen and its standby are one card: its screen and a + that works.
        let screens = [screen("m1", "Tony’s Mac mini", &["Tony’s Mac mini"], "")];
        let cards = machines(&rows, this, &screens, &there);
        let said: Vec<(&str, &str, usize, bool, Option<&str>)> = cards
            .iter()
            .map(|card| {
                (
                    card.key.as_str(),
                    card.host.as_str(),
                    card.rows.len(),
                    card.group.online,
                    card.screen.as_ref().map(|screen| screen.id.as_str()),
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                ("laptop", "laptop", 1, true, None),
                // Among the others by name; connected, since its standby is.
                ("tonysmacmini", "Tonys-Mac-mini.local", 0, true, Some("m1")),
                // Its one session is gone, but the machine is there to be asked.
                ("studio", "studio", 1, true, None),
            ]
        );
        // They aren't counted in what runs there, and nothing of theirs waits.
        assert_eq!(cards[0].group.summary(), "1 session");
        assert_eq!(cards[1].group.summary(), "");
        assert_eq!((cards[1].group.sessions, cards[1].group.waiting), (0, 0));
        assert_eq!(cards[2].group.summary(), "1 session");
        // And they can be asked: the standby is what there is of the machine on the hub.
        let asked = |host: &str| {
            let able = asked_among(&there, host);
            able.first().map(|session| session.sid.clone())
        };
        assert_eq!(asked("Tonys-Mac-mini.local").as_deref(), Some("b1"));
        assert_eq!(asked("studio").as_deref(), Some("b4"));
        assert_eq!(asked("nas"), None);
        // A standby's home folder isn't offered as somewhere to start: only where its
        // machine's sessions run is, a folder typed, and one chosen by looking through
        // the machine's.
        assert_eq!(new_rows("", &[], true), [NewRow::Choose]);
        assert_eq!(
            new_rows("~/dev/x", &[], true),
            [NewRow::Start("~/dev/x".into()), NewRow::Choose]
        );
    }

    #[test]
    fn a_machine_is_asked_through_its_own_sessions_before_its_standby_and_a_worker_last() {
        let host = "mini";
        let own = elsewhere("s5", host, "~/api", true);
        let factory = HubSession {
            factory: true,
            ..elsewhere("s9", host, "~", true)
        };
        let by = standby("b1", host, true);
        let work = worker("a0", host, "s5");
        let asked = |there: &[HubSession]| {
            let able = asked_among(there, host);
            able.first().map(|session| session.sid.clone())
        };
        // As it was before standbys: the factory, then a session of your own, so what's
        // started has the backend of the one asked.
        let all = [work.clone(), by.clone(), own.clone(), factory.clone()];
        assert_eq!(asked(&all).as_deref(), Some("s9"));
        // The rest after it, for when it's been running since before an update and doesn't
        // know what it's asked for.
        let order: Vec<String> = asked_among(&all, host).into_iter().map(|s| s.sid).collect();
        assert_eq!(order, ["s9", "s5", "b1", "a0"]);
        let no_factory = [work.clone(), by.clone(), own.clone()];
        assert_eq!(asked(&no_factory).as_deref(), Some("s5"));
        // Then the standby, before a worker, which may be done before it has answered.
        assert_eq!(asked(&[work.clone(), by.clone()]).as_deref(), Some("b1"));
        assert_eq!(asked(std::slice::from_ref(&work)).as_deref(), Some("a0"));
        // One that's offline, isn't encrypted, or is on another machine can't be asked.
        let plain_text = HubSession {
            e2e: false,
            ..standby("b2", host, true)
        };
        let away = [
            standby("b3", host, false),
            plain_text,
            standby("b4", "nas", true),
        ];
        assert_eq!(asked(&away), None);
    }

    #[test]
    fn a_standby_waits_for_nobody_and_is_never_notified_of() {
        let this = "laptop";
        // Whatever it says of itself (it has no backend, so it would say it needs one).
        let needy = HubSession {
            needs: true,
            note: "Needs a backend".into(),
            approval: true,
            ..standby("b1", "mini", true)
        };
        let mut local = running(9, "/home/me", "", false);
        local.standby = true;
        local.needs = true;
        local.state = SessionState::NeedsApproval;
        let rows = listed(&[local], std::slice::from_ref(&needy), this);
        assert!(rows.is_empty());
        assert!(newly_waiting(&rows, &HashSet::new(), this).is_empty());
        let cards = machines(&rows, this, &[], &[needy]);
        assert_eq!(cards.len(), 2);
        assert!(cards.iter().all(|card| card.group.waiting == 0));
    }

    #[test]
    fn a_name_given_to_this_machine_under_its_old_key_is_carried_to_its_new_one() {
        let (old, new) = (plain("Mac-735.lan"), plain("tony-mbp-m4.local"));
        let mut names = HashMap::new();
        names.insert(old.clone(), "Laptop".to_string());
        names.insert("tonysmacmini".to_string(), "Build box".to_string());
        assert!(carried_over(&mut names, &old, &new));
        assert_eq!(names.get(&new).map(String::as_str), Some("Laptop"));
        assert!(!names.contains_key(&old));
        assert_eq!(
            names.get("tonysmacmini").map(String::as_str),
            Some("Build box")
        );
        // Once is enough, and a name the new key has already isn't written over.
        assert!(!carried_over(&mut names, &old, &new));
        names.insert(old.clone(), "Old name".to_string());
        assert!(!carried_over(&mut names, &old, &new));
        assert_eq!(names.get(&new).map(String::as_str), Some("Laptop"));
        // A machine whose name didn't change has nothing to carry.
        assert!(!carried_over(&mut names, &new, &new));
        assert!(!carried_over(&mut names, "", &new));
    }
}
