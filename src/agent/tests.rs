use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use rig_core::completion::message::ReasoningContent;
use rig_core::completion::{CompletionRequest, CompletionResponse};
use rig_core::streaming::{
    RawStreamingChoice, RawStreamingToolCall, StreamFinal, StreamingCompletionResponse,
    ToolCallDeltaContent, ToolInputEnd, UnparseableToolInput,
};
use serde_json::json;

use super::models::context_window;
use super::*;
use crate::config::Settings;
use crate::permissions::{Mode, Policy};
use rig_core::completion::CompletionError;

/// Tools run without approval or checkpoints.
fn unrestricted() -> TurnCtx {
    let mut policy = Policy::new(&Settings::default().permissions, std::env::temp_dir());
    policy.mode = Mode::Auto;
    TurnCtx::new(policy.shared(), None)
}

#[derive(Clone, Default)]
struct Model {
    requests: Arc<Mutex<Vec<CompletionRequest>>>,
    responses: Arc<Mutex<VecDeque<Vec<RawStreamingChoice>>>>,
    omit_final: bool,
}

impl CompletionModel for Model {
    async fn completion(
        &self,
        _: CompletionRequest,
    ) -> Result<CompletionResponse, CompletionError> {
        panic!("tamale should stream requests")
    }

    async fn stream(
        &self,
        request: CompletionRequest,
    ) -> Result<StreamingCompletionResponse, CompletionError> {
        self.requests.lock().unwrap().push(request);
        let mut response = self.responses.lock().unwrap().pop_front().unwrap();
        if !self.omit_final
            && !response
                .iter()
                .any(|c| matches!(c, RawStreamingChoice::FinalResponse(_)))
        {
            response.push(final_response(FinishReason::Stop));
        }
        Ok(StreamingCompletionResponse::stream(
            "anthropic",
            Box::pin(futures::stream::iter(response.into_iter().map(Ok))),
        ))
    }
}

fn final_response(reason: FinishReason) -> RawStreamingChoice {
    RawStreamingChoice::FinalResponse(
        StreamFinal::new(
            "anthropic",
            Usage {
                output_tokens: 10,
                ..Usage::default()
            },
        )
        .with_finish_reason(reason),
    )
}

#[tokio::test]
async fn token_limits_continue_text_thinking_and_empty_responses() {
    let signed = ReasoningContent::Text {
        text: String::new(),
        signature: Some("signed-state".into()),
    };
    let model = Model::new(vec![
        vec![
            RawStreamingChoice::Message("Part one. ".into()),
            final_response(FinishReason::Length),
        ],
        vec![
            RawStreamingChoice::Reasoning {
                id: "thinking-1".into(),
                provider_id: None,
                content: signed.clone(),
            },
            final_response(FinishReason::Length),
        ],
        vec![final_response(FinishReason::Length)],
        vec![RawStreamingChoice::Message("Finished.".into())],
    ]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut history = vec![Message::user("Complete the long task")];
    run_inner(
        model.clone(),
        &mut history,
        Settings::default().turn_config(0),
        &Workspace::current().unwrap(),
        &mut unrestricted(),
        &tx,
    )
    .await
    .unwrap();

    let requests = model.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|r| r.max_tokens == Some(64000)));
    assert!(history.iter().any(|message| matches!(message, Message::Assistant { content, .. }
        if content.iter().any(|c| matches!(c, AssistantContent::Reasoning(r) if r.content == vec![signed.clone()])))));
    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::Continuing(_)))
            .count(),
        3
    );
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Part one. Finished.");
    let output: u64 = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Usage(u) => Some(u.output_tokens),
            _ => None,
        })
        .sum();
    assert_eq!(output, 40);
}

#[tokio::test]
async fn truncated_tools_are_not_executed_or_replayed() {
    // Even a complete call from a cut-off message must be reissued. Include
    // an incomplete JSON call to exercise Rig's in-band parsing error too.
    let model = Model::new(vec![
        vec![
            RawStreamingChoice::ToolCall(RawStreamingToolCall::new(
                "tool-1",
                "unknown_test_tool".into(),
                json!({}),
            )),
            RawStreamingChoice::ToolCallDelta {
                id: "tool-2".into(),
                content: ToolCallDeltaContent::Name("write_file".into()),
            },
            RawStreamingChoice::ToolCallDelta {
                id: "tool-2".into(),
                content: ToolCallDeltaContent::Delta("{\"path\":\"unfinished".into()),
            },
            RawStreamingChoice::ToolInputEnd(ToolInputEnd::new(
                "tool-2",
                UnparseableToolInput::Error,
            )),
            RawStreamingChoice::Reasoning {
                id: "thinking-1".into(),
                provider_id: None,
                content: ReasoningContent::Text {
                    text: "unfinished thinking".into(),
                    signature: None,
                },
            },
            final_response(FinishReason::Length),
        ],
        vec![RawStreamingChoice::ToolCall(RawStreamingToolCall::new(
            "tool-3",
            "unknown_test_tool".into(),
            json!({}),
        ))],
        vec![RawStreamingChoice::Message("Finished.".into())],
    ]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut history = vec![Message::user("Do the task")];
    run_inner(
        model.clone(),
        &mut history,
        Settings::default().turn_config(0),
        &Workspace::current().unwrap(),
        &mut unrestricted(),
        &tx,
    )
    .await
    .unwrap();

    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::ToolCall { .. }))
            .count(),
        1
    );
    let requests = model.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        !requests[1]
            .chat_history
            .iter()
            .any(|m| matches!(m, Message::Assistant { .. }))
    );
    assert!(!history.iter().any(|m| matches!(m, Message::Assistant { content, .. }
        if content.iter().any(|c| matches!(c, AssistantContent::ToolCall(tc) if tc.id == "tool-1" || tc.id == "tool-2")))));
}

#[tokio::test]
async fn empty_truncation_after_tools_keeps_tool_results_first() {
    let model = Model::new(vec![
        vec![RawStreamingChoice::ToolCall(RawStreamingToolCall::new(
            "tool-1",
            "unknown_test_tool".into(),
            json!({}),
        ))],
        vec![final_response(FinishReason::Length)],
        vec![RawStreamingChoice::Message("Finished".into())],
    ]);
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut history = vec![Message::user("Task")];
    run_inner(
        model.clone(),
        &mut history,
        Settings::default().turn_config(0),
        &Workspace::current().unwrap(),
        &mut unrestricted(),
        &tx,
    )
    .await
    .unwrap();
    let requests = model.requests.lock().unwrap();
    let Some(Message::User { content }) = requests[2].chat_history.last() else {
        panic!("missing tool results");
    };
    assert!(matches!(content.first(), Some(UserContent::ToolResult(_))));
    assert!(matches!(content.last(), Some(UserContent::Text(_))));
}

#[tokio::test]
async fn compaction_continues_truncated_summary_and_counts_all_usage() {
    let model = Model::new(vec![
        vec![
            RawStreamingChoice::Message("Task: implement. ".into()),
            final_response(FinishReason::Length),
        ],
        vec![RawStreamingChoice::Message("Next: verify.".into())],
    ]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let history = compact_history(
        &model,
        "system",
        &[],
        &[Message::user("Task")],
        None,
        Settings::default().turn_config(0),
        &tx,
    )
    .await
    .unwrap();
    assert!(
        serde_json::to_string(&history)
            .unwrap()
            .contains("Task: implement. Next: verify.")
    );
    assert!(
        model
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.max_tokens == Some(8000))
    );
    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Compacted { usage, .. } if usage.output_tokens == 20))
    );
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::TextDelta(_))));
}

#[tokio::test]
async fn context_limit_compacts_and_resumes_the_task() {
    let model = Model::new(vec![
        vec![
            RawStreamingChoice::Message("Progress. ".into()),
            final_response(FinishReason::Other("model_context_window_exceeded".into())),
        ],
        vec![RawStreamingChoice::Message(
            "Summary with remaining work".into(),
        )],
        vec![RawStreamingChoice::Message("Finished.".into())],
    ]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut history = vec![Message::user("Task")];
    run_inner(
        model.clone(),
        &mut history,
        Settings::default().turn_config(0),
        &Workspace::current().unwrap(),
        &mut unrestricted(),
        &tx,
    )
    .await
    .unwrap();
    let requests = model.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1].max_tokens, Some(8000));
    assert!(
        serde_json::to_string(&requests[2].chat_history)
            .unwrap()
            .contains("Summary with remaining work")
    );
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|e| matches!(e, AgentEvent::Compacted { .. }))
    );
}

#[tokio::test]
async fn empty_end_turn_recovers_once_then_reports_failure() {
    for recover in [true, false] {
        let second = if recover {
            vec![RawStreamingChoice::Message("Finished.".into())]
        } else {
            vec![]
        };
        let model = Model::new(vec![vec![], second]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        run(
            model.clone(),
            vec![Message::user("Task")],
            Settings::default().turn_config(0),
            Workspace::current().unwrap(),
            unrestricted(),
            tx,
        )
        .await;
        assert_eq!(model.requests.lock().unwrap().len(), 2);
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(
            events.iter().any(|e| matches!(e, AgentEvent::Error(_))),
            !recover
        );
        assert!(matches!(events.last(), Some(AgentEvent::Done)));
    }
}

#[tokio::test]
async fn pause_turn_replays_the_assistant_without_adding_user_input() {
    let model = Model::new(vec![
        vec![
            RawStreamingChoice::Message("Progress".into()),
            final_response(FinishReason::Other("pause_turn".into())),
        ],
        vec![RawStreamingChoice::Message("Finished".into())],
    ]);
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut history = vec![Message::user("Task")];
    run_inner(
        model.clone(),
        &mut history,
        Settings::default().turn_config(0),
        &Workspace::current().unwrap(),
        &mut unrestricted(),
        &tx,
    )
    .await
    .unwrap();
    let requests = model.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(matches!(
        requests[1].chat_history.last(),
        Some(Message::Assistant { .. })
    ));
}

#[tokio::test]
async fn refusal_and_unknown_stop_reasons_report_errors_without_running_tools() {
    for reason in [
        FinishReason::ContentFilter,
        FinishReason::Other("unexpected_reason".into()),
    ] {
        let model = Model::new(vec![vec![
            RawStreamingChoice::ToolCall(RawStreamingToolCall::new(
                "tool-1",
                "unknown_test_tool".into(),
                json!({}),
            )),
            final_response(reason),
        ]]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        run(
            model.clone(),
            vec![Message::user("Task")],
            Settings::default().turn_config(0),
            Workspace::current().unwrap(),
            unrestricted(),
            tx,
        )
        .await;
        assert_eq!(model.requests.lock().unwrap().len(), 1);
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Error(_))));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AgentEvent::ToolCall { .. } | AgentEvent::Retry { .. }))
        );
        assert!(matches!(events.last(), Some(AgentEvent::Done)));
    }
}

#[tokio::test]
async fn incomplete_streams_retry_instead_of_looking_finished() {
    let mut model = Model::new(vec![vec![RawStreamingChoice::Message("Partial".into())]; 2]);
    model.omit_final = true;
    let mut settings = Settings::default();
    settings.agent.max_retries = 1;
    let (tx, mut rx) = mpsc::unbounded_channel();
    run(
        model.clone(),
        vec![Message::user("Task")],
        settings.turn_config(0),
        Workspace::current().unwrap(),
        unrestricted(),
        tx,
    )
    .await;
    assert_eq!(model.requests.lock().unwrap().len(), 2);
    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(events.iter().any(|e| matches!(e, AgentEvent::Retry { .. })));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Error(e) if e.contains("final response")))
    );
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::History(_))));
}

#[derive(Clone)]
struct StallingModel {
    calls: Arc<std::sync::atomic::AtomicU32>,
    stall_opening: bool,
}

impl CompletionModel for StallingModel {
    async fn completion(
        &self,
        _: CompletionRequest,
    ) -> Result<CompletionResponse, CompletionError> {
        unreachable!()
    }

    async fn stream(
        &self,
        _: CompletionRequest,
    ) -> Result<StreamingCompletionResponse, CompletionError> {
        if self
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            == 0
        {
            if self.stall_opening {
                return std::future::pending().await;
            }
            return Ok(StreamingCompletionResponse::stream(
                "anthropic",
                Box::pin(
                    futures::stream::iter([Ok(RawStreamingChoice::Message("Partial".into()))])
                        .chain(futures::stream::pending()),
                ),
            ));
        }
        Ok(StreamingCompletionResponse::stream(
            "anthropic",
            Box::pin(futures::stream::iter([
                Ok(RawStreamingChoice::Message("Recovered".into())),
                Ok(final_response(FinishReason::Stop)),
            ])),
        ))
    }
}

#[tokio::test]
async fn stalled_opening_and_stream_retry_and_recover() {
    for stall_opening in [true, false] {
        let model = StallingModel {
            calls: Arc::default(),
            stall_opening,
        };
        let mut settings = Settings::default();
        settings.agent.request_timeout_secs = 1;
        settings.agent.max_retries = 1;
        let (tx, mut rx) = mpsc::unbounded_channel();
        run(
            model.clone(),
            vec![Message::user("Task")],
            settings.turn_config(0),
            Workspace::current().unwrap(),
            unrestricted(),
            tx,
        )
        .await;
        assert_eq!(model.calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::Retry { error, .. } if error.contains("timeout")))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::TextDelta(t) if t == "Recovered"))
        );
        assert!(!events.iter().any(|e| matches!(e, AgentEvent::Error(_))));
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_lost_to_a_sleep_is_asked_again_soon_and_isnt_a_failed_attempt() {
    for stall_opening in [true, false] {
        let model = StallingModel {
            calls: Arc::default(),
            stall_opening,
        };
        let mut settings = Settings::default();
        // Five minutes of being awake is what it would have had, and one attempt.
        settings.agent.request_timeout_secs = 300;
        settings.agent.max_retries = 1;
        let (slept, sleeps) = crate::power::tests::sleeper();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let history = [Message::user("Task")];
        let asked = request::Asked {
            preamble: "",
            tool_defs: &[],
            history: &history,
            config: settings.turn_config(0),
            stream_text: true,
        };
        let start = tokio::time::Instant::now();
        slept.store(8 * 3600, std::sync::atomic::Ordering::Relaxed);
        let answered = request::request_through(&model, asked, sleeps, &tx).await;
        assert!(answered.is_ok());
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert!(
            events.iter().any(
                |e| matches!(e, AgentEvent::Retry { error, .. } if error.contains("was asleep"))
            )
        );
    }
}

impl Model {
    fn new(responses: Vec<Vec<RawStreamingChoice>>) -> Self {
        Self {
            responses: Arc::new(Mutex::new(responses.into())),
            ..Self::default()
        }
    }
}

#[test]
fn thinking_defaults_on_and_parses_modes() {
    assert_eq!(Reasoning::default().thinking, Thinking::Adaptive);
    for name in ["adaptive", "on", " ON "] {
        assert_eq!(Thinking::parse(name), Some(Thinking::Adaptive));
    }
    for name in ["off", "disabled", " OFF "] {
        assert_eq!(Thinking::parse(name), Some(Thinking::Off));
    }
    assert_eq!(Thinking::parse("typo"), None);
}

#[test]
fn a_model_that_always_thinks_is_never_asked_not_to() {
    let off = Reasoning {
        thinking: Thinking::Off,
        ..Reasoning::default()
    };
    for model in [
        "claude-opus-5-5",
        "anthropic/claude-sonnet-5-5",
        "claude-fable-5-2",
        "claude-mythos-5-1",
    ] {
        assert_eq!(off.for_model(model).thinking, Thinking::Adaptive, "{model}");
    }
    // A model that takes `disabled` keeps it, and so does an API with no such setting.
    for model in ["claude-opus-5", "claude-opus-4-8", "claude-sonnet-5"] {
        assert_eq!(off.for_model(model).thinking, Thinking::Off, "{model}");
    }
    let openai = Reasoning {
        dialect: Dialect::OpenAi,
        ..off
    };
    assert_eq!(openai.for_model("claude-opus-5-5").thinking, Thinking::Off);
}

#[tokio::test]
async fn a_denied_call_is_told_to_ask_only_where_someone_can_answer() {
    let settings = crate::permissions::PermissionSettings {
        mode: Mode::Auto,
        allow: Vec::new(),
        deny: vec![crate::permissions::Rule::parse("bash:rm *").unwrap()],
    };
    let policy = || Policy::new(&settings, std::env::temp_dir()).shared();
    let (tx, _rx) = mpsc::unbounded_channel();
    let args = json!({ "command": "rm -rf build" });

    let alone = TurnCtx::new(policy(), None)
        .authorize("bash", &args, &tx)
        .await
        .unwrap_err();
    assert!(alone.contains("permission rule `bash:rm *`"), "{alone}");
    assert!(!alone.contains("ask the user"), "{alone}");

    let attended = TurnCtx::new(policy(), None)
        .interactive()
        .authorize("bash", &args, &tx)
        .await
        .unwrap_err();
    assert!(attended.contains("ask the user"), "{attended}");
}

#[tokio::test]
async fn tool_followup_preserves_thinking_and_effort() {
    // Cover normal, signature-only, and redacted thinking. All carry provider
    // state that must survive even though the UI only receives answer text.
    let blocks = [
        ReasoningContent::Text {
            text: "Check the tool result.".into(),
            signature: Some("signed-thinking".into()),
        },
        ReasoningContent::Text {
            text: String::new(),
            signature: Some("signature-only".into()),
        },
        ReasoningContent::Redacted {
            data: "opaque-data".into(),
        },
    ];
    let mut first: Vec<_> = blocks
        .iter()
        .enumerate()
        .map(|(i, content)| RawStreamingChoice::Reasoning {
            id: format!("thinking-{i}").into(),
            provider_id: None,
            content: content.clone(),
        })
        .collect();
    // An unknown tool exercises the result loop without filesystem side effects.
    first.push(RawStreamingChoice::ToolCall(RawStreamingToolCall::new(
        "tool-1",
        "unknown_test_tool".into(),
        json!({}),
    )));
    let model = Model::new(vec![
        first,
        vec![RawStreamingChoice::Message("Done".into())],
    ]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut history = vec![Message::user("Do the task")];
    let mut settings = Settings::default();
    settings.agent.max_tokens = 2048;
    settings.model.effort = Some(Effort::High);
    run_inner(
        model.clone(),
        &mut history,
        settings.turn_config(0),
        &Workspace::current().unwrap(),
        &mut unrestricted(),
        &tx,
    )
    .await
    .unwrap();

    let requests = model.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests.iter() {
        assert_eq!(request.max_tokens, Some(2048));
        assert_eq!(
            request.additional_params,
            Some(json!({
                "thinking": {
                    "type": "adaptive",
                    "block_binding": { "prefix_mismatch_behavior": "drop_block" },
                },
                "output_config": { "effort": "high" },
            }))
        );
    }
    let content = requests[1]
        .chat_history
        .iter()
        .find_map(|message| match message {
            Message::Assistant { content, .. } => Some(content),
            _ => None,
        })
        .expect("missing assistant turn before tool results");
    let replayed: Vec<_> = content
        .iter()
        .filter_map(|c| match c {
            AssistantContent::Reasoning(r) => Some(r.content.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(replayed, blocks);
    let mut text = String::new();
    while let Ok(event) = rx.try_recv() {
        if let AgentEvent::TextDelta(delta) = event {
            text.push_str(&delta);
        }
    }
    assert_eq!(text, "Done");
}

#[tokio::test]
async fn thinking_is_kept_but_not_sent_while_it_is_off() {
    let thought = || {
        AssistantContent::Reasoning(
            rig_core::completion::message::Reasoning::new_with_signature(
                "Earlier thinking",
                Some("signed".into()),
            ),
        )
    };
    let mut history = vec![
        Message::user("Task"),
        Message::Assistant {
            id: None,
            content: vec![thought(), AssistantContent::text("Progress")],
        },
        Message::user("Go on"),
    ];
    let model = Model::new(vec![vec![RawStreamingChoice::Message("Done".into())]]);
    let mut settings = Settings::default();
    settings.model.thinking = Thinking::Off;
    let (tx, _rx) = mpsc::unbounded_channel();
    run_inner(
        model.clone(),
        &mut history,
        settings.turn_config(0),
        &Workspace::current().unwrap(),
        &mut unrestricted(),
        &tx,
    )
    .await
    .unwrap();

    let thinks = |messages: &[Message]| {
        messages.iter().any(|m| {
            matches!(m, Message::Assistant { content, .. }
                if content.iter().any(|c| matches!(c, AssistantContent::Reasoning(_))))
        })
    };
    let requests = model.requests.lock().unwrap();
    let sent: Vec<Message> = requests[0].chat_history.iter().cloned().collect();
    assert!(!thinks(&sent));
    assert!(sent.contains(&Message::assistant("Progress")));
    assert!(thinks(&history), "the conversation lost its thinking");
}

#[tokio::test]
async fn manual_and_automatic_compaction_use_configured_limits_and_thinking() {
    for thinking in [Thinking::Adaptive, Thinking::Off] {
        let model = Model::new(vec![
            vec![RawStreamingChoice::Message("Summary".into())],
            vec![RawStreamingChoice::Message("Summary".into())],
            vec![RawStreamingChoice::Message("Done".into())],
        ]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut history = vec![Message::user("Task"), Message::assistant("Progress")];
        let mut settings = Settings::default();
        settings.model.thinking = thinking;
        settings.model.context_window = Some(1000);
        settings.agent.max_tokens = 2048;
        settings.agent.compact_max_tokens = 1024;
        settings.agent.auto_compact_percent = 25;
        let mut workspace = Workspace::current().unwrap();
        workspace.add_dir(&std::env::temp_dir()).unwrap();
        compact(
            model.clone(),
            history.clone(),
            None,
            settings.turn_config(0),
            workspace.clone(),
            tx.clone(),
        )
        .await;
        assert!(
            std::iter::from_fn(|| rx.try_recv().ok())
                .any(|e| matches!(e, AgentEvent::Compacted { .. }))
        );
        // A custom threshold forces compaction well below the default 80%.
        run_inner(
            model.clone(),
            &mut history,
            settings.turn_config(250),
            &workspace,
            &mut unrestricted(),
            &tx,
        )
        .await
        .unwrap();
        let requests = model.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].max_tokens, Some(1024));
        assert_eq!(requests[1].max_tokens, Some(1024));
        assert_eq!(requests[2].max_tokens, Some(2048));
        for request in requests.iter() {
            let Some(Message::System { content: preamble }) = request.chat_history.first() else {
                panic!("missing system prompt");
            };
            assert!(preamble.contains("Additional directories in scope"));
            assert!(preamble.contains(&workspace.additional_dirs[0].display().to_string()));
            assert_eq!(
                request.additional_params,
                Some(json!({
                    "thinking": if thinking == Thinking::Adaptive {
                        json!({
                            "type": "adaptive",
                            "block_binding": { "prefix_mismatch_behavior": "drop_block" },
                        })
                    } else {
                        json!({ "type": "disabled" })
                    },
                }))
            );
        }
    }
}

#[test]
fn compaction_threshold_handles_boundaries_and_large_windows() {
    let mut settings = Settings::default();
    settings.model.context_window = Some(1000);
    settings.agent.auto_compact_percent = 25;
    assert!(!settings.turn_config(249).should_compact());
    assert!(settings.turn_config(250).should_compact());
    settings.model.context_window = Some(u64::MAX);
    settings.agent.auto_compact_percent = 100;
    assert!(!settings.turn_config(u64::MAX - 1).should_compact());
    assert!(settings.turn_config(u64::MAX).should_compact());
}

#[derive(Clone, Default)]
struct FailingModel(Arc<std::sync::atomic::AtomicU32>);

impl CompletionModel for FailingModel {
    async fn completion(
        &self,
        _: CompletionRequest,
    ) -> Result<CompletionResponse, CompletionError> {
        panic!("tamale should stream requests")
    }

    async fn stream(
        &self,
        _: CompletionRequest,
    ) -> Result<StreamingCompletionResponse, CompletionError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(CompletionError::ProviderError("connection reset".into()))
    }
}

#[tokio::test]
async fn configured_retry_limit_controls_actual_attempts() {
    for retries in [0, 1] {
        let model = FailingModel::default();
        let mut settings = Settings::default();
        settings.agent.max_retries = retries;
        let (tx, mut rx) = mpsc::unbounded_channel();
        run(
            model.clone(),
            vec![Message::user("Task")],
            settings.turn_config(0),
            Workspace::current().unwrap(),
            unrestricted(),
            tx,
        )
        .await;
        assert_eq!(
            model.0.load(std::sync::atomic::Ordering::Relaxed),
            retries + 1
        );
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::Retry { .. }))
                .count(),
            retries as usize
        );
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Error(_))));
        assert!(matches!(events.last(), Some(AgentEvent::Done)));
    }
}

#[test]
fn context_windows_match_models_api() {
    for model in [
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "claude-fable-5-2",
        "claude-fable-5-1",
        "claude-opus-5",
        "claude-opus-4-8",
        "claude-opus-4-7",
        "claude-opus-4-6",
        "claude-sonnet-4-6",
        "anthropic/claude-opus-5-5",
    ] {
        assert_eq!(context_window(model), 1_000_000, "{model}");
    }
    for model in [
        "gemini-4-neon",
        "gemini-4-neon-high",
        "gemini-4-carbon-low",
        "gemini-3.8-flash",
        "gemini-pro-orchestrator-neon",
        "google/gemini-4-neon",
    ] {
        assert_eq!(context_window(model), 1_048_576, "{model}");
    }
    for model in [
        "claude-opus-4-5-20251101",
        "claude-sonnet-4-5-20250929",
        "claude-haiku-4-5-20251001",
        "some-other-model",
    ] {
        assert_eq!(context_window(model), 200_000, "{model}");
    }
}

#[tokio::test]
async fn tool_calls_wait_for_approval_and_writes_are_checkpointed() {
    let root = std::env::temp_dir().join(format!("tamale-approval-{}", crate::session::new_id()));
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("a.txt");
    std::fs::write(&file, "old").unwrap();
    let call = |id: &str, name: &str, args: serde_json::Value| {
        RawStreamingChoice::ToolCall(RawStreamingToolCall::new(id, name.into(), args))
    };
    let model = Model::new(vec![
        vec![
            call(
                "write",
                "write_file",
                json!({"description": "Write", "path": file, "content": "new"}),
            ),
            call(
                "blocked",
                "bash",
                json!({"description": "Clean", "command": "rm -rf x"}),
            ),
            call(
                "denied",
                "bash",
                json!({"description": "Build", "command": "make"}),
            ),
        ],
        vec![RawStreamingChoice::Message("Done.".into())],
    ]);
    let rules = |list: &[&str]| {
        list.iter()
            .map(|r| crate::permissions::Rule::parse(r).unwrap())
            .collect()
    };
    let settings = crate::permissions::PermissionSettings {
        mode: Mode::Ask,
        allow: rules(&[]),
        deny: rules(&["bash:rm *"]),
    };
    let checkpoint = root.join("checkpoint");
    let ctx = TurnCtx::new(
        Policy::new(&settings, root.clone()).shared(),
        Some(Recorder::new(checkpoint.clone())),
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(run(
        model,
        vec![Message::user("Task")],
        Settings::default().turn_config(0),
        Workspace::current().unwrap(),
        ctx,
        tx,
    ));
    let mut asked = Vec::new();
    let mut history = Vec::new();
    while let Some(event) = rx.recv().await {
        match event {
            AgentEvent::Approve {
                name,
                always,
                reply,
                ..
            } => {
                let answer = if name == "write_file" {
                    Approval::Allow
                } else {
                    Approval::Deny {
                        reason: Some("use cargo instead".into()),
                    }
                };
                asked.push((name, always));
                reply.send(answer).unwrap();
            }
            AgentEvent::History(h) => history = h,
            AgentEvent::Done => break,
            _ => {}
        }
    }
    // The deny rule blocks `rm` without asking.
    assert_eq!(
        asked,
        [
            (
                "write_file".to_string(),
                vec!["write_file:a.txt".to_string()]
            ),
            ("bash".to_string(), vec!["bash:make*".to_string()]),
        ]
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
    let results: Vec<String> = history
        .iter()
        .filter_map(|m| match m {
            Message::User { content } => Some(content),
            _ => None,
        })
        .flatten()
        .filter_map(|c| match c {
            UserContent::ToolResult(r) => Some(format!("{:?}", r.content)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 3);
    assert!(
        results[1].contains("permission rule `bash:rm *`"),
        "{}",
        results[1]
    );
    assert!(results[2].contains("use cargo instead"), "{}", results[2]);

    // Denied commands never ran, so only the write is in the checkpoint.
    assert_eq!(crate::checkpoint::summary(&checkpoint), (1, 0));
    crate::checkpoint::restore(&[checkpoint]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn queued_user_messages_are_delivered_with_the_next_tool_result() {
    let steering = Steering::default();
    let mut ctx = unrestricted().with_steering(steering.clone());
    let workspace = Workspace::current().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();

    let (output, is_error) = ctx
        .call_tool("bash", json!({"command": "echo plain"}), &workspace, &tx)
        .await;
    assert!(!is_error);
    assert!(!output.contains(STEERING_MARKER));
    assert!(rx.try_recv().is_err());

    steering.lock().unwrap().push("use tabs, not spaces".into());
    let (output, _) = ctx
        .call_tool("bash", json!({"command": "echo again"}), &workspace, &tx)
        .await;
    let (tool, message) = output.split_once(STEERING_MARKER).unwrap();
    assert_eq!(tool, "again\n\n[exit code: 0]");
    assert!(message.contains("use tabs, not spaces"));
    assert!(steering.lock().unwrap().is_empty());
    assert!(matches!(rx.try_recv(), Ok(AgentEvent::Steered(m)) if m == ["use tabs, not spaces"]));
}

#[test]
fn open_fences_are_detected_only_until_closed() {
    let open = ends_in_open_fence;
    assert!(open("Hi\n\n```openui\nroot = Card(["));
    assert!(!open("Hi\n\n```openui\nroot = Card([])\n```"));
    assert!(open("````md\n```\nstill inside\n"));
    assert!(!open("````md\n```\n````\n"));
    assert!(!open("just `inline` code"));
    assert!(open("~~~\n```\n"));
}

#[tokio::test]
async fn ask_user_waits_for_answers_only_when_someone_can_answer() {
    use crate::tools::ask::{Answer, Reply};
    let workspace = Workspace::current().unwrap();
    let args = json!({
        "description": "Pick a database",
        "questions": [{ "question": "Which database?", "options": [{ "label": "Postgres" }, { "label": "SQLite" }] }]
    });

    // Non-interactive runs (and subagents) get told to assume instead.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (output, is_error) = unrestricted()
        .call_tool("ask_user", args.clone(), &workspace, &tx)
        .await;
    assert!(
        is_error && output.contains("reasonable assumption"),
        "{output}"
    );
    assert!(rx.try_recv().is_err());

    let mut ctx = unrestricted().interactive();
    let (output, is_error) = ctx
        .call_tool("ask_user", json!({ "questions": [] }), &workspace, &tx)
        .await;
    assert!(is_error && output.contains("at least one"), "{output}");

    let answering = tokio::spawn(async move {
        match rx.recv().await {
            Some(AgentEvent::Ask {
                description,
                questions,
                reply,
            }) => {
                assert_eq!(description, "Pick a database");
                assert_eq!(questions[0].options[1].label, "SQLite");
                reply
                    .send(Reply::Answers(vec![Answer {
                        chosen: vec!["SQLite".into()],
                        other: None,
                    }]))
                    .unwrap();
            }
            _ => panic!("expected the questions"),
        }
        // Dropping the reply dismisses the next questions.
        drop(rx.recv().await);
    });
    let (output, is_error) = ctx
        .call_tool("ask_user", args.clone(), &workspace, &tx)
        .await;
    assert!(
        !is_error && output.contains("Which database? → SQLite"),
        "{output}"
    );
    let (output, is_error) = ctx.call_tool("ask_user", args, &workspace, &tx).await;
    assert!(is_error && output.contains("dismissed"), "{output}");
    answering.await.unwrap();
}

#[tokio::test]
async fn the_artifact_tool_gives_the_guide_then_shows_the_document() {
    let call = |id: &str, args: serde_json::Value| {
        RawStreamingChoice::ToolCall(RawStreamingToolCall::new(
            id,
            crate::web::ARTIFACT_TOOL.into(),
            args,
        ))
    };
    let document = "title = \"Sync flow\"\nroot = Card([CardHeader(\"How sync works\")])";
    let responses = || {
        vec![
            vec![call("guide", json!({ "description": "Read the guide" }))],
            vec![call(
                "broken",
                json!({ "description": "Show it", "document": "root = Nope()" }),
            )],
            vec![call(
                "shown",
                json!({ "description": "Show it", "document": document }),
            )],
            vec![RawStreamingChoice::Message("There it is.".into())],
        ]
    };
    // What the calls came to, and the documents shown, for a turn with `ctx`.
    async fn turn(
        responses: Vec<Vec<RawStreamingChoice>>,
        ctx: TurnCtx,
    ) -> (Vec<(String, bool)>, Vec<String>) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        tokio::spawn(run(
            Model::new(responses),
            vec![Message::user("Can you generate an artifact for this?")],
            Settings::default().turn_config(0),
            Workspace::current().unwrap(),
            ctx,
            tx,
        ));
        let (mut results, mut shown) = (Vec::new(), Vec::new());
        while let Some(event) = rx.recv().await {
            match event {
                AgentEvent::ToolResult { output, is_error } => results.push((output, is_error)),
                AgentEvent::Artifact(document) => shown.push(document),
                AgentEvent::Approve { .. } => panic!("showing an artifact is never asked about"),
                AgentEvent::Done => break,
                _ => {}
            }
        }
        (results, shown)
    }
    // Even where every edit and command is asked about, and whatever else the role has.
    let asking = || {
        let policy = Policy::new(&Settings::default().permissions, std::env::temp_dir());
        TurnCtx::new(policy.shared(), None)
    };

    // A session whose instructions have no guide: the first call hands it over, a document
    // with mistakes comes back with them, and the good one is shown once.
    let (results, shown) = turn(responses(), asking().with_artifacts(false)).await;
    assert_eq!(shown, [document]);
    assert_eq!(results.len(), 3);
    assert!(results[0].0.contains("## Components") && !results[0].1);
    assert!(results[1].0.starts_with("Not shown") && results[1].1);
    assert!(results[2].0.contains("\"Sync flow\"") && !results[2].1);

    // One written for the web has the guide already, and still shows what it's handed.
    let (results, shown) = turn(responses(), asking().with_artifacts(true)).await;
    assert_eq!(shown, [document]);
    assert!(results[0].0.contains("already in your instructions"));
    assert!(!results[0].0.contains("## Components"));

    // Where no one reads the conversation as a page (a subagent, a -p run), it says so.
    let (results, shown) = turn(responses(), asking()).await;
    assert!(shown.is_empty());
    assert!(
        results
            .iter()
            .all(|(text, error)| *error && text.contains("can't be shown"))
    );
}
