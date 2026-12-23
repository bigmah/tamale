//! Driving a session on another machine from this terminal, through a tamale-hub.
//!
//! This is what the iPhone app does (`apple/ios.md`): list the key's sessions with
//! `Authorization: Bearer`, then open `<sid>.<hub>/ws`, where tamale starts a Noise handshake
//! and every `/web` message after it travels sealed. Anything unsealed drops the connection,
//! so a hub can't forge a session's output or talk this end into plaintext.
//!
//! A session on this machine is reached without a hub ([`Connection::local`]): over the
//! socket its own page uses, which it opens when asked (as for `tamale web`). A factory
//! talks to its devs here that way (see [`crate::factory`]).

use std::time::Duration;

use anyhow::{Context, anyhow};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};

use crate::config::HubSettings;
use crate::session::Entry;
use crate::web::e2e::{self, Keys};
use crate::web::{Approval, Status, wire};

const TIMEOUT: Duration = Duration::from_secs(20);
const PING: Duration = Duration::from_secs(25);
/// How long the hub, which answers every ping, may say nothing before it counts as gone.
const SILENT_FOR: Duration = Duration::from_secs(75);
const MAX_RETRY: Duration = Duration::from_secs(5);
/// Largest `/web` message taken from a session.
const MAX_MESSAGE: usize = 64 << 20;

/// A session in the hub's list, with its sealed labels opened.
pub use tamale_core::hub::Session as HubSession;

/// The sessions this key can reach, in the hub's order: waiting for approval first. On an
/// isolated machine, only its own. Never a standby, which a machine keeps on the hub to be
/// asked for sessions and isn't one itself: the hub leaves those out unless they're asked
/// for, and one from before it did is told by its label.
pub async fn sessions(hub: &HubSettings) -> Result<Vec<HubSession>, String> {
    let key = hub.key_bytes()?;
    let url = format!("{}/api/sessions", hub.site());
    let response = reqwest::Client::new()
        .get(&url)
        .bearer_auth(tamale_hub_protocol::auth_value(&key))
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Couldn't reach the hub: {}", e.without_url()))?;
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    let listed = tamale_core::hub::read(status, &body, &Keys::from_key(&key))?;
    // An isolated machine keeps to its own (see `isolation`).
    Ok(crate::isolation::seen(listed_here(listed)))
}

/// A hub's list as this machine reads it: without the standbys, and with what this machine
/// runs under the name it went by before (see [`crate::web::this_machine`]) under the one
/// it has now, so its own sessions are told from another machine's by the one name.
fn listed_here(sessions: Vec<HubSession>) -> Vec<HubSession> {
    tamale_core::hub::shown(sessions)
        .into_iter()
        .map(|mut session| {
            session.host = tamale_core::machine::current(std::mem::take(&mut session.host));
            session
        })
        .collect()
}

/// A `/web` message this end acts on.
pub enum Incoming {
    /// The entries from `from` on, replacing what's there.
    Entries {
        from: usize,
        items: Vec<Entry>,
    },
    Status(Box<Status>),
    Approval(Option<Approval>),
    /// Whether the agent has questions waiting for answers.
    Asking(bool),
    /// Where a dev is with its ticket (see [`crate::dev`]).
    Dev(Box<wire::Dev>),
    /// A factory's board (see [`crate::factory`]).
    Factory(Box<wire::Factory>),
    /// The answer to a side question asked with `{"t":"ask"}`, by its id.
    Answer {
        id: String,
        text: String,
        error: bool,
    },
    /// A factory's reply to something asked of its board (`{"t":"factory_op"}`), by the
    /// `seq` it was asked with: what was done, or why it couldn't be.
    Reply {
        seq: u64,
        result: Result<String, String>,
    },
}

fn parse_incoming(text: &str) -> Option<Incoming> {
    let mut message: Value = serde_json::from_str(text).ok()?;
    match message["t"].as_str()? {
        "entries" => {
            let Value::Array(items) = message["items"].take() else {
                return None;
            };
            Some(Incoming::Entries {
                from: message["from"].as_u64()? as usize,
                // An entry of a kind this tamale doesn't know is left out.
                items: items
                    .into_iter()
                    .filter_map(|item| serde_json::from_value::<wire::Entry>(item).ok())
                    .filter_map(wire::into_session)
                    .collect(),
            })
        }
        "status" => Some(Incoming::Status(Box::new(
            serde_json::from_value(message["status"].take()).ok()?,
        ))),
        "approval" => Some(Incoming::Approval(
            serde_json::from_value(message["approval"].take()).ok()?,
        )),
        "question" => Some(Incoming::Asking(!message["question"].is_null())),
        "dev" => Some(Incoming::Dev(Box::new(
            serde_json::from_value(message["dev"].take()).ok()?,
        ))),
        "factory" => Some(Incoming::Factory(Box::new(
            serde_json::from_value(message["factory"].take()).ok()?,
        ))),
        "answer" => Some(Incoming::Answer {
            id: message["id"].as_str()?.to_string(),
            text: message["text"].as_str().unwrap_or("").to_string(),
            error: message["error"].as_bool().unwrap_or(false),
        }),
        "factory_op" => {
            let text = |key: &str| message[key].as_str().unwrap_or("").to_string();
            Some(Incoming::Reply {
                seq: message["seq"].as_u64()?,
                result: if message["ok"].as_bool() == Some(true) {
                    Ok(text("message"))
                } else {
                    Err(text("error"))
                },
            })
        }
        _ => None,
    }
}

/// How a connection is going.
pub enum Event {
    /// Not connected, and why not yet.
    Connecting(Option<String>),
    Live,
    /// Won't retry: the session ended, or the key doesn't fit.
    Stopped(String),
    Message(Incoming),
}

/// A connection to one session, retried until dropped.
pub struct Connection {
    out: mpsc::UnboundedSender<String>,
    task: tokio::task::JoinHandle<()>,
}

impl Connection {
    /// Connects to session `sid` on the hub in `hub`.
    pub fn open(
        hub: &HubSettings,
        sid: &str,
        events: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let key = hub.key_bytes()?;
        Ok(Self::to(
            tamale_core::hub::socket_url(&hub.url, sid),
            format!("Bearer {}", tamale_hub_protocol::auth_value(&key)),
            Keys::from_key(&key),
            sid.to_string(),
            events,
        ))
    }

    fn to(
        url: String,
        auth: String,
        keys: Keys,
        sid: String,
        events: impl Fn(Event) + Send + Sync + 'static,
    ) -> Self {
        let (out, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(url, auth, keys, sid, rx, events));
        Self { out, task }
    }

    /// Connects to session `id` on this machine, which serves its page's socket for it if
    /// it wasn't already. Nothing is sealed: it never leaves the machine, and the address
    /// carries the token only this user's processes can ask for.
    pub fn local(id: u32, events: impl Fn(Event) + Send + Sync + 'static) -> Self {
        let (out, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run_local(id, rx, events));
        Self { out, task }
    }

    pub fn send(&self, message: Value) {
        let _ = self.out.send(message.to_string());
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Ends session `sid` on whichever machine it runs, as `tamale kill` would there: it stays
/// saved. Waits until it has gone.
pub async fn close(hub: &HubSettings, sid: &str) -> Result<(), String> {
    let (tx, events) = mpsc::unbounded_channel();
    let connection = Connection::open(hub, sid, move |event| {
        let _ = tx.send(event);
    })?;
    close_over(connection, events).await
}

async fn close_over(
    connection: Connection,
    mut events: mpsc::UnboundedReceiver<Event>,
) -> Result<(), String> {
    // Goes as soon as the channel is up.
    connection.send(json!({ "t": "close" }));
    let gone = async {
        let mut live = false;
        while let Some(event) = events.recv().await {
            match event {
                Event::Live => live = true,
                // Once it has had the message, the connection ending is the session ending.
                Event::Connecting(_) | Event::Stopped(_) if live => return Ok(()),
                Event::Stopped(why) => return Err(why),
                Event::Connecting(_) | Event::Message(_) => {}
            }
        }
        Err("The connection to it ended.".to_string())
    };
    tokio::time::timeout(TIMEOUT, gone)
        .await
        .unwrap_or_else(|_| Err("It didn't answer in time.".into()))
}

enum Ended {
    Retry(String),
    Stop(String),
}

async fn run(
    url: String,
    auth: String,
    keys: Keys,
    sid: String,
    mut rx: mpsc::UnboundedReceiver<String>,
    events: impl Fn(Event) + Send + Sync,
) {
    let mut failures = 0;
    events(Event::Connecting(None));
    loop {
        let mut went_live = false;
        let ended = connection(&url, &auth, &keys, &sid, &mut rx, &events, &mut went_live).await;
        if went_live {
            failures = 0;
        }
        let why = match ended {
            Ended::Stop(why) => {
                events(Event::Stopped(why));
                return;
            }
            Ended::Retry(why) => why,
        };
        events(Event::Connecting(Some(why)));
        let delay = Duration::from_millis(250 * (1u64 << failures.min(8))).min(MAX_RETRY);
        failures += 1;
        tokio::time::sleep(delay).await;
    }
}

async fn connection(
    url: &str,
    auth: &str,
    keys: &Keys,
    sid: &str,
    rx: &mut mpsc::UnboundedReceiver<String>,
    events: &(impl Fn(Event) + Sync),
    went_live: &mut bool,
) -> Ended {
    let request = url
        .into_client_request()
        .map_err(|e| anyhow!(e))
        .and_then(|mut request| {
            request
                .headers_mut()
                .insert("authorization", auth.parse().context("a bad key")?);
            Ok(request)
        });
    let request = match request {
        Ok(request) => request,
        Err(e) => return Ended::Stop(format!("Can't connect to {url}: {e:#}")),
    };
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE));
    let connect = tokio_tungstenite::connect_async_with_config(request, Some(config), false);
    let mut socket = match tokio::time::timeout(TIMEOUT, connect).await {
        Ok(Ok((socket, _))) => socket,
        Ok(Err(tungstenite::Error::Http(response))) => {
            return match response.status().as_u16() {
                401 => Ended::Stop("The hub doesn't know this key.".into()),
                404 => Ended::Stop("This key doesn't have that session, or it has ended.".into()),
                503 => Ended::Retry("tamale is offline there.".into()),
                429 => Ended::Retry("Too many connections.".into()),
                code => Ended::Retry(format!("The hub answered {code}.")),
            };
        }
        Ok(Err(e)) => return Ended::Retry(format!("Couldn't connect: {e}")),
        Err(_) => return Ended::Retry("Timed out connecting.".into()),
    };
    let mut ping = tokio::time::interval(PING);
    ping.tick().await;
    // A connection that died without a word (this machine slept, or its network changed)
    // would otherwise be waited on for good.
    let mut sleeps = crate::power::Sleeps::new();
    let mut heard = tokio::time::Instant::now();
    let mut handshake: Option<e2e::Handshake> = None;
    let mut channel: Option<e2e::Channel> = None;
    const BROKEN: &str = "The encrypted connection broke.";
    loop {
        tokio::select! {
            frame = socket.next() => {
                heard = tokio::time::Instant::now();
                let text = match frame {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(close))) => {
                        let (code, reason) = close
                            .map(|c| (u16::from(c.code), c.reason.to_string()))
                            .unwrap_or((0, String::new()));
                        return if code == 4000 {
                            Ended::Stop(explain(&reason))
                        } else {
                            Ended::Retry("The connection dropped.".into())
                        };
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Ended::Retry(format!("The connection dropped: {e}")),
                    None => return Ended::Retry("The connection dropped.".into()),
                };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                    return Ended::Retry(BROKEN.into());
                };
                let field = |name: &str| frame[name].as_str().unwrap_or("");
                match field("t") {
                    "hs0" if handshake.is_none() && channel.is_none() => {
                        let started = e2e::decode(field("n"))
                            .and_then(|nonce| keys.initiate(sid, &nonce, br#"{"v":1}"#).ok());
                        let Some((hs, hs1)) = started else {
                            return Ended::Retry(BROKEN.into());
                        };
                        handshake = Some(hs);
                        let hello = json!({ "t": "hs1", "m": hs1 }).to_string();
                        if socket.send(Message::text(hello)).await.is_err() {
                            return Ended::Retry("The connection dropped.".into());
                        }
                    }
                    "hs2" if handshake.is_some() => {
                        let Some(Ok(mut opened)) = handshake.take().map(|hs| hs.finish(field("m"))) else {
                            return Ended::Retry(BROKEN.into());
                        };
                        // Says replies shouldn't be written for the web UI (see `web::handle`).
                        let hello = json!({ "t": "terminal" }).to_string();
                        if send_sealed(&mut socket, &mut opened, &hello).await.is_err() {
                            return Ended::Retry("The connection dropped.".into());
                        }
                        channel = Some(opened);
                        *went_live = true;
                        events(Event::Live);
                    }
                    "box" if channel.is_some() => {
                        let opened = channel.as_mut().map(|c| c.open(field("m"), MAX_MESSAGE));
                        match opened {
                            Some(Ok(Some(message))) => {
                                if let Some(incoming) = parse_incoming(&message) {
                                    events(Event::Message(incoming));
                                }
                            }
                            Some(Ok(None)) => {}
                            _ => return Ended::Retry(BROKEN.into()),
                        }
                    }
                    // Plaintext, or a step out of order: nothing a session of ours sends.
                    _ => return Ended::Retry(BROKEN.into()),
                }
            }
            Some(message) = rx.recv(), if channel.is_some() => {
                let Some(opened) = &mut channel else { continue };
                if send_sealed(&mut socket, opened, &message).await.is_err() {
                    return Ended::Retry("The connection dropped.".into());
                }
            }
            _ = sleeps.woke() => return Ended::Retry("This machine was asleep.".into()),
            _ = ping.tick() => {
                if heard.elapsed() > SILENT_FOR {
                    return Ended::Retry("The hub stopped answering.".into());
                }
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    return Ended::Retry("The connection dropped.".into());
                }
            }
        }
    }
}

/// A local session's socket and the origin its page has, from the page's address
/// (`http://127.0.0.1:53124/?t=…`, as `tamale web` prints it).
fn local_socket(page: &str) -> Option<(String, String)> {
    let rest = page.strip_prefix("http://")?;
    let (host, query) = rest.split_once("/?")?;
    let token = query.split('&').find_map(|pair| pair.strip_prefix("t="))?;
    (!host.is_empty() && !token.is_empty()).then(|| {
        (
            format!("ws://{host}/ws?t={token}"),
            format!("http://{host}"),
        )
    })
}

async fn run_local(
    id: u32,
    mut rx: mpsc::UnboundedReceiver<String>,
    events: impl Fn(Event) + Send + Sync,
) {
    let mut failures = 0;
    events(Event::Connecting(None));
    loop {
        let mut went_live = false;
        let ended = local_connection(id, &mut rx, &events, &mut went_live).await;
        if went_live {
            failures = 0;
        }
        let why = match ended {
            Ended::Stop(why) => {
                events(Event::Stopped(why));
                return;
            }
            Ended::Retry(why) => why,
        };
        events(Event::Connecting(Some(why)));
        let delay = Duration::from_millis(250 * (1u64 << failures.min(8))).min(MAX_RETRY);
        failures += 1;
        tokio::time::sleep(delay).await;
    }
}

async fn local_connection(
    id: u32,
    rx: &mut mpsc::UnboundedReceiver<String>,
    events: &(impl Fn(Event) + Sync),
    went_live: &mut bool,
) -> Ended {
    // Asked each time: a session that stopped serving its page serves it again at another
    // address.
    let page = match crate::background::client::web_address(id).await {
        Ok(page) => page,
        Err(_) if crate::background::status_of(id).is_none() => {
            return Ended::Stop("That session has ended.".into());
        }
        Err(e) => return Ended::Retry(format!("{e:#}")),
    };
    let Some((url, origin)) = local_socket(&page) else {
        return Ended::Stop(format!(
            "It answered with an address that doesn't read: {page}"
        ));
    };
    let request = url
        .as_str()
        .into_client_request()
        .map_err(|e| anyhow!(e))
        .and_then(|mut request| {
            request
                .headers_mut()
                .insert("origin", origin.parse().context("a bad address")?);
            Ok(request)
        });
    let request = match request {
        Ok(request) => request,
        Err(e) => return Ended::Stop(format!("Can't connect to it: {e:#}")),
    };
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE));
    let connect = tokio_tungstenite::connect_async_with_config(request, Some(config), false);
    let mut socket = match tokio::time::timeout(TIMEOUT, connect).await {
        Ok(Ok((socket, _))) => socket,
        Ok(Err(e)) => return Ended::Retry(format!("Couldn't connect: {e}")),
        Err(_) => return Ended::Retry("Timed out connecting.".into()),
    };
    // Says replies shouldn't be written for the web UI (see `web::handle`).
    let hello = json!({ "t": "terminal" }).to_string();
    if socket.send(Message::text(hello)).await.is_err() {
        return Ended::Retry("The connection dropped.".into());
    }
    *went_live = true;
    events(Event::Live);
    let mut ping = tokio::time::interval(PING);
    ping.tick().await;
    loop {
        tokio::select! {
            frame = socket.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    if let Some(incoming) = parse_incoming(&text) {
                        events(Event::Message(incoming));
                    }
                }
                Some(Ok(Message::Close(close))) => {
                    let stopped = close.as_ref().is_some_and(|c| u16::from(c.code) == 4000);
                    let reason = close.map(|c| c.reason.to_string()).unwrap_or_default();
                    return if stopped && crate::background::status_of(id).is_none() {
                        Ended::Stop(explain(&reason))
                    } else {
                        // It stopped serving its page (`/web off`), which it does again
                        // when asked.
                        Ended::Retry("The connection dropped.".into())
                    };
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Ended::Retry(format!("The connection dropped: {e}")),
                None => return Ended::Retry("The connection dropped.".into()),
            },
            Some(message) = rx.recv() => {
                if socket.send(Message::text(message)).await.is_err() {
                    return Ended::Retry("The connection dropped.".into());
                }
            }
            _ = ping.tick() => {
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    return Ended::Retry("The connection dropped.".into());
                }
            }
        }
    }
}

async fn send_sealed<S>(socket: &mut S, channel: &mut e2e::Channel, message: &str) -> Result<(), ()>
where
    S: futures::Sink<Message> + Unpin,
{
    for sealed in channel.seal(message).map_err(|_| ())? {
        let frame = json!({ "t": "box", "m": sealed }).to_string();
        // On a connection that's dead a send can wait for as long as an answer.
        tokio::time::timeout(TIMEOUT, socket.send(Message::text(frame)))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
    }
    Ok(())
}

/// Why a session closed the connection, in words for this screen.
fn explain(reason: &str) -> String {
    match reason {
        "" => "That session stopped serving.".into(),
        "e2e: wrong key" => "This key doesn't fit that session.".into(),
        _ => reason.strip_prefix("e2e: ").unwrap_or(reason).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio_tungstenite::accept_async;

    fn keys() -> Keys {
        Keys::from_psk([7; 32])
    }

    #[test]
    fn entries_read_as_the_transcript_expects_with_artifacts_back_in_place() {
        let message = json!({ "t": "entries", "from": 3, "items": [
            { "kind": "user", "text": "hi" },
            { "kind": "assistant", "html": "<p>ignored</p>", "md": "Done.\n\n<!-- artifact 0 -->\n\n",
              "artifacts": [{ "title": "Sync flow", "done": true }] },
            { "kind": "tool", "name": "bash", "summary": "ls", "description": "List",
              "output": "a", "error": true },
            { "kind": "future" },
        ]});
        let Some(Incoming::Entries { from, items }) = parse_incoming(&message.to_string()) else {
            panic!("not entries");
        };
        assert_eq!((from, items.len()), (3, 3));
        let Entry::Assistant(text) = &items[1] else {
            panic!()
        };
        assert!(
            text.contains("```openui\ntitle = \"Sync flow\"\n```"),
            "{text}"
        );
        assert!(matches!(&items[2], Entry::Tool { output: Some((o, true)), .. } if o == "a"));
        assert!(matches!(
            parse_incoming(r#"{"t":"approval","approval":null}"#),
            Some(Incoming::Approval(None))
        ));
    }

    #[test]
    fn a_devs_ticket_and_the_agents_questions_read_too() {
        let dev = json!({ "t": "dev", "dev": { "ticket": "T-3", "phase": "review", "round": 2 } });
        let Some(Incoming::Dev(dev)) = parse_incoming(&dev.to_string()) else {
            panic!("not a dev's ticket");
        };
        assert_eq!(
            (dev.ticket.as_str(), dev.phase.as_str(), dev.round),
            ("T-3", "review", 2)
        );
        let asking =
            json!({ "t": "question", "question": { "description": "d", "questions": [] } });
        assert!(matches!(
            parse_incoming(&asking.to_string()),
            Some(Incoming::Asking(true))
        ));
        assert!(matches!(
            parse_incoming(r#"{"t":"question","question":null}"#),
            Some(Incoming::Asking(false))
        ));
    }

    #[test]
    fn a_factorys_board_reads_too() {
        let board = json!({ "t": "factory", "factory": {
            "host": "laptop",
            "tickets": [{ "id": "T-2", "title": "Rate limits", "status": "review", "later": 1 }],
            "devs": [{ "id": "dev-1", "state": "idle" }],
        }});
        let Some(Incoming::Factory(board)) = parse_incoming(&board.to_string()) else {
            panic!("not a board");
        };
        assert_eq!(board.host, "laptop");
        assert_eq!(
            (
                board.tickets[0].id.as_str(),
                board.tickets[0].status.as_str()
            ),
            ("T-2", "review")
        );
        assert_eq!(board.devs[0].id, "dev-1");
    }

    #[test]
    fn a_session_on_this_machine_is_reached_at_its_pages_socket() {
        assert_eq!(
            local_socket("http://127.0.0.1:53124/?t=abc123"),
            Some((
                "ws://127.0.0.1:53124/ws?t=abc123".to_string(),
                "http://127.0.0.1:53124".to_string()
            ))
        );
        // A hub's address, or one without its token, isn't one.
        assert_eq!(local_socket("https://ab12.tamale-hub.com/"), None);
        assert_eq!(local_socket("http://127.0.0.1:53124/"), None);
    }

    /// A stand-in for the hub and the session behind it, doing the session's side.
    async fn listen() -> (String, tokio::net::TcpListener) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        (
            format!("ws://{}/ws", listener.local_addr().unwrap()),
            listener,
        )
    }

    fn collect() -> (
        impl Fn(Event) + Send + Sync + 'static,
        mpsc::UnboundedReceiver<Event>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            move |event| {
                let _ = tx.send(event);
            },
            rx,
        )
    }

    #[tokio::test]
    async fn drives_a_session_over_the_encrypted_channel() {
        use base64::Engine;
        let (url, listener) = listen().await;
        let session = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let nonce = [9u8; 16];
            let n = base64::engine::general_purpose::STANDARD.encode(nonce);
            ws.send(Message::text(json!({ "t": "hs0", "n": n }).to_string()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(hs1))) = ws.next().await else {
                panic!()
            };
            let hs1: Value = serde_json::from_str(&hs1).unwrap();
            let (mut channel, hs2) = keys()
                .respond("ab", &nonce, hs1["m"].as_str().unwrap())
                .unwrap();
            ws.send(Message::text(json!({ "t": "hs2", "m": hs2 }).to_string()))
                .await
                .unwrap();
            let mut received = Vec::new();
            for _ in 0..2 {
                let Some(Ok(Message::Text(frame))) = ws.next().await else {
                    panic!()
                };
                let frame: Value = serde_json::from_str(&frame).unwrap();
                received.push(
                    channel
                        .open(frame["m"].as_str().unwrap(), 1 << 20)
                        .unwrap()
                        .unwrap(),
                );
            }
            let status = json!({ "t": "status", "status": { "model": "m", "running": true } });
            for m in channel.seal(&status.to_string()).unwrap() {
                ws.send(Message::text(json!({ "t": "box", "m": m }).to_string()))
                    .await
                    .unwrap();
            }
            ws.close(Some(tungstenite::protocol::CloseFrame {
                code: 4000.into(),
                reason: "e2e: wrong key".into(),
            }))
            .await
            .unwrap();
            received
        });
        let (events, mut rx) = collect();
        let connection = Connection::to(url, "Bearer x".into(), keys(), "ab".into(), events);
        connection.send(json!({ "t": "send", "text": "hello" }));

        assert!(matches!(rx.recv().await, Some(Event::Connecting(None))));
        assert!(matches!(rx.recv().await, Some(Event::Live)));
        match rx.recv().await {
            Some(Event::Message(Incoming::Status(status))) => {
                assert!(status.running);
                assert_eq!(status.model, "m");
            }
            _ => panic!("no status"),
        }
        assert!(
            matches!(rx.recv().await, Some(Event::Stopped(why)) if why.contains("doesn't fit"))
        );
        let received = session.await.unwrap();
        assert!(
            received[0].contains("terminal"),
            "says what it is first: {received:?}"
        );
        assert!(received[1].contains("hello"), "{received:?}");
    }

    #[tokio::test]
    async fn closing_asks_the_session_to_end_and_waits_for_it_to_go() {
        use base64::Engine;
        let (url, listener) = listen().await;
        let session = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let nonce = [3u8; 16];
            let n = base64::engine::general_purpose::STANDARD.encode(nonce);
            ws.send(Message::text(json!({ "t": "hs0", "n": n }).to_string()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(hs1))) = ws.next().await else {
                panic!()
            };
            let hs1: Value = serde_json::from_str(&hs1).unwrap();
            let (mut channel, hs2) = keys()
                .respond("ab", &nonce, hs1["m"].as_str().unwrap())
                .unwrap();
            ws.send(Message::text(json!({ "t": "hs2", "m": hs2 }).to_string()))
                .await
                .unwrap();
            let mut received = Vec::new();
            for _ in 0..2 {
                let Some(Ok(Message::Text(frame))) = ws.next().await else {
                    panic!()
                };
                let frame: Value = serde_json::from_str(&frame).unwrap();
                received.push(
                    channel
                        .open(frame["m"].as_str().unwrap(), 1 << 20)
                        .unwrap()
                        .unwrap(),
                );
            }
            // What the hub does when tamale says it has ended.
            ws.close(Some(tungstenite::protocol::CloseFrame {
                code: 4000.into(),
                reason: "This session ended.".into(),
            }))
            .await
            .unwrap();
            received
        });
        let (tx, events) = mpsc::unbounded_channel();
        let connection =
            Connection::to(url, "Bearer x".into(), keys(), "ab".into(), move |event| {
                let _ = tx.send(event);
            });
        assert_eq!(close_over(connection, events).await, Ok(()));
        let received = session.await.unwrap();
        assert_eq!(received[1], r#"{"t":"close"}"#);
    }

    #[tokio::test]
    async fn closing_a_session_that_isnt_there_says_why() {
        let (tx, events) = mpsc::unbounded_channel();
        tx.send(Event::Connecting(None)).unwrap();
        tx.send(Event::Stopped(
            "This key doesn't have that session, or it has ended.".into(),
        ))
        .unwrap();
        let (url, _listener) = listen().await;
        let connection = Connection::to(url, "Bearer x".into(), keys(), "ab".into(), |_| {});
        let result = close_over(connection, events).await;
        assert!(result.is_err_and(|why| why.contains("ended")));
    }

    #[tokio::test]
    async fn plaintext_from_the_hub_never_reaches_the_screen() {
        let (url, listener) = listen().await;
        let accepted = Arc::new(Mutex::new(0));
        let count = accepted.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = accept_async(stream).await.unwrap();
                *count.lock().unwrap() += 1;
                let forged = json!({ "t": "status", "status": { "model": "forged" } });
                let _ = ws.send(Message::text(forged.to_string())).await;
                let _ = ws.next().await;
            }
        });
        let (events, mut rx) = collect();
        let _connection = Connection::to(url, "Bearer x".into(), keys(), "ab".into(), events);
        assert!(matches!(rx.recv().await, Some(Event::Connecting(None))));
        match rx.recv().await {
            Some(Event::Connecting(Some(why))) => assert!(why.contains("encrypted"), "{why}"),
            _ => panic!("expected to drop the connection"),
        }
        assert_eq!(*accepted.lock().unwrap(), 1);
    }
}
