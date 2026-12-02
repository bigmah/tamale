//! The messages a session sends whoever is looking at it, and the ones it takes back: its
//! status, the tool call waiting for approval, the agent's questions, its entries. tamale's
//! server writes them (`src/web.rs`); the page and the desktop app (`web/`) and a tamale
//! driving a session on another machine (`src/remote.rs`) read them. They all use these
//! types, so no side can change a field alone. (The iPhone app is checked against samples
//! of them, see `src/web/fixtures.rs`.)
//!
//! The session at the other end may be an older or a newer tamale, so reading is lenient:
//! a missing field takes its default and an unknown one is ignored.

use serde::{Deserialize, Serialize};

/// The session's state besides its entries, as a status bar shows it.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Status {
    pub project: String,
    pub cwd: String,
    pub dirs: Vec<String>,
    pub model: String,
    pub backend: String,
    pub signed_in: bool,
    pub mode: String,
    pub effort: Option<String>,
    pub thinking: String,
    pub running: bool,
    pub compacting: bool,
    /// Unix seconds when the current run began.
    pub since: Option<u64>,
    /// Unix seconds when the run's current step (model request, tool call, wait) began.
    pub step_since: Option<u64>,
    /// What the run is doing now (a tool's description, "Thinking", …), its kind (think,
    /// write, tool, subagent, wait, compact), its tool calls so far and its subagent's.
    pub step: String,
    pub step_kind: String,
    pub steps: usize,
    pub sub_steps: usize,
    pub context: u64,
    pub window: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost: f64,
    pub cost_partial: bool,
    pub goal: Option<String>,
    /// Where the goal stands, as the TUI shows it: `goal 3/20 · 4m`, `goal paused 3/20`, ….
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal_state: Option<String>,
    pub queued: Vec<String>,
    /// Whether this session is a tamale chef, which looks after the others.
    pub chef: bool,
    /// Whether it answers a chef's side questions (`ask`); older tamales don't.
    pub asks: bool,
}

/// A tool call waiting for an answer.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Approval {
    pub name: String,
    pub summary: String,
    pub description: String,
    pub always: Vec<String>,
}

/// One entry of the conversation, as an `entries` message carries it.
#[derive(Serialize, Deserialize, PartialEq, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Entry {
    User {
        #[serde(default)]
        text: String,
    },
    Assistant {
        /// The reply as the page shows it, its artifacts embedded.
        #[serde(default)]
        html: String,
        /// For viewers that render markdown themselves: the reply without its artifacts,
        /// and the artifacts to put where their markers are.
        #[serde(default)]
        md: String,
        #[serde(default)]
        artifacts: Vec<Artifact>,
    },
    Note {
        #[serde(default)]
        html: String,
        #[serde(default)]
        md: String,
    },
    Info {
        #[serde(default)]
        text: String,
    },
    Error {
        #[serde(default)]
        text: String,
    },
    Tool {
        #[serde(default)]
        name: String,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        description: String,
        /// `None` until the call has finished.
        #[serde(default)]
        output: Option<String>,
        /// Whether `output` is an error.
        #[serde(default)]
        error: bool,
        /// Whether `output` is only the start of a long one.
        #[serde(default)]
        cut: bool,
    },
    /// A kind this build doesn't know, from a newer tamale: shown as nothing. A session
    /// never sends it.
    #[serde(other)]
    Unknown,
}

impl Entry {
    pub fn kind(&self) -> &'static str {
        match self {
            Entry::User { .. } => "user",
            Entry::Assistant { .. } => "assistant",
            Entry::Note { .. } => "note",
            Entry::Info { .. } => "info",
            Entry::Error { .. } => "error",
            Entry::Tool { .. } => "tool",
            Entry::Unknown => "unknown",
        }
    }

    pub fn is_tool(&self) -> bool {
        matches!(self, Entry::Tool { .. })
    }
}

/// An artifact in an assistant's reply.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Artifact {
    /// What to ask for its document by, once it's finished.
    pub id: Option<String>,
    pub title: String,
    /// Whether its block has closed, rather than still being written.
    pub done: bool,
    pub hash: Option<String>,
}

/// One of the agent's `ask_user` questions. The agent writes these too, so a question
/// without its text, or an option without its label, doesn't read.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Question {
    pub question: String,
    /// A very short label for the question, shown in the question tabs.
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub options: Vec<Choice>,
    #[serde(default, alias = "multiSelect")]
    pub multi_select: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Choice {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// The agent's questions, waiting for answers.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Questions {
    pub description: String,
    pub questions: Vec<Question>,
}

/// The user's answer to one question, as `answer` sends it: the labels they picked, and
/// what they typed instead or as well.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Answer {
    pub chosen: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
}

impl Answer {
    pub fn is_empty(&self) -> bool {
        self.chosen.is_empty() && self.other.as_deref().is_none_or(|o| o.trim().is_empty())
    }
}

/// The sessions a chef looks after, as its kitchen panel lists them.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Kitchen {
    pub sessions: Vec<KitchenSession>,
    /// Why the list couldn't be had (no key, the hub's down), if it couldn't.
    pub problem: Option<String>,
    pub loading: bool,
}

#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct KitchenSession {
    /// The short id the chef and the user call it by.
    pub id: String,
    pub host: String,
    pub cwd: String,
    pub title: String,
    pub model: String,
    /// `working`, `approval`, `idle` or `offline`.
    pub state: String,
    pub viewers: usize,
}

/// A model a picker lists.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_reads_back_as_it_was_sent() {
        let status = Status {
            project: "tamale".into(),
            mode: "ask".into(),
            effort: Some("high".into()),
            running: true,
            since: Some(1_700_000_000),
            step_kind: "tool".into(),
            cost: 0.42,
            goal_state: Some("goal 2/20 · 4m".into()),
            queued: vec!["then run the tests".into()],
            asks: true,
            ..Status::default()
        };
        let sent = serde_json::to_string(&status).unwrap();
        assert_eq!(serde_json::from_str::<Status>(&sent).unwrap(), status);
    }

    #[test]
    fn what_another_version_sends_still_reads() {
        let status: Status =
            serde_json::from_str(r#"{"model":"m","running":true,"not_yet_known":1}"#).unwrap();
        assert_eq!(
            (status.model.as_str(), status.running, status.asks),
            ("m", true, false)
        );
        let entry: Entry =
            serde_json::from_str(r#"{"kind":"tool","name":"bash","output":"ok"}"#).unwrap();
        assert!(matches!(entry, Entry::Tool { ref name, output: Some(_), .. } if name == "bash"));
        // A kind from a newer tamale reads as one to leave out, rather than failing the lot.
        let entry: Entry = serde_json::from_str(r#"{"kind":"not_yet_known"}"#).unwrap();
        assert_eq!(entry, Entry::Unknown);
    }

    #[test]
    fn questions_read_in_either_spelling_and_answers_leave_out_what_wasnt_typed() {
        let q: Questions = serde_json::from_str(
            r#"{"description":"d","questions":[{"question":"q","options":[{"label":"a"}],"multiSelect":true}]}"#,
        )
        .unwrap();
        assert!(q.questions[0].multi_select);
        assert_eq!(q.questions[0].options[0].description, "");
        assert!(serde_json::from_str::<Question>(r#"{"header":"no question"}"#).is_err());

        let picked = Answer {
            chosen: vec!["a".into()],
            other: None,
        };
        assert_eq!(
            serde_json::to_string(&picked).unwrap(),
            r#"{"chosen":["a"]}"#
        );
        assert!(!picked.is_empty());
        let blank: Answer = serde_json::from_str(r#"{"other":"  "}"#).unwrap();
        assert!(blank.is_empty());
    }
}
