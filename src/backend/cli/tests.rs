use serde_json::json;

use super::*;

#[test]
fn replays_earlier_conversation_without_the_new_prompt() {
    let mut history = vec![
        Message::user("first"),
        Message::Assistant {
            id: None,
            content: vec![
                AssistantContent::text("checking"),
                AssistantContent::tool_call("t1", "read_file", json!({"path": "a.rs"})),
            ],
        },
        Message::User {
            content: vec![UserContent::tool_result_from_wire(
                "t1",
                "read_file",
                vec![ToolResultContent::text("x".repeat(SEED_RESULT_CHARS + 10))],
            )],
        },
    ];
    agent::push_user_text(&mut history, "next".into());

    let prior = without_prompt(&history, "next");
    assert_eq!(prior.len(), 3);
    let Message::User { content } = &prior[2] else {
        panic!("tool results stay");
    };
    assert_eq!(content.len(), 1);

    let prompt = seed(&prior, "next");
    assert!(prompt.starts_with("<previous_conversation>"));
    assert!(prompt.contains("[user]\nfirst\n"));
    assert!(prompt.contains("[assistant]\nchecking\n"));
    assert!(prompt.contains(r#"[tool call] read_file {"path":"a.rs"}"#));
    assert!(prompt.contains("… [shortened]"));
    assert!(prompt.ends_with("</previous_conversation>\n\nnext"));

    assert_eq!(without_prompt(&[Message::user("only")], "only").len(), 0);
    assert_eq!(seed(&[], "only"), "only");
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_reads_the_prompt_and_reports_each_json_line_then_how_it_ended() {
    let mut command = Command::new("sh");
    command.args([
        "-c",
        r#"read -r prompt; echo "not json"; echo "{\"said\":\"$prompt\"}"; echo "went wrong" >&2; exit 3"#,
    ]);
    let mut events = Vec::new();
    let (mut connection, _rx) = connection();
    let dir = std::env::temp_dir();
    let exit = stream(command, &dir, "hello\n".into(), &mut connection, |event| {
        events.push(event);
        Sign::Model
    })
    .await
    .unwrap()
    .expect("it ended by itself");
    assert_eq!(events, [json!({"said": "hello"})]);
    assert_eq!(
        exit.unfinished("The CLI").await.to_string(),
        "The CLI exited (exit status: 3) before finishing the response: went wrong"
    );
}

/// A connection that may be quiet for a moment only.
fn connection() -> (Connection, mpsc::UnboundedReceiver<AgentEvent>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let quiet = Duration::from_millis(300);
    (Connection::new(quiet, Default::default(), tx), rx)
}

/// Runs a CLI that says one thing and then nothing, on a machine that sleeps right after it
/// started, for up to three seconds. Whether it was stopped.
#[cfg(unix)]
async fn silent_after_a_sleep(connection: &mut Connection, sign: Sign) -> bool {
    let (slept, sleeps) = crate::power::tests::sleeper();
    connection.sleeps = sleeps;
    slept.store(3600, Ordering::Relaxed);
    let mut command = Command::new("sh");
    // It speaks after the wake was noticed.
    command.args(["-c", r#"sleep 0.1; echo "{}"; exec sleep 60"#]);
    let dir = std::env::temp_dir();
    let run = stream(command, &dir, String::new(), connection, |_| sign);
    match tokio::time::timeout(Duration::from_secs(3), run).await {
        Ok(ended) => {
            assert!(ended.unwrap().is_none(), "stopped, not ended");
            true
        }
        Err(_) => false,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_thats_silent_after_a_sleep_is_stopped_unless_a_tool_or_the_model_explains_it() {
    let (mut hung, _a) = connection();
    let (mut heard, _b) = connection();
    let (mut own_tool, _c) = connection();
    let (mut our_tool, _d) = connection();
    our_tool.calls.store(1, Ordering::Relaxed);
    let stopped = tokio::join!(
        silent_after_a_sleep(&mut hung, Sign::Other),
        silent_after_a_sleep(&mut heard, Sign::Model),
        silent_after_a_sleep(&mut own_tool, Sign::Tool),
        silent_after_a_sleep(&mut our_tool, Sign::Other),
    );
    assert_eq!(stopped, (true, false, false, false));
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_is_taken_up_again_and_any_other_failure_isnt() {
    let failed = |text: &str| {
        Ok(Outcome {
            is_error: true,
            text: text.into(),
            signed_out: None,
        })
    };
    let (mut connection, mut rx) = connection();
    let mut told = 0;
    // Nothing heard: the same prompt goes in again.
    let slept = Err(anyhow!(power::SLEPT));
    assert_eq!(connection.again(&slept, || told += 1).await, Some(false));
    // Heard: the session has it, and the run carries on.
    connection.heard = true;
    let cut = failed("API Error: Connection error.");
    assert_eq!(connection.again(&cut, || told += 1).await, Some(true));
    assert_eq!(told, 2);
    let Some(AgentEvent::Retry { error, .. }) = rx.recv().await else {
        panic!("the user is told");
    };
    assert_eq!(error, power::SLEPT);

    let done = Ok(Outcome {
        is_error: false,
        text: "Connection error.".into(),
        signed_out: None,
    });
    for ended in [
        done,
        failed("You've hit your limit"),
        failed("Invalid model"),
        Err(anyhow!("The CLI exited (exit status: 3)")),
    ] {
        assert_eq!(connection.again(&ended, || told += 1).await, None);
    }
    assert_eq!(told, 2);

    // One that's lost over and over though nothing slept comes to an end.
    let (mut connection, _rx) = self::connection();
    let mut again = 0;
    crate::power::expect_answers();
    loop {
        connection.heard = true;
        connection.patience.answered();
        if connection
            .again(&failed("Unable to connect to API (ENOTFOUND)"), || ())
            .await
            .is_none()
        {
            break;
        }
        again += 1;
    }
    assert_eq!(again, MAX_LOST);
}
