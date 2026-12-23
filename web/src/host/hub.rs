//! The sessions on your other machines, for the desktop app: what a tamale-hub lists for
//! `TAMALE_HUB_KEY`, as the hub's own page and tamale's `/sessions` show them. The app is a
//! native client of the hub's, as tamale's terminal and the iPhone app are: it lists the
//! key's sessions with `Authorization: Bearer`, and opens `<sid>.<hub>/ws` the same way,
//! where the session's page seals everything end to end with the key's secret
//! (`conn.rs`). The key comes from the environment, as tamale's does, and never from a file.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt, Shared};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tamale_core::e2e::{self, Keys};
use tamale_core::hub;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::Request;
use tokio_tungstenite::tungstenite::{self, Message};

pub use tamale_core::hub::Session as HubSession;

use super::{Place, local};

/// Where tamale connects unless it's told otherwise.
const DEFAULT: &str = "wss://tamale-hub.com";
const TIMEOUT: Duration = Duration::from_secs(20);
/// The most of a session's message read while waiting for it to end.
const MAX_MESSAGE: usize = 64 << 20;

/// The hub and what the key gives there.
struct Hub {
    /// Its agent socket's base (`wss://tamale-hub.com`), which sessions' own sockets are
    /// named after, and its site.
    socket: String,
    site: String,
    /// What proves the key to the hub, which never sees the key itself.
    auth: String,
    /// What opens the list's sealed labels, and starts a session's handshake.
    keys: Keys,
    /// The handshake's secret, which a session's page takes as its key.
    secret: [u8; 32],
}

static HUB: OnceLock<Result<Option<Hub>, String>> = OnceLock::new();

/// The hub to ask, from the environment tamale reads: `None` without `TAMALE_HUB_KEY`,
/// and an error for one that isn't a key. Looked up once; the first look may ask the login
/// shell for its environment, so it's made away from the window's thread.
fn hub() -> &'static Result<Option<Hub>, String> {
    HUB.get_or_init(|| {
        let Some(key) = local::env_var("TAMALE_HUB_KEY") else {
            return Ok(None);
        };
        let socket = local::env_var("TAMALE_HUB_URL")
            .or_else(configured_url)
            .unwrap_or_else(|| DEFAULT.into());
        read_hub(&key, &socket).map(Some)
    })
}

fn read_hub(key: &str, socket: &str) -> Result<Hub, String> {
    let site = hub::site(socket);
    let key = tamale_hub_protocol::decode_key(key)
        .ok_or_else(|| format!("TAMALE_HUB_KEY isn't a key (thk_…). Make one at {site}"))?;
    Ok(Hub {
        socket: socket.trim_end_matches('/').to_string(),
        site,
        auth: tamale_hub_protocol::auth_value(&key),
        keys: Keys::from_key(&key),
        secret: tamale_hub_protocol::e2e_secret(&key),
    })
}

/// `[hub] url` in your own settings file, which tamale reads too. (A project's file can't
/// set it.)
fn configured_url() -> Option<String> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    let text = std::fs::read_to_string(dir.join("tamale").join("config.toml")).ok()?;
    hub_url_in(&text)
}

fn hub_url_in(settings: &str) -> Option<String> {
    let settings: toml::Table = settings.parse().ok()?;
    let url = settings.get("hub")?.get("url")?.as_str()?.trim();
    (!url.is_empty()).then(|| url.to_string())
}

/// The hub, once it's been looked up.
fn known() -> Option<&'static Hub> {
    HUB.get()?.as_ref().ok()?.as_ref()
}

async fn settled() -> Result<Option<&'static Hub>, String> {
    let hub = match HUB.get() {
        Some(hub) => hub,
        None => tokio::task::spawn_blocking(hub)
            .await
            .map_err(|e| format!("Couldn't read the hub's settings: {e}"))?,
    };
    hub.as_ref().map(Option::as_ref).map_err(Clone::clone)
}

/// One client for every request, so the connection to the hub is kept between looks.
fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new)
}

/// Sends `request` and reads the answer: its status and body.
async fn answered(request: reqwest::RequestBuilder) -> Result<(u16, String), String> {
    // On tokio's own threads: its I/O belongs there.
    let done = tokio::spawn(async move {
        let response = request.timeout(TIMEOUT).send().await?;
        let status = response.status().as_u16();
        Ok::<_, reqwest::Error>((status, response.text().await.unwrap_or_default()))
    })
    .await;
    match done {
        Ok(Ok(answer)) => Ok(answer),
        _ => Err("Couldn't reach the hub. Check the network.".into()),
    }
}

type Listed = Result<Option<Vec<HubSession>>, String>;

/// The first time the hub is asked, as the app starts, and when that was: everything that
/// wants the list then has this one's answer.
static FIRST: OnceLock<(std::time::Instant, Shared<BoxFuture<'static, Listed>>)> = OnceLock::new();
const FIRST_FOR: Duration = Duration::from_secs(2);

/// Asks the hub for its sessions now, for whoever asks next.
pub(super) fn list_first() {
    let asked = tokio::spawn(ask_sessions());
    let listed = async move {
        let listed = asked.await;
        listed.unwrap_or_else(|e| Err(format!("Couldn't ask the hub: {e}")))
    };
    let _ = FIRST.set((std::time::Instant::now(), listed.boxed().shared()));
}

/// The sessions the key can reach, on every machine that uses it: `None` without a key,
/// which is nothing to say anything about.
pub async fn hub_sessions() -> Listed {
    if let Some((_, first)) = FIRST.get().filter(|(at, _)| at.elapsed() < FIRST_FOR) {
        return first.clone().await;
    }
    ask_sessions().await
}

async fn ask_sessions() -> Listed {
    let Some(hub) = settled().await? else {
        return Ok(None);
    };
    // With the standbys, which a hub leaves out unless they're asked for: a machine's
    // standby is what there is to ask for a session there when nothing else of its is
    // connected. They're marked, and the list of sessions leaves them out (`rail.rs`).
    let request = client()
        .get(format!("{}{}", hub.site, hub::LIST_WITH_STANDBYS))
        .bearer_auth(&hub.auth);
    let (status, body) = answered(request).await?;
    let listed = as_named_now(hub::read(status, &body, &hub.keys)?);
    // An isolated machine keeps to what it runs itself (see `isolated`).
    Ok(Some(if isolated() {
        hub::only_on(listed, &host_name())
    } else {
        listed
    }))
}

/// `listed` with what this machine runs under the name it went by before (a session from
/// before it was called what it is now, still running) under the name it has now, so that
/// it's this machine's in the list and not a machine of its own.
fn as_named_now(listed: Vec<HubSession>) -> Vec<HubSession> {
    listed
        .into_iter()
        .map(|mut session| {
            session.host = tamale_core::machine::current(std::mem::take(&mut session.host));
            // It's shown in minutes at the least: to the second, no two lists are the same.
            session.idle -= session.idle % 60;
            session
        })
        .collect()
}

/// Whether there's a hub key here, once that's been looked up: what [`has_hub`] says, for
/// what can't wait for the list to have been asked for first.
pub(super) async fn has_key() -> bool {
    matches!(settled().await, Ok(Some(_)))
}

/// Whether there's a hub to reach other machines through: a key is set.
pub fn has_hub() -> bool {
    known().is_some()
}

/// Where it's written that this machine is isolated: beside the app's settings, where
/// tamale's sessions read it too (`src/isolation.rs`).
fn isolated_file() -> Option<PathBuf> {
    super::data_file(hub::ISOLATED)
}

/// Whether this machine keeps to itself: the app and tamale's sessions here leave your
/// other machines alone. They don't list them, open their sessions, start anything there
/// or look at their screens. It's this machine's own choice, kept in a file here, and not
/// a wall: the hub key it holds is still the one that reaches the rest.
pub fn isolated() -> bool {
    let said = std::env::var("TAMALE_ISOLATED").unwrap_or_default();
    matches!(said.as_str(), "1" | "true" | "on")
        || isolated_file().is_some_and(|file| file.exists())
}

/// Isolates this machine, or lets it see the others again.
pub fn set_isolated(on: bool) -> Result<(), String> {
    let file = isolated_file().ok_or("There's nowhere to keep that setting.")?;
    if on {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't keep that: {e}"))?;
        }
        std::fs::write(
            &file,
            "This machine is isolated: tamale here leaves your other machines alone.\n",
        )
        .map_err(|e| format!("Couldn't keep that: {e}"))
    } else {
        match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Couldn't change that: {e}")),
        }
    }
}

impl Hub {
    /// What a native client says to the hub in place of a browser's cookie.
    fn bearer(&self) -> String {
        format!("Bearer {}", self.auth)
    }
}

/// What opens the socket of a session reached through the hub.
pub(super) fn bearer() -> Option<String> {
    known().map(Hub::bearer)
}

/// Where `session` is, through `hub`: its own host there, sealed with the key's secret.
fn place_through(hub: &Hub, session: &HubSession) -> Place {
    let ws_url = hub::socket_url(&hub.socket, &session.sid);
    Place {
        base: hub::site(ws_url.trim_end_matches("/ws")),
        ws_url,
        sid: session.sid.clone(),
        hub: Some(hub.site.clone()),
        e2e: Some(Some(hub.secret.to_vec())),
        // What's remembered of a project is kept by where it is: there, not here.
        project: format!("{}:{}", session.host, session.cwd),
        session: None,
    }
}

/// Where the session the hub lists as `session` is, for the app to show it.
pub(super) fn hub_place(session: &HubSession) -> Option<Place> {
    Some(place_through(known()?, session))
}

/// Where session `sid` of `project` (`host:folder`) is, without asking the hub whether it's
/// still there. `None` with no key, or on a machine that leaves the others alone.
pub(super) async fn place_unasked(sid: &str, project: &str) -> Option<Place> {
    let hub = settled().await.ok()??;
    if isolated() {
        return None;
    }
    let session = HubSession {
        sid: sid.to_string(),
        ..HubSession::default()
    };
    Some(Place {
        project: project.to_string(),
        ..place_through(hub, &session)
    })
}

/// Puts a session on another machine on screen (`true`). One that isn't encrypted is only
/// the hub's word, which the app doesn't take, as tamale's terminal doesn't: it opens in
/// the browser, on the hub's page (`false`).
pub fn open_hub_session(session: &HubSession) -> Result<bool, String> {
    let hub = known().ok_or("The hub isn't set up here: set TAMALE_HUB_KEY.")?;
    if session.e2e {
        super::show(place_through(hub, session));
        return Ok(true);
    }
    let page = format!("{}/open/{}", hub.site, session.sid);
    if super::open_outside(&page) {
        Ok(false)
    } else {
        Err(format!("Couldn't open {page} in your browser."))
    }
}

/// Ends a session on whichever machine it runs, as `tamale kill` would there: asked over
/// its own encrypted channel, as its page's ⏻ button asks. It stays saved. Waits until it
/// has gone.
pub async fn end_hub_session(sid: &str) -> Result<(), String> {
    said_over(sid, json!({ "t": "close" }), None, TIMEOUT)
        .await
        .map(drop)
}

/// How long a machine is given to start a session it was asked for: a factory, which has
/// its devs to find, takes a while.
const START_TIMEOUT: Duration = Duration::from_secs(45);
/// The number the one question asked over a connection of its own goes by.
const ASKED: u64 = 1;

/// Asks the machine session `sid` runs on for a session of its own: a new one in folder
/// `dir` there (`what` is `session`), its factory (`factory`) or its pull requests (`prs`),
/// as `tamale web new`, `tamale web factory` and `tamale web prs` would start one there. Asked of a session that's connected, over
/// its own encrypted channel, since that's what there is of the machine to ask; what it
/// starts is on the hub from the start. The answer is the new session's id on the hub.
pub async fn start_through(sid: &str, what: &str, dir: &str) -> Result<String, String> {
    let ask = json!({ "t": "start", "seq": ASKED, "what": what, "dir": dir });
    let answer = match said_over(sid, ask, Some("start"), START_TIMEOUT).await {
        Ok(answer) => answer.unwrap_or(Value::Null),
        // A tamale from before it could be asked says nothing, as to anything it doesn't know.
        Err(why) if why == UNANSWERED => {
            return Err(
                "The tamale there didn't answer. If it's older than this app, update it: \
                 starting a session from another machine is new."
                    .into(),
            );
        }
        Err(why) => return Err(why),
    };
    if let Some(why) = answer["error"].as_str() {
        return Err(why.to_string());
    }
    match answer["body"]["sid"].as_str() {
        Some(sid) if !sid.is_empty() => Ok(sid.to_string()),
        _ => Err("It started, but didn't say which session it is. Check the list.".into()),
    }
}

const UNANSWERED: &str = "It didn't answer in time.";

/// What opens session `sid`'s socket through `hub`, as this key.
fn line_request(hub: &Hub, sid: &str) -> Result<Request<()>, String> {
    let mut request = hub::socket_url(&hub.socket, sid)
        .into_client_request()
        .map_err(|e| format!("Couldn't reach it: {e}"))?;
    let auth = hub
        .bearer()
        .parse()
        .map_err(|_| "The key can't be sent.".to_string())?;
    request.headers_mut().insert("Authorization", auth);
    Ok(request)
}

/// Says `say` to session `sid` over a connection of its own through the hub, and waits:
/// for its answer of kind `awaited`, or with nothing awaited, for the connection to end.
async fn said_over(
    sid: &str,
    say: Value,
    awaited: Option<&'static str>,
    within: Duration,
) -> Result<Option<Value>, String> {
    let hub = known().ok_or("The hub isn't set up here: set TAMALE_HUB_KEY.")?;
    let request = line_request(hub, sid)?;
    let (keys, sid) = (hub.keys.clone(), sid.to_string());
    let saying = tokio::spawn(async move {
        let said = async {
            // The end of the connection is what says that a session has ended: that's never
            // taken from one opened earlier, which may have ended by itself.
            let ready = awaited.and_then(|_| ready_line(&sid));
            let line = match ready {
                Some(line) => line,
                None => Line::open(request, &keys, &sid).await?,
            };
            say_over(line, say, awaited).await
        };
        tokio::time::timeout(within, said).await
    });
    match saying.await {
        Ok(Ok(said)) => said,
        Ok(Err(_)) => Err(UNANSWERED.into()),
        Err(e) => Err(format!("Couldn't reach it: {e}")),
    }
}

/// A line opened ahead of the question it's for: the session it's to, and since when.
static READY: std::sync::Mutex<Option<(String, std::time::Instant, Line)>> =
    std::sync::Mutex::new(None);
/// How long such a line is trusted to still be there: a question lost with it would go
/// unanswered, and one that starts something isn't asked twice.
const READY_FOR: Duration = Duration::from_secs(30);

/// The line that's ready to session `sid`, if there is one and it hasn't ended since.
fn ready_line(sid: &str) -> Option<Line> {
    let ready = READY.lock().unwrap().take_if(|(to, ..)| to == sid);
    let (_, since, mut line) = ready?;
    (since.elapsed() < READY_FOR && line.still_there()).then_some(line)
}

/// Opens a line to session `sid`, which is likely to be asked something next: what's asked
/// of another machine is then only the one trip, not the several it takes to connect.
pub fn ready_to_ask(sid: &str) {
    let Some(Ok(request)) = known().map(|hub| line_request(hub, sid)) else {
        return;
    };
    let sid = sid.to_string();
    tokio::spawn(async move {
        let Some(hub) = known() else { return };
        let opened = tokio::time::timeout(TIMEOUT, Line::open(request, &hub.keys, &sid)).await;
        if let Ok(Ok(line)) = opened {
            let since = std::time::Instant::now();
            *READY.lock().unwrap() = Some((sid, since, line));
            // Nothing asked: it's closed again.
            tokio::time::sleep(READY_FOR).await;
            READY.lock().unwrap().take_if(|(_, at, _)| *at == since);
        }
    });
}

/// Says `say` over `line`. With nothing `awaited` it then waits for the connection to end
/// (asked to close, that's the session ending); otherwise for the session's answer of that
/// kind to the question's `seq`.
async fn say_over(
    mut line: Line,
    say: Value,
    awaited: Option<&'static str>,
) -> Result<Option<Value>, String> {
    line.say(&say).await?;
    match awaited {
        Some(kind) => {
            let answer = line.answer(kind, &say["seq"]).await?;
            line.close().await;
            Ok(Some(answer))
        }
        None => line.ended().await.map(|()| None),
    }
}

const BROKEN: &str = "The encrypted connection broke.";
const DROPPED: &str = "The connection to it dropped.";

/// A connection of its own to a session, through the hub and past the handshake: what's
/// said over it is sealed with the key's secret, as a page's is.
struct Line {
    socket: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    channel: e2e::Channel,
}

impl Line {
    /// Opens the session's socket and does the handshake.
    async fn open(request: Request<()>, keys: &Keys, sid: &str) -> Result<Line, String> {
        let connect = tokio_tungstenite::connect_async_with_config(request, None, true);
        let mut socket = match connect.await {
            Ok((socket, _)) => socket,
            Err(tungstenite::Error::Http(response)) => {
                return Err(match response.status().as_u16() {
                    401 => "The hub doesn't know this key.".into(),
                    404 => "This key doesn't have that session, or it has ended.".into(),
                    503 => "tamale is offline there.".into(),
                    code => format!("The hub answered {code}."),
                });
            }
            Err(e) => return Err(format!("Couldn't connect: {e}")),
        };
        let mut handshake: Option<e2e::Handshake> = None;
        while let Some(frame) = socket.next().await {
            let text = match frame {
                Ok(Message::Text(text)) => text,
                Ok(Message::Close(close)) => {
                    let reason = close.map(|c| c.reason.to_string()).unwrap_or_default();
                    return Err(explain(&reason));
                }
                Err(_) => break,
                Ok(_) => continue,
            };
            let frame: Value = serde_json::from_str(&text).map_err(|_| BROKEN)?;
            let field = |name: &str| frame[name].as_str().unwrap_or("");
            match field("t") {
                "hs0" if handshake.is_none() => {
                    let nonce = e2e::decode(field("n")).ok_or(BROKEN)?;
                    let (hs, first) = keys
                        .initiate(sid, &nonce, br#"{"v":1}"#)
                        .map_err(|_| BROKEN)?;
                    handshake = Some(hs);
                    let hello = json!({ "t": "hs1", "m": first }).to_string();
                    socket
                        .send(Message::text(hello))
                        .await
                        .map_err(|_| DROPPED)?;
                }
                "hs2" if handshake.is_some() => {
                    let hs = handshake.take().ok_or(BROKEN)?;
                    let channel = hs.finish(field("m")).map_err(|_| BROKEN)?;
                    return Ok(Line { socket, channel });
                }
                // Plaintext, or a step out of order: nothing a session of ours sends.
                _ => return Err(BROKEN.into()),
            }
        }
        Err(DROPPED.into())
    }

    async fn say(&mut self, say: &Value) -> Result<(), String> {
        for sealed in self.channel.seal(&say.to_string()).map_err(|_| BROKEN)? {
            let frame = json!({ "t": "box", "m": sealed }).to_string();
            self.socket
                .send(Message::text(frame))
                .await
                .map_err(|_| DROPPED)?;
        }
        Ok(())
    }

    /// The next thing the session says, opened; `None` once the connection has ended.
    /// What it says that isn't for anyone (the whole session, as to any tab) is read in
    /// order all the same: the channel's counters depend on it.
    async fn heard(&mut self) -> Result<Option<Value>, String> {
        while let Some(frame) = self.socket.next().await {
            let text = match frame {
                Ok(Message::Text(text)) => text,
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => continue,
            };
            let frame: Value = serde_json::from_str(&text).map_err(|_| BROKEN)?;
            if frame["t"] != "box" {
                return Err(BROKEN.into());
            }
            let sealed = frame["m"].as_str().unwrap_or("");
            let said = self.channel.open(sealed, MAX_MESSAGE).map_err(|_| BROKEN)?;
            // A long message comes in pieces: there's something to read once it's whole.
            if let Some(said) = said {
                return Ok(Some(serde_json::from_str(&said).unwrap_or(Value::Null)));
            }
        }
        Ok(None)
    }

    /// The session's answer of `kind` to the question numbered `seq`.
    async fn answer(&mut self, kind: &str, seq: &Value) -> Result<Value, String> {
        while let Some(said) = self.heard().await? {
            if said["t"] == kind && said["seq"] == *seq {
                return Ok(said);
            }
        }
        Err(DROPPED.into())
    }

    /// Whether the connection hasn't ended, as far as it has said: what the session said
    /// meanwhile is read, and was for no one.
    fn still_there(&mut self) -> bool {
        loop {
            match self.heard().now_or_never() {
                None => return true,
                Some(Ok(Some(_))) => {}
                Some(_) => return false,
            }
        }
    }

    /// Waits for the connection to end.
    async fn ended(&mut self) -> Result<(), String> {
        while self.heard().await?.is_some() {}
        Ok(())
    }

    async fn close(&mut self) {
        let _ = self.socket.close(None).await;
    }
}

/// How long a machine is given to list a folder.
const DIRS_TIMEOUT: Duration = Duration::from_secs(15);

/// The line a machine's folders are asked over while they're looked through, kept open
/// between questions: opening one takes several trips through the hub, and a folder is a
/// click. It's for one session at a time: the one it's to, the line, and how many
/// questions it has carried.
type Kept = Option<(String, Line, u64)>;
static BROWSING: tokio::sync::Mutex<Kept> = tokio::sync::Mutex::const_new(None);

/// Asks the machine session `sid` runs on what's in its folder `path` (with `start`,
/// where a picker opens for it): tamale's `dirs` reply, as a factory's page gets it for a
/// ticket's repositories. Asked over the session's own encrypted channel, so the hub sees
/// no folder's name.
pub async fn dirs_through(sid: &str, path: &str, start: bool) -> Result<Value, String> {
    let hub = known().ok_or("The hub isn't set up here: set TAMALE_HUB_KEY.")?;
    let (sid, path) = (sid.to_string(), path.to_string());
    let asking = tokio::spawn(async move {
        let asked = async {
            let mut kept = BROWSING.lock().await;
            let open = || async {
                match ready_line(&sid) {
                    Some(line) => Ok(line),
                    None => Line::open(line_request(hub, &sid)?, &hub.keys, &sid).await,
                }
            };
            dirs_over(&mut kept, &sid, &path, start, open).await
        };
        tokio::time::timeout(DIRS_TIMEOUT, asked).await
    });
    match asking.await {
        Ok(Ok(listed)) => listed,
        Ok(Err(_)) => Err(UNANSWERED.into()),
        Err(e) => Err(format!("Couldn't reach it: {e}")),
    }
}

/// Asks for a folder over the line that's `kept`, if it's to this session and still
/// there, or else over one `open` makes, which is kept for the next.
async fn dirs_over<F, Opening>(
    kept: &mut Kept,
    sid: &str,
    path: &str,
    start: bool,
    open: F,
) -> Result<Value, String>
where
    F: Fn() -> Opening,
    Opening: Future<Output = Result<Line, String>>,
{
    let mut line = match kept.take() {
        Some((to, line, asked)) if to == sid => Some((line, asked)),
        Some((_, mut other, _)) => {
            other.close().await;
            None
        }
        None => None,
    };
    loop {
        // A line that was kept may have gone meanwhile: then it's asked over a new one.
        let kept_one = line.is_some();
        let (mut on, asked) = match line.take() {
            Some(line) => line,
            None => (open().await?, 0),
        };
        let ask = json!({ "t": "dirs", "seq": asked + 1, "path": path, "start": start });
        let answered = match on.say(&ask).await {
            Ok(()) => on.answer("dirs", &ask["seq"]).await,
            Err(why) => Err(why),
        };
        match answered {
            Ok(listed) => {
                *kept = Some((sid.to_string(), on, asked + 1));
                return Ok(listed);
            }
            Err(_) if kept_one => continue,
            Err(why) => return Err(why),
        }
    }
}

/// The folders have been looked through: the line they were asked over is closed.
pub fn done_browsing() {
    tokio::spawn(async {
        if let Some((_, mut line, _)) = BROWSING.lock().await.take() {
            line.close().await;
        }
    });
}

/// Why a session closed the connection before it was asked anything.
fn explain(reason: &str) -> String {
    match reason {
        "" => "The connection to it ended.".into(),
        "e2e: wrong key" => "This key doesn't fit that session.".into(),
        _ => reason.strip_prefix("e2e: ").unwrap_or(reason).to_string(),
    }
}

/// Takes offline sessions off the hub's list. One whose tamale comes back is listed again.
pub async fn forget_hub_sessions(sids: &[String]) -> Result<(), String> {
    let hub = known().ok_or("The hub isn't set up here: set TAMALE_HUB_KEY.")?;
    let request = client()
        .post(format!("{}/api/sessions/forget", hub.site))
        .bearer_auth(&hub.auth)
        .header("Content-Type", "application/json")
        .body(json!({ "sids": sids }).to_string());
    let (status, body) = answered(request).await?;
    if status == 200 {
        return Ok(());
    }
    let said = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|answer| answer["error"].as_str().map(String::from));
    Err(said.unwrap_or_else(|| "Couldn't remove that.".into()))
}

/// This machine's name, as its sessions give it to a hub: what the list calls it by. tamale
/// asks the same place (`tamale_core::machine`), so the two can't come to different names:
/// which of a hub's sessions are this machine's is told by it.
pub fn host_name() -> String {
    tamale_core::machine::name()
}

/// The name this machine went by before, where that's another (a Mac's host name, which
/// was whatever its network called it): what the app kept under it is carried over.
pub fn old_host_name() -> Option<String> {
    tamale_core::machine::legacy_name()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "0123456789abcdef0123456789abcdef";

    fn a_hub(socket: &str) -> Hub {
        let key = tamale_hub_protocol::encode_key(&[0x37; 32]);
        read_hub(&key, socket).unwrap()
    }

    /// A line opened ahead is used as long as the session is at its other end, whatever it
    /// has said meanwhile, and not once it has hung up.
    #[tokio::test]
    async fn a_line_opened_ahead_that_has_ended_isnt_used() {
        use base64::Engine;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/s/ab/ws", listener.local_addr().unwrap());
        let keys = Keys::from_psk([7; 32]);
        let theirs = keys.clone();
        let (hang_up, asked_to) = tokio::sync::oneshot::channel::<()>();
        let session = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let nonce = [3u8; 32];
            let n = base64::engine::general_purpose::STANDARD.encode(nonce);
            let hs0 = json!({ "t": "hs0", "n": n }).to_string();
            ws.send(Message::text(hs0)).await.unwrap();
            let Some(Ok(Message::Text(hs1))) = ws.next().await else {
                panic!()
            };
            let hs1: Value = serde_json::from_str(&hs1).unwrap();
            let (mut channel, hs2) = theirs
                .respond("ab", &nonce, hs1["m"].as_str().unwrap())
                .unwrap();
            let hs2 = json!({ "t": "hs2", "m": hs2 }).to_string();
            ws.send(Message::text(hs2)).await.unwrap();
            for m in channel.seal(r#"{"t":"status"}"#).unwrap() {
                let boxed = json!({ "t": "box", "m": m }).to_string();
                ws.send(Message::text(boxed)).await.unwrap();
            }
            asked_to.await.unwrap();
            ws.close(None).await.unwrap();
        });
        let request = url.into_client_request().unwrap();
        let mut line = Line::open(request, &keys, "ab").await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(line.still_there());
        hang_up.send(()).unwrap();
        session.await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!line.still_there());
    }

    /// Says `say` to session `ab` over a line of its own.
    async fn say_once(
        request: Request<()>,
        keys: Keys,
        say: Value,
        awaited: Option<&'static str>,
    ) -> Result<Option<Value>, String> {
        let line = Line::open(request, &keys, "ab").await?;
        say_over(line, say, awaited).await
    }

    #[test]
    fn a_session_on_the_hub_is_at_its_own_host_sealed_with_the_keys_secret() {
        let hub = a_hub("wss://tamale-hub.com/");
        assert_eq!(hub.site, "https://tamale-hub.com");
        let session = HubSession {
            sid: SID.into(),
            host: "vps-b".into(),
            cwd: "~/api".into(),
            e2e: true,
            online: true,
            ..HubSession::default()
        };
        let place = place_through(&hub, &session);
        assert_eq!(place.ws_url, format!("wss://{SID}.tamale-hub.com/ws"));
        assert_eq!(place.base, format!("https://{SID}.tamale-hub.com"));
        assert_eq!(place.sid, SID);
        assert_eq!(place.hub.as_deref(), Some("https://tamale-hub.com"));
        // The page's key is the handshake's secret, not the key and not what the hub gets.
        let secret = tamale_hub_protocol::e2e_secret(&[0x37; 32]);
        assert_eq!(place.e2e, Some(Some(secret.to_vec())));
        assert_ne!(hub.auth.as_bytes(), secret);
        assert_eq!(place.project, "vps-b:~/api");
        assert!(place.session.is_none());
        // A hub of your own, without TLS.
        let local = place_through(&a_hub("ws://hub.localhost:8787"), &session);
        assert_eq!(local.ws_url, format!("ws://{SID}.hub.localhost:8787/ws"));
        assert_eq!(local.base, format!("http://{SID}.hub.localhost:8787"));
    }

    #[test]
    fn what_isnt_a_key_is_said_to_be_none() {
        let why = read_hub("thk_nope", DEFAULT).err().unwrap();
        assert!(why.contains("TAMALE_HUB_KEY") && why.contains("https://tamale-hub.com"));
    }

    #[test]
    fn the_hubs_address_is_read_from_your_settings() {
        assert_eq!(
            hub_url_in("[model]\nname = \"x\"\n\n[hub]\nurl = \"wss://hub.example\"\n"),
            Some("wss://hub.example".into())
        );
        assert_eq!(hub_url_in("[hub]\nconnect = \"auto\"\n"), None);
        assert_eq!(hub_url_in("[hub]\nurl = \"\"\n"), None);
        assert_eq!(hub_url_in("not toml ["), None);
    }

    #[test]
    fn why_a_session_hung_up_is_put_in_words() {
        assert_eq!(
            explain("e2e: wrong key"),
            "This key doesn't fit that session."
        );
        assert_eq!(explain("This session ended."), "This session ended.");
        assert_eq!(explain(""), "The connection to it ended.");
    }

    /// A stand-in for the hub and the session behind it, doing the session's side.
    #[tokio::test]
    async fn ending_a_session_asks_it_over_the_sealed_channel_and_waits_for_it_to_go() {
        use base64::Engine;
        use tokio_tungstenite::tungstenite::protocol::CloseFrame;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let keys = Keys::from_psk([7; 32]);
        let theirs = keys.clone();
        let session = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let nonce = [3u8; 16];
            let n = base64::engine::general_purpose::STANDARD.encode(nonce);
            ws.send(Message::text(json!({ "t": "hs0", "n": n }).to_string()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(hs1))) = ws.next().await else {
                panic!()
            };
            let hs1: Value = serde_json::from_str(&hs1).unwrap();
            let (mut channel, hs2) = theirs
                .respond("ab", &nonce, hs1["m"].as_str().unwrap())
                .unwrap();
            ws.send(Message::text(json!({ "t": "hs2", "m": hs2 }).to_string()))
                .await
                .unwrap();
            // Something of its own first, as a session sends its status on connecting.
            for m in channel.seal(r#"{"t":"status"}"#).unwrap() {
                ws.send(Message::text(json!({ "t": "box", "m": m }).to_string()))
                    .await
                    .unwrap();
            }
            let Some(Ok(Message::Text(frame))) = ws.next().await else {
                panic!()
            };
            let frame: Value = serde_json::from_str(&frame).unwrap();
            let asked = channel
                .open(frame["m"].as_str().unwrap(), 1 << 20)
                .unwrap()
                .unwrap();
            // What the hub does when tamale says it has ended.
            ws.close(Some(CloseFrame {
                code: 4000.into(),
                reason: "This session ended.".into(),
            }))
            .await
            .unwrap();
            asked
        });
        let request = url.into_client_request().unwrap();
        let said = say_once(request, keys, json!({ "t": "close" }), None).await;
        assert_eq!(said, Ok(None));
        assert_eq!(session.await.unwrap(), r#"{"t":"close"}"#);
    }

    /// The same stand-in, asked for a session of its machine's own: it answers what any
    /// tab is told first, then the question, by its number.
    #[tokio::test]
    async fn a_machine_is_asked_for_a_session_over_one_of_its_sessions_sealed_channel() {
        use base64::Engine;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let keys = Keys::from_psk([7; 32]);
        let theirs = keys.clone();
        let session = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let nonce = [3u8; 16];
            let n = base64::engine::general_purpose::STANDARD.encode(nonce);
            ws.send(Message::text(json!({ "t": "hs0", "n": n }).to_string()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(hs1))) = ws.next().await else {
                panic!()
            };
            let hs1: Value = serde_json::from_str(&hs1).unwrap();
            let (mut channel, hs2) = theirs
                .respond("ab", &nonce, hs1["m"].as_str().unwrap())
                .unwrap();
            ws.send(Message::text(json!({ "t": "hs2", "m": hs2 }).to_string()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(frame))) = ws.next().await else {
                panic!()
            };
            let frame: Value = serde_json::from_str(&frame).unwrap();
            let asked = channel
                .open(frame["m"].as_str().unwrap(), 1 << 20)
                .unwrap()
                .unwrap();
            let asked: Value = serde_json::from_str(&asked).unwrap();
            // Its state, as to any tab; an answer to someone else's question; then this one's.
            let says = [
                json!({ "t": "status", "seq": asked["seq"] }),
                json!({ "t": "start", "seq": 99, "body": { "sid": "other" } }),
                json!({ "t": "start", "seq": asked["seq"], "body": { "id": 7, "sid": "cd" } }),
            ];
            for say in says {
                for m in channel.seal(&say.to_string()).unwrap() {
                    ws.send(Message::text(json!({ "t": "box", "m": m }).to_string()))
                        .await
                        .unwrap();
                }
            }
            // It stays connected: the asker has what it came for, and hangs up.
            while let Some(Ok(_)) = ws.next().await {}
            asked
        });
        let request = url.into_client_request().unwrap();
        let ask = json!({ "t": "start", "seq": ASKED, "what": "session", "dir": "~/api" });
        let said = say_once(request, keys, ask.clone(), Some("start")).await;
        assert_eq!(said.unwrap().unwrap()["body"]["sid"], "cd");
        assert_eq!(session.await.unwrap(), ask);
    }

    /// A machine's folders are asked for one after another over one connection, which is
    /// kept between them; a line that has gone meanwhile is opened again, unnoticed.
    #[tokio::test]
    async fn a_machines_folders_are_asked_over_one_line_kept_open_between_them() {
        use base64::Engine;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let keys = Keys::from_psk([7; 32]);
        let theirs = keys.clone();
        // The session's side: each connection answers two questions, then hangs up. It
        // says how many connections it took and what it was asked.
        let session = tokio::spawn(async move {
            let mut asked = Vec::new();
            for connection in 1..=2u64 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let nonce = [connection as u8; 16];
                let n = base64::engine::general_purpose::STANDARD.encode(nonce);
                ws.send(Message::text(json!({ "t": "hs0", "n": n }).to_string()))
                    .await
                    .unwrap();
                let Some(Ok(Message::Text(hs1))) = ws.next().await else {
                    panic!()
                };
                let hs1: Value = serde_json::from_str(&hs1).unwrap();
                let (mut channel, hs2) = theirs
                    .respond("ab", &nonce, hs1["m"].as_str().unwrap())
                    .unwrap();
                ws.send(Message::text(json!({ "t": "hs2", "m": hs2 }).to_string()))
                    .await
                    .unwrap();
                for _ in 0..2 {
                    let Some(Ok(Message::Text(frame))) = ws.next().await else {
                        return (connection, asked);
                    };
                    let frame: Value = serde_json::from_str(&frame).unwrap();
                    let said = channel
                        .open(frame["m"].as_str().unwrap(), 1 << 20)
                        .unwrap()
                        .unwrap();
                    let said: Value = serde_json::from_str(&said).unwrap();
                    // Its state first, as to any tab; then the answer, by its number.
                    let says = [
                        json!({ "t": "status" }),
                        json!({ "t": "dirs", "seq": said["seq"], "path": said["path"],
                                "shown": said["path"], "dirs": [{ "name": "api", "git": true }] }),
                    ];
                    asked.push(said);
                    for say in says {
                        for m in channel.seal(&say.to_string()).unwrap() {
                            ws.send(Message::text(json!({ "t": "box", "m": m }).to_string()))
                                .await
                                .unwrap();
                        }
                    }
                }
                let _ = ws.close(None).await;
            }
            (2, asked)
        });
        let opened = std::sync::atomic::AtomicU32::new(0);
        let open = || {
            opened.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (keys, url) = (keys.clone(), url.clone());
            async move { Line::open(url.into_client_request().unwrap(), &keys, "ab").await }
        };
        let mut kept: Kept = None;
        let first = dirs_over(&mut kept, "ab", "~/dev", true, open)
            .await
            .unwrap();
        assert_eq!(first["dirs"][0]["name"], "api");
        let second = dirs_over(&mut kept, "ab", "~/dev/api", false, open)
            .await
            .unwrap();
        assert_eq!(second["path"], "~/dev/api");
        // Both over the one line, each by its own number.
        assert_eq!(opened.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(matches!(&kept, Some((to, _, 2)) if to == "ab"));
        // The session hung up after two: the third is asked over a line of its own.
        let third = dirs_over(&mut kept, "ab", "~", false, open).await.unwrap();
        assert_eq!(third["path"], "~");
        assert_eq!(opened.load(std::sync::atomic::Ordering::SeqCst), 2);
        if let Some((_, mut line, _)) = kept.take() {
            line.close().await;
        }
        let (connections, asked) = session.await.unwrap();
        assert_eq!(connections, 2);
        let seqs: Vec<u64> = asked.iter().map(|a| a["seq"].as_u64().unwrap()).collect();
        assert_eq!(seqs, [1, 2, 1]);
        assert_eq!(asked[0]["start"], true);
        assert_eq!(asked[1]["t"], "dirs");
    }

    /// Against a hub and a standby that are really running (`TAMALE_HUB_URL`,
    /// `TAMALE_HUB_KEY`, and `tamale standby` on this machine): lists the key's sessions as
    /// the app does, finds this machine's standby, asks it for a session in
    /// `TAMALE_LIVE_START_DIR` as a card's **+** would, and waits for the hub to list it.
    /// Run it against a hub of your own, in a home folder of its own:
    /// `cargo test live_a_machines_standby -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "needs a hub and a standby running; see the comment"]
    async fn live_a_machines_standby_is_asked_for_a_session_and_starts_one() {
        let Ok(dir) = std::env::var("TAMALE_LIVE_START_DIR") else {
            panic!("set TAMALE_LIVE_START_DIR to a folder on this machine");
        };
        let listed = hub_sessions()
            .await
            .unwrap()
            .expect("TAMALE_HUB_KEY is set");
        let this = host_name();
        let standby = listed
            .iter()
            .find(|session| session.standby && session.online && session.host == this)
            .unwrap_or_else(|| panic!("no standby of {this} among {listed:?}"));
        assert!(standby.e2e, "{standby:?}");
        println!("standby {} on {this}", standby.sid);
        // A caller that doesn't ask for standbys isn't shown it (a hub that knows of them).
        let hub = known().unwrap();
        let plain = client()
            .get(format!("{}{}", hub.site, hub::LIST))
            .bearer_auth(&hub.auth);
        let (status, body) = answered(plain).await.unwrap();
        let unasked = hub::read(status, &body, &hub.keys).unwrap();
        assert!(
            unasked.iter().all(|session| session.sid != standby.sid),
            "{unasked:?}"
        );
        println!(
            "{} lists {} without it, {} with",
            hub::LIST,
            unasked.len(),
            listed.len()
        );
        let before: Vec<String> = listed.iter().map(|s| s.sid.clone()).collect();
        let sid = start_through(&standby.sid, "session", &dir).await.unwrap();
        assert!(!before.contains(&sid));
        let mut found = None;
        for _ in 0..40 {
            let listed = hub_sessions().await.unwrap().unwrap();
            found = listed.into_iter().find(|s| s.sid == sid && s.online);
            if found.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let started = found.expect("the session it started reached the hub");
        println!(
            "started {} in {} on {}",
            started.sid, started.cwd, started.host
        );
        assert!(!started.standby && started.host == this);
        // Somewhere that isn't there is refused by the machine, in its own words.
        let refused = start_through(&standby.sid, "session", "~/no/such/folder/here")
            .await
            .unwrap_err();
        assert!(refused.contains("There's no folder"), "{refused}");
        // And its folders are there to look through, as a picker would: where it opens
        // for the folder just started in, then that one's parent, over the same line.
        let near = dirs_through(&standby.sid, &dir, true).await.unwrap();
        println!(
            "opens at {} ({} folders)",
            near["shown"],
            near["dirs"].as_array().map_or(0, Vec::len)
        );
        assert!(near["error"].is_null(), "{near}");
        let parent = near["parent"]
            .as_str()
            .expect("it has a parent")
            .to_string();
        let up = dirs_through(&standby.sid, &parent, false).await.unwrap();
        assert_eq!(up["path"], parent);
        assert!(matches!(&*BROWSING.lock().await, Some((to, _, 2)) if *to == standby.sid));
        done_browsing();
    }

    #[tokio::test]
    async fn a_session_that_takes_another_key_says_so() {
        use tokio_tungstenite::tungstenite::protocol::CloseFrame;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            ws.close(Some(CloseFrame {
                code: 4000.into(),
                reason: "e2e: wrong key".into(),
            }))
            .await
            .unwrap();
        });
        let request = url.into_client_request().unwrap();
        let keys = Keys::from_psk([7; 32]);
        let ended = say_once(request, keys, json!({ "t": "close" }), None).await;
        assert_eq!(ended, Err("This key doesn't fit that session.".into()));
    }
}
