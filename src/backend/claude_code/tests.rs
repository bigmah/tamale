use serde_json::json;
use tokio::sync::Mutex;

use super::*;
use crate::config::Settings;
use crate::permissions::{Mode, Policy};
use crate::workspace::Workspace;

fn parse_all(lines: &[Value]) -> Vec<Update> {
    let mut parser = Parser::default();
    lines.iter().filter_map(|l| parser.parse(l)).collect()
}

#[test]
fn parses_session_text_usage_and_result() {
    let updates = parse_all(&[
        json!({"type": "system", "subtype": "init", "session_id": "s1", "parent_tool_use_id": null}),
        json!({"type": "stream_event", "event": {"type": "message_start", "message": {"usage": {
            "input_tokens": 2, "cache_creation_input_tokens": 300, "cache_read_input_tokens": 50}}}}),
        json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": "Hel"}}}),
        json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 1,
            "delta": {"type": "thinking_delta", "thinking": "hmm"}}}),
        json!({"type": "stream_event", "event": {"type": "message_delta", "usage": {"output_tokens": 7}}}),
        json!({"type": "rate_limit_event"}),
        json!({"type": "result", "subtype": "success", "is_error": false, "result": "Hello"}),
    ]);
    let mut expected = Usage::new();
    expected.input_tokens = 2;
    expected.cache_creation_input_tokens = 300;
    expected.cached_input_tokens = 50;
    expected.output_tokens = 7;
    expected.total_tokens = 359;
    assert_eq!(
        updates,
        vec![
            Update::Session("s1".into()),
            Update::Text("Hel".into()),
            Update::Usage(expected),
            Update::Done(Outcome {
                is_error: false,
                text: "Hello".into(),
                signed_out: None,
            }),
        ]
    );
}

#[test]
fn later_text_blocks_start_a_new_paragraph() {
    let block = || {
        json!({"type": "stream_event", "event": {"type": "content_block_start",
        "content_block": {"type": "text", "text": ""}}})
    };
    let delta = |text: &str| {
        json!({"type": "stream_event", "event": {"type": "content_block_delta",
        "delta": {"type": "text_delta", "text": text}}})
    };
    assert_eq!(
        parse_all(&[block(), delta("Checking."), block(), delta("Done.")]),
        vec![
            Update::Text("Checking.".into()),
            Update::Text("\n\n".into()),
            Update::Text("Done.".into()),
        ]
    );
}

#[test]
fn ignores_subagent_events_and_reads_error_lists() {
    let updates = parse_all(&[
        json!({"type": "assistant", "parent_tool_use_id": "toolu_1",
            "message": {"id": "m", "content": [{"type": "text", "text": "sub"}]}}),
        json!({"type": "user", "message": {"content": [{"type": "text", "text": "not a result"}]}}),
        json!({"type": "result", "is_error": true, "errors": ["boom", "again"]}),
    ]);
    assert_eq!(
        updates,
        vec![Update::Done(Outcome {
            is_error: true,
            text: "boom\nagain".into(),
            signed_out: None,
        })]
    );
}

#[test]
fn a_refused_sign_in_is_told_apart_from_other_errors() {
    let signed_out = |text: &str, signed_out: Option<bool>| {
        let error = Outcome {
            is_error: true,
            text: text.into(),
            signed_out,
        }
        .into_result::<ClaudeCode>()
        .unwrap_err();
        (error.is::<cli::SignedOut>(), error.to_string())
    };
    // An older Claude Code doesn't say what kind of failure it is: it reads like one.
    let said = "Not logged in · Please run /login";
    assert_eq!(signed_out(said, None), (true, said.into()));
    assert_eq!(signed_out("Overloaded", None), (false, "Overloaded".into()));
    // One that says goes by what it says, whatever the words.
    assert!(signed_out("OAuth token has expired", Some(true)).0);
    assert!(!signed_out("Rate limited: log in to a bigger plan", Some(false)).0);
}

#[test]
fn what_claude_code_says_in_the_models_place_is_the_error_not_a_reply() {
    // As `claude -p` reports a sign-in that ran out.
    let updates = parse_all(&[
        json!({"type": "assistant", "error": "authentication_failed",
            "is_api_error_message": true, "api_error": "no_credential",
            "message": {"id": "m", "model": "<synthetic>",
                "content": [{"type": "text", "text": "Not logged in · Please run /login"}]}}),
        json!({"type": "result", "subtype": "success", "is_error": true,
            "result": "Not logged in · Please run /login"}),
    ]);
    assert_eq!(
        updates,
        vec![Update::Done(Outcome {
            is_error: true,
            text: "Not logged in · Please run /login".into(),
            signed_out: Some(true),
        })]
    );
    // Another kind of failure isn't taken for it, though it mentions logging in.
    let updates = parse_all(&[
        json!({"type": "assistant", "error": "rate_limit", "is_api_error_message": true,
            "message": {"id": "m", "content": [{"type": "text", "text": "Limit reached · /login to switch"}]}}),
        json!({"type": "result", "is_error": true, "result": "Limit reached · /login to switch"}),
    ]);
    assert_eq!(
        updates,
        vec![Update::Done(Outcome {
            is_error: true,
            text: "Limit reached · /login to switch".into(),
            signed_out: Some(false),
        })]
    );
}

#[test]
fn reads_when_the_sign_in_runs_out() {
    assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(
        unix_seconds("2026-12-30T19:12:45.775Z"),
        Some(1_798_657_965)
    );
    // A leap day, and the day after it.
    assert_eq!(
        unix_seconds("2024-02-29T00:00:00.000Z"),
        Some(1_709_164_800)
    );
    assert_eq!(unix_seconds("2024-03-01T00:00:00Z"), Some(1_709_251_200));
    for bad in [
        "",
        "soon",
        "2026-12-30",
        "2026-13-01T00:00:00Z",
        "2026-12-30T19:12:45",
    ] {
        assert_eq!(unix_seconds(bad), None, "{bad}");
    }
    let account = |json: Value| serde_json::from_value::<Account>(json).unwrap();
    let signed_in = account(json!({"loggedIn": true, "authMethod": "claude.ai",
        "loginExpiresAt": "2026-12-30T19:12:45.775Z"}));
    assert_eq!(signed_in.expires(), Some(1_798_657_965));
    // A key doesn't run out, and a login that's signed out has nothing to.
    assert_eq!(
        account(json!({"loggedIn": true, "loginExpiresAt": null})).expires(),
        None
    );
    let signed_out = account(json!({"loggedIn": false,
        "loginExpiresAt": "2026-12-30T19:12:45.775Z"}));
    assert_eq!(signed_out.expires(), None);
}

#[test]
fn recorder_builds_history_and_events() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut recorder = Recorder::new(vec![Message::user("find it")], &tx);
    // One response, sent as one message per content block.
    recorder.apply(Update::Assistant {
        id: "msg_1".into(),
        content: vec![json!({"type": "text", "text": "Looking."})],
    });
    recorder.apply(Update::Assistant {
        id: "msg_1".into(),
        content: vec![
            json!({"type": "tool_use", "id": "toolu_1", "name": "mcp__tamale__grep",
            "input": {"pattern": "fn seed", "description": "Find seed"}}),
        ],
    });
    recorder.apply(Update::ToolResults(vec![json!({"type": "tool_result",
        "tool_use_id": "toolu_1", "content": [{"type": "text", "text": "src/a.rs:1"}]})]));
    recorder.apply(Update::Assistant {
        id: "msg_2".into(),
        content: vec![
            json!({"type": "thinking", "thinking": "x", "signature": "s"}),
            json!({"type": "text", "text": "src/a.rs"}),
        ],
    });

    assert_eq!(recorder.history.len(), 4);
    let Message::Assistant { content, .. } = &recorder.history[1] else {
        panic!("expected assistant message");
    };
    assert_eq!(content.len(), 2);
    let AssistantContent::ToolCall(call) = &content[1] else {
        panic!("expected tool call");
    };
    assert_eq!(call.function.name, "grep");
    let Message::User { content } = &recorder.history[2] else {
        panic!("expected tool results");
    };
    let UserContent::ToolResult(result) = &content[0] else {
        panic!("expected tool result");
    };
    assert_eq!(result.name, "grep");
    assert_eq!(
        result.provider.as_ref().map(|p| p.call_id.as_str()),
        Some("toolu_1")
    );
    let Message::Assistant { content, .. } = &recorder.history[3] else {
        panic!("expected final answer");
    };
    assert!(matches!(&content[..], [AssistantContent::Text(t)] if t.text == "src/a.rs"));

    let mut calls = 0;
    let mut results = Vec::new();
    let mut snapshots = Vec::new();
    while let Ok(event) = rx.try_recv() {
        match event {
            AgentEvent::History(h) => snapshots.push(h.len()),
            AgentEvent::ToolCall {
                name, description, ..
            } => {
                assert_eq!((name.as_str(), description.as_str()), ("grep", "Find seed"));
                calls += 1;
            }
            AgentEvent::ToolResult { output, is_error } => results.push((output, is_error)),
            _ => {}
        }
    }
    assert_eq!(calls, 1);
    assert_eq!(results, vec![("src/a.rs:1".to_string(), false)]);
    // Text before the call, after its result, and the answer; never mid-call.
    assert_eq!(snapshots, vec![2, 3, 4]);
}

#[test]
fn labels_describe_the_account() {
    let mut cc = ClaudeCode::signed_out("claude".into(), None);
    assert_eq!(cc.label(), "Claude Code (signed out)");
    assert_eq!(cc.label_with_account(), "Claude Code (signed out)");
    cc.account = serde_json::from_value(json!({"loggedIn": true, "authMethod": "claude.ai",
        "subscriptionType": "max", "email": "a@b.c"}))
    .unwrap();
    assert_eq!(cc.label(), "Claude Code · Max");
    assert_eq!(cc.label_with_account(), "Claude Code · Max · a@b.c");
    let mut other = cc.clone();
    assert!(cc.same_account(&other));
    other.account.org_id = Some("another-org".into());
    assert!(!cc.same_account(&other));
    cc.account.subscription_type = None;
    cc.account.auth_method = Some("api_key".into());
    assert_eq!(cc.label(), "Claude Code · API key");
}

fn unrestricted() -> TurnCtx {
    let mut policy = Policy::new(&Settings::default().permissions, std::env::temp_dir());
    policy.mode = Mode::Auto;
    TurnCtx::new(policy.shared(), None)
}

async fn rpc_as(url: &str, token: &str, body: Value) -> (reqwest::StatusCode, String) {
    let response = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&body)
        .send()
        .await
        .unwrap();
    (response.status(), response.text().await.unwrap())
}

/// What the CLI sends.
async fn rpc(bridge: &Bridge, body: Value) -> (reqwest::StatusCode, String) {
    rpc_as(&bridge.url, &bridge.token, body).await
}

#[tokio::test]
async fn bridge_serves_tamale_tools_over_mcp() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let dir = std::env::temp_dir().join(format!("tamale-mcp-{}", crate::session::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("note.txt"), "pumpernickel\n").unwrap();
    let bridge = Bridge::start(Tools {
        ctx: Some(Mutex::new(unrestricted())),
        workspace: Workspace {
            cwd: dir.clone(),
            additional_dirs: vec![],
        },
        tx,
        role: crate::agent::Role::Coder,
        results: None,
        external: Vec::new(),
    })
    .await
    .unwrap();

    let (status, body) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0", "id": 1,
        "method": "initialize", "params": {"protocolVersion": "2025-11-25"}}),
    )
    .await;
    assert_eq!(status, 200);
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["result"]["protocolVersion"], "2025-11-25");

    let (status, _) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0",
        "method": "notifications/initialized"}),
    )
    .await;
    assert_eq!(status, 202);

    let (_, body) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0", "id": 2, "method": "server/discover"}),
    )
    .await;
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["error"]["code"], -32601);

    let (_, body) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    )
    .await;
    let body: Value = serde_json::from_str(&body).unwrap();
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"read_file") && names.contains(&"bash"));

    let path = dir.join("note.txt");
    let (_, body) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "read_file", "arguments": {"path": path}}}),
    )
    .await;
    let data = body
        .lines()
        .find_map(|l| l.strip_prefix("data: "))
        .expect("an SSE data line");
    let reply: Value = serde_json::from_str(data).unwrap();
    assert_eq!(reply["id"], 4);
    assert_eq!(reply["result"]["isError"], false);
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("pumpernickel")
    );

    // Without the token nothing answers, and no tool runs.
    let marker = dir.join("ran");
    let call = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {
        "name": "bash", "arguments": {"command": format!("touch {}", marker.display())}}});
    let (status, _) = rpc_as(&bridge.url, "nope", call.clone()).await;
    assert_eq!(status, 401);
    let unauthenticated = reqwest::Client::new()
        .post(&bridge.url)
        .json(&call)
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), 401);
    assert!(!marker.exists(), "a call without the token ran");
    // Anywhere else isn't found, token or not.
    let elsewhere = format!("{}/nope", bridge.url);
    let (status, _) = rpc_as(&elsewhere, &bridge.token, call).await;
    assert_eq!(status, 404);
    assert!(rx.try_recv().is_err(), "the bridge reports nothing itself");

    // What a CLI is told holds nothing another user could read and use.
    assert!(!bridge.url.contains(&bridge.token));
    assert!(
        !bridge.config().contains(&bridge.token),
        "{}",
        bridge.config()
    );
    assert!(
        bridge.config().contains("Bearer ${TAMALE_MCP_TOKEN}"),
        "{}",
        bridge.config()
    );

    drop(bridge);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn bridge_refuses_calls_without_a_turn() {
    let (tx, _rx) = mpsc::unbounded_channel();
    let bridge = Bridge::start(Tools {
        ctx: None,
        workspace: Workspace::current().unwrap(),
        tx,
        role: crate::agent::Role::Coder,
        results: None,
        external: Vec::new(),
    })
    .await
    .unwrap();
    let (_, body) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "bash", "arguments": {"command": "touch should-not-exist"}}}),
    )
    .await;
    assert!(body.contains(r#""isError":true"#));
    assert!(!std::path::Path::new("should-not-exist").exists());
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tamale-{name}-{}", crate::session::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn listed_servers_come_from_the_login_with_local_scope_first() {
    let dir = temp_dir("cc-state");
    let canonical = std::fs::canonicalize(&dir).unwrap();
    let state = json!({
        "mcpServers": {
            "slack": {"type": "http", "url": "https://user.example/mcp"},
            "gmail": {"type": "stdio", "command": "gmail-mcp"},
            "tamale": {"type": "stdio", "command": "not-tamale"},
            "unlisted": {"type": "stdio", "command": "anything"},
        },
        "projects": {canonical.to_string_lossy(): {"mcpServers": {
            "slack": {"type": "http", "url": "https://local.example/mcp"},
        }}},
    });
    let wanted: Vec<String> = ["slack", "gmail", "missing", "tamale"]
        .map(String::from)
        .into();
    let servers = server_definitions(&state, &dir, &wanted);
    let mut names: Vec<&String> = servers.keys().collect();
    names.sort();
    assert_eq!(names, ["gmail", "slack"]);
    assert_eq!(servers["slack"]["url"], "https://local.example/mcp");
    assert!(server_definitions(&Value::Null, &dir, &wanted).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

fn args_of(command: &Command) -> Vec<String> {
    command
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn flag(args: &[String], name: &str) -> Option<String> {
    let at = args.iter().position(|a| a == name)?;
    args.get(at + 1).cloned()
}

#[tokio::test]
async fn listed_servers_join_the_run_and_ask_tamale_first() {
    let dir = temp_dir("cc-login");
    std::fs::write(
        dir.join(".claude.json"),
        json!({"mcpServers": {
            "slack": {"type": "stdio", "command": "slack-mcp", "env": {"SLACK_TOKEN": "xoxb-secret"}},
            "unlisted": {"type": "stdio", "command": "anything"},
        }})
        .to_string(),
    )
    .unwrap();
    let cc = ClaudeCode::signed_out("claude".into(), Some(dir.clone())).with_mcp(&["slack".into()]);
    let settings = Settings::default();
    let turn = Turn {
        model: "claude-haiku-5-5".into(),
        history: vec![],
        prompt: "hi".into(),
        thread: None,
        config: settings.turn_config(0),
        workspace: Workspace {
            cwd: dir.clone(),
            additional_dirs: vec![],
        },
    };
    let run = |external| Run {
        prompt: "hi".into(),
        resume: None,
        persist: true,
        max_tokens: 1000,
        reasoning: turn.config.reasoning,
        external,
    };
    let (tx, _rx) = mpsc::unbounded_channel();
    let servers = cc.external_servers(&dir);
    let mut tools = cli::tools(&turn, None, &tx);
    tools.external = servers.keys().cloned().collect();
    let bridge = Bridge::start(tools).await.unwrap();

    let config = McpConfig::write(&bridge, servers).unwrap();
    let args = args_of(&cc.args(&turn, &run(true), &bridge, &config));
    assert!(
        args.contains(&"--strict-mcp-config".to_string()),
        "never the repository's servers"
    );
    assert_eq!(
        flag(&args, "--permission-prompt-tool").as_deref(),
        Some(mcp::APPROVE_TOOL)
    );
    assert_eq!(
        flag(&args, "--disallowedTools").as_deref(),
        Some(mcp::APPROVE_TOOL)
    );
    assert!(
        !args.iter().any(|a| a.contains("xoxb-secret")),
        "keys stay off the command line"
    );
    let file = PathBuf::from(flag(&args, "--mcp-config").unwrap());
    let written: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(
        written["mcpServers"]["slack"]["env"]["SLACK_TOKEN"],
        "xoxb-secret"
    );
    assert_eq!(written["mcpServers"]["tamale"]["url"], bridge.url.as_str());
    assert!(written["mcpServers"].get("unlisted").is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "only this user can read it");
    }
    drop(config);
    assert!(!file.exists(), "removed when the run ends");

    // Without servers (none listed, a chef, or compacting) the run is as before.
    let plain = McpConfig::write(&bridge, Map::new()).unwrap();
    let args = args_of(&cc.args(&turn, &run(false), &bridge, &plain));
    assert_eq!(flag(&args, "--mcp-config"), Some(bridge.config()));
    assert!(!args.iter().any(|a| a == "--permission-prompt-tool"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn mcp_list_lines_become_names_and_statuses() {
    let output = "Checking MCP server health…\n\n\
slack: https://mcp.slack.com/mcp (HTTP) - ✔ Connected\n\
gmail: npx -y gmail-mcp - ! Needs authentication\n\
claude.ai Notion: https://mcp.notion.com/mcp - ✔ Connected\n\
repo: python3 server.py - ⏸ Pending approval (run `claude` to approve)\n";
    assert_eq!(
        parse_mcp_list(output),
        [
            ("slack", "✔ Connected"),
            ("gmail", "! Needs authentication"),
            ("claude.ai Notion", "✔ Connected"),
            ("repo", "⏸ Pending approval (run `claude` to approve)"),
        ]
        .map(|(n, s)| (n.to_string(), s.to_string()))
    );
    assert!(
        parse_mcp_list("No MCP servers configured. Use `claude mcp add` to add a server.")
            .is_empty()
    );
}

#[test]
fn mcp_rows_show_what_tamale_uses_and_what_it_never_loads() {
    let dir = temp_dir("cc-rows");
    let canonical = std::fs::canonicalize(&dir).unwrap();
    let state = json!({
        "mcpServers": {"slack": {}, "notes": {}},
        "projects": {canonical.to_string_lossy(): {"mcpServers": {"slack": {}, "jira": {}}}},
    });
    let servers = login_servers(&state, &dir);
    assert_eq!(
        servers,
        [
            ("jira".to_string(), "local"),
            ("notes".into(), "user"),
            ("slack".into(), "local")
        ]
    );
    let listed: Vec<String> = ["slack", "gmail"].map(String::from).into();
    let health: Vec<(String, String)> = [
        ("slack", "✔ Connected"),
        ("jira", "✗ Failed to connect"),
        ("claude.ai Notion", "✔ Connected"),
    ]
    .map(|(n, s)| (n.to_string(), s.to_string()))
    .into();
    let row = |name: &str, scope, status: Option<&str>, used| McpServer {
        name: name.into(),
        scope,
        status: status.map(Into::into),
        used,
    };
    let rows = mcp_rows(&listed, &servers, &health);
    assert_eq!(
        rows,
        [
            row("jira", Some("local"), Some("✗ Failed to connect"), false),
            row("notes", Some("user"), None, false),
            row("slack", Some("local"), Some("✔ Connected"), true),
            row("gmail", None, None, true),
            row("claude.ai Notion", None, Some("✔ Connected"), false),
        ]
    );
    let toggleable: Vec<bool> = rows.iter().map(McpServer::toggleable).collect();
    assert_eq!(toggleable, [true, true, true, true, false]);
    // Before the check: the same, without statuses or what only Claude Code loads.
    assert_eq!(mcp_rows(&listed, &servers, &[]).len(), 4);
    let _ = std::fs::remove_dir_all(dir);
}

/// What the bridge's approve tool answered, as Claude Code reads it.
fn verdict(body: &str) -> Value {
    let data = body
        .lines()
        .find_map(|l| l.strip_prefix("data: "))
        .expect("an SSE data line");
    let reply: Value = serde_json::from_str(data).unwrap();
    serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn approve(id: u64, tool: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "approve",
        "arguments": {"tool_name": tool, "input": {"query": "lunch"}, "tool_use_id": "toolu_1"}}})
}

#[tokio::test]
async fn the_bridge_approves_listed_servers_by_the_rules_and_the_user() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut policy = Policy::new(&Settings::default().permissions, std::env::temp_dir());
    policy.mode = Mode::Ask;
    let bridge = Bridge::start(Tools {
        ctx: Some(Mutex::new(TurnCtx::new(policy.shared(), None))),
        workspace: Workspace::current().unwrap(),
        tx,
        role: crate::agent::Role::Coder,
        results: None,
        external: vec!["slack".into()],
    })
    .await
    .unwrap();

    let (_, body) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    )
    .await;
    assert!(body.contains(r#""name":"approve""#), "{body}");

    // A server that isn't listed is refused without asking.
    let (_, body) = rpc(&bridge, approve(2, "mcp__gmail__send")).await;
    let answer = verdict(&body);
    assert_eq!(answer["behavior"], "deny");
    assert!(
        answer["message"]
            .as_str()
            .unwrap()
            .contains("backend.mcp.claude")
    );
    assert!(rx.try_recv().is_err());

    // A listed one asks the user, and their answer goes back.
    for (id, approval, behavior) in [
        (3, crate::permissions::Approval::Allow, "allow"),
        (
            4,
            crate::permissions::Approval::Deny {
                reason: Some("not now".into()),
            },
            "deny",
        ),
    ] {
        let user = async {
            match rx.recv().await {
                Some(AgentEvent::Approve { name, reply, .. }) => {
                    assert_eq!(name, "mcp__slack__search");
                    let _ = reply.send(approval);
                }
                _ => panic!("expected an approval prompt"),
            }
        };
        let ((_, body), ()) = tokio::join!(rpc(&bridge, approve(id, "mcp__slack__search")), user);
        let answer = verdict(&body);
        assert_eq!(answer["behavior"], behavior);
        if behavior == "allow" {
            assert_eq!(answer["updatedInput"]["query"], "lunch");
        } else {
            assert!(answer["message"].as_str().unwrap().contains("not now"));
        }
    }
}

#[tokio::test]
async fn without_listed_servers_there_is_no_approve_tool() {
    let (tx, _rx) = mpsc::unbounded_channel();
    let tools = |external: Vec<String>, tx| Tools {
        ctx: None,
        workspace: Workspace::current().unwrap(),
        tx,
        role: crate::agent::Role::Coder,
        results: None,
        external,
    };
    let bridge = Bridge::start(tools(vec![], tx.clone())).await.unwrap();
    let (_, body) = rpc(
        &bridge,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    )
    .await;
    assert!(!body.contains(r#""name":"approve""#));

    // While compacting (no turn), even a listed server is refused.
    let bridge = Bridge::start(tools(vec!["slack".into()], tx))
        .await
        .unwrap();
    let (_, body) = rpc(&bridge, approve(1, "mcp__slack__search")).await;
    assert_eq!(verdict(&body)["behavior"], "deny");
}

/// Runs against the installed, signed-in `claude` CLI:
/// `cargo test live_claude_code -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn live_claude_code_continues_and_compacts() {
    let cc = ClaudeCode::connect("claude".into(), None).await.unwrap();
    assert!(
        cc.account.logged_in,
        "sign in with `claude auth login` first"
    );
    let settings = Settings::default();
    let turn = |history: Vec<Message>, prompt: &str, thread: Option<String>| Turn {
        model: "claude-haiku-5-5".into(),
        history,
        prompt: prompt.into(),
        thread,
        config: settings.turn_config(0),
        workspace: Workspace::current().unwrap(),
    };
    async fn drive(
        future: impl std::future::Future<Output = ()>,
        mut rx: mpsc::UnboundedReceiver<AgentEvent>,
    ) -> (Vec<Message>, Option<String>, String) {
        future.await;
        let (mut history, mut thread, mut text) = (Vec::new(), None, String::new());
        while let Ok(event) = rx.try_recv() {
            match event {
                AgentEvent::History(h) => history = h,
                AgentEvent::Thread(id) => thread = Some(id),
                AgentEvent::TextDelta(t) => text.push_str(&t),
                AgentEvent::Error(e) => panic!("{e}"),
                _ => {}
            }
        }
        (history, thread, text)
    }

    let mut history = vec![Message::user(
        "Remember the word 'quince'. Reply with just OK.",
    )];
    let (tx, rx) = mpsc::unbounded_channel();
    let first = turn(
        history.clone(),
        "Remember the word 'quince'. Reply with just OK.",
        None,
    );
    let (h, thread, _) = drive(cc.clone().run(first, unrestricted(), tx), rx).await;
    history = h;
    assert!(thread.is_some());

    // Continue the same Claude Code session.
    agent::push_user_text(&mut history, "What word? One word.".into());
    let (tx, rx) = mpsc::unbounded_channel();
    let second = turn(history.clone(), "What word? One word.", thread.clone());
    let (h, _, text) = drive(cc.clone().run(second, unrestricted(), tx), rx).await;
    assert!(text.to_lowercase().contains("quince"), "{text}");

    // Compact, then a fresh session sees only the summary.
    let (tx, rx) = mpsc::unbounded_channel();
    let (summary, _, _) = drive(cc.clone().compact(turn(h, "", thread), None, tx), rx).await;
    assert_eq!(summary.len(), 1);
    let mut history = summary;
    agent::push_user_text(
        &mut history,
        "Which word did I ask you to remember? One word.".into(),
    );
    let (tx, rx) = mpsc::unbounded_channel();
    let third = turn(
        history,
        "Which word did I ask you to remember? One word.",
        None,
    );
    let (_, _, text) = drive(cc.run(third, unrestricted(), tx), rx).await;
    assert!(text.to_lowercase().contains("quince"), "{text}");
}
