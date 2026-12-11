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

use std::collections::HashSet;
use std::rc::Rc;

use dioxus::prelude::*;
use serde_json::json;

use crate::host::{self, HubSession, Place, Session, SessionState};
use crate::icons::{I, icon};

/// The list's width when it hasn't been dragged, and how far it drags: narrower than `OFF`
/// puts it away.
const WIDTH: f64 = 248.0;
const LEAST: f64 = 180.0;
const MOST: f64 = 520.0;
const OFF: f64 = 120.0;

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
    /// Hands tickets to devs: first on its machine, its devs after it.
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
            Kind::Factory => "factory",
            Kind::Dev => "dev",
            Kind::Worker => "worker",
            Kind::Session => "",
        }
    }

    /// Where it goes among its machine's: the factory, its devs, then the rest.
    fn rank(self) -> u8 {
        match self {
            Kind::Chef | Kind::Factory => 0,
            Kind::Dev => 1,
            Kind::Worker | Kind::Session => 2,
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

    fn kind(&self) -> Kind {
        let (chef, factory, dev, worker) = match self {
            Listed::Here(s) => (s.chef, s.factory, s.dev, s.worker),
            Listed::There(s) => (s.chef, s.factory, s.dev, s.worker),
        };
        if chef {
            Kind::Chef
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

    /// What it's called: a chef and the factory by what they are, any other by what it
    /// was first asked (a dev, the ticket it has), or else its folder.
    fn title(&self) -> String {
        let title = match self {
            Listed::Here(session) => &session.title,
            Listed::There(session) => &session.title,
        };
        match self.kind() {
            Kind::Chef => return "tamale chef".into(),
            Kind::Factory => return "tamale factory".into(),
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
    /// already, and the factory by what it is.
    fn meta(&self) -> String {
        let line = |parts: &[&str]| {
            let said: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
            said.join(" · ")
        };
        let kind = self.kind();
        let under = matches!(kind, Kind::Factory | Kind::Dev);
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
}

/// The box a session is started from.
#[derive(Clone, PartialEq, Default, Debug)]
struct New {
    typed: String,
    at: usize,
    /// What's being done about the row that was picked, while it is.
    busy: Option<&'static str>,
    problem: Option<String>,
    /// What it did instead of what was asked.
    note: Option<String>,
}

/// One of that box's rows.
#[derive(Clone, PartialEq, Debug)]
enum NewRow {
    /// In this folder: the one typed, or one a session already runs in.
    Start(String),
    /// In a folder picked with the system's dialog.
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
    /// Whether this machine's factory is being started.
    starting_factory: Signal<bool>,
    /// The list's width, if it was dragged, and whether it's put away.
    width: Signal<Option<f64>>,
    off: Signal<bool>,
    drag: Signal<Option<Drag>>,
    /// The time, for how long each has been idle: kept with the list.
    now: Signal<u64>,
    /// Bumped to have both lists asked for again now, rather than when they're next due.
    kick: Signal<u64>,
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
            starting_factory: Signal::new(false),
            width: Signal::new(host::store_get("rail").and_then(|v| v.as_f64())),
            off: Signal::new(host::store_get("railOff").and_then(|v| v.as_bool()) == Some(true)),
            drag: Signal::new(None),
            now: Signal::new(now()),
            kick: Signal::new(0),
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
                match host::latest().await {
                    Some(place) => host::show(place),
                    None => self.leave(),
                }
            }),
        }
        self.run(async move {
            loop {
                self.list().await;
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
                let listed =
                    |list: &[Session], id: u32| list.iter().any(|session| session.id == id);
                if let Some(id) = on_screen
                    && self.on_screen() == Some(Which::Here(id))
                    && before.as_deref().is_some_and(|before| listed(before, id))
                    && !listed(&running, id)
                {
                    self.leave();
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
        self.now.set(now());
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
            Ok(Some(listed)) => {
                // The one on screen was listed and no longer is: it has ended, and the hub
                // has dropped it. (One that's only offline stays listed, and its page goes
                // on trying.)
                let has = |list: &[HubSession], sid: &str| list.iter().any(|s| s.sid == sid);
                if let Some(sid) = on_screen
                    && self.on_screen() == Some(Which::There(sid.clone()))
                    && before.as_deref().is_some_and(|before| has(before, &sid))
                    && !has(&listed, &sid)
                {
                    self.leave();
                }
                if before.as_ref() != Some(&listed) {
                    self.there.set(Some(listed));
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
        if self.on_screen() == Some(session.which()) {
            return;
        }
        self.problem.set(None);
        match session {
            Listed::Here(session) => self.run(async move {
                if let Err(why) = host::open_session(&session).await {
                    self.problem.set(Some(why));
                }
            }),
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
        self.problem.set(None);
        host::set_place(Place::default());
        self.stage.set(Stage::Macs);
        host::set_title("Remote Macs");
        if let Some(macs) = try_consume_context::<crate::macs::Macs>() {
            macs.show();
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
            if close {
                self.asking.set(None);
            }
            return Some(close);
        }
        // While the Macs are shown, what they ask and the one that's opened up come first.
        #[cfg(target_os = "macos")]
        if *self.stage.peek() == Stage::Macs
            && let Some(handled) =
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

    /// Asks where to start a session: the menu's, and the button under the list.
    pub fn ask_new(mut self) {
        self.new.set(New::default());
        self.asking.set(Some(Ask::New));
        self.run(async move {
            host::next_frame().await;
            if *self.asking.peek() == Some(Ask::New) {
                host::focus("new-find");
            }
        });
    }

    /// The folders sessions run in now, as they're shown: somewhere to start another.
    fn folders(self) -> Vec<String> {
        let mut folders = Vec::new();
        for session in self.sessions.peek().iter().flatten() {
            let shown = host::tilde(&session.cwd);
            if !session.chef && !folders.contains(&shown) {
                folders.push(shown);
            }
        }
        folders
    }

    fn step_new(mut self, by: isize) {
        let count = new_rows(&self.new.peek().typed, &self.folders()).len() as isize;
        let at = self.new.peek().at as isize;
        self.new.write().at = (at + by).clamp(0, count - 1) as usize;
    }

    /// Does what the row is for.
    fn choose_new(mut self, i: usize) {
        if self.new.peek().busy.is_some() {
            return;
        }
        let Some(row) = new_rows(&self.new.peek().typed, &self.folders())
            .get(i)
            .cloned()
        else {
            return;
        };
        match row {
            NewRow::Start(folder) => self.start_in(Some(folder)),
            NewRow::Choose => self.start_in(None),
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
                    host::start_session(&folder).await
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

    // ------------------------------------------------------------ the factory

    /// This machine's factory, if the list has it.
    fn factory(self) -> Option<Session> {
        self.sessions
            .peek()
            .iter()
            .flatten()
            .find(|s| s.factory)
            .cloned()
    }

    /// Goes to this machine's factory, starting it if it isn't running: the menu's, and
    /// the button under the list.
    pub fn open_factory(mut self) {
        if *self.starting_factory.peek() {
            return;
        }
        if let Some(factory) = self.factory() {
            return self.open(Listed::Here(factory));
        }
        self.problem.set(None);
        self.starting_factory.set(true);
        // Started from a session of this machine's, it runs on that session's backend.
        let from = match self.on_screen() {
            Some(Which::Here(id)) => Some(id),
            _ => None,
        };
        self.run(async move {
            let started = host::start_factory(from).await;
            // Listed before the button says it's running.
            self.list().await;
            self.starting_factory.set(false);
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
/// factory comes first, then its devs, then the rest by folder, those that are gone last.
/// One of this machine's that the hub lists too is reached directly, so it's listed once,
/// as this machine's; what this machine runs that tamale doesn't list (a session kept to
/// its terminal) goes with the rest of this machine's.
fn listed(here: &[Session], there: &[HubSession], this: &str) -> Vec<Listed> {
    let mut there: Vec<&HubSession> = there
        .iter()
        .filter(|h| !here.iter().any(|s| s.sid == h.sid))
        .collect();
    there.sort_by_key(|h| &h.sid);
    let here = here.iter().cloned().map(Listed::Here);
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
    rows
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

/// What the factory's button says: whether the factory is being started, or is running
/// already (`listed`) and only to be gone to.
fn factory_label(listed: bool, starting: bool) -> &'static str {
    match (starting, listed) {
        (true, _) => "Starting…",
        (false, true) => "Open factory",
        (false, false) => "Start factory",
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
fn new_rows(typed: &str, folders: &[String]) -> Vec<NewRow> {
    let typed = typed.trim();
    let mut rows = Vec::new();
    if typed.starts_with("http://") || typed.starts_with("https://") {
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
                "aria-label": "Resize the session list",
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

/// The list of sessions, and the way to a new one under it.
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
    let _ = rail.stage.read();
    let on_screen = rail.on_screen();
    let factory = factory_label(rail.factory().is_some(), *rail.starting_factory.read());
    let rows = rail.rows();
    let groups = groups(&rows, &host::host_name());
    let none = answered && rows.is_empty();
    let offline: Vec<String> = rows
        .iter()
        .filter_map(|row| match row {
            Listed::There(session) if !session.online => Some(session.sid.clone()),
            _ => None,
        })
        .collect();
    rsx! {
        div { class: "brand",
            span { class: "mark", "🫔" }
            span { class: "name", "tamale" }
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
        nav { class: "rail-list", "aria-label": "Sessions",
            if let Some(problem) = problem {
                p { class: "empty problem", id: "rail-problem", "{problem}" }
            }
            div { id: "sessions",
                for (session, group) in rows.into_iter().zip(groups) {
                    Row {
                        key: "{session.which():?}",
                        active: on_screen == Some(session.which()),
                        closing: ending.contains(&session.which()),
                        now,
                        group,
                        session,
                    }
                }
            }
            if none {
                p { class: "empty", id: "empty",
                    "No sessions are running on this machine. "
                    b { "New session" }
                    " starts one in a folder you pick, "
                    b { "Start factory" }
                    " the tamale factory."
                }
            }
            if let Some(problem) = hub_problem {
                p { class: "empty problem", id: "hub-problem", "{problem}" }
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
        {macs_button(rail)}
        button {
            r#type: "button",
            class: "rail-keys",
            id: "start-factory",
            title: "Open the tamale factory: a board of tickets and the devs that work them  ⇧⌘F",
            "aria-busy": if *rail.starting_factory.read() { "true" } else { "false" },
            onclick: move |_| rail.open_factory(),
            "{factory}"
        }
        button {
            r#type: "button",
            class: "rail-keys",
            id: "new-session",
            title: "Start a session in a folder  ⌘N",
            onclick: move |_| rail.ask_new(),
            "New session…"
        }
    }
}

/// The way to your other Macs' screens, under the list: on a Mac, which is what shows them.
#[cfg(target_os = "macos")]
fn macs_button(rail: Rail) -> Element {
    let on = *rail.stage.read() == Stage::Macs;
    rsx! {
        button {
            r#type: "button",
            class: if on { "rail-keys on" } else { "rail-keys" },
            id: "remote-macs",
            title: "See your other Macs' screens side by side, and work on one  ⇧⌘M",
            "aria-pressed": if on { "true" } else { "false" },
            onclick: move |_| rail.open_macs(),
            "Remote Macs"
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn macs_button(_rail: Rail) -> Element {
    rsx! {}
}

/// One session in the list: what it's called and what it's up to, and its close button.
/// `group` is what to put above it, where a machine's sessions start.
#[component]
fn Row(session: Listed, group: Option<Group>, active: bool, closing: bool, now: u64) -> Element {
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
    rsx! {
        if let Some(group) = group {
            MachineHeader { group }
        }
        div { class: if chef { "session-row chef" } else { "session-row" },
            div {
                class: "{class}",
                role: "link",
                tabindex: "0",
                "data-id": id.clone(),
                "data-sid": sid.clone(),
                title: "{details}",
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

/// A machine's name over its sessions: whether it's connected, which one this is, and what
/// runs there.
#[component]
fn MachineHeader(group: Group) -> Element {
    let summary = group.summary();
    let state = if group.online { "online" } else { "offline" };
    let title = format!(
        "{}{}: {}{}",
        group.name,
        if group.this { " (this machine)" } else { "" },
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
    rsx! {
        div { class: "group machine {state}", "data-machine": "{group.name}", title: "{title}",
            span { class: "machine-dot" }
            span { class: "machine-name", "{group.name}" }
            if group.this {
                span { class: "here", "this machine" }
            } else if !group.online {
                span { class: "here", "offline" }
            }
            if group.waiting > 0 {
                span { class: "machine-waiting", title: "{group.waiting} waiting for you", "{group.waiting}" }
            }
            span { class: "machine-what", "{summary}" }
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
                p { class: "keys-hint", "New session, under the list, starts one in a folder you pick, Start factory the tamale factory." }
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
    // Read here so the folders offered follow the list.
    let _ = rail.sessions.read();
    let rows = new_rows(&new.typed, &rail.folders());
    let at = new.at.min(rows.len() - 1);
    let typed = new.typed.trim();
    let unread = !typed.is_empty() && rows.len() == 1;
    let busy = new.busy.is_some();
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
                        placeholder: "A folder to work in (~/… or /…), or an address /web printed",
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
                    div { class: "model-note", id: "new-note", "A folder starts with ~ or /, an address with http." }
                }
                div { class: "model-list", id: "new-list", role: "listbox", "aria-label": "New session",
                    div { class: "model-count", id: "new-count", "{new.busy.unwrap_or(\"Start a session\")}" }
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
                                        NewRow::Choose => rsx! { "In a folder you choose…" },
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
            worker: false,
            note: String::new(),
            needs: false,
            parent: String::new(),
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
    fn the_factory_button_starts_the_factory_or_goes_to_it() {
        assert_eq!(factory_label(false, false), "Start factory");
        assert_eq!(factory_label(true, false), "Open factory");
        assert_eq!(factory_label(false, true), "Starting…");
        assert_eq!(factory_label(true, true), "Starting…");
    }

    #[test]
    fn a_new_session_starts_in_a_folder_typed_or_chosen_or_one_already_in_use() {
        let folders = ["~/dev/tamale".to_string()];
        // Nothing typed: the system's dialog, then where sessions already run.
        assert_eq!(
            new_rows("", &folders),
            [NewRow::Choose, NewRow::Start("~/dev/tamale".into())]
        );
        // What starts like a path is a folder; what starts like an address is one.
        assert_eq!(
            new_rows(" ~/dev/new ", &folders),
            [NewRow::Start("~/dev/new".into()), NewRow::Choose]
        );
        assert_eq!(
            new_rows("/srv/app", &[]),
            [NewRow::Start("/srv/app".into()), NewRow::Choose]
        );
        assert_eq!(
            new_rows("http://127.0.0.1:53124/?t=abc", &folders),
            [
                NewRow::Address("http://127.0.0.1:53124/?t=abc".into()),
                NewRow::Choose
            ]
        );
        // Anything else is neither: only the dialog is left.
        assert_eq!(new_rows("dev/new", &folders), [NewRow::Choose]);
    }
}
