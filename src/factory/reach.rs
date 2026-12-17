//! Reaching the devs: one connection to each dev on the board, kept for as long as it's
//! there, and a look every few seconds at which dev sessions are running that aren't.
//!
//! A dev on this machine is reached directly, over the socket its own page uses (see
//! [`Connection::local`]), which needs no hub. One on another machine is reached through
//! the hub, sealed end to end, as the chef reaches sessions. A dev that's started again is
//! another session: one here is found again by its conversation, if it kept that, or else
//! by the directory it's in.

use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::sync::mpsc;

use super::{Board, DevEntry, Found, Heard, Line, Shop};
use crate::background;
use crate::remote::{self, Connection, Event, Incoming};

/// How long before looking again for a dev that isn't running, or that ended.
const RETRY: Duration = Duration::from_secs(5);
/// How often to look for dev sessions that aren't on the board.
const LOOK: Duration = Duration::from_secs(8);
/// How long the hub gets to list its sessions.
const HUB_TIMEOUT: Duration = Duration::from_secs(8);

/// Why a dev can't be reached for now.
struct Away {
    why: String,
    /// It's this machine's, and isn't running: the factory can start it again.
    stopped: bool,
}

impl From<String> for Away {
    fn from(why: String) -> Self {
        Away {
            why,
            stopped: false,
        }
    }
}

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
                Err(away) => {
                    shop.offline(&id, away);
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
                    shop.offline(&id, why.into());
                    drop(shop);
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
            }
        }
        while let Some(event) = events.recv().await {
            let Some(shop) = shop.upgrade() else { return };
            let stopped = matches!(event, Event::Stopped(_));
            if let Some(event) = heard(event) {
                shop.heard(&id, event);
            }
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

/// The session of `entry` among this machine's (`sessions`), if it's running here: the one
/// the board has for it; or, if it was started again, the one with its conversation
/// (`tamale dev -c` keeps it); or failing that a dev in its directory that isn't another of
/// the board's, since a dev that cleared its conversation comes back with a new one.
fn here<'a>(
    board: &Board,
    entry: &DevEntry,
    sessions: &'a [background::Status],
) -> Option<&'a background::Status> {
    let own = crate::web::sid();
    let devs = || sessions.iter().filter(|s| s.dev && s.sid != own);
    let anothers = |s: &background::Status| {
        let mut others = board.devs.iter().filter(|d| d.id != entry.id);
        others.any(|d| !d.sid.is_empty() && d.sid == s.sid)
    };
    sessions
        .iter()
        .find(|s| !entry.sid.is_empty() && s.sid == entry.sid)
        .or_else(|| {
            devs().find(|s| !entry.session_id.is_empty() && s.session_id == entry.session_id)
        })
        .or_else(|| {
            let this_machine = crate::web::this_machine(&entry.host);
            devs().find(|s| this_machine && super::tilde(&s.cwd) == entry.cwd && !anothers(s))
        })
}

/// Whether the dev of `entry` is running on this machine.
pub(super) fn running(shop: &Shop, entry: &DevEntry) -> bool {
    let sessions = background::list();
    let state = shop.state.lock().unwrap();
    here(&state.board, entry, &sessions).is_some()
}

/// Where dev `id` is now. `Ok(None)` once it's off the board, and `Err` says why it can't be
/// reached for now.
fn find(shop: &Arc<Shop>, id: &str) -> Result<Option<Target>, Away> {
    let sessions = background::list();
    let mut state = shop.state.lock().unwrap();
    let Some(entry) = state.board.devs.iter().find(|d| d.id == id).cloned() else {
        return Ok(None);
    };
    if let Some(session) = here(&state.board, &entry, &sessions) {
        // Which session it is now, and which conversation: what finds it the next time.
        let moved = entry.sid != session.sid
            || (!session.session_id.is_empty() && entry.session_id != session.session_id);
        if moved {
            if let Some(entry) = state.board.devs.iter_mut().find(|d| d.id == id) {
                entry.sid = session.sid.clone();
                if !session.session_id.is_empty() {
                    entry.session_id = session.session_id.clone();
                }
            }
            state.available.retain(|found| found.sid != session.sid);
            shop.commit(&mut state);
        }
        return Ok(Some(Target::Here(session.id)));
    }
    // Not among this machine's background sessions. One the hub lists is reached there,
    // whatever its machine is called: another machine may share this one's name, and a dev
    // kept to its terminal here (`--foreground`) is only on the hub.
    let this_machine = crate::web::this_machine(&entry.host);
    let on_hub = state.on_hub.contains(&entry.sid);
    drop(state);
    if this_machine && !on_hub {
        return Err(Away {
            why: "It isn't running. Start gets it going again, where it was.".into(),
            stopped: true,
        });
    }
    if !this_machine && crate::isolation::on() {
        return Err(format!(
            "It runs on {}, and this machine is isolated: it doesn't reach your other machines.",
            entry.host
        )
        .into());
    }
    match shop.hub.key_bytes() {
        Ok(_) if !entry.sid.is_empty() => Ok(Some(Target::Hub(entry.sid))),
        Ok(_) => Err("Its session isn't known.".to_string().into()),
        Err(problem) => Err(format!(
            "It runs on {}, which is reached through the hub: {problem}",
            entry.host
        )
        .into()),
    }
}

/// Looks for dev sessions that are running on this machine and aren't on the board. A
/// factory is its machine's: the devs on the user's other machines are for the factories
/// there, and aren't offered here. With a hub key the hub is still asked what it lists: a
/// dev kept to its terminal here is only there, and so is one of the board's that runs on
/// another machine (taken on before factories kept to their own), which is reached through
/// it.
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
                    if offered(&s, own, &host) && !known {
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
    // Only the board's devs on other machines need the hub: with none, it's no one's
    // problem that it can't be asked.
    if !state.board.devs.iter().any(|d| d.host != host) {
        problem = None;
    }
    // A dev's conversation changes when it clears it, as it does once a ticket has shipped:
    // the board keeps up, so the dev is found by it if it's started again.
    let mut moved = false;
    for f in found.iter().filter(|f| f.here && !f.session_id.is_empty()) {
        if let Some(entry) = state.board.devs.iter_mut().find(|d| d.sid == f.sid)
            && entry.session_id != f.session_id
        {
            entry.session_id = f.session_id.clone();
            moved = true;
        }
    }
    if moved {
        shop.commit(&mut state);
    }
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

/// Whether a dev session the hub lists is one to offer the board: one that can be reached,
/// on this machine (`host`), which tamale doesn't list itself (it's kept to its terminal).
/// One on another machine is that machine's factory's.
fn offered(session: &remote::HubSession, own: &str, host: &str) -> bool {
    session.dev && session.online && session.e2e && session.sid != own && session.host == host
}

impl Shop {
    /// Dev `id` can't be reached for now, and why.
    fn offline(&self, id: &str, away: Away) {
        let mut state = self.state.lock().unwrap();
        let live = state.live.entry(id.to_string()).or_default();
        if live.online
            || live.stopped != away.stopped
            || live.problem.as_deref() != Some(away.why.as_str())
        {
            live.online = false;
            live.stopped = away.stopped;
            live.problem = Some(away.why);
            drop(state);
            self.changed();
        }
    }
}

/// A connection's event, as the shop hears it, if it's one the shop listens for.
fn heard(event: Event) -> Option<Heard> {
    Some(match event {
        Event::Connecting(why) => Heard::Connecting(why),
        Event::Live => Heard::Live,
        Event::Stopped(why) => Heard::Stopped(why),
        Event::Message(Incoming::Entries { from, items }) => Heard::Entries { from, items },
        Event::Message(Incoming::Status(status)) => Heard::Status(status),
        Event::Message(Incoming::Approval(approval)) => Heard::Approval(approval.is_some()),
        Event::Message(Incoming::Asking(asking)) => Heard::Asking(asking),
        Event::Message(Incoming::Dev(dev)) => Heard::Dev(dev),
        Event::Message(Incoming::Answer { id, text, error }) => Heard::Answer { id, text, error },
        // Only what asks a factory's board for something hears its replies, and a dev has
        // no board.
        Event::Message(Incoming::Reply { .. } | Incoming::Factory(_)) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: u32, sid: &str, conversation: &str, cwd: &str) -> background::Status {
        background::Status {
            id,
            cwd: cwd.into(),
            session_id: conversation.into(),
            title: String::new(),
            state: background::State::Idle,
            attached: false,
            since: 0,
            sid: sid.into(),
            chef: false,
            dev: true,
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
    fn only_this_machines_devs_are_offered_the_board() {
        let listed = |host: &str| remote::HubSession {
            sid: "aaaa".into(),
            host: host.into(),
            dev: true,
            online: true,
            e2e: true,
            ..remote::HubSession::default()
        };
        // One kept to its terminal here, which only the hub lists.
        assert!(offered(&listed("studio"), "ffff", "studio"));
        // One on another machine is that machine's factory's, however reachable.
        assert!(!offered(&listed("laptop"), "ffff", "studio"));
        // And never the factory itself, one that's gone, or one that isn't a dev.
        assert!(!offered(&listed("studio"), "aaaa", "studio"));
        for not in [
            remote::HubSession {
                online: false,
                ..listed("studio")
            },
            remote::HubSession {
                e2e: false,
                ..listed("studio")
            },
            remote::HubSession {
                dev: false,
                ..listed("studio")
            },
        ] {
            assert!(!offered(&not, "ffff", "studio"));
        }
    }

    #[test]
    fn a_dev_is_found_again_by_its_session_its_conversation_or_its_directory() {
        let mut board = Board::default();
        let host = crate::web::hostname();
        let mut add = |sid: &str, conversation: &str, cwd: &str| {
            board
                .add_dev(DevEntry {
                    sid: sid.into(),
                    session_id: conversation.into(),
                    host: host.clone(),
                    cwd: cwd.into(),
                    ..DevEntry::default()
                })
                .clone()
        };
        let api = add("aaaa", "c1", "/srv/api");
        let web = add("bbbb", "c2", "/srv/web");
        let found = |entry: &DevEntry, sessions: &[background::Status]| {
            here(&board, entry, sessions).map(|s| s.id)
        };
        // As the board has it.
        let running = [session(1, "aaaa", "c9", "/srv/api")];
        assert_eq!(found(&api, &running), Some(1));
        assert_eq!(found(&web, &running), None);
        // Started again with its conversation, wherever that was.
        let again = [session(2, "cccc", "c1", "/elsewhere")];
        assert_eq!(found(&api, &again), Some(2));
        // Started again after it cleared its conversation: the dev in its directory, unless
        // that's another of the board's, or isn't a dev at all.
        let fresh = [session(3, "dddd", "c7", "/srv/api")];
        assert_eq!(found(&api, &fresh), Some(3));
        assert_eq!(found(&web, &fresh), None);
        let taken = [session(4, "bbbb", "c2", "/srv/api")];
        assert_eq!(found(&api, &taken), None);
        let mut plain = session(5, "eeee", "c8", "/srv/api");
        plain.dev = false;
        assert_eq!(found(&api, &[plain]), None);
        // One on another machine isn't looked for among this machine's.
        let mut away = api.clone();
        away.host = "another-machine".into();
        assert_eq!(found(&away, &fresh), None);
    }
}
