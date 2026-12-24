use std::time::Duration;

use futures::StreamExt;
use rig_core::completion::{
    AssistantContent, CompletionError, CompletionModel, FinishReason, Message, ToolDefinition,
    Usage,
};
use rig_core::streaming::StreamedAssistantContent;
use tokio::sync::mpsc;

use super::{AgentEvent, TurnConfig};
use crate::power::{self, Late, Patience, Sleeps};

pub(super) struct Response {
    pub choice: Vec<AssistantContent>,
    pub usage: Usage,
    pub finish_reason: Option<FinishReason>,
}

/// One completion request, retried with exponential backoff on transient errors. One that
/// was lost to the machine's sleep, or to a network that's gone, is asked again for as long
/// as [`Patience`] has, which leaves the ordinary attempts as they were.
pub(super) async fn request<M>(
    model: &M,
    preamble: &str,
    tool_defs: &[ToolDefinition],
    history: &[Message],
    config: TurnConfig,
    stream_text: bool,
    tx: &mpsc::UnboundedSender<AgentEvent>,
) -> anyhow::Result<Response>
where
    M: CompletionModel + Clone,
{
    let asked = Asked {
        preamble,
        tool_defs,
        history,
        config,
        stream_text,
    };
    request_through(model, asked, Sleeps::new(), tx).await
}

/// What a request asks of the model.
#[derive(Clone, Copy)]
pub(super) struct Asked<'a> {
    pub preamble: &'a str,
    pub tool_defs: &'a [ToolDefinition],
    pub history: &'a [Message],
    pub config: TurnConfig,
    pub stream_text: bool,
}

/// [`request`], on a machine whose sleeps `sleeps` tells of.
pub(super) async fn request_through<M>(
    model: &M,
    asked: Asked<'_>,
    mut sleeps: Sleeps,
    tx: &mpsc::UnboundedSender<AgentEvent>,
) -> anyhow::Result<Response>
where
    M: CompletionModel + Clone,
{
    let Asked {
        preamble,
        tool_defs,
        history,
        config,
        stream_text,
    } = asked;
    let unthinking;
    let history = if config.reasoning.replays_thinking() {
        history
    } else {
        unthinking = without_thinking(history);
        &unthinking
    };
    let (prompt, rest) = history
        .split_last()
        .ok_or_else(|| anyhow::anyhow!("empty history"))?;

    let mut attempt = 0;
    let timeout = Duration::from_secs(config.limits.request_timeout_secs);
    let mut patience = Patience::default();
    loop {
        let result = async {
            let opening = model
                .completion_request(prompt.clone())
                .preamble(preamble.to_string())
                .messages(rest.to_vec())
                .tools(tool_defs.to_vec())
                .max_tokens(if stream_text {
                    config.limits.max_tokens
                } else {
                    config.limits.compact_max_tokens
                })
                .additional_params(config.reasoning.params())
                .stream();
            let mut stream = power::timeout(&mut sleeps, timeout, opening)
                .await
                .map_err(|late| late_error(late, timeout))??;
            let mut content_error = None;
            while let Some(item) = power::timeout(&mut sleeps, timeout, stream.next())
                .await
                .map_err(|late| late_error(late, timeout))?
            {
                match item {
                    Ok(StreamedAssistantContent::Text(t)) if stream_text => {
                        let _ = tx.send(AgentEvent::TextDelta(t.text));
                    }
                    // A token limit can cut a tool's JSON in half. Drain to the
                    // terminal record before deciding whether this is truncation.
                    Err(
                        e @ (CompletionError::JsonError(_) | CompletionError::ResponseError(_)),
                    ) => {
                        content_error.get_or_insert(e);
                    }
                    Err(e) => return Err(e),
                    _ => {}
                }
            }
            let terminal = stream.response.as_ref().ok_or_else(|| {
                CompletionError::ProviderError(
                    "stream ended before a final response was received".into(),
                )
            })?;
            let finish_reason = terminal.finish_reason.clone();
            if let Some(e) = content_error
                && !matches!(finish_reason, Some(FinishReason::Length))
            {
                return Err(e);
            }
            Ok::<_, CompletionError>(Response {
                choice: stream.choice.to_vec(),
                usage: stream.usage(),
                finish_reason,
            })
        }
        .await;

        let e = match result {
            Ok(r) => {
                patience.answered();
                return Ok(r);
            }
            Err(e) => e,
        };
        if sleeps.any() {
            patience.slept();
        }
        if config.limits.max_retries > 0
            && let Some(delay) = unanswered(&e).and_then(|said| patience.lost(&said))
        {
            let _ = tx.send(AgentEvent::Retry {
                attempt: patience.tries(),
                delay,
                error: short_error(&e),
            });
            tokio::time::sleep(delay).await;
            continue;
        }
        if attempt >= config.limits.max_retries || !is_retryable(&e) {
            return Err(e.into());
        }
        attempt += 1;
        let delay = retry_delay(&e, attempt);
        let _ = tx.send(AgentEvent::Retry {
            attempt,
            delay,
            error: short_error(&e),
        });
        tokio::time::sleep(delay).await;
    }
}

/// `history` as it's sent with thinking off. The conversation itself keeps its thinking, for
/// when it's turned on again.
fn without_thinking(history: &[Message]) -> Vec<Message> {
    let mut history = history.to_vec();
    history.retain_mut(|message| match message {
        Message::Assistant { content, .. } => {
            content.retain(|c| !matches!(c, AssistantContent::Reasoning(_)));
            !content.is_empty()
        }
        _ => true,
    });
    history
}

fn late_error(late: Late, timeout: Duration) -> CompletionError {
    CompletionError::ProviderError(match late {
        Late::Slept => power::SLEPT.into(),
        Late::Limit => format!(
            "no response event received for {}s (request timeout)",
            timeout.as_secs()
        ),
    })
}

/// What went wrong with a request that wasn't answered at all, with every cause given for
/// it. `None` for one that was answered, whatever with.
fn unanswered(e: &CompletionError) -> Option<String> {
    if e.provider_response_status().is_some() || e.provider_response_body().is_some() {
        return None;
    }
    let mut said = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(cause) = source {
        said.push_str(": ");
        said.push_str(&cause.to_string());
        source = cause.source();
    }
    Some(said)
}

fn is_retryable(e: &CompletionError) -> bool {
    if let Some(status) = e.provider_response_status() {
        let code = status.as_u16();
        if matches!(code, 408 | 409 | 429) || code >= 500 {
            return true;
        }
        // Some providers send error envelopes with a 2xx status; fall through to the body.
        if !status.is_success() {
            return false;
        }
    }
    if let Some(body) = e.provider_response_body() {
        return [
            "overloaded_error",
            "rate_limit_error",
            "api_error",
            "timeout_error",
        ]
        .iter()
        .any(|k| body.contains(k));
    }
    // No HTTP response at all: connection resets, timeouts, broken streams.
    matches!(
        e,
        CompletionError::HttpError(_) | CompletionError::ProviderError(_)
    )
}

fn retry_delay(e: &CompletionError, attempt: u32) -> Duration {
    let retry_after = e
        .provider_response_headers()
        .and_then(|h| h.get("retry-after"))
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if let Some(secs) = retry_after {
        return Duration::from_secs(secs.clamp(1, 120));
    }
    let base = Duration::from_secs(1 << (attempt - 1).min(5)).min(Duration::from_secs(30));
    let jitter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_millis() % 500)
        .unwrap_or(0);
    base + Duration::from_millis(jitter as u64)
}

fn short_error(e: &CompletionError) -> String {
    if let Ok(Some(json)) = e.provider_response_json()
        && let Some(msg) = json.pointer("/error/message").and_then(|m| m.as_str())
    {
        return match e.provider_response_status() {
            Some(s) if !s.is_success() => format!("{} {msg}", s.as_u16()),
            _ => msg.to_string(),
        };
    }
    let s = e.to_string();
    match s.char_indices().nth(200) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}
