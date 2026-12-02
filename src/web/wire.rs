//! The `/web` messages that tamale reads as well as writes: a session's status, the tool
//! call waiting for approval, and its entries. They are `tamale_core::wire`'s types, which
//! the server sends to every client, the page and the desktop app (`web/`) read, and
//! `crate::remote` reads from a session on another machine, so no side can change a field
//! alone. (The iPhone app is checked against samples of them, see `fixtures`.)
//!
//! What's here is tamale's own: an entry read from another session, back as a transcript
//! holds it.

pub use tamale_core::wire::*;

use crate::session;

/// The entry as a transcript holds it. Each artifact goes back where its marker is, as the
/// kind of block the transcript shows as one line with its title; its document stays on
/// the other machine. `None` for a kind this tamale doesn't know, which is left out.
pub fn into_session(entry: Entry) -> Option<session::Entry> {
    Some(match entry {
        Entry::User { text } => session::Entry::User(text),
        Entry::Assistant { md, artifacts, .. } => {
            let mut text = md;
            for (n, artifact) in artifacts.iter().enumerate() {
                let title = match artifact.title.as_str() {
                    "" => "Artifact",
                    title => title,
                };
                let title = title.replace('\\', "\\\\").replace('"', "\\\"");
                let block = format!("```openui\ntitle = \"{title}\"\n```");
                text = text.replacen(&super::artifact_marker(n), &block, 1);
            }
            session::Entry::Assistant(text)
        }
        Entry::Note { md, .. } => session::Entry::Note(md),
        Entry::Info { text } => session::Entry::Info(text),
        Entry::Error { text } => session::Entry::Error(text),
        Entry::Tool {
            name,
            summary,
            description,
            output,
            error,
            ..
        } => session::Entry::Tool {
            name,
            summary,
            description,
            output: output.map(|output| (output, error)),
        },
        Entry::Unknown => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;

    /// `entry` as the server sends it and another tamale then reads it.
    fn there_and_back(entry: &session::Entry) -> session::Entry {
        let sent = super::super::mirror::wire_entry(entry, &Mutex::default(), None);
        let read: Entry = serde_json::from_str(&serde_json::to_string(&sent).unwrap()).unwrap();
        assert_eq!(read, sent);
        into_session(read).unwrap()
    }

    #[test]
    fn entries_read_back_as_they_were_sent() {
        let tool = |output| session::Entry::Tool {
            name: "bash".into(),
            summary: "cargo test".into(),
            description: "Run the tests".into(),
            output,
        };
        for entry in [
            session::Entry::User("Why does login fail?".into()),
            session::Entry::Assistant("It drops the **cookie**.\n\n```rust\nfn x() {}\n```".into()),
            session::Entry::Note("Compacted *3 turns*.".into()),
            session::Entry::Info("Welcome!".into()),
            session::Entry::Error("The backend timed out.".into()),
            tool(None),
            tool(Some(("ok".into(), false))),
            tool(Some(("1 failed".into(), true))),
        ] {
            // Compared as they're saved: a transcript's entries have no `==` of their own.
            assert_eq!(json!(there_and_back(&entry)), json!(entry));
        }
    }

    #[test]
    fn an_artifact_comes_back_as_its_title_where_it_was() {
        let reply = "Here:\n\n```openui\ntitle = \"Login flow\"\nroot = Card([])\n```\n\nDone.";
        let session::Entry::Assistant(text) =
            there_and_back(&session::Entry::Assistant(reply.into()))
        else {
            panic!("not a reply");
        };
        assert_eq!(
            text,
            "Here:\n\n```openui\ntitle = \"Login flow\"\n```\n\nDone."
        );
    }

    #[test]
    fn what_another_version_sends_still_reads() {
        let entry: Entry = serde_json::from_str(r#"{"kind":"tool","name":"bash"}"#).unwrap();
        assert!(matches!(
            into_session(entry),
            Some(session::Entry::Tool { name, output: None, .. }) if name == "bash"
        ));
        // A kind from a newer tamale is left out of the transcript.
        let entry: Entry = serde_json::from_str(r#"{"kind":"not_yet_known"}"#).unwrap();
        assert!(into_session(entry).is_none());
    }
}
