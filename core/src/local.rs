//! The sessions running in the background on this machine, as each describes itself in
//! its `<id>.json` and `tamale ls --json` lists them: tamale's own `/sessions` reads them,
//! and so does the desktop app's list.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What a session is up to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Running,
    /// A turn is waiting for someone to answer an approval prompt.
    NeedsApproval,
    Idle,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NeedsApproval => "needs approval",
            Self::Idle => "idle",
        }
    }
}

/// One background session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// What `tamale attach`, `tamale web` and `tamale kill` call it by.
    pub id: u32,
    pub cwd: PathBuf,
    pub session_id: String,
    /// The conversation's first message; empty until there is one.
    pub title: String,
    pub state: State,
    /// Whether a terminal is attached to it.
    pub attached: bool,
    /// When `state` last changed, in Unix seconds.
    pub since: u64,
    /// Its id on a hub, which lists it if it's connected to one.
    #[serde(default)]
    pub sid: String,
    /// Whether it's a tamale chef (`tamale chef`), which `/chef` goes to.
    #[serde(default)]
    pub chef: bool,
    /// Whether it's a dev (`tamale dev`), which takes tickets.
    #[serde(default)]
    pub dev: bool,
    /// Whether it's the tamale factory (`tamale factory`), which `/factory` goes to.
    #[serde(default)]
    pub factory: bool,
    /// Whether it's this machine's pull requests (`tamale prs`), which `/prs` goes to.
    #[serde(default)]
    pub prs: bool,
    /// Whether it's a worker: a session another one started to carry out a spec.
    #[serde(default)]
    pub worker: bool,
    /// Where it stands beyond running or idle, in a few words, for a list that shows it
    /// among others: a dev's ticket and how far it is ("T-3 · working"), a factory's board
    /// ("1 for your verdict · 2 working"), "Needs sign-in". Empty when there's nothing to add.
    #[serde(default)]
    pub note: String,
    /// Whether what `note` says is waiting for the user: a verdict, a sign-in.
    #[serde(default)]
    pub needs: bool,
    /// For a worker, the session that started it, by that session's `sid`: a list puts
    /// the worker under it. Empty for any other, and for a worker from before this.
    #[serde(default)]
    pub parent: String,
    /// Whether it's this machine's standby (`tamale standby`): not a session to show, but
    /// what answers when another machine asks this one to start something. `tamale ls`
    /// leaves it out; `--json` says it's there, for the desktop app, which keeps it running.
    #[serde(default)]
    pub standby: bool,
    /// The version of tamale it runs, which is the one it was started with: an update
    /// changes the file, not what's running. Empty for one from before they said.
    #[serde(default)]
    pub version: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_reads_back_as_it_was_written() {
        let status = Status {
            id: 4242,
            cwd: PathBuf::from("/Users/me/dev/tamale"),
            session_id: "0193".into(),
            title: "Fix the login bug".into(),
            state: State::NeedsApproval,
            attached: true,
            since: 1_700_000_000,
            sid: "ab12".into(),
            chef: false,
            dev: true,
            factory: false,
            prs: false,
            worker: false,
            note: "Your verdict · T-3".into(),
            needs: true,
            parent: "cd34".into(),
            standby: false,
            version: "0.1.39".into(),
        };
        let written = serde_json::to_string(&status).unwrap();
        assert!(written.contains(r#""state":"NeedsApproval""#));
        assert_eq!(serde_json::from_str::<Status>(&written).unwrap(), status);
        // One from before hubs, chefs and factories still reads.
        let old: Status = serde_json::from_str(
            r#"{"id":1,"cwd":"/x","session_id":"s","title":"","state":"Idle","attached":false,"since":0}"#,
        )
        .unwrap();
        assert_eq!((old.sid.as_str(), old.chef), ("", false));
        assert!(!old.dev && !old.factory && old.parent.is_empty() && !old.standby);
        assert!(old.version.is_empty());
        // A standby says so.
        let standby: Status = serde_json::from_str(
            r#"{"id":2,"cwd":"/home/me","session_id":"","title":"","state":"Idle","attached":false,"since":0,"standby":true}"#,
        )
        .unwrap();
        assert!(standby.standby);
    }
}
