//! Remote Macs: your other Macs' screens in the window, side by side, and one of them to work
//! on.
//!
//! The list's "Remote Macs" shows this where a session would be: a tile for each Mac you've
//! saved, live, a few frames a second, and those found on the network beside them. A click
//! opens one up, with the keyboard and the pointer going to it; Minimize (or ⌃⌥⎋) makes it
//! a tile again. Opened up, this Mac's camera and microphone can go to it: only while an app
//! there is using them, always, or never. "Share this Mac" is what this Mac needs to be one
//! that another shows.
//!
//! The tiles are laid out to fit the room there is, all in sight at once, nine to a page: a
//! picture can't be cut where a list would scroll it out of sight.
//!
//! Each saved Mac is also on its machine's card in the pane beside the session (`rail.rs`,
//! which is told of them as [`crate::rail::Screen`]s): a small picture of a screen there
//! puts its live picture on the card, whatever the window is showing, and a click on that
//! opens it up here.
//!
//! The pictures aren't the page's. `remotemac` (github.com/bigmah/remote_mac) receives and
//! decodes them and draws them itself, in layers of its own over the window; the page says
//! where: an empty box per Mac, which `bridge.js` keeps this told the place of. Everything
//! else here is the page's: names, what each is up to, what's asked. Which Macs are saved is
//! kept with the app's settings, and each one's access key in the Keychain.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use dioxus::desktop::tao::platform::macos::WindowExtMacOS;
use dioxus::prelude::*;
use futures_channel::mpsc::{UnboundedSender, unbounded};
use futures_util::StreamExt;
use remotemac::core::ScreensAsk;
use remotemac::core::wire::RemoteDisplayChoice;
use remotemac::macos::camera::{CameraExtensionInstaller, ExtensionStatus, VirtualCameraFeeder};
use remotemac::macos::mic::VirtualMic;
use remotemac::macos::system::{self, HostKeyStore, SettingsPane, keychain};
use remotemac::macos::view::SystemKeyTap;
use remotemac::{
    AccessKey, DiscoveredHost, Discovery, Event, Host, HostConfig, HostEvent, Mode, Reason, Rect,
    SessionId, State, SystemKeyMode, Target, Uplink, Viewer, ViewerSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::host;
use crate::icons::{I, icon};

mod arrows;
mod tailnet;

/// Whether this Mac's camera, or its microphone, goes to one of them.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sends {
    /// While an app there is using it.
    #[default]
    Auto,
    On,
    Off,
}

impl Sends {
    const ALL: [Sends; 3] = [Sends::Auto, Sends::On, Sends::Off];

    fn uplink(self) -> Uplink {
        match self {
            Sends::Auto => Uplink::Auto,
            Sends::On => Uplink::On,
            Sends::Off => Uplink::Off,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Sends::Auto => "Auto",
            Sends::On => "On",
            Sends::Off => "Off",
        }
    }

    /// The one a click on a tile's icon goes to: round all three.
    fn next(self) -> Sends {
        match self {
            Sends::Auto => Sends::On,
            Sends::On => Sends::Off,
            Sends::Off => Sends::Auto,
        }
    }
}

/// A Mac the list keeps: what it's called here and where it is. Its access key is in the
/// Keychain, under its `id`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct Saved {
    id: String,
    name: String,
    /// `host` or `host:port`. Empty for one found on the network, which is looked for by
    /// the name it announces each time it's connected to, wherever it is by then.
    #[serde(default)]
    address: String,
    /// The name and the domain one found on the network announced.
    #[serde(default)]
    announced: Option<(String, String)>,
    /// Its address on Tailscale, once that's been learned (`look_elsewhere`): where it's
    /// reached when it isn't on this network.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tailscale: String,
    #[serde(default)]
    camera: Sends,
    #[serde(default)]
    mic: Sends,
    /// What the Mac called itself the last time it was connected to: one of the names its
    /// machine's card in the pane knows it by.
    #[serde(default)]
    called: String,
    /// The machine in the pane it was said to be (by that machine's key there), once it's
    /// been: naming it from its card says so, as does adding it from one.
    #[serde(default)]
    machine: String,
    /// Which of its Mac's screens this is: 0 its desktop, and 1 and up a screen of its own
    /// beside that, which the Mac makes for whoever looks at it. Each is kept, and shown, as
    /// the Mac it's a screen of is: a tile of its own, connected to by itself.
    #[serde(default)]
    screen: u8,
    /// For a screen beside the desktop: the id of the one that is its Mac's desktop, whose
    /// access key is the Mac's. Empty for a desktop.
    #[serde(default)]
    of: String,
    /// For a desktop: the screens beside it that were removed here and that its Mac hasn't been
    /// told of yet, since it wasn't connected. It is, the next time it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unwanted: Vec<u8>,
}

/// What a machine's card in the pane asks about its screen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ScreenAsk {
    /// Open it up where the session is.
    Open,
    Connect,
    Disconnect,
    /// Its access key.
    Key,
    /// Whether to forget it.
    Forget,
}

impl Saved {
    fn target(&self) -> Target {
        match &self.announced {
            Some((name, domain)) => Target::Found(DiscoveredHost {
                name: name.clone(),
                domain: domain.clone(),
            }),
            None => Target::parse(&self.address),
        }
    }

    /// Where else it may be, when it isn't where `target` says.
    fn elsewhere(&self) -> Option<Target> {
        (!self.tailscale.is_empty() && self.tailscale != self.address).then(|| Target::Address {
            host: self.tailscale.clone(),
            port: remotemac::core::DEFAULT_PORT,
        })
    }

    /// The name its Mac gives itself, as far as is known.
    fn own_name(&self) -> &str {
        match &self.announced {
            Some((name, _)) => name,
            None => &self.called,
        }
    }

    /// What its Mac's access key is kept under: its own id, or for a screen beside the
    /// desktop the desktop's.
    fn key_id(&self) -> &str {
        if self.of.is_empty() {
            &self.id
        } else {
            &self.of
        }
    }

    /// Where it is, in a few words.
    fn place(&self) -> String {
        match &self.announced {
            Some(_) if self.tailscale.is_empty() => "on this network".into(),
            Some(_) => "on this network or Tailscale".into(),
            None => self.address.clone(),
        }
    }
}

/// How far a Mac's connection has got.
#[derive(Clone, PartialEq, Debug, Default)]
enum Phase {
    /// Not connected, and not being.
    #[default]
    Off,
    Connecting,
    Live,
    /// Lost, or not made, and being tried again: why.
    Trying(String),
    /// Over until something is done about it: why, and whether that's another access key.
    Ended {
        why: String,
        key: bool,
    },
}

/// What's known of one Mac's connection.
#[derive(Clone, PartialEq, Debug, Default)]
struct Seen {
    /// The viewer's number for it, while there is one.
    session: Option<u64>,
    phase: Phase,
    /// What the Mac calls itself.
    host: Option<String>,
    /// Whether it has a camera, and a microphone, for this Mac's to be.
    takes: (bool, bool),
    /// How many screens beside its desktop it shows.
    screens: u8,
    /// Whether it can be asked to remove a screen, start over with them, and send its log.
    asks: bool,
    /// What it says is wrong with its displays.
    trouble: Option<String>,
    /// For a screen beside a desktop: what shares its Mac turned out to be from before a Mac
    /// had such screens, and took this connection for one to its desktop, in place of the
    /// one there was. For a desktop: that it was taken from it ([`took_its_own`]).
    took: bool,
    /// Whether an app there is using them now.
    wants: (bool, bool),
    /// Whether this Mac's are going there now.
    sends: (bool, bool),
    /// The picture's width and height.
    picture: Option<(u16, u16)>,
    /// Frames a second on this screen, milliseconds from its screen to this one, megabits a
    /// second.
    rate: Option<(f64, f64, f64)>,
}

/// What the page asks over itself.
#[derive(Clone, PartialEq, Debug)]
enum Ask {
    /// A Mac to save: one typed in, or one found on the network (`announced`).
    Add {
        name: String,
        address: String,
        key: String,
        announced: Option<(String, String)>,
        problem: Option<String>,
        /// The machine in the pane it's being added as the screen of, by its key there.
        machine: String,
    },
    /// The access key of one that's saved.
    Key {
        id: String,
        key: String,
        problem: Option<String>,
    },
    Forget(String),
    /// Whether to have one start over with its screens.
    Reset(String),
    /// What one has written down of what it did (this Mac, by no id), once it's here.
    Log {
        id: String,
        text: Option<String>,
    },
    /// This Mac's own sharing: not a question, but shown the way one is.
    Share,
    /// Whether to replace this Mac's own access key.
    NewKey,
}

/// A piece of the system this Mac needs to give a viewer its camera or its microphone.
#[derive(Clone, PartialEq, Debug, Default)]
struct Piece {
    /// It's installed and working.
    there: bool,
    /// This app has it to install.
    bundled: bool,
    busy: bool,
    note: Option<String>,
}

/// This Mac as one that others show.
#[derive(Clone, PartialEq, Debug, Default)]
struct Share {
    on: bool,
    /// The port it's listening on, once it is.
    port: Option<u16>,
    problem: Option<String>,
    /// The port another program has, when that's why this Mac isn't shared from here: one that
    /// shares it already, as a rule, with an access key of its own.
    taken: Option<u16>,
    /// Who's looking, by the name their Mac gave.
    viewer: Option<String>,
    key: String,
    name: String,
    /// Whether this app may record the screen, and may type and click.
    screen: bool,
    control: bool,
    /// Whether each was asked for from here since the app was opened: one that still
    /// isn't allowed after that is said more about.
    asked_screen: bool,
    asked_control: bool,
    mic: Piece,
    camera: Piece,
    /// Whether this app may use the camera, which is what handing a viewer's picture to
    /// this Mac's camera goes through: `Some(false)` once it's been refused.
    camera_access: Option<bool>,
    /// Whether the speakers go quiet while someone's looking (they hear it instead).
    mute: bool,
}

/// What comes from threads that aren't the window's.
enum Told {
    Found(Vec<DiscoveredHost>),
    Host(HostEvent),
    Mic(Result<(), String>),
    Camera(ExtensionStatus),
    /// The system's answer about the camera has come.
    CameraAccess,
}

/// The viewer and what it's been told, which only the window's thread touches.
struct Native {
    viewer: Viewer,
    _discovery: Option<Discovery>,
    /// Where the page has a box for each Mac's picture now, by the Mac's id.
    boxes: HashMap<String, (f64, f64, f64, f64)>,
}

/// This Mac's own sharing.
struct Sharing {
    host: Host,
    camera: CameraExtensionInstaller,
}

thread_local! {
    static NATIVE: RefCell<Option<Native>> = const { RefCell::new(None) };
    static SHARING: RefCell<Option<Sharing>> = const { RefCell::new(None) };
    static TELL: RefCell<Option<UnboundedSender<Told>>> = const { RefCell::new(None) };
}

fn with_viewer<T>(f: impl FnOnce(&Viewer) -> T) -> Option<T> {
    NATIVE.with(|native| native.borrow().as_ref().map(|native| f(&native.viewer)))
}

fn teller() -> Option<UnboundedSender<Told>> {
    TELL.with(|tell| tell.borrow().clone())
}

/// The access keys of the saved Macs: in the Keychain, each under its Mac's id here.
mod keys {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::{AccessKey, keychain};

    /// What the Keychain files them under. `TAMALE_MACS_KEYCHAIN` names another, so trying
    /// the app out needn't touch the ones in use; `none` keeps them out of the Keychain and
    /// for this run only. A run in a home folder made for it has to say `none`: such a home
    /// has no keychain, and macOS asks whoever is at the screen what to do about that, and
    /// waits for them.
    fn service() -> Option<String> {
        match std::env::var("TAMALE_MACS_KEYCHAIN") {
            Ok(named) if named == "none" => None,
            Ok(named) => Some(named),
            Err(_) => Some("tamale remote Macs".into()),
        }
    }

    /// The keys of a run that keeps them out of the Keychain.
    static UNKEPT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

    pub fn save(id: &str, key: &str) -> Result<(), String> {
        let key = AccessKey::normalize(key);
        match service() {
            Some(service) => keychain::save(&service, id, &key),
            None => {
                UNKEPT.lock().unwrap().insert(id.into(), key);
                Ok(())
            }
        }
    }

    pub fn load(id: &str) -> Option<String> {
        match service() {
            Some(service) => keychain::load(&service, id),
            None => UNKEPT.lock().unwrap().get(id).cloned(),
        }
        .filter(|key| AccessKey::is_valid(key))
    }

    pub fn forget(id: &str) {
        match service() {
            Some(service) => keychain::delete(&service, id),
            None => {
                UNKEPT.lock().unwrap().remove(id);
            }
        }
    }
}

/// Where this Mac's own access key is kept: with tamale's data.
fn own_key() -> Option<HostKeyStore> {
    host::data_file("remote-mac-key").map(HostKeyStore::at)
}

fn saved() -> Vec<Saved> {
    host::store_get("macs")
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

/// An id for a Mac being saved: nothing but being its own is asked of it.
fn fresh_id(taken: &[Saved]) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or_default();
    let mut n = now;
    loop {
        let id = format!("m{n:x}");
        if !taken.iter().any(|saved| saved.id == id) {
            return id;
        }
        n += 1;
    }
}

/// Whether the connection to the desktop kept as `desktop` was taken from it by one to a
/// screen beside it: what shares that Mac is from before there were such screens, took the
/// second connection for another viewer of its desktop, and dropped the first. Both have
/// ended by then, the screen's for good.
fn took_its_own(saved: &[Saved], seen: &HashMap<String, Seen>, desktop: &str) -> bool {
    let took = |mac: &Saved| seen.get(&mac.id).is_some_and(|seen| seen.took);
    let ended = |mac: &Saved| seen.get(&mac.id).is_none_or(|seen| seen.session.is_none());
    let of_it = |mac: &&Saved| mac.screen > 0 && mac.of == desktop;
    saved
        .iter()
        .any(|mac| mac.id == desktop && took(mac) && ended(mac))
        && saved.iter().filter(of_it).any(took)
        && saved
            .iter()
            .filter(of_it)
            .filter(|mac| took(mac))
            .all(ended)
}

/// The screens kept here of the Mac that `id` is, or is a screen of: its desktop first, then
/// those beside it by their numbers.
fn screens_of(saved: &[Saved], id: &str) -> Vec<Saved> {
    let Some(desktop) = saved.iter().find(|mac| mac.id == id).map(Saved::key_id) else {
        return Vec::new();
    };
    let of_it = saved.iter().filter(|mac| mac.key_id() == desktop);
    let mut screens: Vec<Saved> = of_it.cloned().collect();
    screens.sort_by_key(|mac| mac.screen);
    screens
}

/// The number of the next screen beside its desktop for the Mac whose desktop is kept as
/// `desktop`: the lowest of 1 to `shows` (how many that Mac shows) that isn't among `saved`
/// already. None once it has them all, or shows none.
fn next_screen(saved: &[Saved], desktop: &str, shows: u8) -> Option<u8> {
    (1..=shows).find(|number| {
        !saved
            .iter()
            .any(|mac| mac.of == desktop && mac.screen == *number)
    })
}

/// How sharp the picture of the Mac that's opened up is: what the store calls each, what
/// the page does, and the most pixels along its longer side (0 for all of them).
const QUALITIES: [(&str, &str, u16); 3] = [
    ("fast", "Fastest (1080p)", 1920),
    ("balanced", "Balanced (1440p)", 2560),
    ("sharp", "Sharpest (pixel for pixel)", 0),
];

/// The most of this Mac's own log that is shown, in bytes: as much as another Mac sends of its.
const LOG_SHOWN: usize = 96 * 1024;

/// Which of its displays a Mac that's opened up shows.
const DISPLAYS: [(&str, &str, RemoteDisplayChoice); 3] = [
    (
        "automatic",
        "One made to fit, if it has no monitor",
        RemoteDisplayChoice::Automatic,
    ),
    (
        "matched",
        "Always one made to fit this window",
        RemoteDisplayChoice::Matched,
    ),
    ("own", "Always its own", RemoteDisplayChoice::HostsOwn),
];

/// Which of the shortcuts macOS keeps for itself go to the Mac that's opened up instead, and
/// when. It takes Accessibility on this Mac: without it they stay here. The first is how it
/// is until something is chosen: `arrows` has a tap of its own (see [`arrows`]), since the
/// viewer's takes every key or none.
const SHORTCUTS: [(&str, &str, SystemKeyMode); 4] = [
    ("arrows", "Only ⌃ with an arrow key", SystemKeyMode::Never),
    (
        "fullscreen",
        "All (⌘Tab, ⌘Space…) while this window is full screen",
        SystemKeyMode::FullScreenOnly,
    ),
    ("always", "All, always", SystemKeyMode::Always),
    ("never", "None", SystemKeyMode::Never),
];

/// What the store has under `key` if it's one of `known`, else `otherwise`.
fn kept_choice(key: &str, known: &[&str], otherwise: &str) -> String {
    host::store_get(key)
        .and_then(|value| value.as_str().map(String::from))
        .filter(|value| known.contains(&value.as_str()))
        .unwrap_or_else(|| otherwise.to_string())
}

/// How the viewer is set for a quality, a choice of display and when the system's shortcuts
/// go there, by their names in the store.
fn settings(quality: &str, display: &str, shortcuts: &str) -> ViewerSettings {
    ViewerSettings {
        client_name: Some(host::host_name()),
        max_long_edge: QUALITIES
            .iter()
            .find(|(name, ..)| *name == quality)
            .map_or(0, |(.., edge)| *edge),
        display: DISPLAYS
            .iter()
            .find(|(name, ..)| *name == display)
            .map_or(RemoteDisplayChoice::Automatic, |(.., choice)| *choice),
        system_keys: SHORTCUTS
            .iter()
            .find(|(name, ..)| *name == shortcuts)
            .map_or(SHORTCUTS[0].2, |(.., mode)| *mode),
        // For checks: a drawn picture and a tone go in place of this Mac's camera and
        // microphone, which are then never switched on or asked for.
        stand_in_devices: std::env::var("TAMALE_MACS_DEVICES").is_ok_and(|said| said == "stand-in"),
        ..ViewerSettings::default()
    }
}

/// How many tiles a page of them has.
const PAGE: usize = 9;
/// How long the system is given to load the microphone driver it has just been handed, in
/// milliseconds, before the row says it hasn't; and to bring up the camera it has just been
/// allowed.
const MIC_LOADS_WITHIN: u32 = 12_000;
const CAMERA_LOADS_WITHIN: u32 = 20_000;
/// The room between tiles, what a tile has under its picture (the gap, and the line with
/// its name), the widest a tile gets and the shape its picture's box has until the picture
/// says its own. In the page's points; `macs.css` goes by the same.
const GAP: f64 = 18.0;
const FOOT: f64 = 31.0;
const WIDEST: f64 = 520.0;
const SHAPE: f64 = 1.6;

/// How `count` tiles fill a room of this width and height with all of them in sight: how
/// many across, and how wide each. It's the arrangement with the widest tiles.
fn fit(count: usize, room: (f64, f64)) -> (usize, f64) {
    let count = count.max(1);
    let (width, height) = room;
    let mut best = (1, 0.0);
    for across in 1..=count {
        let down = count.div_ceil(across);
        let by_width = (width - GAP * (across - 1) as f64) / across as f64;
        let by_height = ((height - GAP * (down - 1) as f64) / down as f64 - FOOT) * SHAPE;
        let wide = by_width.min(by_height);
        if wide > best.1 {
            best = (across, wide);
        }
    }
    (best.0, best.1.clamp(96.0, WIDEST).floor())
}

/// The width and height of a picture's box in a tile this wide: the picture's own shape,
/// within the box the tiles were laid out for.
fn boxed(wide: f64, picture: Option<(u16, u16)>) -> (f64, f64) {
    let shape = picture
        .filter(|(width, height)| *width > 0 && *height > 0)
        .map_or(SHAPE, |(width, height)| width as f64 / height as f64);
    if shape >= SHAPE {
        (wide, (wide / shape).round())
    } else {
        ((wide / SHAPE * shape).round(), (wide / SHAPE).round())
    }
}

/// What a tile says of this Mac's camera (or microphone) and that Mac: going there, wanted
/// there but not going, or neither.
fn indicated(wants: bool, sends: bool) -> &'static str {
    match (sends, wants) {
        (true, _) => "on",
        (false, true) => "wanted",
        (false, false) => "off",
    }
}

/// Everything about the remote Macs. It's `Copy`: every handle is a signal, owned by the
/// window's component, so it's there whether or not the window is showing them.
#[derive(Clone, Copy)]
pub struct Macs {
    scope: ScopeId,
    saved: Signal<Vec<Saved>>,
    /// Each saved Mac's connection, by its id.
    seen: Signal<HashMap<String, Seen>>,
    /// Those sharing on the network now.
    found: Signal<Vec<DiscoveredHost>>,
    /// The one opened up, by its id.
    open: Signal<Option<String>>,
    /// The one to open up once it's live, by its id: another screen of the Mac that's open.
    opening: Signal<Option<String>>,
    /// Whether Tailscale is being asked where they are (`look_elsewhere`).
    looking: Signal<bool>,
    /// Whether ⌃ with an arrow key is being looked after (`watch_arrows`).
    catching: Signal<bool>,
    asking: Signal<Option<Ask>>,
    share: Signal<Share>,
    /// Whether the window is showing them.
    shown: Signal<bool>,
    /// Those whose pictures are on their machines' cards in the pane, by their ids.
    peeked: Signal<Vec<String>>,
    /// Whether the page is being asked where its boxes are, and the pictures are drawn.
    drawing: Signal<bool>,
    /// Whether what this Mac may do is being kept current (`watch_share`).
    watching: Signal<bool>,
    /// The width and height of the room the tiles have, once the page has said.
    room: Signal<Option<(f64, f64)>>,
    /// Which page of tiles is shown, when there are more than one page takes.
    page: Signal<usize>,
    /// How sharp the one that's opened up is, and which of its displays it shows: their
    /// names in `QUALITIES` and `DISPLAYS`.
    quality: Signal<String>,
    display: Signal<String>,
    shortcuts: Signal<String>,
}

impl Macs {
    /// Made by the window's component, which it then belongs to.
    pub fn new() -> Macs {
        let (tell, mut told) = unbounded::<Told>();
        TELL.with(|slot| *slot.borrow_mut() = Some(tell));
        let macs = Macs {
            scope: dioxus::core::current_scope_id(),
            saved: Signal::new(saved()),
            seen: Signal::new(HashMap::new()),
            found: Signal::new(Vec::new()),
            open: Signal::new(None),
            opening: Signal::new(None),
            looking: Signal::new(false),
            catching: Signal::new(false),
            asking: Signal::new(None),
            share: Signal::new(Share {
                mute: host::store_get("macsMute").and_then(|v| v.as_bool()) != Some(false),
                ..Share::default()
            }),
            shown: Signal::new(false),
            peeked: Signal::new(Vec::new()),
            drawing: Signal::new(false),
            watching: Signal::new(false),
            room: Signal::new(None),
            page: Signal::new(0),
            quality: Signal::new(kept_choice(
                "macsQuality",
                &QUALITIES.map(|(name, ..)| name),
                "sharp",
            )),
            display: Signal::new(kept_choice(
                "macsDisplay",
                &DISPLAYS.map(|(name, ..)| name),
                "automatic",
            )),
            shortcuts: Signal::new(kept_choice(
                "macsShortcuts",
                &SHORTCUTS.map(|(name, ..)| name),
                SHORTCUTS[0].0,
            )),
        };
        let runtime = dioxus::core::Runtime::current();
        host::set_mac_boxes(Rc::new(move |boxes, room| {
            let _guard = dioxus::core::RuntimeGuard::new(runtime.clone());
            runtime.in_scope(macs.scope, || macs.boxes(boxes, room));
        }));
        let runtime = dioxus::core::Runtime::current();
        arrows::set_handler(move |caught| {
            let _guard = dioxus::core::RuntimeGuard::new(runtime.clone());
            runtime.in_scope(macs.scope, || macs.caught(caught));
        });
        spawn(async move {
            while let Some(told) = told.next().await {
                macs.told(told);
            }
        });
        provide_context(macs);
        // What sharing does is written down from the start: when a screen goes wrong it's what
        // there is to go by, here and from the Mac that was looking.
        if let Some(path) = host::data_file("remote-macs.log") {
            let kept = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| remotemac::core::log::keep_in(&path));
            if let Err(why) = kept {
                eprintln!(
                    "tamale: no log of remote Macs is kept in {}: {why}",
                    path.display()
                );
            }
        }
        // Sharing that was left on is on again.
        if host::store_get("macsShare").and_then(|v| v.as_bool()) == Some(true) {
            macs.set_sharing(true, false);
        }
        macs
    }

    /// Whether the Mac that `id` is, or is a screen of, is connected and takes what's asked of
    /// its screens.
    fn can_be_asked(self, id: &str) -> bool {
        let seen = self.seen.read();
        screens_of(&self.saved.read(), id).iter().any(|mac| {
            seen.get(&mac.id)
                .is_some_and(|seen| seen.phase == Phase::Live && seen.asks)
        })
    }

    /// What the Mac that `id` is, or is a screen of, is called here.
    fn mac_name(self, id: &str) -> String {
        screens_of(&self.saved.read(), id)
            .first()
            .map(|mac| mac.name.clone())
            .unwrap_or_default()
    }

    /// Runs `task` as the window's own, whichever component started it.
    fn run(self, task: impl Future<Output = ()> + 'static) {
        dioxus::core::Runtime::current().in_scope(self.scope, || {
            spawn(task);
        });
    }

    // ------------------------------------------------------------ showing them

    /// The viewer, made the first time the Macs are shown: until then nothing of this is in
    /// the window, and nothing is looked for on the network.
    fn native(self) -> bool {
        if NATIVE.with(|native| native.borrow().is_some()) {
            return true;
        }
        let window = dioxus::desktop::window();
        // SAFETY: the app's window, which is there for as long as the app is, and this is its
        // thread: the one components and their handlers run on.
        let viewer = unsafe { Viewer::new(window.window.ns_window()) };
        viewer.set_settings(settings(
            &self.quality.peek(),
            &self.display.peek(),
            &self.shortcuts.peek(),
        ));
        let Some(mut events) = viewer.events() else {
            return false;
        };
        self.run(async move {
            while let Some((id, event)) = events.recv().await {
                self.heard(id.0, event);
            }
        });
        // Macs sharing on this network, but for this one.
        let discovery = teller().and_then(|tell| {
            remotemac::discover(Some(system::computer_name()), move |hosts| {
                let _ = tell.unbounded_send(Told::Found(hosts));
            })
            .ok()
        });
        NATIVE.with(|native| {
            *native.borrow_mut() = Some(Native {
                viewer,
                _discovery: discovery,
                boxes: HashMap::new(),
            })
        });
        true
    }

    /// The window shows them now: the list's button, and the menu's.
    pub fn show(mut self) {
        if *self.shown.peek() {
            return;
        }
        self.shown.set(true);
        if !self.native() {
            return;
        }
        for mac in self.saved.peek().clone() {
            // One that ended stays ended until it's asked for again.
            let ended = matches!(
                self.seen.peek().get(&mac.id).map(|seen| &seen.phase),
                Some(Phase::Ended { .. })
            );
            if !ended {
                self.connect(&mac);
            }
        }
        self.draw();
        self.watch_share();
    }

    /// The window shows something else. The Macs stay connected, at rest: nothing of them is
    /// drawn but those on their machines' cards, and each sends only enough to have a
    /// picture ready.
    pub fn hide(mut self) {
        if !*self.shown.peek() {
            return;
        }
        self.shown.set(false);
        self.minimize();
        self.draw();
    }

    /// Has the pictures drawn, and the page asked where their boxes are, for as long as
    /// there's anywhere for one to go: the Macs are shown, or one is on its machine's card.
    fn draw(mut self) {
        let on = *self.shown.peek() || !self.peeked.peek().is_empty();
        if *self.drawing.peek() == on {
            return;
        }
        self.drawing.set(on);
        host::watch_mac_boxes(on);
        with_viewer(|viewer| viewer.set_visible(on));
    }

    /// Keeps what this Mac may do, and has installed, as it is now, for as long as that's
    /// being looked at: it changes in System Settings, outside the app, with nothing to say
    /// so. Looked at again the moment the window has the focus back, which is when
    /// whoever went there to allow something returns.
    fn watch_share(mut self) {
        self.look_at_share();
        if std::mem::replace(&mut *self.watching.write(), true) {
            return;
        }
        self.run(async move {
            let looked_at = || {
                *self.shown.peek() || matches!(*self.asking.peek(), Some(Ask::Share | Ask::NewKey))
            };
            let mut focused = host::has_focus();
            let mut waited = 0;
            while looked_at() {
                host::sleep(250).await;
                waited += 250;
                let focus = host::has_focus();
                if waited >= 2000 || focus && !focused {
                    waited = 0;
                    self.look_at_share();
                }
                focused = focus;
            }
            self.watching.set(false);
        });
    }

    // ------------------------------------------------------------ on their machines' cards

    /// The saved Macs, as the pane has each on its machine's card.
    pub fn screens(self) -> Vec<crate::rail::Screen> {
        let seen = self.seen.read();
        let peeked = self.peeked.read();
        self.saved
            .read()
            .iter()
            // A screen beside a Mac's desktop is no machine: it's among the tiles.
            .filter(|mac| mac.screen == 0)
            .map(|mac| {
                let seen = seen.get(&mac.id).cloned().unwrap_or_default();
                let (state, says) = standing(&seen.phase);
                let announced = mac.announced.as_ref().map(|(name, _)| name.clone());
                let known = [
                    Some(mac.name.clone()),
                    announced,
                    Some(mac.called.clone()),
                    seen.host.clone(),
                    Some(mac.address.clone()),
                ];
                crate::rail::Screen {
                    id: mac.id.clone(),
                    name: mac.name.clone(),
                    known: known
                        .into_iter()
                        .flatten()
                        .filter(|name| !name.is_empty())
                        .collect(),
                    machine: mac.machine.clone(),
                    state: match state {
                        "live" => "live",
                        "busy" => "busy",
                        _ => "off",
                    },
                    says,
                    wants_key: matches!(seen.phase, Phase::Ended { key: true, .. }),
                    connected: seen.session.is_some(),
                    picture: seen.picture,
                    peeked: peeked.contains(&mac.id),
                }
            })
            .collect()
    }

    /// Puts a Mac's picture on its machine's card, connecting to it if it isn't connected,
    /// or takes it off again. It stays connected, at rest, as the others do.
    pub fn peek(mut self, id: &str, on: bool) {
        let was = self.peeked.peek().iter().any(|peeked| peeked == id);
        if on && !was {
            if !self.native() {
                return;
            }
            self.peeked.write().push(id.to_string());
            // Asked for, so one that ended is tried again.
            let connected = self
                .seen
                .peek()
                .get(id)
                .is_some_and(|seen| seen.session.is_some());
            if !connected {
                self.again(id);
            }
        } else if !on && was {
            self.peeked.write().retain(|peeked| peeked != id);
        }
        self.draw();
    }

    /// Opens a Mac up, once the Macs are shown: a click on its picture on its card.
    pub fn open_up(self, id: &str) {
        self.expand(id);
    }

    /// Something its machine's card asks about a Mac.
    pub fn screen_ask(mut self, id: &str, ask: ScreenAsk) {
        match ask {
            ScreenAsk::Open => self.expand(id),
            ScreenAsk::Connect => {
                if self.native() {
                    self.again(id);
                }
            }
            ScreenAsk::Disconnect => self.more(id, "disconnect"),
            ScreenAsk::Key => self.ask_key(id),
            ScreenAsk::Forget => self.asking.set(Some(Ask::Forget(id.to_string()))),
        }
    }

    /// Calls a Mac what its machine's card was named (nothing leaves its name alone), and
    /// says which machine that is, so the name it was known by needn't be what matches.
    pub fn rename(mut self, id: &str, name: &str, machine: &str) {
        {
            let mut saved = self.saved.write();
            let Some(mac) = saved.iter_mut().find(|mac| mac.id == id) else {
                return;
            };
            if !name.is_empty() {
                mac.name = name.to_string();
            }
            if !machine.is_empty() {
                mac.machine = machine.to_string();
            }
        }
        self.keep();
    }

    /// Asks for the Mac that is a machine's screen, from that machine's card: one found on
    /// the network by that name, if there is one, or one to type in.
    pub fn ask_add_for(mut self, machine: &str, name: &str) {
        let found = self
            .found
            .peek()
            .iter()
            .find(|found| crate::rail::same_machine(&found.name, machine))
            .cloned();
        self.native();
        self.ask_add(found);
        if let Some(Ask::Add {
            name: asked,
            machine: of,
            ..
        }) = self.asking.write().as_mut()
        {
            if asked.is_empty() {
                *asked = name.to_string();
            }
            *of = machine.to_string();
        }
    }

    /// Shows this Mac's own sharing: from its card in the pane, and the Macs' own bar.
    pub fn ask_share(mut self) {
        self.asking.set(Some(Ask::Share));
        self.watch_share();
    }

    /// This machine is isolated from now on (`host::isolated`): it stops looking at the
    /// others. Sharing its own screen is another matter, and stays as it is.
    pub fn isolate(mut self) {
        let ids: Vec<String> = self.seen.peek().keys().cloned().collect();
        for id in ids {
            self.disconnect(&id);
        }
        self.peeked.write().clear();
        self.hide();
        self.draw();
    }

    /// Where the page has its boxes now: each Mac's picture goes in its own, and one with no
    /// box isn't drawn. With them, the room the tiles have, which they're laid out to fit.
    fn boxes(mut self, boxes: HashMap<String, (f64, f64, f64, f64)>, room: Option<(f64, f64)>) {
        if room.is_some() && *self.room.peek() != room {
            self.room.set(room);
        }
        NATIVE.with(|native| {
            if let Some(native) = native.borrow_mut().as_mut() {
                native.boxes = boxes;
            }
        });
        self.place();
    }

    fn place(self) {
        let sessions: Vec<(String, u64)> = self
            .seen
            .peek()
            .iter()
            .filter_map(|(id, seen)| Some((id.clone(), seen.session?)))
            .collect();
        NATIVE.with(|native| {
            let native = native.borrow();
            let Some(native) = native.as_ref() else {
                return;
            };
            for (id, session) in sessions {
                match native.boxes.get(&id) {
                    Some(&(x, y, width, height)) => native
                        .viewer
                        .place(SessionId(session), Rect::new(x, y, width, height)),
                    None => native.viewer.hide(SessionId(session)),
                }
            }
        });
    }

    // ------------------------------------------------------------ connections

    /// Connects to `mac`, unless it's connected already. Without its access key it's said
    /// to need one.
    fn connect(mut self, mac: &Saved) {
        if self
            .seen
            .peek()
            .get(&mac.id)
            .is_some_and(|seen| seen.session.is_some())
        {
            return;
        }
        let Some(key) = keys::load(mac.key_id()) else {
            self.seen.write().insert(
                mac.id.clone(),
                Seen {
                    phase: Phase::Ended {
                        why: "Its access key isn't in your keychain.".into(),
                        key: true,
                    },
                    ..Seen::default()
                },
            );
            return;
        };
        let session = with_viewer(|viewer| {
            let session = viewer.connect_screen(mac.target(), &key, mac.screen);
            viewer.set_elsewhere(session, mac.elsewhere());
            viewer.set_uplink(session, mac.camera.uplink(), mac.mic.uplink());
            session
        });
        let Some(session) = session else { return };
        self.seen.write().insert(
            mac.id.clone(),
            Seen {
                session: Some(session.0),
                phase: Phase::Connecting,
                ..Seen::default()
            },
        );
        self.look_elsewhere();
    }

    /// Asks Tailscale, if it's here, where the saved Macs are, keeps what it says, and tells
    /// the connections there are. An address that was learned stays when Tailscale is off or
    /// no longer says.
    fn look_elsewhere(mut self) {
        if *self.looking.peek() {
            return;
        }
        self.looking.set(true);
        self.run(async move {
            let peers = tailnet::peers().await;
            self.looking.set(false);
            let mut learned = Vec::new();
            for mac in self.saved.peek().iter() {
                if let Some(address) = tailnet::address_of(mac.own_name(), &peers)
                    && address != mac.tailscale
                {
                    learned.push((mac.id.clone(), address));
                }
            }
            if learned.is_empty() {
                return;
            }
            for (id, address) in learned {
                let mac = {
                    let mut saved = self.saved.write();
                    let Some(mac) = saved.iter_mut().find(|mac| mac.id == id) else {
                        continue;
                    };
                    mac.tailscale = address;
                    mac.clone()
                };
                let session = self.seen.peek().get(&id).and_then(|seen| seen.session);
                if let Some(session) = session {
                    with_viewer(|viewer| viewer.set_elsewhere(SessionId(session), mac.elsewhere()));
                }
            }
            self.keep();
        });
    }

    /// Ends the connection to the Mac with this id, if there is one.
    fn disconnect(mut self, id: &str) {
        let session = self.seen.peek().get(id).and_then(|seen| seen.session);
        if let Some(session) = session {
            with_viewer(|viewer| viewer.close(SessionId(session)));
        }
        self.seen.write().remove(id);
        if self.open.peek().as_deref() == Some(id) {
            self.open.set(None);
        }
    }

    /// Connects again to one that ended, or was never connected.
    fn again(mut self, id: &str) {
        self.disconnect(id);
        let mac = self.saved.peek().iter().find(|mac| mac.id == id).cloned();
        if let Some(mac) = mac {
            self.connect(&mac);
        }
    }

    /// The viewer has something to say of a connection.
    fn heard(mut self, session: u64, event: Event) {
        let id = self
            .seen
            .peek()
            .iter()
            .find(|(_, seen)| seen.session == Some(session))
            .map(|(id, _)| id.clone());
        let Some(id) = id else { return };
        if event == Event::MinimizeRequested {
            return self.minimize();
        }
        if let Event::Log(text) = event {
            // For the question that asked for it, if it's still up.
            if let Some(Ask::Log {
                id: asked,
                text: slot,
            }) = self.asking.write().as_mut()
                && *asked == id
            {
                *slot = Some(text);
            }
            return;
        }
        // What it calls itself is kept: its machine's card in the pane knows it by that
        // too, the next time, before it's connected.
        if let Event::Host { name, .. } = &event {
            let changed = {
                let mut saved = self.saved.write();
                match saved
                    .iter_mut()
                    .find(|mac| mac.id == id && mac.called != *name)
                {
                    Some(mac) => {
                        mac.called = name.clone();
                        true
                    }
                    None => false,
                }
            };
            if changed {
                self.keep();
            }
        }
        let (desktop, number) = self
            .saved
            .peek()
            .iter()
            .find(|mac| mac.id == id)
            .map(|mac| (mac.key_id().to_string(), mac.screen))
            .unwrap_or_default();
        let lost = matches!(&event, Event::State(State::Reconnecting { .. }));
        let mut all = self.seen.write();
        // What shares a Mac and knows nothing of screens beside its desktop shows one
        // viewer at a time: this connection has just taken the desktop's place.
        let lacking = matches!(&event, Event::Host { extra_screens, .. } if *extra_screens < number)
            && all
                .get(&desktop)
                .is_some_and(|seen| seen.session.is_some() || seen.took);
        let Some(seen) = all.get_mut(&id) else { return };
        seen.took |= lacking || matches!(&event, Event::State(State::Closed(Reason::Replaced)));
        match event {
            Event::State(State::Connecting) => seen.phase = Phase::Connecting,
            Event::State(State::Live) => seen.phase = Phase::Live,
            Event::State(State::Reconnecting { why }) => {
                seen.phase = Phase::Trying(why);
                seen.rate = None;
            }
            Event::State(State::Closed(reason)) => {
                seen.session = None;
                seen.rate = None;
                seen.phase = match reason {
                    Reason::Local => Phase::Off,
                    Reason::WrongKey => Phase::Ended {
                        why: "That isn't its access key.".into(),
                        key: true,
                    },
                    Reason::Replaced => Phase::Ended {
                        why:
                            "Another Mac connected to this screen of it: each shows one at a time."
                                .into(),
                        key: false,
                    },
                    Reason::Host(why) => Phase::Ended { why, key: false },
                };
            }
            Event::Host {
                name,
                has_camera,
                has_microphone,
                extra_screens,
                takes_asks,
            } => {
                seen.host = Some(name);
                seen.takes = (has_camera, has_microphone);
                seen.screens = extra_screens;
                seen.asks = takes_asks;
            }
            Event::StreamSize { width, height, .. } => seen.picture = Some((width, height)),
            Event::DeviceDemand { camera, mic } => seen.wants = (camera, mic),
            Event::Uplink { camera, mic } => seen.sends = (camera, mic),
            Event::Stats(stats) => {
                seen.rate = Some((stats.fps, stats.latency_ms, stats.bitrate_mbps));
            }
            Event::Trouble(why) => seen.trouble = why,
            Event::Log(_) | Event::MinimizeRequested => {}
        }
        // The desktop is given back what a screen of its own took from it: that screen's
        // connection has ended by now, with why.
        let saved = self.saved.peek().clone();
        let back = took_its_own(&saved, &all, &desktop);
        if back {
            for mac in saved.iter().filter(|mac| mac.key_id() == desktop) {
                if let Some(seen) = all.get_mut(&mac.id) {
                    seen.took = false;
                }
            }
        }
        // One that was to be opened up is, or won't be.
        let now = all.get(&id).map(|seen| seen.phase.clone());
        drop(all);
        // Not to be had where it was: Tailscale may have come on, or know it by now.
        if lost {
            self.look_elsewhere();
        }
        if now == Some(Phase::Live) {
            self.remove_unwanted(&desktop);
        }
        if self.opening.peek().as_deref() == Some(id.as_str()) {
            match now {
                Some(Phase::Live) => self.expand(&id),
                Some(Phase::Ended { .. } | Phase::Off) | None => self.opening.set(None),
                Some(Phase::Connecting | Phase::Trying(_)) => {}
            }
        }
        if back {
            self.again(&desktop);
        }
    }

    // ------------------------------------------------------------ one opened up

    /// Opens up the Mac with this id, if it's live: its full picture and its sound, with the
    /// keyboard and the pointer going to it.
    fn expand(mut self, id: &str) {
        let session = match self.seen.peek().get(id) {
            Some(seen) if seen.phase == Phase::Live => seen.session,
            _ => None,
        };
        let Some(session) = session else { return };
        if self.open.peek().as_deref() == Some(id) {
            return;
        }
        self.minimize();
        self.open.set(Some(id.to_string()));
        with_viewer(|viewer| viewer.set_mode(SessionId(session), Mode::Expanded));
        self.watch_arrows();
    }

    /// Opens up another screen of the Mac that's open, in its place: at once if it's live,
    /// and otherwise as soon as it is, with the one that's open staying until then.
    fn switch(mut self, id: &str) {
        let phase = self.seen.peek().get(id).map(|seen| seen.phase.clone());
        match phase.unwrap_or_default() {
            Phase::Live => return self.expand(id),
            Phase::Connecting | Phase::Trying(_) => {}
            Phase::Off | Phase::Ended { .. } => self.again(id),
        }
        self.opening.set(Some(id.to_string()));
    }

    /// A key was caught ahead of the system, while a Mac is opened up.
    fn caught(self, caught: arrows::Caught) {
        let Some(open) = self.open.peek().clone() else {
            return;
        };
        match caught {
            arrows::Caught::Send(event) => {
                let session = self.seen.peek().get(&open).and_then(|seen| seen.session);
                if let Some(session) = session {
                    with_viewer(|viewer| viewer.send_input(SessionId(session), event));
                }
            }
            arrows::Caught::Screen(number) => {
                let screens = screens_of(&self.saved.peek(), &open);
                if let Some(screen) = screens.iter().find(|mac| mac.screen == number) {
                    self.switch(&screen.id);
                }
            }
        }
    }

    /// Has ⌃ with an arrow key caught for as long as a Mac is opened up and this window is
    /// the one in front. Looked at a few times a second: Accessibility can be allowed
    /// meanwhile, in System Settings, with nothing to say so.
    fn watch_arrows(mut self) {
        if std::mem::replace(&mut *self.catching.write(), true) {
            return;
        }
        self.run(async move {
            while self.open.peek().is_some() {
                let live = {
                    let open = self.open.peek().clone().unwrap_or_default();
                    let seen = self.seen.peek();
                    seen.get(&open)
                        .is_some_and(|seen| seen.phase == Phase::Live)
                };
                let wanted = *self.shortcuts.peek() == SHORTCUTS[0].0;
                arrows::catch(live && wanted && *self.shown.peek() && host::has_focus());
                host::sleep(200).await;
            }
            arrows::catch(false);
            self.catching.set(false);
        });
    }

    /// Makes the one that's opened up a tile again.
    pub fn minimize(mut self) {
        self.opening.set(None);
        let Some(id) = self.open.take() else { return };
        let session = self.seen.peek().get(&id).and_then(|seen| seen.session);
        if let Some(session) = session {
            with_viewer(|viewer| viewer.set_mode(SessionId(session), Mode::Tile));
        }
    }

    /// Sets whether this Mac's camera (or its microphone) goes to the one with this id.
    fn send(mut self, id: &str, camera: bool, sends: Sends) {
        let mut found = None;
        {
            let mut saved = self.saved.write();
            if let Some(mac) = saved.iter_mut().find(|mac| mac.id == id) {
                if camera {
                    mac.camera = sends;
                } else {
                    mac.mic = sends;
                }
                found = Some(mac.clone());
            }
        }
        let Some(mac) = found else { return };
        self.keep();
        let session = self.seen.peek().get(id).and_then(|seen| seen.session);
        if let Some(session) = session {
            with_viewer(|viewer| {
                viewer.set_uplink(SessionId(session), mac.camera.uplink(), mac.mic.uplink())
            });
        }
    }

    /// Sets how sharp the one that's opened up is.
    fn set_quality(mut self, quality: &str) {
        if !QUALITIES.iter().any(|(name, ..)| *name == quality) {
            return;
        }
        host::store_set("macsQuality", &json!(quality));
        self.quality.set(quality.to_string());
        self.set_viewer();
    }

    /// Something chosen from the menu of the one that's opened up: which of its displays to
    /// show, when the system's shortcuts go to it, or to be done with it.
    fn more(mut self, id: &str, chosen: &str) {
        if let Some(display) = chosen.strip_prefix("display-") {
            if DISPLAYS.iter().any(|(name, ..)| *name == display) {
                host::store_set("macsDisplay", &json!(display));
                self.display.set(display.to_string());
                self.set_viewer();
            }
        } else if chosen == "keys-allow" {
            // The system's own question, the first time; after that, where it's answered.
            if !system::request_accessibility() {
                system::open_settings(SettingsPane::Accessibility);
            }
        } else if let Some(shortcuts) = chosen.strip_prefix("keys-") {
            if SHORTCUTS.iter().any(|(name, ..)| *name == shortcuts) {
                host::store_set("macsShortcuts", &json!(shortcuts));
                self.shortcuts.set(shortcuts.to_string());
                self.set_viewer();
            }
        } else if chosen == "disconnect" {
            self.disconnect(id);
            // Until it's asked for again, as with one that ended by itself.
            self.seen.write().insert(
                id.to_string(),
                Seen {
                    phase: Phase::Ended {
                        why: "Disconnected.".into(),
                        key: false,
                    },
                    ..Seen::default()
                },
            );
        } else if chosen == "screen-add" {
            self.add_screen(id);
        } else if chosen == "reset" {
            self.asking.set(Some(Ask::Reset(id.to_string())));
        } else if chosen == "log" {
            self.ask_log(id);
        } else if chosen == "forget" {
            self.asking.set(Some(Ask::Forget(id.to_string())));
        }
        // The menu is one the system draws (the page can't draw over a picture), and it
        // goes back to saying what it is.
        let _ = document::eval(
            "const more = document.getElementById('mac-more'); if (more) more.value = '';",
        );
    }

    /// Asks the Mac that `id` is, or is a screen of, for something about its screens, over
    /// whichever connection to it can carry it. Says whether one could.
    fn ask_host(self, id: &str, ask: ScreensAsk) -> bool {
        let screens = screens_of(&self.saved.peek(), id);
        let sessions: Vec<u64> = {
            let seen = self.seen.peek();
            let live = |mac: &Saved| {
                let seen = seen.get(&mac.id)?;
                (seen.phase == Phase::Live && seen.asks).then_some(seen.session?)
            };
            screens.iter().filter_map(live).collect()
        };
        sessions
            .into_iter()
            .any(|session| with_viewer(|viewer| viewer.ask(SessionId(session), ask)) == Some(true))
    }

    /// Has the Mac whose desktop is kept as `desktop` take away the screens that were removed
    /// here, now if it's connected and otherwise once it is.
    fn remove_unwanted(mut self, desktop: &str) {
        let unwanted = self
            .saved
            .peek()
            .iter()
            .find(|mac| mac.id == desktop)
            .map(|mac| mac.unwanted.clone())
            .unwrap_or_default();
        if unwanted.is_empty() {
            return;
        }
        let left: Vec<u8> = unwanted
            .iter()
            .copied()
            .filter(|screen| !self.ask_host(desktop, ScreensAsk::Remove(*screen)))
            .collect();
        if left != unwanted {
            if let Some(mac) = self.saved.write().iter_mut().find(|mac| mac.id == desktop) {
                mac.unwanted = left;
            }
            self.keep();
        }
    }

    /// Shows the log of the Mac with this id, or with none this Mac's own.
    fn ask_log(mut self, id: &str) {
        let text = if id.is_empty() {
            Some(remotemac::core::log::tail(LOG_SHOWN).unwrap_or_default())
        } else {
            None
        };
        self.asking.set(Some(Ask::Log {
            id: id.to_string(),
            text,
        }));
        let session = self.seen.peek().get(id).and_then(|seen| seen.session);
        if let Some(session) = session {
            with_viewer(|viewer| viewer.ask(SessionId(session), ScreensAsk::Log));
        }
    }

    /// Gives the Mac that `id` is, or is a screen of, another screen beside its desktop: the
    /// lowest number it hasn't one of here, as a tile of its own after the Mac's others, and
    /// opens it up. Nothing if it has as many as it shows.
    fn add_screen(mut self, id: &str) {
        let saved = self.saved.peek().clone();
        let Some(desktop) = saved
            .iter()
            .find(|mac| mac.id == id)
            .and_then(|mac| saved.iter().find(|base| base.id == mac.key_id()))
            .cloned()
        else {
            return;
        };
        let shows = self
            .seen
            .peek()
            .iter()
            .filter(|(of, _)| {
                saved
                    .iter()
                    .any(|mac| mac.id == **of && mac.key_id() == desktop.id)
            })
            .map(|(_, seen)| seen.screens)
            .max()
            .unwrap_or(0);
        let Some(number) = next_screen(&saved, &desktop.id, shows) else {
            return;
        };
        let screen = Saved {
            id: fresh_id(&saved),
            name: format!("{} · screen {}", desktop.name, number + 1),
            screen: number,
            of: desktop.id.clone(),
            // A screen is no machine in the pane, and what the Mac calls itself is its
            // desktop's to keep.
            machine: String::new(),
            called: String::new(),
            unwanted: Vec::new(),
            ..desktop.clone()
        };
        {
            let mut all = self.saved.write();
            // Wanted again.
            if let Some(mac) = all.iter_mut().find(|mac| mac.id == desktop.id) {
                mac.unwanted.retain(|unwanted| *unwanted != number);
            }
            let after = all
                .iter()
                .rposition(|mac| mac.key_id() == desktop.id)
                .map_or(all.len(), |at| at + 1);
            all.insert(after, screen.clone());
        }
        self.keep();
        self.switch(&screen.id);
        self.draw();
    }

    fn set_viewer(self) {
        let settings = settings(
            &self.quality.peek(),
            &self.display.peek(),
            &self.shortcuts.peek(),
        );
        with_viewer(|viewer| viewer.set_settings(settings));
    }

    /// Puts away what's asked. A question asked from this Mac's sharing goes back to it.
    fn dismiss(mut self) {
        let back = matches!(*self.asking.peek(), Some(Ask::NewKey));
        self.asking.set(back.then_some(Ask::Share));
    }

    /// A key pressed anywhere in the window while the Macs are shown, before anything else
    /// hears of it. `None` leaves it to whatever would have had it.
    pub fn key(mut self, key: &host::Key) -> Option<bool> {
        // What's asked is over the window whatever it's showing.
        if self.asking.peek().is_some() {
            if key.key == "Escape" && !key.composing {
                self.dismiss();
                return Some(true);
            }
            return None;
        }
        if !*self.shown.peek() {
            return None;
        }
        // The picture hears this one itself while the keys are going to it; here it's the
        // page that had them.
        if key.key == "Escape" && key.ctrl && key.alt && self.open.peek().is_some() {
            self.minimize();
            return Some(true);
        }
        None
    }

    // ------------------------------------------------------------ the list

    /// Writes the list down.
    fn keep(self) {
        host::store_set("macs", &json!(*self.saved.peek()));
    }

    /// Asks for a Mac to save: one to type in, or the one found on the network.
    fn ask_add(mut self, found: Option<DiscoveredHost>) {
        let (name, announced) = match found {
            Some(found) => (found.name.clone(), Some((found.name, found.domain))),
            None => (String::new(), None),
        };
        let first = if announced.is_some() {
            "mac-ask-key"
        } else {
            "mac-ask-address"
        };
        self.asking.set(Some(Ask::Add {
            name,
            address: String::new(),
            key: String::new(),
            announced,
            problem: None,
            machine: String::new(),
        }));
        self.focus(first);
    }

    fn ask_key(mut self, id: &str) {
        self.asking.set(Some(Ask::Key {
            id: id.to_string(),
            key: String::new(),
            problem: None,
        }));
        self.focus("mac-ask-key");
    }

    /// Puts the caret in what's asked, once it's drawn.
    fn focus(self, id: &'static str) {
        self.run(async move {
            host::next_frame().await;
            if self.asking.peek().is_some() {
                host::focus(id);
            }
        });
    }

    /// Takes what was asked: saves the Mac, or its key, and connects to it.
    fn answer(mut self) {
        let asking = self.asking.peek().clone();
        match asking {
            Some(Ask::Add {
                name,
                address,
                key,
                announced,
                machine,
                ..
            }) => {
                let address = address.trim().to_string();
                let problem = if announced.is_none() && address.is_empty() {
                    Some("Its name on the network, or its address: mini.local, 192.168.1.20.")
                } else if !AccessKey::is_valid(&key) {
                    Some("An access key is 20 letters and digits, like ABCDE-FGHJK-LMNPQ-RSTUV.")
                } else {
                    None
                };
                if let Some(problem) = problem {
                    return self.say(problem.into());
                }
                let id = fresh_id(&self.saved.peek());
                if let Err(why) = keys::save(&id, &key) {
                    return self.say(format!("The key couldn't be kept in your keychain: {why}"));
                }
                let name = match name.trim() {
                    "" => announced
                        .as_ref()
                        .map(|(name, _)| name.clone())
                        .unwrap_or_else(|| address.clone()),
                    name => name.to_string(),
                };
                let mac = Saved {
                    id,
                    name,
                    address,
                    announced,
                    tailscale: String::new(),
                    camera: Sends::Auto,
                    mic: Sends::Auto,
                    called: String::new(),
                    machine: machine.clone(),
                    screen: 0,
                    of: String::new(),
                    unwanted: Vec::new(),
                };
                self.saved.write().push(mac.clone());
                self.keep();
                self.asking.set(None);
                // Added from a machine's card, its picture goes there.
                if machine.is_empty() || !self.native() {
                    self.connect(&mac);
                } else {
                    self.peek(&mac.id, true);
                }
            }
            Some(Ask::Key { id, key, .. }) => {
                if !AccessKey::is_valid(&key) {
                    return self.say(
                        "An access key is 20 letters and digits, like ABCDE-FGHJK-LMNPQ-RSTUV."
                            .into(),
                    );
                }
                // The key is the Mac's: every screen of it that's kept is connected to
                // with it.
                let saved = self.saved.peek().clone();
                let Some(of) = saved
                    .iter()
                    .find(|mac| mac.id == id)
                    .map(|mac| mac.key_id().to_string())
                else {
                    return self.asking.set(None);
                };
                if let Err(why) = keys::save(&of, &key) {
                    return self.say(format!("The key couldn't be kept in your keychain: {why}"));
                }
                self.asking.set(None);
                for mac in saved.iter().filter(|mac| mac.key_id() == of) {
                    let ended = matches!(
                        self.seen.peek().get(&mac.id).map(|seen| &seen.phase),
                        Some(Phase::Ended { key: true, .. })
                    );
                    if mac.id == id || ended {
                        self.again(&mac.id);
                    }
                }
            }
            Some(Ask::Forget(id)) => {
                // A Mac goes with the screens beside its desktop, and its key with it; one
                // of those screens goes by itself.
                let gone: Vec<Saved> = self
                    .saved
                    .peek()
                    .iter()
                    .filter(|mac| mac.id == id || mac.of == id)
                    .cloned()
                    .collect();
                // A screen goes from its Mac as well, with a connection there still is.
                for screen in gone.iter().filter(|mac| mac.screen > 0) {
                    if let Some(desktop) = self
                        .saved
                        .write()
                        .iter_mut()
                        .find(|mac| mac.id == screen.of)
                    {
                        desktop.unwanted.push(screen.screen);
                    }
                }
                if let Some(first) = gone.first() {
                    self.remove_unwanted(first.key_id());
                }
                for mac in &gone {
                    self.disconnect(&mac.id);
                    if mac.of.is_empty() {
                        keys::forget(&mac.id);
                    }
                }
                self.saved
                    .write()
                    .retain(|mac| !gone.iter().any(|gone| gone.id == mac.id));
                self.keep();
                self.asking.set(None);
                self.peeked
                    .write()
                    .retain(|peeked| !gone.iter().any(|gone| gone.id == *peeked));
                self.draw();
            }
            Some(Ask::Reset(id)) => {
                self.asking.set(None);
                self.ask_host(&id, ScreensAsk::Reset);
            }
            Some(Ask::NewKey) => {
                self.asking.set(Some(Ask::Share));
                self.new_key();
            }
            Some(Ask::Log { .. } | Ask::Share) => self.asking.set(None),
            None => {}
        }
    }

    /// Says what's wrong with what was typed.
    fn say(mut self, why: String) {
        if let Some(Ask::Add { problem, .. } | Ask::Key { problem, .. }) =
            self.asking.write().as_mut()
        {
            *problem = Some(why);
        }
    }

    // ------------------------------------------------------------ sharing this Mac

    /// What comes from the network and the system's own threads.
    fn told(mut self, told: Told) {
        match told {
            Told::Found(found) => self.found.set(found),
            Told::Host(event) => {
                let mut share = self.share.write();
                match event {
                    HostEvent::Listening { port } => {
                        share.port = Some(port);
                        share.problem = None;
                        share.taken = None;
                    }
                    HostEvent::Stopped => {
                        share.port = None;
                        share.viewer = None;
                    }
                    HostEvent::Failed(why) => {
                        share.port = None;
                        share.viewer = None;
                        share.problem = Some(why);
                    }
                    HostEvent::PortTaken { port } => {
                        share.port = None;
                        share.viewer = None;
                        share.taken = Some(port);
                    }
                    HostEvent::ClientConnected(who) => share.viewer = Some(who),
                    HostEvent::ClientDisconnected(_) => share.viewer = None,
                }
            }
            Told::Mic(Err(why)) => {
                let mut share = self.share.write();
                share.mic.busy = false;
                share.mic.note = Some(why);
            }
            // The system takes a moment to load a driver it has just been given: until it has,
            // the row goes on saying it's being installed, and doesn't offer to again.
            Told::Mic(Ok(())) => self.run(async move {
                let mut waited = 0;
                while !VirtualMic::is_available() && waited < MIC_LOADS_WITHIN {
                    host::sleep(250).await;
                    waited += 250;
                }
                let mut share = self.share;
                {
                    let mut share = share.write();
                    share.mic.busy = false;
                    share.mic.note = (!VirtualMic::is_available())
                        .then(|| "It's in place, but this Mac hasn't loaded it yet.".to_string());
                }
                self.look_at_share();
            }),
            Told::Camera(status) => {
                let finished = matches!(status, ExtensionStatus::Installed);
                {
                    let mut share = self.share.write();
                    let (busy, note) = match status {
                        ExtensionStatus::Requesting => (true, None),
                        ExtensionStatus::NeedsApproval => (
                            true,
                            Some(
                                "Allow it in System Settings, under Login Items & Extensions."
                                    .to_string(),
                            ),
                        ),
                        ExtensionStatus::WillCompleteAfterReboot => (
                            false,
                            Some("It will be there once this Mac has restarted.".to_string()),
                        ),
                        ExtensionStatus::Failed(why) => (false, Some(why)),
                        ExtensionStatus::Installed
                        | ExtensionStatus::Uninstalled
                        | ExtensionStatus::Unknown => (false, None),
                    };
                    share.camera.busy = busy;
                    share.camera.note = note;
                }
                // Allowed, it takes the system a moment to bring the camera up: until it
                // has, the row goes on saying it's being installed, as the microphone's
                // does, rather than offering to install it again.
                if finished {
                    self.share.write().camera.busy = true;
                }
                self.run(async move {
                    host::sleep(1500).await;
                    let mut waited = 1500;
                    while finished
                        && !VirtualCameraFeeder::is_available()
                        && waited < CAMERA_LOADS_WITHIN
                    {
                        host::sleep(500).await;
                        waited += 500;
                    }
                    if finished {
                        let mut share = self.share;
                        let mut share = share.write();
                        share.camera.busy = false;
                        share.camera.note = (!VirtualCameraFeeder::is_available()).then(|| {
                            "It's allowed, but this Mac hasn't brought it up yet. Quit tamale \
                             and open it again; if it still isn't here, restart this Mac."
                                .to_string()
                        });
                    }
                    self.look_at_share();
                });
            }
            Told::CameraAccess => self.look_at_share(),
        }
    }

    /// Reads what this Mac may do and has installed, as it is now.
    fn look_at_share(mut self) {
        let mut next = self.share.peek().clone();
        next.name = system::computer_name();
        if next.key.is_empty() {
            next.key = own_key()
                .and_then(|store| store.load())
                .map(|key| AccessKey::format(&key))
                .unwrap_or_default();
        }
        next.screen = system::screen_recording_allowed();
        // Asked both ways: whether this process is trusted for Accessibility is answered
        // as it is now, where whether it may post events is, on some systems, answered as
        // it was when the app was opened, so the switch could be on and this still say no.
        next.control = SystemKeyTap::is_permitted() || system::accessibility_allowed();
        next.mic.there = VirtualMic::is_available();
        next.mic.bundled = VirtualMic::bundled_driver_path().is_some();
        next.camera.there = VirtualCameraFeeder::is_available();
        next.camera.bundled = CameraExtensionInstaller::is_bundled();
        next.camera_access = match system::camera_permission() {
            system::Permission::Granted => Some(true),
            system::Permission::Denied => Some(false),
            system::Permission::NotDetermined => None,
        };
        // What's allowed needs nothing more said about it.
        next.asked_screen &= !next.screen;
        next.asked_control &= !next.control;
        if *self.share.peek() != next {
            self.share.set(next);
        }
    }

    /// This Mac's sharing, made the first time it's turned on.
    fn sharing<T>(self, f: impl FnOnce(&Sharing) -> T) -> Option<T> {
        SHARING.with(|sharing| {
            let mut sharing = sharing.borrow_mut();
            if sharing.is_none() {
                let tell = teller()?;
                let (host_tell, camera_tell) = (tell.clone(), tell);
                *sharing = Some(Sharing {
                    host: Host::new(move |event| {
                        let _ = host_tell.unbounded_send(Told::Host(event));
                    }),
                    camera: CameraExtensionInstaller::new(move |status| {
                        let _ = camera_tell.unbounded_send(Told::Camera(status));
                    }),
                });
            }
            sharing.as_ref().map(f)
        })
    }

    /// Turns sharing this Mac on or off; `keep` remembers it for the next time the app is
    /// opened.
    fn set_sharing(mut self, on: bool, keep: bool) {
        if keep {
            host::store_set("macsShare", &json!(on));
        }
        if !on {
            self.sharing(|sharing| sharing.host.stop());
            let mut share = self.share.write();
            share.on = false;
            share.port = None;
            share.viewer = None;
            share.problem = None;
            share.taken = None;
            return;
        }
        let Some(key) = own_key().map(|store| store.load_or_create()) else {
            self.share.write().problem =
                Some("There's nowhere to keep this Mac's access key.".into());
            return;
        };
        let mut config = HostConfig::new(key.clone(), system::computer_name());
        // Not settings anyone is shown: a port of your own, or sharing without announcing it,
        // is for trying things out.
        if let Some(port) = host::store_get("macsPort").and_then(|v| v.as_u64()) {
            config.port = port as u16;
        }
        config.advertise = host::store_get("macsAnnounce").and_then(|v| v.as_bool()) != Some(false);
        config.mute_speakers = self.share.peek().mute;
        self.sharing(|sharing| sharing.host.start(config));
        let mut share = self.share.write();
        share.on = true;
        share.problem = None;
        share.taken = None;
        share.key = AccessKey::format(&key);
    }

    /// Whether the speakers go quiet while someone's looking: from the next viewer on.
    fn set_mute(mut self, mute: bool) {
        host::store_set("macsMute", &json!(mute));
        self.share.write().mute = mute;
        if self.share.peek().on && self.share.peek().viewer.is_none() {
            self.set_sharing(true, false);
        }
    }

    /// Replaces this Mac's access key: whoever has the old one is shut out.
    fn new_key(mut self) {
        let Some(store) = own_key() else { return };
        let key = store.regenerate();
        self.share.write().key = AccessKey::format(&key);
        if self.share.peek().on {
            self.set_sharing(true, false);
        }
    }

    /// Installs the driver that gives a viewer's microphone to this Mac: the system asks for
    /// an administrator's password, and that waits on a thread of its own.
    fn install_mic(mut self) {
        let Some(tell) = teller() else { return };
        {
            let mut share = self.share.write();
            share.mic.busy = true;
            share.mic.note = None;
        }
        std::thread::spawn(move || {
            let _ = tell.unbounded_send(Told::Mic(VirtualMic::install()));
        });
    }

    fn install_camera(mut self) {
        {
            let mut share = self.share.write();
            share.camera.busy = true;
            share.camera.note = None;
        }
        // A viewer's picture is handed to this Mac's camera through the system's camera
        // machinery, which takes this app being allowed the camera: asked for with it, the
        // once, rather than found out when a viewer's camera never shows.
        self.ask_camera();
        self.sharing(|sharing| sharing.camera.install());
    }

    /// Asks the system to allow this app the camera, if it never has been asked; refused
    /// before, it's System Settings that can allow it.
    fn ask_camera(self) {
        match system::camera_permission() {
            system::Permission::Granted => {}
            system::Permission::Denied => system::open_settings(SettingsPane::Camera),
            system::Permission::NotDetermined => {
                let tell = teller();
                system::request_camera(move |_| {
                    if let Some(tell) = tell {
                        let _ = tell.unbounded_send(Told::CameraAccess);
                    }
                });
            }
        }
    }

    /// Asks the system to let this app record the screen (`screen`), or type and click:
    /// its own question the first time, and after that System Settings, where it's
    /// answered. Looked at again at once, and said more about if it still isn't allowed.
    fn ask_allow(mut self, screen: bool) {
        let allowed = if screen {
            system::request_screen_recording()
        } else {
            system::request_accessibility()
        };
        if !allowed {
            system::open_settings(if screen {
                SettingsPane::ScreenRecording
            } else {
                SettingsPane::Accessibility
            });
        }
        {
            let mut share = self.share.write();
            if screen {
                share.asked_screen = true;
            } else {
                share.asked_control = true;
            }
        }
        self.look_at_share();
    }
}

// ---------------------------------------------------------------- the page

/// The Macs, where a session would be.
#[component]
pub fn Panel() -> Element {
    let macs = use_context::<Macs>();
    // Whatever takes its place, they're no longer shown.
    use_drop(move || macs.hide());
    let open = macs.open.read().clone();
    let mac = open.and_then(|id| macs.saved.read().iter().find(|mac| mac.id == id).cloned());
    rsx! {
        div { class: "macs", id: "macs",
            match mac {
                Some(mac) => rsx! { Opened { mac } },
                None => rsx! { Tiles {} },
            }
        }
    }
}

/// What a Mac's box says while there's no picture to put in it.
fn standing(phase: &Phase) -> (&'static str, String) {
    match phase {
        Phase::Off => ("off", "Not connected".into()),
        Phase::Connecting => ("busy", "Connecting…".into()),
        Phase::Live => ("live", String::new()),
        Phase::Trying(why) => ("busy", format!("{why} Trying again…")),
        Phase::Ended { why, .. } => ("off", why.clone()),
    }
}

/// A tile: a Mac that's saved, or one found on the network that isn't yet.
#[derive(Clone, PartialEq)]
enum Shown {
    Saved(Saved),
    Found(DiscoveredHost),
}

/// The tiles: every saved Mac, then those found on the network, laid out to fit the room
/// there is, nine to a page.
#[component]
fn Tiles() -> Element {
    let mut macs = use_context::<Macs>();
    let saved = macs.saved.read().clone();
    let seen = macs.seen.read().clone();
    let share = macs.share.read().clone();
    // Those on the network that aren't saved already.
    let found = macs.found.read().clone().into_iter().filter(|found| {
        !saved.iter().any(|mac| {
            mac.announced
                .as_ref()
                .is_some_and(|(name, _)| *name == found.name)
        })
    });
    let all: Vec<Shown> = saved
        .iter()
        .cloned()
        .map(Shown::Saved)
        .chain(found.map(Shown::Found))
        .collect();
    let pages = all.len().div_ceil(PAGE).max(1);
    let page = (*macs.page.read()).min(pages - 1);
    let here: Vec<Shown> = all.into_iter().skip(page * PAGE).take(PAGE).collect();
    // Until the page has said how much room there is, nothing is laid out to be seen.
    let room = *macs.room.read();
    let (across, wide) = fit(here.len(), room.unwrap_or((900.0, 560.0)));
    rsx! {
        div { class: "macs-bar",
            h1 { "Remote Macs" }
            if pages > 1 {
                div { class: "macs-pages", role: "group", "aria-label": "Pages",
                    button {
                        r#type: "button",
                        class: "iconbtn sm",
                        id: "macs-prev",
                        title: "The nine before",
                        "aria-label": "Previous page",
                        disabled: page == 0,
                        onclick: move |_| macs.page.set(page.saturating_sub(1)),
                        "‹"
                    }
                    span { id: "macs-page", "{page + 1} of {pages}" }
                    button {
                        r#type: "button",
                        class: "iconbtn sm",
                        id: "macs-next",
                        title: "The nine after",
                        "aria-label": "Next page",
                        disabled: page + 1 >= pages,
                        onclick: move |_| macs.page.set(page + 1),
                        "›"
                    }
                }
            }
            span { class: "grow" }
            button {
                r#type: "button",
                class: "btn sm",
                id: "mac-share-open",
                title: "Let your other Macs see and control this one",
                onclick: move |_| macs.ask_share(),
                if share.on {
                    span { class: if share.viewer.is_some() { "mac-dot busy" } else { "mac-dot live" } }
                    span { "Sharing this Mac…" }
                } else {
                    span { "Share this Mac…" }
                }
            }
            button {
                r#type: "button",
                class: "btn sm",
                id: "mac-add",
                title: "Save a Mac by its name or address and its access key",
                onclick: move |_| macs.ask_add(None),
                {icon(I::Plus)}
                span { "Add a Mac…" }
            }
        }
        div { class: "macs-body", id: "macs-body", "data-mac-within": "", "data-mac-room": "",
            if here.is_empty() {
                p { class: "macs-empty", id: "macs-empty",
                    "No Macs yet. A Mac that's sharing on this network shows up here by itself; "
                    b { "Add a Mac" }
                    " saves one by its name or address. Either way it takes that Mac's access key, which it shows where its sharing is turned on."
                }
            } else {
                div {
                    class: if room.is_some() { "macs-grid" } else { "macs-grid unmeasured" },
                    id: "macs-grid",
                    style: "--across: {across}; --wide: {wide}px",
                    for tile in here {
                        match tile {
                            Shown::Saved(mac) => rsx! {
                                Tile { key: "{mac.id}", seen: seen.get(&mac.id).cloned().unwrap_or_default(), mac, wide }
                            },
                            Shown::Found(found) => rsx! {
                                div { key: "found {found.name}", class: "mac found", "data-found": "{found.name}",
                                    div { class: "mac-frame",
                                        div { class: "mac-screen",
                                            p { "Sharing on this network" }
                                            button {
                                                r#type: "button",
                                                class: "btn sm",
                                                onclick: {
                                                    let found = found.clone();
                                                    move |_| macs.ask_add(Some(found.clone()))
                                                },
                                                "Connect…"
                                            }
                                        }
                                    }
                                    div { class: "mac-foot",
                                        span { class: "mac-dot off" }
                                        span { class: "mac-name", "{found.name}" }
                                    }
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

/// One saved Mac among the others: its picture, a few frames a second, or what stands in the
/// way of one; and under it what it's called.
#[component]
fn Tile(mac: Saved, seen: Seen, wide: f64) -> Element {
    let mut macs = use_context::<Macs>();
    let live = seen.phase == Phase::Live;
    let (dot, says) = standing(&seen.phase);
    // The box is the picture's shape once there is one, within what the tiles were laid
    // out for.
    let (width, height) = boxed(wide, seen.picture.filter(|_| live));
    let shape = format!("width: {width}px; height: {height}px");
    // This Mac's camera and microphone, where that Mac has somewhere to put them.
    let sending = [
        (true, mac.camera, seen.takes.0, seen.wants.0, seen.sends.0),
        (false, mac.mic, seen.takes.1, seen.wants.1, seen.sends.1),
    ];
    let what = match (&seen.host, live) {
        (Some(host), true) if *host != mac.name => host.clone(),
        _ => mac.place(),
    };
    let (open_id, key_id, again_id, forget_id) = (
        mac.id.clone(),
        mac.id.clone(),
        mac.id.clone(),
        mac.id.clone(),
    );
    rsx! {
        div { class: "mac", "data-id": "{mac.id}", "data-phase": "{dot}",
            div { class: if live { "mac-frame live" } else { "mac-frame" },
                div {
                    class: "mac-screen",
                    style: "{shape}",
                    role: if live { "button" },
                    tabindex: if live { "0" },
                    title: if live { "Open it up, to work on it" },
                    "aria-label": if live { "Open {mac.name}" },
                    // Only a live one has a picture to be put here.
                    "data-mac": if live { "{mac.id}" },
                    onclick: move |_| macs.expand(&open_id),
                    if !live {
                        p { "{says}" }
                        match &seen.phase {
                            Phase::Ended { key: true, .. } => rsx! {
                                button { r#type: "button", class: "btn sm", onclick: move |_| macs.ask_key(&key_id), "Enter its access key…" }
                            },
                            Phase::Ended { .. } | Phase::Off => rsx! {
                                button { r#type: "button", class: "btn sm", onclick: move |_| macs.again(&again_id), "Connect" }
                            },
                            _ => rsx! {},
                        }
                    }
                }
            }
            div { class: "mac-foot",
                span { class: "mac-dot {dot}" }
                span { class: "mac-name", "{mac.name}" }
                span { class: "mac-what", "{what}" }
                for (camera, chosen, takes, wants, sends) in sending {
                    if live && takes {
                        Indicator { id: mac.id.clone(), camera, chosen, wants, sends }
                    }
                }
                button {
                    r#type: "button",
                    class: "iconbtn sm mac-forget",
                    title: if mac.screen == 0 { "Forget this Mac" } else { "Remove this screen" },
                    "aria-label": if mac.screen == 0 { "Forget {mac.name}" } else { "Remove {mac.name}" },
                    onclick: move |_| macs.asking.set(Some(Ask::Forget(forget_id.clone()))),
                    {icon(I::Trash)}
                }
            }
        }
    }
}

/// On a tile: whether this Mac's camera (or its microphone) is going to that Mac, is wanted
/// there and isn't going, or neither; and a click on it for whether it may, round Auto, On
/// and Off.
#[component]
fn Indicator(id: String, camera: bool, chosen: Sends, wants: bool, sends: bool) -> Element {
    let macs = use_context::<Macs>();
    let what = if camera { "camera" } else { "microphone" };
    let state = indicated(wants, sends);
    let now = match state {
        "on" => format!("This Mac's {what} is going there"),
        "wanted" => format!("An app there is using its {what}, and this Mac's isn't going there"),
        _ => format!("Nothing there is using its {what}"),
    };
    let (mode, next) = (chosen.label(), chosen.next().label());
    let title = format!("{now}. It's on {mode}: click for {next}");
    rsx! {
        button {
            r#type: "button",
            class: "mac-ind {state}",
            "data-what": "{what}",
            "data-mode": "{mode.to_lowercase()}",
            title: "{title}",
            "aria-label": "{title}",
            onclick: move |_| macs.send(&id, camera, chosen.next()),
            {icon(if camera { I::Film } else { I::Mic })}
        }
    }
}

/// The Mac that's opened up: its picture in all the room there is, and over it the way
/// back, what of this Mac goes to it, how sharp it is, and the rest in a menu.
#[component]
fn Opened(mac: Saved) -> Element {
    let mut macs = use_context::<Macs>();
    let seen = macs.seen.read().get(&mac.id).cloned().unwrap_or_default();
    let live = seen.phase == Phase::Live;
    let (dot, says) = standing(&seen.phase);
    let rate = match (live, seen.rate) {
        (true, Some((fps, latency, mbps))) => {
            format!("{fps:.0} fps · {latency:.0} ms · {mbps:.1} Mbps")
        }
        _ => String::new(),
    };
    let (key_id, again_id, more_id) = (mac.id.clone(), mac.id.clone(), mac.id.clone());
    // Another screen beside its desktop, while it shows more of them than are kept here.
    let another = live && next_screen(&macs.saved.read(), mac.key_id(), seen.screens).is_some();
    let quality = macs.quality.read().clone();
    let display = macs.display.read().clone();
    let shortcuts = macs.shortcuts.read().clone();
    // The shortcuts are caught before the system has them, which it lets the app do once
    // it's allowed Accessibility: until then, the menu has the way to be.
    let unheard = shortcuts != "never" && !SystemKeyTap::is_permitted();
    let allow_id = mac.id.clone();
    let add_id = mac.id.clone();
    let trouble_id = mac.id.clone();
    // The Mac's screens, to go straight from one to another.
    let screens = screens_of(&macs.saved.read(), &mac.id);
    let opening = macs.opening.read().clone();
    rsx! {
        div { class: "macs-bar",
            button {
                r#type: "button",
                class: "btn sm",
                id: "mac-minimize",
                title: "Back to all of them  ⌃⌥⎋",
                onclick: move |_| macs.minimize(),
                {icon(I::Shrink)}
                span { "Minimize" }
            }
            span { class: "mac-dot {dot}" }
            span { class: "mac-name", id: "mac-open-name", "{mac.name}" }
            if screens.len() > 1 || another {
                div { class: "mac-seg", id: "mac-screens", role: "group", "aria-label": "Its screens",
                    for screen in screens {
                        {
                            let phase = macs.seen.read().get(&screen.id).map(|seen| seen.phase.clone()).unwrap_or_default();
                            let here = screen.id == mac.id;
                            let coming = opening.as_ref() == Some(&screen.id);
                            let number = screen.screen + 1;
                            rsx! {
                                button {
                                    key: "{screen.id}",
                                    r#type: "button",
                                    class: if here { "on" } else if coming { "coming" },
                                    "data-screen": "{screen.screen}",
                                    "aria-pressed": if here { "true" } else { "false" },
                                    title: "{screen_hint(&screen, &phase)}",
                                    onclick: {
                                        let id = screen.id.clone();
                                        move |_| macs.switch(&id)
                                    },
                                    "{number}"
                                }
                            }
                        }
                    }
                    if another {
                        button {
                            r#type: "button",
                            id: "mac-screen-add",
                            title: "Another screen of this Mac, beside the ones it has",
                            "aria-label": "Another screen of this Mac",
                            onclick: move |_| macs.add_screen(&add_id),
                            "+"
                        }
                    }
                }
            }
            span { class: "mac-what", id: "mac-open-rate", "{rate}" }
            span { class: "grow" }
            if unheard {
                button {
                    r#type: "button",
                    class: "btn sm",
                    id: "mac-allow",
                    title: "macOS keeps ⌃← ⌃→ ⌃↑ and the like for this Mac until tamale is allowed Accessibility. Allow it, and they go to {mac.name}",
                    onclick: move |_| macs.more(&allow_id, "keys-allow"),
                    "Allow ⌃ arrows…"
                }
            }
            Sending { id: mac.id.clone(), camera: true, chosen: mac.camera, takes: seen.takes.0, wants: seen.wants.0, sends: seen.sends.0 }
            Sending { id: mac.id.clone(), camera: false, chosen: mac.mic, takes: seen.takes.1, wants: seen.wants.1, sends: seen.sends.1 }
            // Both are menus the system draws, over the picture: the page can't draw there.
            select {
                class: "mac-pick",
                id: "mac-quality",
                title: "How sharp its picture is",
                "aria-label": "Quality",
                onchange: move |ev| macs.set_quality(&ev.value()),
                for (name, label, _) in QUALITIES {
                    option { key: "{name}", value: "{name}", selected: name == quality, "{label}" }
                }
            }
            select {
                class: "mac-pick more",
                id: "mac-more",
                title: "Which of its displays, which shortcuts go there, another screen of it, disconnect, forget",
                "aria-label": "More",
                onchange: move |ev| macs.more(&more_id, &ev.value()),
                option { value: "", hidden: true, selected: true, "More" }
                optgroup { label: "Which of its displays",
                    for (name, label, _) in DISPLAYS {
                        option {
                            key: "{name}",
                            value: "display-{name}",
                            if name == display { "✓ {label}" } else { "{label}" }
                        }
                    }
                }
                optgroup { label: "Shortcuts of the system's that go there",
                    for (name, label, _) in SHORTCUTS {
                        option {
                            key: "{name}",
                            value: "keys-{name}",
                            if name == shortcuts { "✓ {label}" } else { "{label}" }
                        }
                    }
                    if unheard {
                        option { value: "keys-allow", "Allow tamale Accessibility, which that takes…" }
                    }
                }
                optgroup { label: "{mac.name}",
                    if another {
                        option { value: "screen-add", "Another screen of this Mac" }
                    }
                    if live && seen.asks {
                        option { value: "reset", "Reset its screens…" }
                        option { value: "log", "Its log…" }
                    }
                    option { value: "disconnect", "Disconnect" }
                    option { value: "forget", if mac.screen == 0 { "Forget…" } else { "Remove this screen…" } }
                }
            }
        }
        if let Some(trouble) = seen.trouble.clone().filter(|_| live) {
            div { class: "mac-trouble", id: "mac-trouble", role: "status",
                span { "{trouble}" }
                button {
                    r#type: "button",
                    class: "btn sm",
                    onclick: move |_| macs.more(&trouble_id, "reset"),
                    "Reset its screens…"
                }
            }
        }
        div { class: "mac-stage",
            div {
                class: "mac-screen open",
                id: "mac-open",
                "data-mac": if live { "{mac.id}" },
                if !live {
                    p { "{says}" }
                    match &seen.phase {
                        Phase::Ended { key: true, .. } => rsx! {
                            button { r#type: "button", class: "btn sm", onclick: move |_| macs.ask_key(&key_id), "Enter its access key…" }
                        },
                        Phase::Ended { .. } | Phase::Off => rsx! {
                            button { r#type: "button", class: "btn sm", onclick: move |_| macs.again(&again_id), "Connect" }
                        },
                        _ => rsx! {},
                    }
                }
            }
        }
    }
}

/// What the button for one of a Mac's screens says when it's pointed at.
fn screen_hint(screen: &Saved, phase: &Phase) -> String {
    let number = screen.screen + 1;
    let what = match screen.screen {
        0 => "Its desktop".to_string(),
        _ => format!("Its screen {number}"),
    };
    let (_, says) = standing(phase);
    match (phase, says.is_empty()) {
        (Phase::Live, _) | (_, true) => format!("{what}  ⌃⌥{number}"),
        _ => format!("{what}  ⌃⌥{number}\n{says}"),
    }
}

/// Whether this Mac's camera, or its microphone, goes to the one that's opened up.
#[component]
fn Sending(
    id: String,
    camera: bool,
    chosen: Sends,
    takes: bool,
    wants: bool,
    sends: bool,
) -> Element {
    let macs = use_context::<Macs>();
    let (what, name) = if camera {
        ("Camera", "camera")
    } else {
        ("Microphone", "mic")
    };
    let lower = what.to_lowercase();
    let title = if !takes {
        format!("That Mac has no RemoteMac {what} installed for this Mac's to be")
    } else if sends {
        format!("This Mac's {lower} is going there now")
    } else {
        match (chosen, wants) {
            (Sends::Auto, true) => format!("An app there is using its {lower}"),
            (Sends::Auto, false) => {
                format!("Auto sends this Mac's {lower} while an app there is using it")
            }
            // Asked for and not going: it's starting, or macOS hasn't allowed it.
            (Sends::On, _) => format!(
                "This Mac's {lower} isn't going there yet. If it stays so, see that tamale is allowed it in System Settings, Privacy & Security"
            ),
            (Sends::Off, true) => {
                format!("An app there is using its {lower}, and this Mac's isn't going there")
            }
            (Sends::Off, false) => format!("This Mac's {lower} doesn't go there"),
        }
    };
    rsx! {
        div { class: if sends { "mac-send sending" } else { "mac-send" }, id: "mac-send-{name}", title: "{title}",
            span { class: "mac-send-what",
                {icon(if camera { I::Film } else { I::Mic })}
                span { "{what}" }
            }
            div { class: "mac-seg", role: "group", "aria-label": "{what}",
                for option in Sends::ALL {
                    button {
                        key: "{option:?}",
                        r#type: "button",
                        class: if option == chosen { "on" },
                        "aria-pressed": if option == chosen { "true" } else { "false" },
                        disabled: !takes,
                        onclick: {
                            let id = id.clone();
                            move |_| macs.send(&id, camera, option)
                        },
                        "{option.label()}"
                    }
                }
            }
        }
    }
}

/// This Mac as one that others show: whether it's shared, its access key, and what the
/// system has to allow and have installed for it.
#[component]
fn ShareThis() -> Element {
    let mut macs = use_context::<Macs>();
    let share = macs.share.read().clone();
    let state = match (&share.problem, share.port, &share.viewer) {
        // The key that works is that program's, so this one's isn't shown beside it.
        _ if share.taken.is_some() => {
            "Another app is sharing this Mac already (RemoteMac, if that's open), and \
             it's the one your other Macs reach: they need its access key, not this app's. To \
             share from here instead, quit that app and turn this on again."
                .into()
        }
        (Some(problem), _, _) => format!("It couldn't be shared: {problem}"),
        (None, Some(_), Some(viewer)) => format!("{viewer} is looking at it."),
        (None, Some(port), None) => format!(
            "Others find it as “{}”, or at this Mac's address (port {port}).",
            share.name
        ),
        (None, None, _) if share.on => "Starting…".into(),
        _ => "Other Macs can see and control this one, with its access key.".into(),
    };
    let key = share.key.clone();
    rsx! {
        section { class: "mac-share", id: "mac-share", "aria-label": "Share this Mac",
            div { class: "mac-share-head",
                h2 { "Share this Mac" }
                button {
                    r#type: "button",
                    class: if share.on { "mac-switch on" } else { "mac-switch" },
                    id: "mac-share-switch",
                    role: "switch",
                    "aria-checked": if share.on { "true" } else { "false" },
                    onclick: move |_| macs.set_sharing(!share.on, true),
                    if share.on { "On" } else { "Off" }
                }
            }
            p { class: if share.problem.is_some() || share.taken.is_some() { "mac-share-state problem" } else { "mac-share-state" }, id: "mac-share-state", "{state}" }
            if share.on {
                div { class: "mac-share-rows",
                    if share.taken.is_none() {
                        div { class: "mac-row",
                            span { class: "mac-row-what", "Access key" }
                            code { id: "mac-share-key", "{share.key}" }
                            button {
                                r#type: "button",
                                class: "btn sm",
                                id: "mac-share-copy",
                                onclick: move |_| {
                                    let key = key.clone();
                                    macs.run(async move {
                                        host::copy_text(&key).await;
                                    });
                                },
                                {icon(I::Copy)}
                                span { "Copy" }
                            }
                            button { r#type: "button", class: "btn sm", id: "mac-share-new-key", onclick: move |_| macs.asking.set(Some(Ask::NewKey)), "New key…" }
                            if share.viewer.is_some() {
                                button {
                                    r#type: "button",
                                    class: "btn sm danger",
                                    id: "mac-share-disconnect",
                                    onclick: move |_| {
                                        macs.sharing(|sharing| sharing.host.disconnect_client());
                                    },
                                    "Disconnect"
                                }
                            }
                        }
                    }
                    Allowed {
                        what: "Screen Recording",
                        why: "to show the screen",
                        allowed: share.screen,
                        // macOS answers this one as it was when the app was opened.
                        still: share.asked_screen.then_some("If it's on in System Settings already, quit tamale and open it again: macOS only tells an app so when it starts."),
                        onallow: move |_| macs.ask_allow(true),
                    }
                    Allowed {
                        what: "Accessibility",
                        why: "to be typed and clicked on",
                        allowed: share.control,
                        still: share.asked_control.then_some("If its switch is on in System Settings already, it may be an older copy of tamale's: remove tamale from that list (−), add it again, and turn it on."),
                        onallow: move |_| macs.ask_allow(false),
                    }
                    Installed {
                        what: "Microphone",
                        why: "a viewer's microphone, as one of this Mac's",
                        without: "This build of the app doesn't have the driver to install.",
                        piece: share.mic.clone(),
                        oninstall: move |_| macs.install_mic(),
                    }
                    Installed {
                        what: "Camera",
                        why: "a viewer's camera, as one of this Mac's",
                        without: "It takes an app signed by a developer team to install one.",
                        piece: share.camera.clone(),
                        oninstall: move |_| macs.install_camera(),
                    }
                    // Installed, it still takes this app being allowed the camera to hand
                    // a viewer's picture to it.
                    if share.camera.there && share.camera_access != Some(true) {
                        Allowed {
                            what: "Camera access",
                            why: "to hand a viewer's picture to that camera",
                            allowed: false,
                            still: (share.camera_access == Some(false)).then_some("It was refused before: turn tamale on under Camera in System Settings."),
                            onallow: move |_| macs.ask_camera(),
                        }
                    }
                    label { class: "mac-row check",
                        input {
                            r#type: "checkbox",
                            id: "mac-share-mute",
                            checked: share.mute,
                            onchange: move |ev| macs.set_mute(ev.checked()),
                        }
                        span { "Quiet this Mac's speakers while someone's looking: they hear it instead" }
                    }
                }
            }
        }
    }
}

/// Something the system has to allow this app, and the way to ask.
///
/// `still` is what to say of one that was asked for from here and still isn't allowed:
/// what the switch in System Settings may be up to.
#[component]
fn Allowed(
    what: &'static str,
    why: &'static str,
    allowed: bool,
    #[props(default)] still: Option<&'static str>,
    onallow: EventHandler<()>,
) -> Element {
    rsx! {
        div { class: "mac-row", "data-what": "{what}",
            span { class: "mac-row-what", "{what}" }
            span { class: "mac-row-why",
                "{why}"
                if let Some(still) = still.filter(|_| !allowed) {
                    span { class: "mac-row-note", " · {still}" }
                }
            }
            if allowed {
                span { class: "mac-row-ok", {icon(I::Check)} "Allowed" }
            } else {
                button { r#type: "button", class: "btn sm", onclick: move |_| onallow.call(()), "Allow…" }
            }
        }
    }
}

/// A piece of the system to have installed, and the way to install it.
#[component]
fn Installed(
    what: &'static str,
    why: &'static str,
    without: &'static str,
    piece: Piece,
    oninstall: EventHandler<()>,
) -> Element {
    rsx! {
        div { class: "mac-row", "data-what": "{what}",
            span { class: "mac-row-what", "{what}" }
            span { class: "mac-row-why",
                "{why}"
                if let Some(note) = &piece.note {
                    span { class: "mac-row-note", " · {note}" }
                } else if !piece.there && !piece.bundled {
                    span { class: "mac-row-note", " · {without}" }
                }
            }
            if piece.there {
                span { class: "mac-row-ok", {icon(I::Check)} "Installed" }
            } else if piece.bundled {
                button {
                    r#type: "button",
                    class: "btn sm",
                    disabled: piece.busy,
                    onclick: move |_| oninstall.call(()),
                    if piece.busy { "Installing…" } else { "Install…" }
                }
            }
        }
    }
}

/// What's asked over the window: a Mac to save, a key, whether to forget one, this Mac's
/// own sharing. Wherever it was asked from: the Macs' own bar, or a machine's card.
#[component]
pub fn Asked() -> Element {
    let mut macs = use_context::<Macs>();
    let asking = macs.asking.read().clone();
    let Some(asking) = asking else {
        return rsx! {};
    };
    if asking == Ask::Share {
        return rsx! {
            div {
                class: "pickmask",
                id: "mac-asking",
                onmousedown: move |_| macs.dismiss(),
                div { class: "pickbox endbox mac-ask mac-share-box", role: "dialog", "aria-modal": "true", "aria-label": "Share this Mac",
                    onmousedown: move |ev| ev.stop_propagation(),
                    ShareThis {}
                    div { class: "end-actions",
                        button { r#type: "button", class: "btn", id: "mac-share-log", onclick: move |_| macs.ask_log(""), "This Mac's log…" }
                        button { r#type: "button", class: "btn", id: "mac-ask-cancel", onclick: move |_| macs.dismiss(), "Done" }
                    }
                }
            }
        };
    }
    if let Ask::Log { id, text } = &asking {
        let whose = if id.is_empty() {
            "This Mac's log".to_string()
        } else {
            format!("The log of “{}”", macs.mac_name(id))
        };
        // The newest first: what went wrong is what it's opened for.
        let lines = text
            .as_ref()
            .map(|text| text.lines().rev().collect::<Vec<_>>().join("\n"));
        let copied = text.clone().unwrap_or_default();
        let nothing = lines.as_ref().is_none_or(|lines| lines.is_empty());
        return rsx! {
            div {
                class: "pickmask",
                id: "mac-asking",
                onmousedown: move |_| macs.dismiss(),
                div { class: "pickbox endbox mac-ask mac-log-box", role: "dialog", "aria-modal": "true", "aria-labelledby": "mac-ask-title",
                    onmousedown: move |ev| ev.stop_propagation(),
                    h2 { id: "mac-ask-title", "{whose}" }
                    p { "What it did to share its screens, newest first. Times are UTC." }
                    match lines {
                        None => rsx! { p { id: "mac-log-none", "Asking for it…" } },
                        Some(_) if nothing => rsx! { p { id: "mac-log-none", "Nothing has been written down yet." } },
                        Some(lines) => rsx! { pre { class: "mac-log", id: "mac-log", tabindex: "0", "{lines}" } },
                    }
                    div { class: "end-actions",
                        if !nothing {
                            button {
                                r#type: "button",
                                class: "btn",
                                id: "mac-log-copy",
                                onclick: move |_| {
                                    let copied = copied.clone();
                                    macs.run(async move {
                                        host::copy_text(&copied).await;
                                    });
                                },
                                "Copy"
                            }
                        }
                        button { r#type: "button", class: "btn", id: "mac-ask-cancel", onclick: move |_| macs.dismiss(), "Done" }
                    }
                }
            }
        };
    }
    let (heading, text, go, danger) = match &asking {
        Ask::Add { announced: Some((name, _)), .. } => (
            format!("Connect to “{name}”"),
            "Its access key is shown on that Mac, where its sharing is turned on.".to_string(),
            "Connect",
            false,
        ),
        // Asked from a machine's card, it's that machine's screen that's being added.
        Ask::Add { machine, .. } if !machine.is_empty() => (
            "Add this machine's screen".to_string(),
            "The Mac it runs on, by its name or address. Its access key is shown on that \
             Mac, where its sharing is turned on."
                .to_string(),
            "Connect",
            false,
        ),
        Ask::Add { .. } => (
            "Add a Mac".to_string(),
            "Its access key is shown on that Mac, where its sharing is turned on.".to_string(),
            "Connect",
            false,
        ),
        Ask::Key { id, .. } => {
            let name = macs
                .saved
                .read()
                .iter()
                .find(|mac| mac.id == *id)
                .map(|mac| mac.name.clone())
                .unwrap_or_default();
            (
                format!("The access key of “{name}”"),
                "It's shown on that Mac, where its sharing is turned on.".to_string(),
                "Connect",
                false,
            )
        }
        Ask::Forget(id) => {
            let saved = macs.saved.read();
            let mac = saved.iter().find(|mac| mac.id == *id);
            let name = mac.map(|mac| mac.name.clone()).unwrap_or_default();
            let screens = saved.iter().filter(|mac| mac.of == *id).count();
            match mac.map_or(0, |mac| mac.screen) {
                0 => (
                    format!("Forget “{name}”?"),
                    match screens {
                        0 => "It's taken off the list, and its access key out of your keychain.".to_string(),
                        1 => "It's taken off the list with the screen beside its desktop, and its access key out of your keychain.".to_string(),
                        _ => "It's taken off the list with the screens beside its desktop, and its access key out of your keychain.".to_string(),
                    },
                    "Forget",
                    true,
                ),
                _ => (
                    format!("Remove “{name}”?"),
                    if macs.can_be_asked(id) {
                        "The screen goes from its Mac too, and the windows on it move to that Mac's desktop. To keep it as it is, disconnect it instead.".to_string()
                    } else {
                        "It's taken off the list now. Its Mac isn't connected, or has an older tamale: the screen goes from it the next time you're connected and it can be asked.".to_string()
                    },
                    "Remove",
                    true,
                ),
            }
        }
        Ask::NewKey => (
            "Give this Mac a new access key?".to_string(),
            "Whoever has the one it has now can no longer connect, and anyone looking is disconnected."
                .to_string(),
            "New key",
            true,
        ),
        Ask::Reset(id) => {
            let name = macs.mac_name(id);
            (
                format!("Reset the screens of “{name}”?"),
                "Every screen tamale made on that Mac goes and is made again, for whoever is \
                 looking at it. Its apps and windows stay open, moved to its desktop."
                    .to_string(),
                "Reset",
                true,
            )
        }
        // Shown above, in a box of its own.
        Ask::Log { .. } | Ask::Share => return rsx! {},
    };
    let problem = match &asking {
        Ask::Add { problem, .. } | Ask::Key { problem, .. } => problem.clone(),
        _ => None,
    };
    let enter = move |ev: KeyboardEvent| {
        if ev.key() == Key::Enter {
            ev.prevent_default();
            macs.answer();
        }
    };
    rsx! {
        div {
            class: "pickmask",
            id: "mac-asking",
            onmousedown: move |_| macs.dismiss(),
            div { class: "pickbox endbox mac-ask", role: "dialog", "aria-modal": "true", "aria-labelledby": "mac-ask-title",
                onmousedown: move |ev| ev.stop_propagation(),
                h2 { id: "mac-ask-title", "{heading}" }
                p { "{text}" }
                if let Ask::Add { name, address, announced, .. } = &asking {
                    if announced.is_none() {
                        input {
                            class: "mac-field",
                            id: "mac-ask-address",
                            placeholder: "Its name or address: mini.local, 192.168.1.20",
                            spellcheck: "false",
                            autocomplete: "off",
                            autocapitalize: "off",
                            value: "{address}",
                            oninput: move |ev| {
                                if let Some(Ask::Add { address, problem, .. }) = macs.asking.write().as_mut() {
                                    *address = ev.value();
                                    *problem = None;
                                }
                            },
                            onkeydown: enter,
                        }
                        input {
                            class: "mac-field",
                            id: "mac-ask-name",
                            placeholder: "What to call it here (optional)",
                            spellcheck: "false",
                            autocomplete: "off",
                            value: "{name}",
                            oninput: move |ev| {
                                if let Some(Ask::Add { name, .. }) = macs.asking.write().as_mut() {
                                    *name = ev.value();
                                }
                            },
                            onkeydown: enter,
                        }
                    }
                }
                if let Ask::Add { key, .. } | Ask::Key { key, .. } = &asking {
                    input {
                        class: "mac-field key",
                        id: "mac-ask-key",
                        placeholder: "Access key: ABCDE-FGHJK-LMNPQ-RSTUV",
                        spellcheck: "false",
                        autocomplete: "off",
                        autocapitalize: "characters",
                        value: "{key}",
                        oninput: move |ev| {
                            if let Some(Ask::Add { key, problem, .. } | Ask::Key { key, problem, .. }) = macs.asking.write().as_mut() {
                                *key = ev.value();
                                *problem = None;
                            }
                        },
                        onkeydown: enter,
                    }
                }
                if let Some(problem) = problem {
                    p { class: "mac-ask-problem", id: "mac-ask-problem", "{problem}" }
                }
                div { class: "end-actions",
                    button { r#type: "button", class: "btn", id: "mac-ask-cancel", onclick: move |_| macs.dismiss(), "Cancel" }
                    button {
                        r#type: "button",
                        class: if danger { "btn end-go" } else { "btn primary" },
                        id: "mac-ask-go",
                        onclick: move |_| macs.answer(),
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

    /// A list an earlier build kept, with less in it, still reads; what it lacks is as it
    /// would be for a Mac just added.
    #[test]
    fn a_saved_mac_reads_with_or_without_what_was_added_later() {
        let kept = json!([
            { "id": "m1", "name": "Studio", "address": "studio.local" },
            { "id": "m2", "name": "Mini", "announced": ["Mini", "local."], "camera": "on", "mic": "off" },
        ]);
        let macs: Vec<Saved> = serde_json::from_value(kept).unwrap();
        assert_eq!(macs[0].camera, Sends::Auto);
        assert_eq!(macs[0].mic, Sends::Auto);
        assert_eq!(macs[0].place(), "studio.local");
        assert_eq!(macs[1].camera, Sends::On);
        assert_eq!(macs[1].mic, Sends::Off);
        assert_eq!(macs[1].place(), "on this network");
        // And goes back as it came.
        let again: Vec<Saved> =
            serde_json::from_value(serde_json::to_value(&macs).unwrap()).unwrap();
        assert_eq!(again, macs);
    }

    /// One at an address is connected to there; one found on the network is looked for by
    /// the name it announced, whatever address it was saved beside.
    #[test]
    fn a_mac_is_reached_by_its_address_or_by_the_name_it_announces() {
        let mut mac = Saved {
            id: "m1".into(),
            name: "Studio".into(),
            address: "10.0.0.7:5000".into(),
            announced: None,
            tailscale: String::new(),
            camera: Sends::Auto,
            mic: Sends::Auto,
            called: String::new(),
            machine: String::new(),
            screen: 0,
            of: String::new(),
            unwanted: Vec::new(),
        };
        assert!(
            matches!(mac.target(), Target::Address { ref host, port: 5000 } if host == "10.0.0.7")
        );
        mac.announced = Some(("Studio".into(), "local.".into()));
        assert!(
            matches!(mac.target(), Target::Found(ref found) if found.name == "Studio" && found.domain == "local.")
        );
        // On Tailscale as well, once that's known, and it's kept.
        assert_eq!(mac.elsewhere(), None);
        assert!(
            serde_json::to_value(&mac)
                .unwrap()
                .get("tailscale")
                .is_none()
        );
        mac.tailscale = "100.64.0.7".into();
        assert!(
            matches!(mac.elsewhere(), Some(Target::Address { ref host, port: 47823 }) if host == "100.64.0.7")
        );
        assert!(matches!(mac.target(), Target::Found(_)));
        let again: Saved = serde_json::from_value(serde_json::to_value(&mac).unwrap()).unwrap();
        assert_eq!(again, mac);
        // One saved by that very address has nowhere else to be.
        mac.address = "100.64.0.7".into();
        mac.announced = None;
        assert_eq!(mac.elsewhere(), None);
    }

    #[test]
    fn a_new_id_is_none_of_those_taken() {
        let mut taken: Vec<Saved> = Vec::new();
        for _ in 0..50 {
            let id = fresh_id(&taken);
            assert!(taken.iter().all(|mac| mac.id != id));
            taken.push(Saved {
                id,
                name: String::new(),
                address: String::new(),
                announced: None,
                tailscale: String::new(),
                camera: Sends::Auto,
                mic: Sends::Auto,
                called: String::new(),
                machine: String::new(),
                screen: 0,
                of: String::new(),
                unwanted: Vec::new(),
            });
        }
    }

    /// A Mac's screens beside its desktop are kept as it is, each under an id of its own and
    /// with its Mac's key; the next to add is the lowest number that Mac shows and isn't
    /// kept, and one from before there were any is a desktop.
    #[test]
    fn a_screen_beside_a_desktop_is_kept_with_its_macs_key_and_the_lowest_free_number() {
        let old: Vec<Saved> = serde_json::from_value(json!([
            {"id": "m1", "name": "mini", "address": "mini.local"},
        ]))
        .unwrap();
        assert_eq!(
            (old[0].screen, old[0].of.as_str(), old[0].key_id()),
            (0, "", "m1")
        );

        let screen = |id: &str, of: &str, number: u8| Saved {
            id: id.into(),
            screen: number,
            of: of.into(),
            unwanted: Vec::new(),
            ..old[0].clone()
        };
        assert_eq!(screen("m2", "m1", 1).key_id(), "m1");
        // It shows none (or hasn't said): there's none to add.
        assert_eq!(next_screen(&old, "m1", 0), None);
        assert_eq!(next_screen(&old, "m1", 3), Some(1));
        let mut saved = old.clone();
        saved.push(screen("m2", "m1", 1));
        saved.push(screen("m3", "m1", 3));
        // Another Mac's screens are its own.
        saved.push(screen("m9", "m8", 2));
        assert_eq!(next_screen(&saved, "m1", 3), Some(2));
        saved.push(screen("m4", "m1", 2));
        assert_eq!(next_screen(&saved, "m1", 3), None);
        assert_eq!(next_screen(&saved, "m8", 3), Some(1));
        // To go from one to another they're by number, whichever of them is asked about.
        for id in ["m1", "m3"] {
            let numbers: Vec<u8> = screens_of(&saved, id).iter().map(|m| m.screen).collect();
            assert_eq!(numbers, [0, 1, 2, 3], "{id}");
        }
        assert_eq!(screens_of(&saved, "m7"), []);
        // And they go back as they came.
        let again: Vec<Saved> =
            serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        assert_eq!(again, saved);
    }

    /// A screen removed while its Mac wasn't connected is kept with the Mac's desktop until
    /// it's been told, and a list with nothing to tell is written as it always was.
    #[test]
    fn a_removed_screen_is_remembered_until_its_mac_is_told() {
        let mut mac: Saved = serde_json::from_value(json!({"id": "m1", "name": "mini"})).unwrap();
        assert!(mac.unwanted.is_empty());
        assert!(
            serde_json::to_value(&mac)
                .unwrap()
                .get("unwanted")
                .is_none()
        );
        mac.unwanted = vec![1, 3];
        let kept = serde_json::to_value(&mac).unwrap();
        assert_eq!(serde_json::from_value::<Saved>(kept).unwrap(), mac);
    }

    /// What shares a Mac and is from before it had screens beside its desktop takes a
    /// connection to one for another viewer of the desktop, and drops the one there was.
    /// Once both have ended the desktop is connected to again; a desktop another Mac took
    /// is left to it.
    #[test]
    fn a_desktop_is_given_back_what_a_screen_of_its_own_took() {
        let saved: Vec<Saved> = serde_json::from_value(json!([
            {"id": "m1", "name": "mini", "address": "mini.local"},
            {"id": "m2", "name": "mini 2", "address": "mini.local", "screen": 1, "of": "m1"},
            {"id": "m3", "name": "studio", "address": "studio.local"},
        ]))
        .unwrap();
        let seen = |session: Option<u64>, took: bool| Seen {
            session,
            took,
            ..Seen::default()
        };
        let all = |desktop: Seen, screen: Seen| {
            HashMap::from([
                ("m1".to_string(), desktop),
                ("m2".to_string(), screen),
                ("m3".to_string(), seen(Some(9), false)),
            ])
        };
        // Both taken and both ended: the desktop's to have again.
        assert!(took_its_own(
            &saved,
            &all(seen(None, true), seen(None, true)),
            "m1"
        ));
        // The screen's connection hasn't ended yet, or the desktop's hasn't been dropped.
        assert!(!took_its_own(
            &saved,
            &all(seen(None, true), seen(Some(2), true)),
            "m1"
        ));
        assert!(!took_its_own(
            &saved,
            &all(seen(Some(1), false), seen(None, true)),
            "m1"
        ));
        // Another Mac took the desktop: no screen of its own did.
        assert!(!took_its_own(
            &saved,
            &all(seen(None, true), seen(Some(2), false)),
            "m1"
        ));
        assert!(!took_its_own(
            &saved,
            &all(seen(None, true), seen(None, false)),
            "m1"
        ));
        // And a Mac with no screens beside its desktop is never given it back.
        assert!(!took_its_own(
            &saved,
            &all(seen(None, true), seen(None, true)),
            "m3"
        ));
    }

    /// All of a page's tiles are in sight at once, as wide as that allows.
    #[test]
    fn tiles_are_laid_out_to_fit_the_room_they_have() {
        for room in [
            (1180.0, 800.0),
            (760.0, 560.0),
            (500.0, 900.0),
            (1600.0, 420.0),
        ] {
            for count in 1..=PAGE {
                let (across, wide) = fit(count, room);
                let down = count.div_ceil(across);
                let needs_width = across as f64 * wide + GAP * (across - 1) as f64;
                let needs_height = down as f64 * (wide / SHAPE + FOOT) + GAP * (down - 1) as f64;
                assert!(
                    needs_width <= room.0 + 0.5,
                    "{count} tiles in {room:?}: {across} across, {wide} wide"
                );
                assert!(
                    needs_height <= room.1 + 0.5,
                    "{count} tiles in {room:?}: {across} across, {wide} wide"
                );
                assert!(wide <= WIDEST);
                // No other number across would have had them wider.
                for other in 1..=count {
                    let rows = count.div_ceil(other);
                    let by_width = (room.0 - GAP * (other - 1) as f64) / other as f64;
                    let by_height =
                        ((room.1 - GAP * (rows - 1) as f64) / rows as f64 - FOOT) * SHAPE;
                    assert!(by_width.min(by_height).min(WIDEST).floor() <= wide);
                }
            }
        }
        // A wide room has them side by side, a tall one above each other.
        assert_eq!(fit(2, (1180.0, 500.0)).0, 2);
        assert_eq!(fit(2, (420.0, 900.0)).0, 1);
        assert_eq!(fit(9, (1180.0, 800.0)).0, 3);
    }

    /// A picture's box has the picture's shape, and stays inside the box laid out for it.
    #[test]
    fn a_pictures_box_keeps_its_shape_within_the_tile() {
        assert_eq!(boxed(320.0, None), (320.0, 200.0));
        assert_eq!(boxed(320.0, Some((1280, 800))), (320.0, 200.0));
        // Wider than the tile's shape: as wide, less high. Taller: as high, less wide.
        assert_eq!(boxed(320.0, Some((1920, 1080))), (320.0, 180.0));
        assert_eq!(boxed(320.0, Some((1024, 1024))), (200.0, 200.0));
    }

    #[test]
    fn a_tile_says_whether_the_camera_goes_there_or_is_only_wanted() {
        assert_eq!(indicated(false, false), "off");
        assert_eq!(indicated(true, false), "wanted");
        assert_eq!(indicated(true, true), "on");
        assert_eq!(indicated(false, true), "on");
        // A click on a tile's icon goes round all three and comes back.
        let mut mode = Sends::Auto;
        let mut round = Vec::new();
        for _ in 0..3 {
            mode = mode.next();
            round.push(mode);
        }
        assert_eq!(round, [Sends::On, Sends::Off, Sends::Auto]);
    }

    #[test]
    fn the_viewer_is_set_by_what_the_store_calls_each_choice() {
        let set = settings("balanced", "own", "always");
        assert_eq!(set.max_long_edge, 2560);
        assert_eq!(set.display, RemoteDisplayChoice::HostsOwn);
        assert_eq!(set.system_keys, SystemKeyMode::Always);
        assert_eq!(
            settings("sharp", "automatic", "never").system_keys,
            SystemKeyMode::Never
        );
        // What it doesn't know is as if nothing had been chosen.
        let set = settings("?", "?", "?");
        assert_eq!(set.max_long_edge, 0);
        assert_eq!(set.display, RemoteDisplayChoice::Automatic);
        // Then only ⌃ with an arrow goes there, which the viewer has no part in.
        assert_eq!(SHORTCUTS[0].0, "arrows");
        assert_eq!(set.system_keys, SystemKeyMode::Never);
        assert_eq!(
            settings("sharp", "automatic", "fullscreen").system_keys,
            SystemKeyMode::FullScreenOnly
        );
    }

    #[test]
    fn a_box_with_no_picture_says_why() {
        assert_eq!(standing(&Phase::Live), ("live", String::new()));
        assert_eq!(
            standing(&Phase::Trying("It went quiet.".into())).1,
            "It went quiet. Trying again…"
        );
        let ended = Phase::Ended {
            why: "That isn't its access key.".into(),
            key: true,
        };
        assert_eq!(
            standing(&ended),
            ("off", "That isn't its access key.".into())
        );
    }
}
