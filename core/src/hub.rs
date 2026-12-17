//! A key's sessions as a tamale-hub lists them (`GET /api/sessions`, with the key's auth
//! value as a bearer), and where each of them is. tamale's `/sessions` reads this to drive a
//! session on another machine, and so does the desktop app's list; the hub's own page reads
//! the same answer in `hub/static/hub.js`.

use serde_json::Value;

use crate::e2e::Keys;

/// A session in the hub's list, with its sealed labels opened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub sid: String,
    pub host: String,
    pub cwd: String,
    pub model: String,
    pub title: String,
    pub e2e: bool,
    pub busy: bool,
    pub approval: bool,
    pub online: bool,
    pub viewers: usize,
    /// A tamale chef, looking after the others rather than working in a project.
    pub chef: bool,
    /// A dev, which takes tickets, or the factory that hands them out.
    pub dev: bool,
    pub factory: bool,
    /// Its machine's pull requests (`tamale prs`).
    pub prs: bool,
    /// A worker, which another session started to carry out a spec, and that session's
    /// `sid` where the worker says (one from before it did says nothing).
    pub worker: bool,
    pub parent: String,
    /// A standby: not a session to show, but what its machine keeps on the hub so that it
    /// can be asked to start one (`tamale standby`). A list leaves it out; what looks for
    /// a machine to ask finds it.
    pub standby: bool,
    /// Where it stands beyond busy or idle, in a few words ("T-3 · working"), and whether
    /// that's waiting for the user (see [`crate::local::Status`]). Only a sealed status says.
    pub note: String,
    pub needs: bool,
    /// How long ago it last did something, in seconds.
    pub idle: u64,
}

/// The file in tamale's data directory (`~/.local/share/tamale`) whose being there makes
/// this machine an isolated one: its tamale, and the desktop app on it, neither list nor
/// reach the sessions on your other machines, while those go on seeing this one's. The
/// app's lock writes it; tamale looks for it each time it asks a hub.
pub const ISOLATED: &str = "isolated";

/// What an isolated machine keeps of a hub's list: its own sessions (those `host` runs),
/// which it mostly lists itself anyway.
pub fn only_on(sessions: Vec<Session>, host: &str) -> Vec<Session> {
    sessions
        .into_iter()
        .filter(|session| session.host == host)
        .collect()
}

/// What a tamale says when it's asked to start something it doesn't know of, which one
/// that's been running since before an update does however new the tamale on disk is. The
/// desktop app knows the answer by its words, and asks another of that machine's, so they
/// stay as every version since the first has had them.
pub const UNKNOWN_START: &str = "The tamale there doesn't know how to start that. Update it.";

/// A hub's list without the standbys: the sessions there are to show.
pub fn shown(sessions: Vec<Session>) -> Vec<Session> {
    sessions
        .into_iter()
        .filter(|session| !session.standby)
        .collect()
}

/// Where a hub lists a key's sessions, on its site; and the same with the standbys, which
/// it leaves out unless they're asked for, so that what doesn't know of them shows none.
pub const LIST: &str = "/api/sessions";
pub const LIST_WITH_STANDBYS: &str = "/api/sessions?standby=1";

/// The hub's site, from its agent socket's base (`wss://tamale-hub.com` →
/// `https://tamale-hub.com`).
pub fn site(hub: &str) -> String {
    let base = hub.trim_end_matches('/');
    if let Some(rest) = base.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = base.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        base.to_string()
    }
}

/// `wss://<sid>.<hub>/ws`, from the hub's agent socket base: a session's own socket.
pub fn socket_url(hub: &str, sid: &str) -> String {
    let base = hub.trim_end_matches('/');
    match base.split_once("://") {
        Some((scheme, host)) => format!("{scheme}://{sid}.{host}/ws"),
        None => format!("wss://{sid}.{base}/ws"),
    }
}

/// Reads the hub's answer to `GET /api/sessions`: the sessions `keys` can reach, in the
/// hub's order (waiting for approval first), or why there's no list.
pub fn read(status: u16, body: &str, keys: &Keys) -> Result<Vec<Session>, String> {
    match status {
        200 => {}
        401 => return Err("The hub doesn't know TAMALE_HUB_KEY; it may have been rotated.".into()),
        429 => return Err("Too many failed attempts at the hub; try again later.".into()),
        code => return Err(format!("The hub answered {code}.")),
    }
    let list: Value =
        serde_json::from_str(body).map_err(|_| "The hub sent something unexpected.".to_string())?;
    // A hub from before bearer keys looks for a cookie, finds none, and lists no keys.
    if list["keys"].as_array().is_none_or(Vec::is_empty) {
        return Err("This hub needs upgrading to list sessions here.".into());
    }
    Ok(sessions(&list, keys))
}

/// The sessions in the hub's list, each label opened with `keys` where it's sealed.
pub fn sessions(list: &Value, keys: &Keys) -> Vec<Session> {
    let text = |value: &Value, name: &str| value[name].as_str().unwrap_or("").to_string();
    let empty = Vec::new();
    list["sessions"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|s| {
            let sid = text(s, "sid");
            // It goes into a hostname that gets the key's auth value, so it must be one.
            if !tamale_hub_protocol::valid_sid(&sid) {
                return None;
            }
            let mut session = Session {
                host: text(s, "host"),
                cwd: text(s, "cwd"),
                model: text(s, "model"),
                title: text(s, "title"),
                e2e: s["e2e"].as_bool().unwrap_or(false),
                busy: s["busy"].as_bool().unwrap_or(false),
                approval: s["approval"].as_bool().unwrap_or(false),
                online: s["online"].as_bool().unwrap_or(false),
                viewers: s["viewers"].as_u64().unwrap_or(0) as usize,
                chef: s["chef"].as_bool().unwrap_or(false),
                dev: s["dev"].as_bool().unwrap_or(false),
                factory: s["factory"].as_bool().unwrap_or(false),
                standby: s["standby"].as_bool().unwrap_or(false),
                idle: s["idle"].as_u64().unwrap_or(0),
                sid,
                ..Session::default()
            };
            let open = |name: &str, kind: &str| -> Option<Value> {
                let sealed = s[name].as_str()?;
                serde_json::from_str(&keys.open(&session.sid, kind, sealed).ok()?).ok()
            };
            let label = open("sealed_label", "label");
            let status = open("sealed_status", "status");
            if let Some(label) = label {
                session.host = text(&label, "host");
                session.cwd = text(&label, "cwd");
                session.model = text(&label, "model");
                session.chef = label["chef"].as_bool().unwrap_or(false);
                session.dev = label["dev"].as_bool().unwrap_or(false);
                session.factory = label["factory"].as_bool().unwrap_or(false);
                session.prs = label["prs"].as_bool().unwrap_or(false);
                session.worker = label["worker"].as_bool().unwrap_or(false);
                session.parent = text(&label, "parent");
                // Either says so: the hub, which a standby told in the clear, or its label.
                session.standby |= label["standby"].as_bool().unwrap_or(false);
            }
            if let Some(status) = status {
                session.title = text(&status, "title");
                session.note = text(&status, "note");
                session.needs = status["needs"].as_bool().unwrap_or(false);
                let model = text(&status, "model");
                if !model.is_empty() {
                    session.model = model;
                }
            }
            Some(session)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn keys() -> Keys {
        Keys::from_psk([7; 32])
    }

    #[test]
    fn the_list_opens_sealed_labels_and_refuses_a_hostile_sid() {
        let keys = keys();
        let sid = "0123456789abcdef0123456789abcdef";
        let list = json!({ "sessions": [
            {
                "sid": sid, "e2e": true, "online": true, "busy": true, "viewers": 2,
                "host": "", "title": "", "idle": 90,
                "sealed_label": keys.seal(sid, "label",
                    r#"{"host":"box","cwd":"~/x","model":"m1","dev":true}"#).unwrap(),
                "sealed_status": keys.seal(sid, "status",
                    r#"{"title":"fix it","model":"m2","note":"Your verdict · T-3","needs":true}"#).unwrap(),
            },
            { "sid": "evil.example/#", "online": true },
        ]});
        let sessions = sessions(&list, &keys);
        assert_eq!(sessions.len(), 1, "{sessions:?}");
        let session = &sessions[0];
        assert_eq!(
            (
                &*session.host,
                &*session.cwd,
                &*session.title,
                &*session.model
            ),
            ("box", "~/x", "fix it", "m2")
        );
        assert!(session.busy && session.online && session.e2e);
        assert_eq!((session.viewers, session.idle), (2, 90));
        // What kind of session it is, and where it stands.
        assert!(session.dev && !session.factory && !session.worker && !session.chef);
        assert_eq!(
            (&*session.note, session.needs),
            ("Your verdict · T-3", true)
        );
    }

    #[test]
    fn a_worker_says_which_session_started_it_and_an_isolated_machine_keeps_its_own() {
        let keys = keys();
        let (dev, worker, far) = (
            "0123456789abcdef0123456789abcdef",
            "1123456789abcdef0123456789abcdef",
            "2123456789abcdef0123456789abcdef",
        );
        let label = |sid: &str, label: Value| keys.seal(sid, "label", &label.to_string()).unwrap();
        let list = json!({ "sessions": [
            { "sid": dev, "e2e": true, "online": true,
              "sealed_label": label(dev, json!({ "host": "mini", "cwd": "~/api", "model": "m", "dev": true })) },
            { "sid": worker, "e2e": true, "online": true,
              "sealed_label": label(worker, json!({
                  "host": "mini", "cwd": "~/api/.tamale/worktrees/limits", "model": "m",
                  "worker": true, "parent": dev,
              })) },
            { "sid": far, "e2e": true, "online": true,
              "sealed_label": label(far, json!({ "host": "laptop", "cwd": "~/notes", "model": "m" })) },
        ]});
        let sessions = sessions(&list, &keys);
        assert_eq!(sessions.len(), 3);
        assert!(sessions[1].worker && sessions[1].parent == dev);
        // One that isn't a worker, or a worker from before they said, names nobody.
        assert!(sessions[0].parent.is_empty() && sessions[2].parent.is_empty());
        // An isolated machine keeps what it runs itself, and nothing of the others'.
        let kept = only_on(sessions.clone(), "mini");
        let sids: Vec<&str> = kept.iter().map(|session| &*session.sid).collect();
        assert_eq!(sids, [dev, worker]);
        assert!(only_on(sessions, "nas").is_empty());
    }

    #[test]
    fn a_standby_says_so_in_its_label_and_isnt_among_the_sessions_to_show() {
        let keys = keys();
        let (session, standby, old) = (
            "0123456789abcdef0123456789abcdef",
            "1123456789abcdef0123456789abcdef",
            "2123456789abcdef0123456789abcdef",
        );
        let label = |sid: &str, label: Value| keys.seal(sid, "label", &label.to_string()).unwrap();
        let list = json!({ "sessions": [
            { "sid": session, "e2e": true, "online": true,
              "sealed_label": label(session, json!({ "host": "mini", "cwd": "~/api", "model": "m" })) },
            // As a hub that knows of standbys lists one that's asked for.
            { "sid": standby, "e2e": true, "online": true, "standby": true,
              "sealed_label": label(standby, json!({ "host": "mini", "cwd": "~", "model": "", "standby": true })) },
            // As a hub from before them does: only its label says.
            { "sid": old, "e2e": true, "online": true,
              "sealed_label": label(old, json!({ "host": "nas", "cwd": "~", "model": "", "standby": true })) },
        ]});
        let sessions = sessions(&list, &keys);
        let standbys: Vec<bool> = sessions.iter().map(|session| session.standby).collect();
        assert_eq!(standbys, [false, true, true]);
        let shown = shown(sessions);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].sid, session);
        assert_eq!(LIST_WITH_STANDBYS, format!("{LIST}?standby=1"));
    }

    #[test]
    fn an_answer_that_isnt_a_list_says_why() {
        let keys = keys();
        let listed = json!({ "keys": [{ "name": "mine" }], "sessions": [] }).to_string();
        assert_eq!(read(200, &listed, &keys), Ok(Vec::new()));
        let why = |status, body: &str| read(status, body, &keys).unwrap_err();
        assert!(why(401, "").contains("TAMALE_HUB_KEY"));
        assert!(why(429, "").contains("later"));
        assert!(why(502, "").contains("502"));
        assert!(why(200, "<html>").contains("unexpected"));
        // A hub from before bearer keys knows no key of this caller's.
        assert!(why(200, r#"{"keys":[],"sessions":[]}"#).contains("upgrading"));
    }

    #[test]
    fn a_hub_has_a_site_and_each_session_a_host_of_its_own() {
        assert_eq!(site("wss://hub.example/"), "https://hub.example");
        assert_eq!(site("ws://hub.localhost:8787"), "http://hub.localhost:8787");
        assert_eq!(
            socket_url("wss://hub.example/", "ab"),
            "wss://ab.hub.example/ws"
        );
        assert_eq!(
            socket_url("ws://hub.localhost:8787", "ab"),
            "ws://ab.hub.localhost:8787/ws"
        );
    }
}
