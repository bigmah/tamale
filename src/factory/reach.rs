//! Reaching the devs: one connection to each dev on the board, kept for as long as it's
//! there, and a look every few seconds at which dev sessions are running that aren't.
//!
//! A dev on this machine is reached directly, over the socket its own page uses (see
//! [`Connection::local`]), which needs no hub. One on another machine is reached through
//! the hub, sealed end to end, as the chef reaches sessions. A dev that's started again is
//! another session: one here is found again by its conversation, which it kept.

use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::sync::mpsc;

use super::{Found, Heard, Line, Shop};
use crate::background;
use crate::remote::{self, Connection, Event, Incoming};

/// How long before looking again for a dev that isn't running, or that ended.
const RETRY: Duration = Duration::from_secs(5);
/// How often to look for dev sessions that aren't on the board.
const LOOK: Duration = Duration::from_secs(8);
/// How long the hub gets to list its sessions.
const HUB_TIMEOUT: Duration = Duration::from_secs(8);

/// Where a dev can be reached.
enum Target {
    /// On this machine, by its server's id.
    Here(u32),
    /// Through the hub, by its session's id there.
    Hub(String),
}

/// Starts watching every dev on the board, and looking for ones that could join it.
pub(super) fn start(shop: &Arc<Shop>) {
    let ids: Vec<String> = {
        let state = shop.state.lock().unwrap();
        state.board.devs.iter().map(|d| d.id.clone()).collect()
    };
    for id in ids {
        watch(shop, &id);
    }
    let weak = Arc::downgrade(shop);
    tokio::spawn(async move {
        let mut every = tokio::time::interval(LOOK);
        loop {
            every.tick().await;
            let Some(shop) = weak.upgrade() else { return };
            look(&shop).await;
        }
    });
}

/// Keeps a connection to dev `id` until it's taken off the board.
pub(super) fn watch(shop: &Arc<Shop>, id: &str) {
    let weak = Arc::downgrade(shop);
    let dev = id.to_string();
    let watcher = tokio::spawn(async move { watching(weak, dev).await });
    let mut state = shop.state.lock().unwrap();
    state.live.entry(id.to_string()).or_default();
    if let Some(old) = state.watchers.insert(id.to_string(), watcher) {
        old.abort();
    }
}

async fn watching(shop: Weak<Shop>, id: String) {
    loop {
        let target = {
            let Some(shop) = shop.upgrade() else { return };
            match find(&shop, &id) {
                Ok(Some(target)) => target,
                // Off the board.
                Ok(None) => return,
                Err(why) => {
                    shop.offline(&id, why);
                    drop(shop);
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
            }
        };
        let (tx, mut events) = mpsc::unbounded_channel();
        let on_event = move |event| {
            let _ = tx.send(event);
        };
        {
            let Some(shop) = shop.upgrade() else { return };
            let here = matches!(target, Target::Here(_));
            let connection = match &target {
                Target::Here(server) => Ok(Connection::local(*server, on_event)),
                Target::Hub(sid) => Connection::open(&shop.hub, sid, on_event),
            };
            match connection {
                Ok(connection) => {
                    // The connection lasts as long as the line that sends over it.
                    let line: Line = Arc::new(move |message| connection.send(message));
                    let mut state = shop.state.lock().unwrap();
                    state.lines.insert(id.clone(), line);
                    state.live.entry(id.clone()).or_default().here = here;
                }
                Err(why) => {
                    shop.offline(&id, why);
                    drop(shop);
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
            }
        }
        while let Some(event) = events.recv().await {
            let Some(shop) = shop.upgrade() else { return };
            let stopped = matches!(event, Event::Stopped(_));
            shop.heard(&id, heard(event));
            if stopped {
                break;
            }
        }
        {
            let Some(shop) = shop.upgrade() else { return };
            shop.state.lock().unwrap().lines.remove(&id);
        }
        // It ended, or was started again as another session: look for it afresh.
        tokio::time::sleep(RETRY).await;
    }
}

/// Where dev `id` is now. `Ok(None)` once it's off the board, and `Err` says why it can't be
/// reached for now.
fn find(shop: &Arc<Shop>, id: &str) -> Result<Option<Target>, String> {
    let Some(entry) = shop
        .state
        .lock()
        .unwrap()
        .board
        .devs
        .iter()
        .find(|d| d.id == id)
        .cloned()
    else {
        return Ok(None);
    };
    let here = background::list();
    if let Some(session) = here
        .iter()
        .find(|s| !entry.sid.is_empty() && s.sid == entry.sid)
    {
        // Which conversation it is, once its listing says: what finds it again if it's
        // started again.
        if entry.session_id.is_empty() && !session.session_id.is_empty() {
            let mut state = shop.state.lock().unwrap();
            if let Some(entry) = state.board.devs.iter_mut().find(|d| d.id == id) {
                entry.session_id = session.session_id.clone();
            }
            shop.commit(&state);
        }
        return Ok(Some(Target::Here(session.id)));
    }
    // Started again (`tamale dev -c`): the same conversation in another session.
    let again = here
        .iter()
        .find(|s| s.dev && !entry.session_id.is_empty() && s.session_id == entry.session_id);
    if let Some(session) = again {
        let mut state = shop.state.lock().unwrap();
        if let Some(entry) = state.board.devs.iter_mut().find(|d| d.id == id) {
            entry.sid = session.sid.clone();
        }
        shop.commit(&state);
        return Ok(Some(Target::Here(session.id)));
    }
    // Not among this machine's background sessions. One the hub lists is reached there,
    // whatever its machine is called: another machine may share this one's name, and a dev
    // kept to its terminal here (`--foreground`) is only on the hub.
    let this_machine = entry.host == crate::web::hostname();
    let on_hub = shop.state.lock().unwrap().on_hub.contains(&entry.sid);
    if this_machine && !on_hub {
        return Err(format!(
            "It isn't running. `tamale dev -c` in {} starts it again.",
            entry.cwd
        ));
    }
    match shop.hub.key_bytes() {
        Ok(_) if !entry.sid.is_empty() => Ok(Some(Target::Hub(entry.sid))),
        Ok(_) => Err("Its session isn't known.".into()),
        Err(problem) => Err(format!(
            "It runs on {}, which is reached through the hub: {problem}",
            entry.host
        )),
    }
}

/// Looks for dev sessions that are running and aren't on the board: this machine's, and
/// with a hub key those on the user's other machines.
async fn look(shop: &Arc<Shop>) {
    let own = crate::web::sid();
    let host = crate::web::hostname();
    let mut found: Vec<Found> = background::list()
        .into_iter()
        .filter(|s| s.dev && s.sid != own)
        .map(|s| Found {
            sid: s.sid,
            session_id: s.session_id,
            host: host.clone(),
            cwd: super::tilde(&s.cwd),
            model: String::new(),
            state: match s.state {
                background::State::Running => "working",
                background::State::NeedsApproval => "approval",
                background::State::Idle => "idle",
            },
            here: true,
        })
        .collect();
    let mut problem = None;
    let mut on_hub = std::collections::HashSet::new();
    if shop.hub.key_bytes().is_ok() {
        match tokio::time::timeout(HUB_TIMEOUT, remote::sessions(&shop.hub)).await {
            Ok(Ok(sessions)) => {
                for s in sessions {
                    if s.online && s.e2e {
                        on_hub.insert(s.sid.clone());
                    }
                    let known = found.iter().any(|f| f.sid == s.sid);
                    if s.dev && s.online && s.e2e && s.sid != own && !known {
                        found.push(Found {
                            sid: s.sid,
                            session_id: String::new(),
                            host: s.host,
                            cwd: s.cwd,
                            model: s.model,
                            state: if s.approval {
                                "approval"
                            } else if s.busy {
                                "working"
                            } else {
                                "idle"
                            },
                            here: false,
                        });
                    }
                }
            }
            Ok(Err(why)) => problem = Some(why),
            Err(_) => problem = Some("The hub didn't answer in time.".into()),
        }
    }
    let mut state = shop.state.lock().unwrap();
    let on_board =
        |f: &Found| {
            state.board.devs.iter().any(|d| {
                d.sid == f.sid || (!f.session_id.is_empty() && d.session_id == f.session_id)
            })
        };
    found.retain(|f| !on_board(f));
    state.on_hub = on_hub;
    if state.available != found || state.problem != problem {
        state.available = found;
        state.problem = problem;
        drop(state);
        shop.changed();
    }
}

impl Shop {
    /// Dev `id` can't be reached for now, and why.
    fn offline(&self, id: &str, why: String) {
        let mut state = self.state.lock().unwrap();
        let live = state.live.entry(id.to_string()).or_default();
        if live.online || live.problem.as_deref() != Some(why.as_str()) {
            live.online = false;
            live.problem = Some(why);
            drop(state);
            self.changed();
        }
    }
}

/// A connection's event, as the shop hears it.
fn heard(event: Event) -> Heard {
    match event {
        Event::Connecting(why) => Heard::Connecting(why),
        Event::Live => Heard::Live,
        Event::Stopped(why) => Heard::Stopped(why),
        Event::Message(Incoming::Entries { from, items }) => Heard::Entries { from, items },
        Event::Message(Incoming::Status(status)) => Heard::Status(status),
        Event::Message(Incoming::Approval(approval)) => Heard::Approval(approval.is_some()),
        Event::Message(Incoming::Asking(asking)) => Heard::Asking(asking),
        Event::Message(Incoming::Dev(dev)) => Heard::Dev(dev),
        Event::Message(Incoming::Answer { id, text, error }) => Heard::Answer { id, text, error },
    }
}
