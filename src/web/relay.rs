//! `/remote`: makes this session reachable through a tamale-hub.
//!
//! tamale connects out to `wss://<hub>/agent` with a key's auth value and says `hello` with
//! this process's session id (sid). The hub serves the session at
//! `https://<sid>.<hub>/`, and relays to it: page GETs (answered by [`super::asset`]) and
//! each browser tab's socket as a channel `c`, whose messages go to the same
//! [`super::handle`] a local tab's do. A relayed tab is a [`super::Client`] like any
//! other, so it gets the same `welcome` and updates. The frames are in
//! `tamale-hub-protocol`.
//!
//! With the key's handshake secret ([`e2e::Keys`]), a channel carries nothing but a Noise handshake and
//! then sealed messages, so the hub only moves opaque bytes: a tab exists only once its
//! handshake succeeds, and anything unsealed closes the channel. See `e2e.md`.
//!
//! The connection is retried with backoff until it's turned off, except when the hub
//! rejects it for good (a bad token, say). Once it's been up, a dropped connection is
//! retried quietly, for as long as it takes: the terminal's footer says so, and nothing
//! else does.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use tamale_hub_protocol::{self as protocol, ToAgent, ToHub};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};

use super::{Out, Shared, WebEvent, e2e};

pub use protocol::Label;

/// What the hub's session list shows of this session.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct HubStatus {
    pub busy: bool,
    pub approval: bool,
    pub title: String,
    pub model: String,
    /// Where it stands beyond busy or idle, in a few words, and whether that's waiting for
    /// the user. They go sealed with the title, or not at all.
    pub note: String,
    pub needs: bool,
}

/// This process's session id: random, and the same for every connection it makes, so
/// the session's URL survives reconnects (and `/clear`, `/resume`).
pub fn sid() -> &'static str {
    static SID: OnceLock<String> = OnceLock::new();
    SID.get_or_init(|| {
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            bytes = (nanos ^ u128::from(std::process::id())).to_le_bytes();
        }
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    })
}

/// The link that opens session `sid` through the hub whose agent socket is at `hub`.
pub fn open_url(hub: &str, sid: &str) -> String {
    format!("{}/open/{sid}", tamale_core::hub::site(hub))
}

/// This machine's name, for the session list: `TAMALE_HOST_NAME` if that's set, on a Mac
/// the name it has on its network (`tonys-mac-mini.local`), else the system's host name.
/// Looked up once (see `tamale_core::machine`, which the desktop app asks too).
pub fn hostname() -> String {
    tamale_core::machine::name()
}

/// Whether `host` is this machine: by its name, or by the one it went by before a Mac was
/// called by its name on the network (its system's host name). What was kept under the old
/// name, a board's devs say, and what still runs under it, is this machine's all the same.
pub fn this_machine(host: &str) -> bool {
    tamale_core::machine::is_this(host)
}

/// How the word that a hub turned this session away for good starts.
pub const REFUSED: &str = "The hub refused this session";

/// Why tamale closed a channel, which the page acts on (see `web/src/conn.rs`).
const WRONG_KEY: &str = "e2e: wrong key";
const BROKEN: &str = "e2e: the encrypted connection broke; reload to reconnect";
const THROTTLED: &str = "e2e: too many failed handshakes; try again later";

/// Failed handshakes in a row before tamale starts turning new ones away.
const FREE_FAILURES: u32 = 5;

/// Backs off from a run of failed handshakes. 256-bit keys make guessing hopeless anyway,
/// but this stops the work and makes the abuse visible.
#[derive(Default)]
struct Throttle {
    failures: u32,
    until: Option<tokio::time::Instant>,
}

impl Throttle {
    fn blocked(&self) -> bool {
        self.until
            .is_some_and(|until| tokio::time::Instant::now() < until)
    }

    /// Counts a failure; true the first time it starts backing off.
    fn failed(&mut self) -> bool {
        self.failures += 1;
        if self.failures < FREE_FAILURES {
            return false;
        }
        let secs = 1u64 << (self.failures - FREE_FAILURES).min(8);
        self.until = Some(tokio::time::Instant::now() + Duration::from_secs(secs));
        self.failures == FREE_FAILURES
    }

    fn succeeded(&mut self) {
        *self = Self::default();
    }
}

/// A browser's channel.
enum Channel {
    /// In plaintext (`[hub] e2e = false`): a tab from the start.
    Plain(u64),
    /// Encrypted, and waiting for a handshake that answers this nonce.
    Waiting([u8; 16]),
    /// Encrypted, and a tab.
    Sealed(u64, Arc<Mutex<e2e::Channel>>),
}

impl Channel {
    fn client(&self) -> Option<u64> {
        match self {
            Self::Plain(id) | Self::Sealed(id, _) => Some(*id),
            Self::Waiting(_) => None,
        }
    }
}

pub struct Relay {
    /// The link that opens this session, for a browser that holds the key. Nothing secret.
    pub open_url: String,
    shared: Arc<Shared>,
    status: watch::Sender<HubStatus>,
    live: Arc<AtomicBool>,
    /// What's wrong with the connection right now, for the terminal's screen.
    problem: Arc<Mutex<Option<String>>>,
    /// Set when the session is over, to tell the hub so (see [`Relay::end`]).
    end: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Relay {
    pub fn start(
        shared: Arc<Shared>,
        url: &str,
        token: &str,
        label: Label,
        keys: Option<e2e::Keys>,
    ) -> Self {
        let (status, status_rx) = watch::channel(HubStatus::default());
        let live = Arc::new(AtomicBool::new(false));
        let problem = Arc::new(Mutex::new(None));
        let open_url = open_url(url, sid());
        let (end, end_rx) = watch::channel(false);
        let task = tokio::spawn(run(
            shared.clone(),
            Target {
                url: format!("{}/agent", url.trim_end_matches('/')),
                token: token.to_string(),
                label,
                open_url: open_url.clone(),
                site: tamale_core::hub::site(url),
                keys,
                end: end_rx,
            },
            status_rx,
            live.clone(),
            problem.clone(),
        ));
        Self {
            open_url,
            shared,
            status,
            live,
            problem,
            end,
            task,
        }
    }

    /// Tells the hub the session is over, so it drops it from the list and its pages stop
    /// waiting for it, rather than showing it offline for a while. Waits a moment for that to
    /// go out; a hub that's out of reach just has it go offline.
    pub async fn end(mut self) {
        let _ = self.end.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut self.task).await;
    }

    /// Sends the hub `status` if it changed.
    pub fn status(&self, status: &HubStatus) {
        self.status.send_if_modified(|current| {
            let changed = current != status;
            if changed {
                *current = status.clone();
            }
            changed
        });
    }

    pub fn live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
    }

    pub fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
        drop_remote_clients(&self.shared);
    }
}

fn drop_remote_clients(shared: &Shared) {
    let ids: Vec<u64> = shared
        .clients
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, c)| c.remote)
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        shared.remove_client(id);
    }
}

struct Target {
    url: String,
    token: String,
    label: Label,
    open_url: String,
    /// The hub's site, for when a key needs replacing.
    site: String,
    keys: Option<e2e::Keys>,
    /// Becomes true when the session is over.
    end: watch::Receiver<bool>,
}

/// How a connection ended.
enum Ended {
    /// Worth retrying; the message says what happened.
    Retry(String),
    /// The hub refused this session; retrying wouldn't help.
    Rejected(String),
    /// The hub refused this chef: the key has another one online.
    ChefTaken(String),
    /// The session is over, and the hub has been told.
    Finished,
}

async fn run(
    shared: Arc<Shared>,
    target: Target,
    mut status: watch::Receiver<HubStatus>,
    live: Arc<AtomicBool>,
    problem: Arc<Mutex<Option<String>>>,
) {
    let mut end = target.end.clone();
    let report = |result: Result<String, String>| {
        *problem.lock().unwrap() = result.as_ref().err().cloned();
        let _ = shared.events.send(WebEvent::Hub(result));
    };
    let mut delay = Duration::from_secs(1);
    // Whether a problem reaching the hub has been reported, so it's reported once.
    let mut reported = false;
    // Whether "reachable" has been said. From then on, the hub going out of reach shows
    // only in the terminal's footer: a session left running for days sees it many times
    // (whenever the laptop sleeps), and a note in the conversation each time would clutter
    // every page showing it.
    let mut announced = false;
    let mut throttle = Throttle::default();
    loop {
        if *end.borrow() {
            return;
        }
        let started = tokio::time::Instant::now();
        let ended = connection(
            &shared,
            &target,
            &mut status,
            &live,
            &mut throttle,
            &problem,
            || {
                if !announced {
                    let message = format!("Reachable through the hub at {}", target.open_url);
                    let _ = shared.events.send(WebEvent::Hub(Ok(message)));
                }
                announced = true;
            },
        )
        .await;
        let was_live = live.swap(false, Ordering::Relaxed);
        drop_remote_clients(&shared);
        match ended {
            Ended::Finished => return,
            Ended::Rejected(why) => {
                report(Err(format!("{REFUSED}: {why}")));
                return;
            }
            Ended::ChefTaken(why) => {
                *problem.lock().unwrap() = Some(why.clone());
                let _ = shared.events.send(WebEvent::ChefTaken(why));
                return;
            }
            Ended::Retry(why) => {
                // The footer says it's reconnecting, and why, either way.
                *problem.lock().unwrap() = Some(why.clone());
                if !announced && !reported {
                    report(Err(format!("Hub connection: {why}; retrying.")));
                    reported = true;
                }
            }
        }
        if was_live || started.elapsed() > Duration::from_secs(60) {
            delay = Duration::from_secs(1);
        }
        tokio::select! {
            _ = tokio::time::sleep(jitter(delay)) => {}
            () = session_over(&mut end) => return,
        }
        delay = (delay * 2).min(Duration::from_secs(30));
    }
}

/// Once the session is over (see [`Relay::end`]).
async fn session_over(end: &mut watch::Receiver<bool>) {
    let over = end.wait_for(|end| *end).await.is_ok();
    if !over {
        // The relay's gone, and this task with it.
        std::future::pending::<()>().await;
    }
}

/// `delay`, give or take a quarter, so many tamales don't reconnect in step.
fn jitter(delay: Duration) -> Duration {
    let mut byte = [0u8; 1];
    let _ = getrandom::fill(&mut byte);
    let spread = delay.as_millis() as u64 / 2;
    let offset = spread * u64::from(byte[0]) / 255;
    delay - Duration::from_millis(spread / 2) + Duration::from_millis(offset)
}

async fn connection(
    shared: &Arc<Shared>,
    target: &Target,
    status: &mut watch::Receiver<HubStatus>,
    live: &AtomicBool,
    throttle: &mut Throttle,
    problem: &Mutex<Option<String>>,
    on_welcome: impl FnOnce(),
) -> Ended {
    let mut end = target.end.clone();
    let mut request = match target.url.as_str().into_client_request() {
        Ok(request) => request,
        Err(e) => return Ended::Rejected(format!("bad hub URL {}: {e}", target.url)),
    };
    let Ok(auth) = format!("Bearer {}", target.token).parse() else {
        return Ended::Rejected("the token has characters a header can't carry".into());
    };
    request.headers_mut().insert("authorization", auth);
    let config = WebSocketConfig::default()
        .max_message_size(Some(protocol::MAX_AGENT_FRAME))
        .max_frame_size(Some(protocol::MAX_AGENT_FRAME));
    let connect = tokio_tungstenite::connect_async_with_config(request, Some(config), false);
    let mut ws = match tokio::time::timeout(Duration::from_secs(20), connect).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(tungstenite::Error::Http(response))) => {
            let code = response.status();
            return if code == 401 || code == 403 {
                Ended::Rejected(format!(
                    "it doesn't know this key: it may have been replaced or deleted. Check \
TAMALE_HUB_KEY, or make a new key at {}",
                    target.site
                ))
            } else {
                Ended::Retry(format!("the hub answered {code}"))
            };
        }
        Ok(Err(e)) => return Ended::Retry(format!("couldn't connect to {}: {e}", target.url)),
        Err(_) => return Ended::Retry(format!("timed out connecting to {}", target.url)),
    };

    let hello = match hello(target) {
        Ok(hello) => hello,
        Err(e) => return Ended::Rejected(format!("couldn't seal the session's label: {e:#}")),
    };
    if !put(&mut ws, text(&hello)).await {
        return Ended::Retry("the hub closed the connection".into());
    }
    match tokio::time::timeout(Duration::from_secs(20), ws.next()).await {
        Ok(Some(Ok(Message::Text(t))))
            if matches!(serde_json::from_str(&t), Ok(ToAgent::Welcome { .. })) => {}
        Ok(Some(Ok(Message::Close(Some(frame))))) => {
            return closed(frame.code.into(), &frame.reason);
        }
        _ => return Ended::Retry("the hub didn't welcome this session".into()),
    }
    live.store(true, Ordering::Relaxed);
    *problem.lock().unwrap() = None;
    on_welcome();
    status.mark_changed();

    // Frames from relayed tabs' channels, to send to the hub.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<ToHub>();
    // The hub's channel ids and this server's client ids.
    let mut channels: HashMap<u64, Channel> = HashMap::new();
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut heard = tokio::time::Instant::now();
    // The wall clock at the last ping. On macOS the monotonic clock stops while the machine
    // sleeps, so a long gap here is how a wake shows: the hub gave up on this connection
    // long ago, and waiting to hear it's gone would only keep the session away for longer.
    let mut last_tick = std::time::SystemTime::now();
    let ended = loop {
        tokio::select! {
            message = ws.next() => {
                heard = tokio::time::Instant::now();
                let message = match message {
                    Some(Ok(message)) => message,
                    Some(Err(e)) => break Ended::Retry(format!("connection lost: {e}")),
                    None => break Ended::Retry("connection lost".into()),
                };
                let frame = match message {
                    Message::Text(t) => t,
                    Message::Close(Some(frame)) => break closed(frame.code.into(), &frame.reason),
                    Message::Close(None) => break Ended::Retry("the hub closed the connection".into()),
                    _ => continue,
                };
                let Ok(frame) = serde_json::from_str::<ToAgent>(&frame) else { continue };
                if let Some(reply) = on_frame(shared, target.keys.as_ref(), throttle, frame, &mut channels, &out_tx)
                    && !put(&mut ws, text(&reply)).await {
                        break Ended::Retry("connection lost".into());
                    }
            }
            Some(frame) = out_rx.recv() => {
                if !put(&mut ws, text(&frame)).await {
                    break Ended::Retry("connection lost".into());
                }
            }
            Ok(()) = status.changed() => {
                let s = status.borrow_and_update().clone();
                let Some(frame) = status_frame(target.keys.as_ref(), s) else { continue };
                if !put(&mut ws, text(&frame)).await {
                    break Ended::Retry("connection lost".into());
                }
            }
            () = session_over(&mut end) => {
                let _ = ws.send(text(&ToHub::End)).await;
                let _ = ws.close(None).await;
                break Ended::Finished;
            }
            _ = ping.tick() => {
                let now = std::time::SystemTime::now();
                let slept = now.duration_since(last_tick).is_ok_and(|gap| gap > PING_EVERY + SILENT_FOR);
                last_tick = now;
                if slept {
                    break Ended::Retry("this machine was asleep".into());
                }
                if heard.elapsed() > SILENT_FOR {
                    break Ended::Retry("the hub stopped answering".into());
                }
                if !put(&mut ws, Message::Ping(Vec::new().into())).await {
                    break Ended::Retry("connection lost".into());
                }
            }
        }
    };
    for id in channels.values().filter_map(Channel::client) {
        shared.remove_client(id);
    }
    ended
}

/// How often the hub is pinged, and how long it may stay silent before the connection
/// counts as gone (the hub pings too, so a live one is never quiet for long).
const PING_EVERY: Duration = Duration::from_secs(30);
const SILENT_FOR: Duration = Duration::from_secs(75);
/// How long one frame may take to go out. A connection that's died without saying so (a
/// network that changed, a NAT that forgot it) can otherwise hold a send for many minutes.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// Sends `message`; false if it failed or took too long.
async fn put<S>(ws: &mut S, message: Message) -> bool
where
    S: futures::Sink<Message> + Unpin,
{
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, ws.send(message)).await,
        Ok(Ok(()))
    )
}

fn closed(code: u16, reason: &str) -> Ended {
    let why = if reason.is_empty() {
        format!("closed with code {code}")
    } else {
        reason.to_string()
    };
    if code == protocol::close::CHEF_TAKEN {
        Ended::ChefTaken(why)
    } else if protocol::is_permanent(code) {
        Ended::Rejected(why)
    } else {
        Ended::Retry(why)
    }
}

fn text(frame: &impl serde::Serialize) -> Message {
    Message::Text(serde_json::to_string(frame).unwrap_or_default().into())
}

/// The first frame: with a handshake secret, the label goes sealed.
fn hello(target: &Target) -> anyhow::Result<ToHub> {
    let (label, mid, sealed) = match &target.keys {
        None => (target.label.clone(), None, None),
        Some(keys) => {
            let sealed = keys.seal(sid(), "label", &serde_json::to_string(&target.label)?)?;
            (Label::default(), Some(keys.mid.clone()), Some(sealed))
        }
    };
    Ok(ToHub::Hello {
        proto: protocol::PROTO,
        sid: sid().to_string(),
        label,
        e2e: mid.is_some(),
        mid,
        sealed,
        chef: target.label.chef,
        standby: target.label.standby,
    })
}

/// A status frame, with the title and model sealed if there's a handshake secret. `None` if
/// they can't be, rather than send them in the clear.
fn status_frame(keys: Option<&e2e::Keys>, s: HubStatus) -> Option<ToHub> {
    let Some(keys) = keys else {
        return Some(ToHub::Status {
            busy: s.busy,
            approval: s.approval,
            title: s.title,
            model: s.model,
            sealed: None,
        });
    };
    let mut plain = serde_json::json!({ "title": s.title, "model": s.model });
    if !s.note.is_empty() {
        plain["note"] = s.note.into();
        plain["needs"] = s.needs.into();
    }
    let plain = plain.to_string();
    Some(ToHub::Status {
        busy: s.busy,
        approval: s.approval,
        title: String::new(),
        model: String::new(),
        sealed: Some(keys.seal(sid(), "status", &plain).ok()?),
    })
}

/// Makes channel `c` a tab: what the app sends it goes to the hub, sealed if `cipher`.
fn open_tab(
    shared: &Arc<Shared>,
    c: u64,
    cipher: Option<Arc<Mutex<e2e::Channel>>>,
    out: &mpsc::UnboundedSender<ToHub>,
) -> u64 {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let tail = cipher
        .as_ref()
        .and_then(|cipher| cipher.lock().unwrap().tail);
    let id = shared.add_client(tx, true, tail);
    let out = out.clone();
    tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            let frames = match (message, &cipher) {
                (Out::Text(data), None) => vec![ToHub::Msg { c, data }],
                (Out::Text(data), Some(cipher)) => {
                    let sealed = cipher.lock().unwrap().seal(&data);
                    match sealed {
                        Ok(boxes) => boxes.into_iter().map(|m| box_frame(c, m)).collect(),
                        Err(_) => vec![ToHub::Close {
                            c,
                            reason: BROKEN.into(),
                        }],
                    }
                }
                (Out::Close(reason), _) => vec![ToHub::Close {
                    c,
                    reason: reason.into(),
                }],
            };
            for frame in frames {
                if out.send(frame).is_err() {
                    return;
                }
            }
        }
    });
    id
}

fn box_frame(c: u64, sealed: String) -> ToHub {
    ToHub::Msg {
        c,
        data: serde_json::json!({ "t": "box", "m": sealed }).to_string(),
    }
}

/// Ends channel `c`: tells the hub why, and drops its tab if it had one.
fn refuse(
    shared: &Shared,
    channels: &mut HashMap<u64, Channel>,
    c: u64,
    reason: &str,
) -> Option<ToHub> {
    if let Some(id) = channels.remove(&c).and_then(|channel| channel.client()) {
        shared.remove_client(id);
    }
    Some(ToHub::Close {
        c,
        reason: reason.into(),
    })
}

/// Acts on one frame from the hub; returns a frame to answer with, if any.
fn on_frame(
    shared: &Arc<Shared>,
    keys: Option<&e2e::Keys>,
    throttle: &mut Throttle,
    frame: ToAgent,
    channels: &mut HashMap<u64, Channel>,
    out: &mpsc::UnboundedSender<ToHub>,
) -> Option<ToHub> {
    match frame {
        ToAgent::Open { c } => {
            if keys.is_none() {
                let id = open_tab(shared, c, None, out);
                if let Some(id) = channels
                    .insert(c, Channel::Plain(id))
                    .and_then(|old| old.client())
                {
                    shared.remove_client(id);
                }
                return None;
            }
            let mut nonce = [0u8; 16];
            if getrandom::fill(&mut nonce).is_err() {
                return Some(ToHub::Close {
                    c,
                    reason: BROKEN.into(),
                });
            }
            if let Some(id) = channels
                .insert(c, Channel::Waiting(nonce))
                .and_then(|old| old.client())
            {
                shared.remove_client(id);
            }
            use base64::Engine;
            let nonce = base64::engine::general_purpose::STANDARD.encode(nonce);
            Some(ToHub::Msg {
                c,
                data: serde_json::json!({ "t": "hs0", "n": nonce }).to_string(),
            })
        }
        ToAgent::Msg { c, data } => match channels.get(&c)? {
            Channel::Plain(id) => {
                if let Ok(request) = serde_json::from_str::<Value>(&data) {
                    super::handle(shared, *id, request);
                }
                None
            }
            Channel::Waiting(nonce) => {
                let nonce = *nonce;
                let keys = keys?;
                let Some(hs1) = sealed_field(&data, "hs1") else {
                    return refuse(shared, channels, c, BROKEN);
                };
                if throttle.blocked() {
                    return refuse(shared, channels, c, THROTTLED);
                }
                match keys.respond(sid(), &nonce, &hs1) {
                    Ok((cipher, hs2)) => {
                        throttle.succeeded();
                        let cipher = Arc::new(Mutex::new(cipher));
                        let id = open_tab(shared, c, Some(cipher.clone()), out);
                        channels.insert(c, Channel::Sealed(id, cipher));
                        // Answered before anything the new tab is sent: the caller sends
                        // this now, and the tab's messages wait in `out`.
                        Some(ToHub::Msg {
                            c,
                            data: serde_json::json!({ "t": "hs2", "m": hs2 }).to_string(),
                        })
                    }
                    Err(_) => {
                        if throttle.failed() {
                            let _ = shared.events.send(WebEvent::Hub(Err(
                                "Several browsers failed the encrypted handshake with this session. \
It may be a browser with an old key, or someone guessing; tamale is slowing them down."
                                    .into(),
                            )));
                        }
                        refuse(shared, channels, c, WRONG_KEY)
                    }
                }
            }
            Channel::Sealed(id, cipher) => {
                let (id, cipher) = (*id, cipher.clone());
                let Some(sealed) = sealed_field(&data, "box") else {
                    return refuse(shared, channels, c, BROKEN);
                };
                let opened = cipher
                    .lock()
                    .unwrap()
                    .open(&sealed, protocol::MAX_BROWSER_MESSAGE);
                match opened {
                    Ok(None) => None,
                    Ok(Some(message)) => {
                        if let Ok(request) = serde_json::from_str::<Value>(&message) {
                            super::handle(shared, id, request);
                        }
                        None
                    }
                    Err(_) => refuse(shared, channels, c, BROKEN),
                }
            }
        },
        ToAgent::Close { c } => {
            if let Some(id) = channels.remove(&c).and_then(|channel| channel.client()) {
                shared.remove_client(id);
            }
            None
        }
        ToAgent::Get { r, path } => {
            // An encrypted session's artifacts travel over the sealed socket only.
            let refused = keys.is_some() && path.starts_with("/artifact/");
            let asset = if protocol::tunnelled_path(&path) && !refused {
                super::asset(shared, &path)
            } else {
                super::Asset {
                    status: axum::http::StatusCode::NOT_FOUND,
                    headers: Vec::new(),
                    body: String::new(),
                    bytes: None,
                }
            };
            let (body, base64) = match asset.bytes {
                Some(bytes) => {
                    use base64::Engine;
                    (
                        base64::engine::general_purpose::STANDARD.encode(bytes),
                        true,
                    )
                }
                None => (asset.body, false),
            };
            Some(ToHub::Got {
                r,
                status: asset.status.as_u16(),
                headers: asset
                    .headers
                    .into_iter()
                    .map(|(name, value)| (name.as_str().to_string(), value.to_string()))
                    .collect(),
                body,
                base64,
            })
        }
        ToAgent::Welcome { .. } => None,
    }
}

/// The `m` of a `{"t": kind, "m": ...}` frame, and nothing else will do.
fn sealed_field(data: &str, kind: &str) -> Option<String> {
    let frame: Value = serde_json::from_str(data).ok()?;
    if frame.get("t")?.as_str()? != kind {
        return None;
    }
    Some(frame.get("m")?.as_str()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standby_says_so_to_the_hub_in_the_clear_and_in_its_sealed_label() {
        let (_end, end) = watch::channel(false);
        let keys = e2e::Keys::from_psk([3u8; 32]);
        let mut target = Target {
            url: "ws://hub.localhost/agent".into(),
            token: "f00d".into(),
            label: Label {
                host: "mini.local".into(),
                cwd: "~".into(),
                standby: true,
                ..Label::default()
            },
            open_url: String::new(),
            site: String::new(),
            keys: Some(keys.clone()),
            end,
        };
        let Ok(ToHub::Hello {
            standby,
            chef,
            label,
            sealed,
            ..
        }) = hello(&target)
        else {
            panic!("no hello")
        };
        // The hub is told, so it can leave it out of the lists of what doesn't ask; where
        // it is stays sealed, and the label says it again for those who hold the key.
        assert!(standby && !chef && label == Label::default());
        let opened = keys.open(sid(), "label", &sealed.unwrap()).unwrap();
        let opened: Label = serde_json::from_str(&opened).unwrap();
        assert!(opened.standby && opened.host == "mini.local");
        // Any other session says nothing of it.
        target.label.standby = false;
        let said = serde_json::to_string(&hello(&target).unwrap()).unwrap();
        assert!(!said.contains("standby"), "{said}");
    }

    #[test]
    fn repeated_handshake_failures_back_off_until_one_succeeds() {
        let mut throttle = Throttle::default();
        for _ in 1..FREE_FAILURES {
            assert!(!throttle.failed());
            assert!(!throttle.blocked());
        }
        assert!(throttle.failed(), "reported the first time");
        assert!(throttle.blocked());
        assert!(!throttle.failed(), "and only then");
        throttle.succeeded();
        assert!(!throttle.blocked());
    }

    #[test]
    fn open_urls_follow_the_hub_scheme() {
        assert_eq!(
            open_url("wss://tamale-hub.com/", "ab"),
            "https://tamale-hub.com/open/ab"
        );
        assert_eq!(
            open_url("ws://hub.localhost:8787", "ab"),
            "http://hub.localhost:8787/open/ab"
        );
        assert!(protocol::valid_sid(sid()));
        assert_eq!(sid(), sid());
    }

    #[test]
    fn jitter_stays_within_a_quarter() {
        for _ in 0..50 {
            let d = jitter(Duration::from_secs(8));
            assert!(
                d >= Duration::from_secs(6) && d <= Duration::from_secs(10),
                "{d:?}"
            );
        }
    }
}
