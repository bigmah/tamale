//! The messages tamale's server sends this app and the ones it takes back (see `src/web.rs`
//! in tamale). The session's status, its entries, approvals, questions, a chef's kitchen, a
//! dev's ticket, a factory's board and an inbox of pull requests are `tamale_core::wire`'s types, the same ones the
//! server writes; what's here besides are the replies only this app asks for. Reading is lenient, as there: the session may be an
//! older or a newer tamale, so a missing field takes its default and an unknown one is
//! ignored.

use serde::Deserialize;
use serde_json::Value;

pub use tamale_core::wire::{
    Answer, Approval, Artifact, BackendRow, Calendar, Dev, Entry, Factory, FactoryDev, Kitchen,
    KitchenSession, Left, Meeting, Model, News, Prs, Pull, PullPage, Questions, Said, Status,
    Ticket, Told,
};

/// Saved artifacts of one session, for the gallery.
#[derive(Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct SavedSession {
    pub current: bool,
    pub title: String,
    pub updated: f64,
    pub items: Vec<SavedArtifact>,
}

#[derive(Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct SavedArtifact {
    pub url: String,
    pub title: String,
    pub file: String,
    pub modified: f64,
}

/// The voice assistant's settings, as tamale keeps them.
#[derive(Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct GeminiSettings {
    pub key: Option<String>,
    pub model: Option<String>,
    pub voice: Option<String>,
    /// `env` or `saved`: where the key came from.
    pub from: Option<String>,
    /// The environment variable tamale reads a key from.
    pub env: Option<String>,
    pub error: Option<String>,
}

/// Reads `value` as `T`, or its default if it isn't one.
pub fn read<T: for<'de> Deserialize<'de> + Default>(value: Option<&Value>) -> T {
    value
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Reads `value` as `T` if it's there and isn't null.
pub fn read_opt<T: for<'de> Deserialize<'de>>(value: Option<&Value>) -> Option<T> {
    match value {
        None | Some(Value::Null) => None,
        Some(v) => serde_json::from_value(v.clone()).ok(),
    }
}

/// The entries of an `entries` message, leaving out any that don't read.
pub fn entries(value: Option<&Value>) -> Vec<Entry> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| serde_json::from_value(item.clone()).unwrap_or(Entry::Unknown))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_tamale_sends() {
        let items = serde_json::json!([
            { "kind": "tool", "name": "bash", "output": "ok" },
            { "kind": "newer_thing" },
            "not an entry at all",
        ]);
        let got = entries(Some(&items));
        assert!(matches!(got[0], Entry::Tool { ref name, output: Some(_), .. } if name == "bash"));
        assert_eq!(got[1], Entry::Unknown);
        assert_eq!(got[2], Entry::Unknown);
        let status: Option<Status> = read_opt(Some(
            &serde_json::json!({ "model": "m", "running": true, "x": 1 }),
        ));
        assert!(status.is_some_and(|s| s.running));
        assert_eq!(read_opt::<Status>(Some(&Value::Null)), None);
        let saved: Vec<SavedSession> = read(Some(&serde_json::json!([
            { "current": true, "items": [{ "url": "/artifact/a", "title": "Login flow" }] }
        ])));
        assert_eq!(saved[0].items[0].title, "Login flow");
    }
}
