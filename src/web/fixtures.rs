//! Writes what the iOS app (`apple/`, see `apple/ios.md`) is tested against: end-to-end
//! encryption vectors and one sample of each `/web` message it reads, into
//! `apple/Fixtures`. The files are checked in; this fails when they're stale, so a change
//! here that would break the app's decoding shows up in the same PR.
//!
//! `UPDATE_FIXTURES=1 cargo test apple_fixtures` rewrites them.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::artifacts::{content_hash, save_artifact};
use super::e2e::{self, testing::Initiator};
use super::*;

const SID: &str = "0123456789abcdef0123456789abcdef";
const NONCE: &[u8; 16] = b"channel-nonce-16";
/// Bigger than one Noise message's piece (65535 - 17 bytes), so it goes in two.
const LONG_COUNT: usize = 32_800;
const ARTIFACT_ID: &str = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0";
const SAMPLE_DIFF: &str = "\
diff --git a/src/auth.rs b/src/auth.rs
index 1111111..2222222 100644
--- a/src/auth.rs
+++ b/src/auth.rs
@@ -1,4 +1,5 @@
 fn login() {
-    drop(cookie);
+    keep(cookie);
+    log(cookie);
 }
 // end
\\ No newline at end of file
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+hello
diff --git a/logo.png b/logo.png
index 4444444..5555555 100644
Binary files a/logo.png and b/logo.png differ
diff --git a/old/name.rs b/new/name.rs
similarity index 100%
rename from old/name.rs
rename to new/name.rs
old mode 100644
new mode 100755
";

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("apple/Fixtures")
}

/// Compares `value` with the checked-in file, or rewrites it with `UPDATE_FIXTURES` set.
fn check(name: &str, value: &Value) -> Option<String> {
    let path = root().join(name);
    let text = format!("{}\n", serde_json::to_string_pretty(value).unwrap());
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
        return None;
    }
    match std::fs::read_to_string(&path) {
        Ok(old) if old == text => None,
        Ok(_) => Some(format!("{name} is stale")),
        Err(_) => Some(format!("{name} is missing")),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn vectors() -> Value {
    let key = [0x42u8; 32];
    let psk = tamale_hub_protocol::e2e_secret(&key);
    let keys = e2e::Keys::from_key(&key);
    let auth = tamale_hub_protocol::auth_value(&key);
    let initiator_e = [0x11u8; 32];
    let responder_e = [0x22u8; 32];
    let mut app = Initiator::new(&psk, SID, NONCE, Some(&initiator_e));
    let payload = r#"{"v":1}"#;
    let hs1 = app.hs1(payload.as_bytes());
    let (mut tamale, hs2) = keys
        .respond_with_ephemeral_for_testing_only(SID, NONCE, &hs1, &responder_e)
        .unwrap();
    let mut app = app.finish(&hs2).unwrap();
    let long = "λ".repeat(LONG_COUNT);
    let mut down = Vec::new();
    for plain in [r#"{"t":"status"}"#, "", long.as_str()] {
        let sealed = tamale.seal(plain).unwrap();
        down.push(
            json!({ "plain": if plain == long { "<long>" } else { plain }, "sealed": sealed }),
        );
    }
    let mut up = Vec::new();
    for plain in [r#"{"t":"send","text":"hi from the app"}"#, long.as_str()] {
        let sealed = app.seal(plain).unwrap();
        up.push(json!({ "plain": if plain == long { "<long>" } else { plain }, "sealed": sealed }));
    }
    let label = r#"{"host":"laptop","cwd":"~/dev/tamale","model":"opus"}"#;
    let status = r#"{"title":"Fix the login bug","model":"opus"}"#;
    json!({
        "key": tamale_hub_protocol::encode_key(&key),
        "auth": auth,
        "id": &content_hash(&auth)[..16],
        "psk": hex(&psk),
        "meta": hex(&keys.meta_key_for_testing_only()),
        "mid": keys.mid,
        "sid": SID,
        "nonce": STANDARD.encode(NONCE),
        "initiator_ephemeral": hex(&initiator_e),
        "responder_ephemeral": hex(&responder_e),
        "hs1_payload": payload,
        "hs1": hs1,
        "hs2": hs2,
        "long": { "repeat": "λ", "count": LONG_COUNT },
        "down": down,
        "up": up,
        "sealed": [
            { "kind": "label", "plain": label, "sealed": keys.seal_with_nonce_for_testing_only(SID, "label", label, [1; 12]).unwrap() },
            { "kind": "status", "plain": status, "sealed": keys.seal_with_nonce_for_testing_only(SID, "status", status, [2; 12]).unwrap() },
        ],
        "not_keys": [
            "thk_", "THK_IJBEEQSCIJBEEQSCIJBEEQSCIJBEEQSCIJBEEQSCIJBEEQSCIJBA",
            format!("{}b", &tamale_hub_protocol::encode_key(&key)[..55]),
            "thk_ijbeeqscijbeeqscijbeeqscijbeeqscijbeeqscijbeeqscijb1",
        ],
    })
}

/// One sample of each message the app reads, with the random artifact id made fixed.
fn messages(dir: &std::path::Path) -> Vec<(&'static str, Value)> {
    let artifact = "title = \"Login flow\"\nroot = Card([CardHeader(\"Login flow\"), TextContent(\"Steps\")])\n";
    let reply = format!(
        "I traced the bug.\n\n- `auth.rs` drops the cookie\n- **fix**: keep it\n\n```openui\n{artifact}```\n\nWant me to apply it?"
    );
    let entries = vec![
        Entry::Info("Welcome! tamale 0.1.2".into()),
        Entry::User("Why does login fail?\n```\nerror: 401\n```".into()),
        Entry::Tool {
            name: "read_file".into(),
            summary: "src/auth.rs".into(),
            description: "Read src/auth.rs".into(),
            output: Some(("fn login() {}".into(), false)),
        },
        Entry::Tool {
            name: "bash".into(),
            summary: "cargo test".into(),
            description: "Run the tests".into(),
            output: Some(("1 failed".into(), true)),
        },
        Entry::Tool {
            name: "grep".into(),
            summary: "cookie".into(),
            description: "Find cookie handling".into(),
            output: None,
        },
        Entry::Assistant(reply),
        Entry::Note("Compacted the conversation: *3 turns* summarised.".into()),
        Entry::Error("The backend timed out.".into()),
        Entry::Assistant(
            "Building:\n\n```openui\ntitle = \"Draft\"\nroot = Card([TextContent(\"half".into(),
        ),
    ];
    let mirror = Mirror::default();
    let mut v = view(&entries);
    v.status = Status {
        project: "tamale".into(),
        cwd: "~/dev/tamale".into(),
        dirs: vec!["~/dev/shared".into()],
        model: "claude-opus-4".into(),
        backend: "anthropic".into(),
        signed_in: true,
        mode: "default".into(),
        effort: Some("high".into()),
        efforts: None,
        effort_note: String::new(),
        thinking: "auto".into(),
        running: true,
        compacting: false,
        since: Some(1_700_000_000),
        step_since: Some(1_700_000_090),
        step: "Run the tests".into(),
        step_kind: "tool".into(),
        steps: 3,
        sub_steps: 0,
        context: 12_345,
        window: 200_000,
        input_tokens: 50_000,
        output_tokens: 4_000,
        cost: 0.42,
        cost_partial: false,
        goal: Some("Fix login".into()),
        goal_state: Some("goal 2/20 · 4m".into()),
        queued: vec!["then run the tests".into()],
        chef: false,
        asks: true,
        dev: false,
        factory: false,
        prs: false,
        listed_as: String::new(),
        note: String::new(),
        needs: false,
        sign_in: None,
        backend_needed: None,
        remote: None,
    };
    v.approval = Some(Approval {
        name: "bash".into(),
        summary: "rm -rf target".into(),
        description: "Clean the build".into(),
        always: vec!["bash: rm *".into()],
    });
    v.question = Some(Questions {
        description: "Ask how to fix login".into(),
        questions: crate::tools::ask::parse(&json!({
            "questions": [
                {
                    "question": "How should the cookie be kept?",
                    "header": "Cookie",
                    "options": [
                        { "label": "Refresh it (Recommended)", "description": "Renew it on every request" },
                        { "label": "Longer expiry" }
                    ]
                },
                {
                    "question": "Which tests should I add?",
                    "header": "Tests",
                    "options": [{ "label": "Unit" }, { "label": "Integration" }],
                    "multi_select": true
                }
            ]
        }))
        .unwrap(),
    });
    let mut mirror = mirror;
    let sent = mirror.update(&v);
    let id = mirror
        .artifacts
        .lock()
        .unwrap()
        .sources
        .keys()
        .next()
        .unwrap()
        .clone();
    let fix =
        |text: &str| -> Value { serde_json::from_str(&text.replace(&id, ARTIFACT_ID)).unwrap() };
    let (page, hash) = {
        let artifacts = mirror.artifacts.lock().unwrap();
        (
            artifacts.sources[&id].clone(),
            artifacts.hashes[&id].clone(),
        )
    };

    let saved = dir.join("session-1");
    save_artifact(&saved, artifact).unwrap();
    let store = Mutex::new(Artifacts::default());
    let mut gallery = saved_artifacts(Some(saved.clone()), std::iter::empty(), &store);
    let gallery_id = store.lock().unwrap().sources.keys().next().unwrap().clone();
    for session in gallery["sessions"].as_array_mut().unwrap() {
        session["updated"] = 1_700_000_100.into();
        for item in session["items"].as_array_mut().unwrap() {
            item["modified"] = 1_700_000_100.into();
            // The real name ends in a hash that can change between Rust versions.
            item["file"] =
                "/home/me/.local/share/tamale/sessions/session-1/login-flow.openui".into();
            item["url"] = format!("/artifact/{ARTIFACT_ID}").into();
        }
    }
    gallery["seq"] = 7.into();
    let _ = gallery_id;

    let older = {
        let mut mirror = Mirror::default();
        let history = [
            Entry::User("The first prompt".into()),
            Entry::Assistant("And its answer.".into()),
            Entry::User("Next".into()),
        ];
        mirror.update(&view(&history));
        mirror.older(2)
    };
    let (factory, dev) = factory_messages();
    let entries = fix(&sent[0]);
    let status = fix(&sent[1]);
    let approval = fix(&sent[2]);
    let question = fix(&sent[3]);
    vec![
        ("entries.json", entries),
        ("status.json", status),
        ("approval.json", approval),
        (
            "approval-none.json",
            json!({ "t": "approval", "approval": null }),
        ),
        ("question.json", question),
        (
            "question-none.json",
            json!({ "t": "question", "question": null }),
        ),
        ("artifact.json", {
            // The page is the viewer's whole module inline (megabytes); its start stands
            // in for it, as the app only hands it to a web view.
            let mut reply = fix(&artifact_reply(&id, Some(&page), Some(&hash), true).to_string());
            let html = reply["html"].as_str().unwrap();
            reply["html"] = html[..html.find("<script").unwrap()].into();
            reply
        }),
        (
            "artifact-missing.json",
            artifact_reply("ffff", None, None, true),
        ),
        ("artifacts.json", gallery),
        (
            "hs0.json",
            json!({ "t": "hs0", "n": STANDARD.encode(NONCE) }),
        ),
        ("loading.json", json!({ "t": "loading", "bytes": 2048 })),
        ("older.json", fix(&older)),
        (
            "diff.json",
            diff::diff_reply("working tree vs HEAD", &crate::diff::parse(SAMPLE_DIFF)),
        ),
        (
            "diff-error.json",
            json!({ "t": "diff", "error": "/tmp is not inside a git repository" }),
        ),
        ("factory.json", factory),
        ("dev.json", dev),
        (
            "factory-op.json",
            json!({ "t": "factory_op", "seq": 4, "ok": true, "message": "T-2 is in ready." }),
        ),
        (
            "factory-op-error.json",
            json!({ "t": "factory_op", "seq": 5, "ok": false, "error": "There's no ticket T-99." }),
        ),
    ]
}

/// A factory's board as its page gets it (a ticket in each status, one up for review with
/// a question asked and a no go before, devs on two machines, one in the trash), and a
/// dev's word on where it is with its ticket, with the review's artifact id made fixed.
fn factory_messages() -> (Value, Value) {
    use crate::web::wire::{Asked, Dev, Factory, FactoryDev, Review, Ticket};
    let ticket = |id: &str, title: &str, status: &str, n: u64| Ticket {
        id: id.into(),
        title: title.into(),
        project: "api".into(),
        repos: vec!["~/dev/api".into()],
        effort: "M".into(),
        description: format!("{title}, as described."),
        acceptance: "- It works\n- Tests pass".into(),
        ship_plan: "Merge into main and push.".into(),
        status: status.into(),
        created: 1_700_000_000 + n,
        updated: 1_700_000_100 + n,
        ..Ticket::default()
    };
    let dev = |id: &str, name: &str, host: &str, cwd: &str| FactoryDev {
        id: id.into(),
        name: name.into(),
        host: host.into(),
        cwd: cwd.into(),
        model: "claude-opus-4".into(),
        state: "idle".into(),
        here: host == "studio",
        ..FactoryDev::default()
    };
    let board = Factory {
        tickets: vec![
            ticket("T-1", "Write the changelog", "backlog", 1),
            Ticket {
                dev: "dev-1".into(),
                // Planned for a day, which is fixed as the sample is checked in.
                day: "2023-11-16".into(),
                ..ticket("T-2", "Paginate search", "ready", 2)
            },
            Ticket {
                dev: "dev-1".into(),
                round: 1,
                ..ticket("T-3", "Cache the index", "working", 3)
            },
            Ticket {
                dev: "dev-2".into(),
                round: 2,
                note: "Search is rate limited per client, with tests.".into(),
                review: Some(Review {
                    round: 2,
                    headline: "Search is rate limited per client, with tests.".into(),
                    md: crate::factory::stand_in::REVIEW.into(),
                    branch: "tamale/rate-limits".into(),
                    code: true,
                    asked: vec![
                        Asked {
                            question: "Why a bucket?".into(),
                            answer: Some("It **smooths** bursts.".into()),
                            ..Asked::default()
                        },
                        Asked {
                            question: "And across instances?".into(),
                            ..Asked::default()
                        },
                    ],
                    feedback: vec!["Use a bucket, not a fixed window.".into()],
                    ..Review::default()
                }),
                ..ticket("T-4", "Rate limit search", "review", 4)
            },
            Ticket {
                note: "Deployed.".into(),
                // It shipped without waiting for a go.
                skip_review: true,
                ..ticket("T-5", "Fix the login redirect", "done", 5)
            },
            Ticket {
                note: "The tests don't build on main.".into(),
                ..ticket("T-6", "Upgrade the HTTP client", "failed", 6)
            },
        ],
        devs: vec![
            FactoryDev {
                state: "working".into(),
                step: "Run the tests".into(),
                ticket: "T-3".into(),
                phase: "working".into(),
                ..dev("dev-1", "api", "studio", "~/dev/api")
            },
            FactoryDev {
                ticket: "T-4".into(),
                phase: "review".into(),
                ..dev("dev-2", "web", "studio", "~/dev/web")
            },
            FactoryDev {
                state: "offline".into(),
                restart: false,
                problem: Some("Its machine isn't connected to the hub.".into()),
                ..dev("dev-3", "infra", "laptop", "~/dev/infra")
            },
        ],
        available: vec![dev("4f2a9c1e", "", "studio", "~/dev/docs")],
        problem: None,
        trash: vec![Ticket {
            trashed: 1_700_000_500,
            ..ticket("T-7", "An idea for later", "backlog", 7)
        }],
        host: "studio".into(),
    };
    let entries = Vec::new();
    let mut mirror = Mirror::default();
    let out = mirror.update(&View {
        dev: Some(Dev {
            ticket: "T-4".into(),
            title: "Rate limit search".into(),
            phase: "review".into(),
            round: 2,
            branch: "tamale/rate-limits".into(),
            worktree: "/home/me/.tamale/worktrees/rate-limits".into(),
            base: "1111111111111111111111111111111111111111".into(),
            headline: "Search is rate limited per client, with tests.".into(),
            review: "**Search is rate limited per client.**".into(),
            ..Dev::default()
        }),
        factory: Some(board),
        prs: None,
        ..view(&entries)
    });
    let id = mirror
        .artifacts
        .lock()
        .unwrap()
        .sources
        .keys()
        .next()
        .unwrap()
        .clone();
    let find = |t: &str| -> Value {
        let found = out
            .iter()
            .find(|m| m.contains(&format!(r#""t":"{t}""#)))
            .unwrap();
        serde_json::from_str(&found.replace(&id, ARTIFACT_ID)).unwrap()
    };
    (find("factory"), find("dev"))
}

fn view(entries: &[Entry]) -> View<'_> {
    View {
        status: Status::default(),
        entries,
        approval: None,
        question: None,
        roots: Vec::new(),
        artifact_dir: None,
        kitchen: None,
        dev: None,
        factory: None,
        prs: None,
        reviews: Vec::new(),
    }
}

#[test]
fn apple_fixtures_are_current() {
    let dir = std::env::temp_dir().join(format!("tamale-fixtures-{}", crate::session::new_id()));
    let mut stale = Vec::new();
    stale.extend(check("e2e-vectors.json", &vectors()));
    for (name, value) in messages(&dir) {
        stale.extend(check(&format!("messages/{name}"), &value));
    }
    let _ = std::fs::remove_dir_all(dir);
    assert!(
        stale.is_empty(),
        "{}; run `UPDATE_FIXTURES=1 cargo test apple_fixtures` and check them in",
        stale.join(", ")
    );
}

#[test]
fn fixtures_come_out_the_same_every_time() {
    assert_eq!(vectors(), vectors());
}
