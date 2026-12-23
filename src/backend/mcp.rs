//! A minimal MCP server (streamable HTTP transport) that offers tamale's tools to a
//! Claude Code, Codex, or Antigravity run. Each call goes through the turn's permission
//! checks and checkpoints, exactly like a call made by the API backend.
//!
//! The server listens on 127.0.0.1 for the length of one run, and every request has to carry
//! a random token, so other local processes can't call the tools. The CLI gets the token in its
//! environment ([`TOKEN_ENV`]) or, for Antigravity, in a config file only this user can read:
//! on its command line, any user on this machine could read it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc};
use tokio::task::{JoinHandle, JoinSet};

use crate::agent::{AgentEvent, TurnCtx};
use crate::workspace::Workspace;

/// Name of the server in Claude Code's MCP config; its tools appear as `mcp__tamale__<tool>`.
pub const SERVER: &str = "tamale";
pub const TOOL_PREFIX: &str = "mcp__tamale__";
/// Claude Code permission rule allowing every tool of the server.
pub const SERVER_RULE: &str = "mcp__tamale";
/// Where the CLI finds the token, which it sends as a bearer token.
pub const TOKEN_ENV: &str = "TAMALE_MCP_TOKEN";
/// The tool Claude Code asks before it calls a tool of one of its own MCP servers
/// (`--permission-prompt-tool`). Offered only when there are such servers, and hidden from
/// the model.
const APPROVE: &str = "approve";
pub const APPROVE_TOOL: &str = "mcp__tamale__approve";
/// The one path the server answers on.
const PATH: &str = "/mcp";
/// Requests larger than this are refused (tool arguments are small).
const MAX_BODY: usize = 16 << 20;
/// SSE comments sent while a tool runs, so long commands don't hit client idle timeouts.
const KEEPALIVE: Duration = Duration::from_secs(15);

/// Recorded output of one MCP tool call, for backends whose event stream omits MCP outputs.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub name: String,
    pub output: String,
    pub is_error: bool,
}

/// Queue of completed MCP tool calls, recorded before the HTTP response is sent.
pub type ToolResults = Arc<std::sync::Mutex<VecDeque<ToolResult>>>;

/// What tool calls can do during a run.
pub struct Tools {
    /// `None` refuses every call (used while compacting).
    pub ctx: Option<Mutex<TurnCtx>>,
    pub workspace: Workspace,
    pub tx: mpsc::UnboundedSender<AgentEvent>,
    /// What the run's agent is there for, which decides the tools listed.
    pub role: crate::agent::Role,
    /// Optional queue where each completed tool call's output is recorded.
    pub results: Option<ToolResults>,
    /// The CLI's own MCP servers it may use this run (`backend.mcp`); calls to their tools
    /// are approved through [`APPROVE`]. Empty for none, which leaves [`APPROVE`] out.
    pub external: Vec<String>,
}

impl Tools {
    async fn call(&self, name: &str, args: Value) -> (String, bool) {
        if name == APPROVE && !self.external.is_empty() {
            return (self.approve(&args).await.to_string(), false);
        }
        let (output, is_error) = match &self.ctx {
            Some(ctx) => {
                // One call at a time, like the API backend (TurnCtx tracks checkpoints).
                let mut ctx = ctx.lock().await;
                ctx.call_tool(name, args, &self.workspace, &self.tx).await
            }
            None => (
                "Tools are unavailable right now; respond with text only.".into(),
                true,
            ),
        };
        if let Some(results) = &self.results {
            results.lock().unwrap().push_back(ToolResult {
                name: name.to_string(),
                output: output.clone(),
                is_error,
            });
        }
        (output, is_error)
    }

    /// Claude Code's question whether it may call `tool_name` with `input`, answered with
    /// the turn's permission rules and, when they say so, the user. Only the servers listed
    /// for this run are ever allowed.
    async fn approve(&self, args: &Value) -> Value {
        let tool = args.get("tool_name").and_then(Value::as_str).unwrap_or("");
        let input = args.get("input").cloned().unwrap_or_else(|| json!({}));
        let listed = crate::permissions::mcp_tool(tool)
            .is_some_and(|(server, _)| self.external.iter().any(|s| s == server));
        let verdict = if !listed {
            Err(format!(
                "tamale doesn't let Claude Code use `{tool}`: only tools of the MCP servers in \
backend.mcp.claude ({}) can be used.",
                self.external.join(", ")
            ))
        } else {
            match &self.ctx {
                Some(ctx) => {
                    let ctx = ctx.lock().await;
                    ctx.authorize_external(tool, &input, &self.tx).await
                }
                None => Err("Tools are unavailable right now; respond with text only.".into()),
            }
        };
        match verdict {
            Ok(()) => json!({ "behavior": "allow", "updatedInput": input }),
            Err(message) => json!({ "behavior": "deny", "message": message }),
        }
    }
}

/// A running server; dropping it stops the server and any calls in progress.
pub struct Bridge {
    pub url: String,
    pub token: String,
    /// How many tool calls are running: while one is, the run is waiting for it, not for
    /// its model.
    pub calls: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Bridge {
    pub async fn start(tools: Tools) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .context("starting the tool server for the CLI backend")?;
        let token = token()?;
        let url = format!("http://{}{PATH}", listener.local_addr()?);
        let tools = Arc::new(tools);
        let expected = Arc::new(format!("Bearer {token}"));
        let calls = Arc::new(AtomicUsize::new(0));
        let running = calls.clone();
        let task = tokio::spawn(async move {
            // Connections live in the set, so aborting the server aborts them too.
            let mut conns = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue };
                        conns.spawn(serve(stream, tools.clone(), expected.clone(), running.clone()));
                    }
                    Some(_) = conns.join_next() => {}
                }
            }
        });
        Ok(Self {
            url,
            token,
            calls,
            task,
        })
    }

    /// The `--mcp-config` value pointing Claude Code at this server. Claude Code fills in
    /// [`TOKEN_ENV`] itself, so the value holds nothing secret.
    pub fn config(&self) -> String {
        let authorization = format!("Bearer ${{{TOKEN_ENV}}}");
        json!({ "mcpServers": { SERVER: {
            "type": "http",
            "url": self.url,
            "headers": { "Authorization": authorization },
        } } })
        .to_string()
    }
}

/// 128 unguessable bits.
fn token() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|e| anyhow::anyhow!("no randomness for the tool server's token: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

struct Request {
    method: String,
    path: String,
    authorization: String,
    body: Vec<u8>,
}

/// Reads one HTTP/1.1 request; `None` when the client closed the connection.
async fn read_request(reader: &mut BufReader<TcpStream>) -> Result<Option<Request>> {
    let mut line = String::new();
    if reader.read_line(&mut line).await? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut length = 0;
    let mut authorization = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(None);
        }
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().context("invalid Content-Length")?;
            } else if name.eq_ignore_ascii_case("authorization") {
                authorization = value.trim().to_string();
            }
        }
    }
    anyhow::ensure!(length <= MAX_BODY, "request body too large");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await?;
    Ok(Some(Request {
        method,
        path,
        authorization,
        body,
    }))
}

async fn serve(
    stream: TcpStream,
    tools: Arc<Tools>,
    expected: Arc<String>,
    calls: Arc<AtomicUsize>,
) {
    let mut reader = BufReader::new(stream);
    while let Ok(Some(request)) = read_request(&mut reader).await {
        let keep_open = handle(&mut reader, request, &tools, &expected, &calls).await;
        if !matches!(keep_open, Ok(true)) {
            break;
        }
    }
}

/// Counts a tool call for as long as it runs, answered or not.
struct Running<'a>(&'a AtomicUsize);

impl<'a> Running<'a> {
    fn new(calls: &'a AtomicUsize) -> Self {
        calls.fetch_add(1, Ordering::Relaxed);
        Self(calls)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Answers one request. `Ok(true)` keeps the connection open for the next one.
async fn handle(
    reader: &mut BufReader<TcpStream>,
    request: Request,
    tools: &Tools,
    expected: &str,
    calls: &AtomicUsize,
) -> Result<bool> {
    let stream = reader.get_mut();
    if request.path != PATH {
        write_response(stream, "404 Not Found", None).await?;
        return Ok(true);
    }
    if !crate::secure::same_secret(&request.authorization, expected) {
        write_response(stream, "401 Unauthorized", None).await?;
        return Ok(true);
    }
    if request.method != "POST" {
        // No server-initiated stream (GET) or session to end (DELETE).
        write_response(stream, "405 Method Not Allowed", None).await?;
        return Ok(true);
    }
    let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
        let error = rpc_error(Value::Null, -32700, "Parse error");
        write_response(stream, "400 Bad Request", Some(&error)).await?;
        return Ok(true);
    };
    let Some(id) = message.get("id").cloned() else {
        // Notifications (and responses) need no answer.
        write_response(stream, "202 Accepted", None).await?;
        return Ok(true);
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match message.get("method").and_then(Value::as_str).unwrap_or("") {
        "tools/call" => {
            let _running = Running::new(calls);
            call_tool(stream, id, params, tools).await?;
            Ok(false)
        }
        method => {
            let reply = respond(id, method, &params, tools);
            write_response(stream, "200 OK", Some(&reply)).await?;
            Ok(true)
        }
    }
}

/// Replies to every method except `tools/call`.
fn respond(id: Value, method: &str, params: &Value, tools: &Tools) -> Value {
    let result = match method {
        "initialize" => json!({
            "protocolVersion": params
                .get("protocolVersion")
                .cloned()
                .unwrap_or_else(|| json!("2025-06-18")),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
        }),
        "ping" => json!({}),
        "tools/list" => {
            let mut list: Vec<Value> = crate::tools::definitions_for(tools.role)
                .into_iter()
                .map(|d| {
                    json!({
                        "name": d.name,
                        "description": d.description,
                        "inputSchema": d.parameters,
                    })
                })
                .collect();
            if !tools.external.is_empty() {
                list.push(approve_definition());
            }
            json!({ "tools": list })
        }
        _ => return rpc_error(id, -32601, "Method not found"),
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// [`APPROVE`], in the shape `--permission-prompt-tool` calls it.
fn approve_definition() -> Value {
    json!({
        "name": APPROVE,
        "description": "Asks tamale whether Claude Code may call a tool of one of its own MCP servers.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "tool_name": { "type": "string" },
                "input": { "type": "object" },
                "tool_use_id": { "type": "string" },
            },
            "required": ["tool_name", "input"],
        },
    })
}

/// Runs a tool and streams the result as a server-sent event, with keepalive comments
/// while it runs (approval prompts and long commands can take minutes).
async fn call_tool(stream: &mut TcpStream, id: Value, params: Value, tools: &Tools) -> Result<()> {
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
Cache-Control: no-cache\r\nConnection: close\r\n\r\n",
        )
        .await?;
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    // Clients that pass a progress token (Claude Code does) only count progress
    // notifications as activity; SSE comments alone don't reset their idle timeouts.
    let token = params
        .get("_meta")
        .and_then(|m| m.get("progressToken"))
        .cloned();
    let call = tools.call(name, args);
    tokio::pin!(call);
    let mut keepalive = tokio::time::interval(KEEPALIVE);
    keepalive.tick().await;
    let mut ticks = 0u64;
    let (output, is_error) = loop {
        tokio::select! {
            result = &mut call => break result,
            _ = keepalive.tick() => {
                ticks += 1;
                stream.write_all(&keepalive_event(token.as_ref(), ticks)).await?;
                stream.flush().await?;
            }
        }
    };
    let reply = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": output }],
            "isError": is_error,
        },
    });
    stream
        .write_all(format!("event: message\ndata: {reply}\n\n").as_bytes())
        .await?;
    stream.flush().await?;
    Ok(())
}

/// What's sent every [`KEEPALIVE`] while a tool runs: a progress notification when the
/// client gave a token (`progress` has to increase each time), else an SSE comment.
fn keepalive_event(token: Option<&Value>, ticks: u64) -> Vec<u8> {
    match token {
        Some(token) => {
            let note = json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": { "progressToken": token, "progress": ticks, "message": "running" },
            });
            format!("event: message\ndata: {note}\n\n").into_bytes()
        }
        None => b": keepalive\n\n".to_vec(),
    }
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

async fn write_response(stream: &mut TcpStream, status: &str, body: Option<&Value>) -> Result<()> {
    let body = body.map(Value::to_string).unwrap_or_default();
    let content_type = if body.is_empty() {
        ""
    } else {
        "Content-Type: application/json\r\n"
    };
    stream
        .write_all(
            format!(
                "HTTP/1.1 {status}\r\n{content_type}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keepalives_are_progress_notifications_when_the_client_asks() {
        let event = String::from_utf8(keepalive_event(Some(&json!(7)), 3)).unwrap();
        let data = event.strip_prefix("event: message\ndata: ").unwrap();
        let note: Value = serde_json::from_str(data.trim_end()).unwrap();
        assert_eq!(note["method"], "notifications/progress");
        assert_eq!(note["params"]["progressToken"], 7);
        assert_eq!(note["params"]["progress"], 3);
        assert!(note.get("id").is_none());

        assert_eq!(keepalive_event(None, 3), b": keepalive\n\n");
    }
}
