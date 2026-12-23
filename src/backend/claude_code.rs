//! The Claude Code backend: inference comes from a signed-in `claude` CLI, run headlessly
//! with `-p` for each turn.
//!
//! Claude Code's built-in tools, settings, hooks, skills and CLAUDE.md loading are turned
//! off. tamale's system prompt and tools are passed in instead (the tools through the
//! [`mcp`] bridge), so tool calls get the same permission prompts and checkpoints as on
//! the API backend. The stream-json output is translated into the same agent events and
//! history.
//!
//! The login's own MCP servers listed in `backend.mcp.claude` are the exception: their
//! definitions are copied from the login's `.claude.json` into the run's MCP config, Claude
//! Code connects to them with the login's credentials, and it asks tamale's bridge before
//! every call (`--permission-prompt-tool`), so the permission rules and approval prompt
//! still decide.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result};
use rig_core::completion::message::{ToolResultContent, UserContent};
use rig_core::completion::{AssistantContent, Message, Usage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::process::Command;
use tokio::sync::mpsc;

use super::Turn;
use super::cli::{self, Cli, Connection, Outcome, Sign, capitalize, seed, without_prompt};
use super::mcp::{self, Bridge, Tools};
use crate::agent::{self, AgentEvent, Reasoning, Thinking, TurnCtx};
use crate::tools;

#[cfg(test)]
mod tests;

/// `claude auth status --json`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    #[serde(default)]
    pub logged_in: bool,
    pub auth_method: Option<String>,
    pub subscription_type: Option<String>,
    pub email: Option<String>,
    pub org_id: Option<String>,
    /// When this sign-in stops working and has to be made again, as Claude Code writes it
    /// (`2026-12-30T19:12:45.775Z`). A sign-in with an API key has none.
    pub login_expires_at: Option<String>,
}

impl Account {
    /// When the sign-in runs out, in Unix seconds.
    pub fn expires(&self) -> Option<u64> {
        self.logged_in
            .then(|| self.login_expires_at.as_deref().and_then(unix_seconds))
            .flatten()
    }
}

/// Unix seconds of a UTC timestamp as Claude Code writes them (`2026-12-30T19:12:45.775Z`).
fn unix_seconds(stamp: &str) -> Option<u64> {
    let stamp = stamp.trim().strip_suffix('Z')?;
    let (date, time) = stamp.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    // Seconds may have a fraction, which doesn't matter here.
    let second: i64 = time.next()?.split('.').next()?.parse().ok()?;
    let in_range = (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && (0..24).contains(&hour)
        && (0..60).contains(&minute)
        && (0..=60).contains(&second);
    if !in_range {
        return None;
    }
    // Days since 1970-01-01 of a date in the Gregorian calendar, counting years from March
    // so a leap day is a year's last.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// One Claude Code login. Each login lives in its own Claude Code config directory.
#[derive(Clone)]
pub struct ClaudeCode {
    program: PathBuf,
    /// `CLAUDE_CONFIG_DIR` for this login; `None` is Claude Code's default (or the
    /// variable tamale was started with).
    pub config_dir: Option<PathBuf>,
    pub account: Account,
    /// The login's own MCP servers its runs may use (`backend.mcp.claude`).
    pub mcp_servers: Vec<String>,
}

impl ClaudeCode {
    /// Finds the CLI and reads its sign-in state. Being signed out is not an error here;
    /// callers decide whether to sign in.
    pub async fn connect(program: PathBuf, config_dir: Option<PathBuf>) -> Result<Self> {
        let mut cc = Self::signed_out(program, config_dir);
        cc.refresh().await?;
        Ok(cc)
    }

    /// A login that hasn't been checked yet (e.g. a new directory about to be signed in).
    pub fn signed_out(program: PathBuf, config_dir: Option<PathBuf>) -> Self {
        Self {
            program,
            config_dir,
            account: Account::default(),
            mcp_servers: Vec::new(),
        }
    }

    /// Lets its runs use these of the login's own MCP servers.
    pub fn with_mcp(mut self, servers: &[String]) -> Self {
        self.mcp_servers = servers.to_vec();
        self
    }

    /// Claude Code's state file for this login, which holds its MCP servers:
    /// `.claude.json` in the config directory, or in the home directory by default.
    fn state_file(&self) -> Option<PathBuf> {
        let dir = self
            .config_dir
            .clone()
            .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from));
        match dir {
            Some(dir) => Some(dir.join(".claude.json")),
            None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude.json")),
        }
    }

    /// The state file's contents, or `Null` if there's none to read.
    fn state(&self) -> Value {
        self.state_file()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null)
    }

    /// The listed servers this login has for `cwd`, as MCP config entries.
    fn external_servers(&self, cwd: &Path) -> Map<String, Value> {
        if self.mcp_servers.is_empty() {
            return Map::new();
        }
        server_definitions(&self.state(), cwd, &self.mcp_servers)
    }

    /// `/mcp`'s rows for `cwd`: the login's servers, listed ones it lacks, and what Claude
    /// Code has that tamale never loads, with `health` from [`Self::mcp_health`] when known.
    pub fn mcp_rows(&self, cwd: &Path, health: Option<&[(String, String)]>) -> Vec<McpServer> {
        mcp_rows(
            &self.mcp_servers,
            &login_servers(&self.state(), cwd),
            health.unwrap_or_default(),
        )
    }

    /// Each server `claude mcp list` checked, with how it went ("✔ Connected"). It connects
    /// to every server, so it takes a moment.
    pub async fn mcp_health(&self, cwd: &Path) -> Result<Vec<(String, String)>, String> {
        let mut command = self.command();
        command
            .args(["mcp", "list"])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(MCP_LIST_TIMEOUT, command.output())
            .await
            .map_err(|_| {
                format!(
                    "`claude mcp list` took over {}s, so there's no status",
                    MCP_LIST_TIMEOUT.as_secs()
                )
            })?
            .map_err(|e| format!("couldn't run `claude mcp list`: {e}"))?;
        Ok(parse_mcp_list(&String::from_utf8_lossy(&output.stdout)))
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        // An API key in the environment takes precedence over the Claude Code sign-in;
        // the API backend is the way to use one.
        cmd.env_remove("ANTHROPIC_API_KEY");
        crate::secure::withhold_secrets(&mut cmd);
        // So a video's scene can narrate itself with the key saved in the web UI too.
        cmd.envs(crate::web::gemini_env());
        if let Some(dir) = &self.config_dir {
            cmd.env("CLAUDE_CONFIG_DIR", dir);
        }
        cmd
    }

    /// Signs this login out (`claude auth logout`), removing its stored credentials.
    pub async fn logout(&self) -> Result<()> {
        let mut command = self.command();
        command.args(["auth", "logout"]);
        cli::sign_out(command, "claude auth logout").await
    }

    /// Whether both are signed in to the same account and organization.
    pub fn same_account(&self, other: &ClaudeCode) -> bool {
        let (a, b) = (&self.account, &other.account);
        a.logged_in && b.logged_in && a.email == b.email && a.org_id == b.org_id
    }

    /// The label plus the account's email, to tell logins apart.
    pub fn label_with_account(&self) -> String {
        let account = &self.account;
        cli::label_with_account(self.label(), account.logged_in, account.email.as_deref())
    }

    pub async fn refresh(&mut self) -> Result<()> {
        let output = self
            .command()
            .args(["auth", "status", "--json"])
            .stdin(Stdio::null())
            .output()
            .await
            .with_context(|| {
                format!(
                    "couldn't run `{} auth status`. Is Claude Code installed? Set \
backend.claude_path if it isn't on PATH",
                    self.program.display()
                )
            })?;
        self.account = serde_json::from_slice(&output.stdout).with_context(|| {
            format!(
                "unexpected `claude auth status` output (Claude Code may be too old): {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
        })?;
        Ok(())
    }

    /// Runs the interactive `claude auth login` in this terminal, then re-reads the
    /// sign-in state.
    pub async fn login(&mut self) -> Result<()> {
        let status = cli::sign_in(self.login_command(), "claude auth login").await?;
        self.finish_login(status.success(), &status.to_string())
            .await
    }

    pub fn login_command(&self) -> Command {
        let mut command = self.command();
        command.args(["auth", "login"]);
        command
    }

    pub async fn finish_login(&mut self, success: bool, status: &str) -> Result<()> {
        self.refresh().await?;
        cli::signed_in::<Self>("claude auth login", success, status, self.account.logged_in)
    }

    /// Where inference comes from, e.g. "Claude Code · Max".
    pub fn label(&self) -> String {
        let account = &self.account;
        if !account.logged_in {
            return "Claude Code (signed out)".into();
        }
        match (
            account
                .subscription_type
                .as_deref()
                .filter(|s| !s.is_empty()),
            account.auth_method.as_deref(),
        ) {
            (Some(plan), _) => format!("Claude Code · {}", capitalize(plan)),
            (None, Some("api_key")) => "Claude Code · API key".into(),
            _ => "Claude Code".into(),
        }
    }
}

impl Cli for ClaudeCode {
    const NAME: &'static str = "Claude Code";
    const SIGN_IN_ERRORS: &'static [&'static str] = &["login", "log in", "authenticat"];
    const QUIET: Duration = Duration::from_secs(60);

    /// Runs one turn: the whole tool loop happens inside one `claude -p` run.
    async fn run_turn(
        &self,
        mut turn: Turn,
        ctx: TurnCtx,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> Result<()> {
        // Claude Code compacts within a run; this mirrors the API backend's check before
        // each turn so the transcript and saved history shrink too.
        if turn.config.should_compact() && turn.history.len() > 1 {
            let prior = without_prompt(&turn.history, &turn.prompt);
            let mut history = self.summarize(&turn, &prior, None, tx).await?;
            agent::push_user_text(&mut history, turn.prompt.clone());
            turn.history = history;
            turn.thread = None;
            let _ = tx.send(AgentEvent::History(turn.history.clone()));
        }
        let prompt = match turn.thread {
            Some(_) => turn.prompt.clone(),
            None => seed(&without_prompt(&turn.history, &turn.prompt), &turn.prompt),
        };
        let run = Run {
            prompt,
            resume: turn.thread.clone(),
            persist: true,
            max_tokens: turn.config.limits.max_tokens,
            reasoning: turn.config.reasoning,
            // A chef has only its own tools, and so has a factory.
            external: !turn.config.role.own_tools_only(),
        };
        let mut recorder = Recorder::new(turn.history.clone(), tx);
        let tools = cli::tools(&turn, Some(ctx), tx);
        let outcome = self
            .exchange(&turn, run, tools, |update| recorder.apply(update))
            .await?;
        outcome.into_result::<Self>()
    }

    async fn summarize(
        &self,
        turn: &Turn,
        history: &[Message],
        instructions: Option<&str>,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> Result<Vec<Message>> {
        let _ = tx.send(AgentEvent::Compacting);
        let request = cli::summary_request(instructions);
        let run = Run {
            prompt: match turn.thread {
                Some(_) => request,
                None => seed(history, &request),
            },
            resume: turn.thread.clone(),
            // The session is replaced by the summary, so the request isn't recorded in it.
            persist: false,
            max_tokens: turn.config.limits.compact_max_tokens,
            reasoning: turn.config.reasoning,
            // Summarizing uses no tools.
            external: false,
        };
        let mut summary = String::new();
        let mut usage = Usage::new();
        let mut before = None;
        let tools = cli::tools(turn, None, tx);
        let outcome = self
            .exchange(turn, run, tools, |update| match update {
                Update::Again => summary.clear(),
                Update::Usage(u) => {
                    before.get_or_insert(agent::context_size(&u) - u.output_tokens);
                    usage += u;
                }
                Update::Assistant { content, .. } => {
                    for block in content {
                        if block["type"] == "text"
                            && let Some(text) = block["text"].as_str()
                        {
                            summary.push_str(text);
                        }
                    }
                }
                _ => {}
            })
            .await?;
        outcome.into_result::<Self>()?;
        cli::summarized(&summary, before.unwrap_or_default(), usage, tx)
    }
}

impl ClaudeCode {
    /// Runs `claude -p` with the tool bridge, feeding each stream update to `on`: once, or
    /// again for as long as it loses its connection.
    async fn exchange(
        &self,
        turn: &Turn,
        mut run: Run,
        tools: Tools,
        mut on: impl FnMut(Update),
    ) -> Result<Outcome> {
        let mut tools = tools;
        let servers = match run.external {
            true => self.external_servers(&turn.workspace.cwd),
            false => Map::new(),
        };
        tools.external = servers.keys().cloned().collect();
        let tx = tools.tx.clone();
        let bridge = Bridge::start(tools).await?;
        // The servers' definitions can hold their keys: they go in a file only this user
        // can read, not on the command line.
        let config = McpConfig::write(&bridge, servers)?;
        let mut connection = Connection::new(Self::QUIET, bridge.calls.clone(), tx);
        let mut session = run.resume.clone();
        loop {
            let command = self.args(turn, &run, &bridge, &config);
            let mut parser = Parser::default();
            let mut outcome = None;
            let (cwd, prompt) = (&turn.workspace.cwd, run.prompt.clone());
            let exit = cli::stream(command, cwd, prompt, &mut connection, |event| {
                match parser.parse(&event) {
                    Some(Update::Done(done)) => outcome = Some(done),
                    Some(update) => {
                        if let Update::Session(id) = &update {
                            session = Some(id.clone());
                        }
                        on(update);
                    }
                    None => {}
                }
                parser.sign(&event)
            })
            .await?;
            let result = cli::ended::<Self>(outcome, exit).await;
            let Some(heard) = connection.again(&result, || on(Update::Again)).await else {
                return result;
            };
            if heard && run.persist && session.is_some() {
                run.resume = session.clone();
                run.prompt = cli::CARRY_ON.into();
            }
        }
    }

    fn args(&self, turn: &Turn, run: &Run, bridge: &Bridge, mcp: &McpConfig) -> Command {
        let mut cmd = self.command();
        cmd.args([
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            // No built-in tools, settings, hooks, skills or CLAUDE.md: tamale supplies
            // the system prompt and tools.
            "--tools",
            "",
            "--setting-sources",
            "",
            "--disable-slash-commands",
            // Only tamale's bridge and the listed servers, never the repository's .mcp.json.
            "--strict-mcp-config",
            "--mcp-config",
            &mcp.arg(bridge),
            // tamale asks for approval itself, so Claude Code never prompts.
            "--allowedTools",
            mcp::SERVER_RULE,
            // Re-render the system prompt on resume (added directories change it).
            "--system-prompt-snapshot",
            "off",
            "--model",
            &turn.model,
            "--system-prompt",
            &agent::instructions(&turn.workspace, &turn.config),
        ]);
        if mcp.external {
            // Calls to the listed servers' tools ask tamale, which the model never sees.
            cmd.args(["--permission-prompt-tool", mcp::APPROVE_TOOL]);
            cmd.args(["--disallowedTools", mcp::APPROVE_TOOL]);
        }
        if let Some(effort) = run.reasoning.effort {
            cmd.args(["--effort", effort.as_str()]);
        }
        if let Some(id) = &run.resume {
            cmd.args(["--resume", id]);
        }
        if !run.persist {
            cmd.arg("--no-session-persistence");
        }
        cmd.env(mcp::TOKEN_ENV, &bridge.token)
            .env("CLAUDE_CODE_MAX_OUTPUT_TOKENS", run.max_tokens.to_string())
            // Tool calls can wait on an approval prompt or a long command.
            .env("MCP_TOOL_TIMEOUT", "86400000")
            // Newer versions also abort a call after 300s without progress (0 disables).
            .env("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT", "0");
        if run.reasoning.thinking == Thinking::Off {
            cmd.env("MAX_THINKING_TOKENS", "0");
        }
        cmd
    }
}

struct Run {
    prompt: String,
    /// Claude Code session to continue.
    resume: Option<String>,
    persist: bool,
    max_tokens: u64,
    reasoning: Reasoning,
    /// Whether the login's listed MCP servers are loaded.
    external: bool,
}

/// `--mcp-config` for one run: the bridge alone, inline, or with the login's own servers, in
/// a private file removed when the run ends.
struct McpConfig {
    file: Option<PathBuf>,
    external: bool,
}

impl McpConfig {
    fn write(bridge: &Bridge, servers: Map<String, Value>) -> Result<Self> {
        if servers.is_empty() {
            return Ok(Self {
                file: None,
                external: false,
            });
        }
        let mut config: Value = serde_json::from_str(&bridge.config())?;
        let entries = config["mcpServers"]
            .as_object_mut()
            .context("the bridge's MCP config has no servers")?;
        for (name, server) in servers {
            // The bridge's name is tamale's; a server of the same name doesn't replace it.
            entries.entry(name).or_insert(server);
        }
        let file = std::env::temp_dir().join(format!(
            "tamale-claude-mcp-{}-{}.json",
            std::process::id(),
            crate::session::new_id()
        ));
        crate::secure::write_private(&file, config.to_string())
            .context("writing Claude Code's MCP config")?;
        Ok(Self {
            file: Some(file),
            external: true,
        })
    }

    fn arg(&self, bridge: &Bridge) -> String {
        match &self.file {
            Some(file) => file.to_string_lossy().into_owned(),
            None => bridge.config(),
        }
    }
}

impl Drop for McpConfig {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// The entries of `wanted` among the MCP servers in Claude Code's state file: a server
/// added for this directory (local scope) over one added for every directory (user scope).
/// Names it doesn't have, and tamale's own, are left out.
fn server_definitions(state: &Value, cwd: &Path, wanted: &[String]) -> Map<String, Value> {
    let local = local_servers(state, cwd);
    let user = state["mcpServers"].as_object();
    wanted
        .iter()
        .filter(|name| name.as_str() != mcp::SERVER)
        .filter_map(|name| {
            let server = local
                .and_then(|servers| servers.get(name))
                .or_else(|| user.and_then(|servers| servers.get(name)))?;
            Some((name.clone(), server.clone()))
        })
        .collect()
}

/// The servers added for `cwd` alone (local scope), under its path as given or resolved.
fn local_servers<'a>(state: &'a Value, cwd: &Path) -> Option<&'a Map<String, Value>> {
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    [canonical.as_path(), cwd]
        .iter()
        .find_map(|dir| state["projects"][dir.to_string_lossy().as_ref()]["mcpServers"].as_object())
}

/// How long `/mcp` waits for `claude mcp list`, which connects to every server.
const MCP_LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// The servers tamale can load from this login for `cwd`, by name, with their scope.
fn login_servers(state: &Value, cwd: &Path) -> Vec<(String, &'static str)> {
    let mut servers: Vec<(String, &'static str)> = Vec::new();
    for (scope, found) in [
        ("local", local_servers(state, cwd)),
        ("user", state["mcpServers"].as_object()),
    ] {
        for name in found.into_iter().flat_map(Map::keys) {
            if !servers.iter().any(|(known, _)| known == name) {
                servers.push((name.clone(), scope));
            }
        }
    }
    servers.sort();
    servers
}

/// `claude mcp list`'s lines, `name: command or URL - ✔ Connected`, as names and statuses.
fn parse_mcp_list(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(": ")?;
            let (_, status) = rest.rsplit_once(" - ")?;
            Some((name.trim().to_string(), status.trim().to_string()))
        })
        .collect()
}

/// One row of `/mcp`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct McpServer {
    pub name: String,
    /// Where the login has it, "local" (this directory) or "user"; `None` when it doesn't.
    pub scope: Option<&'static str>,
    /// How `claude mcp list` found it ("✔ Connected"); `None` until checked.
    pub status: Option<String>,
    /// Listed in `backend.mcp.claude`, so tamale's runs load it (if the login has it).
    pub used: bool,
}

impl McpServer {
    /// Whether `/mcp` can turn it on or off for tamale: the login has it, or it's listed.
    pub fn toggleable(&self) -> bool {
        self.scope.is_some() || self.used
    }
}

/// `/mcp`'s rows: the login's servers by name, listed ones it lacks, then what only Claude
/// Code itself loads (claude.ai connectors, the repository's `.mcp.json`).
fn mcp_rows(
    listed: &[String],
    servers: &[(String, &'static str)],
    health: &[(String, String)],
) -> Vec<McpServer> {
    let status = |name: &str| {
        health
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, s)| s.clone())
    };
    let known = |name: &str| servers.iter().any(|(n, _)| n == name);
    let mut rows: Vec<McpServer> = servers
        .iter()
        .map(|(name, scope)| McpServer {
            name: name.clone(),
            scope: Some(scope),
            status: status(name),
            used: listed.contains(name),
        })
        .collect();
    rows.extend(
        listed
            .iter()
            .filter(|name| !known(name))
            .map(|name| McpServer {
                name: name.clone(),
                scope: None,
                status: None,
                used: true,
            }),
    );
    rows.extend(
        health
            .iter()
            .filter(|(name, _)| !known(name) && !listed.contains(name))
            .map(|(name, status)| McpServer {
                name: name.clone(),
                scope: None,
                status: Some(status.clone()),
                used: false,
            }),
    );
    rows
}

/// What a stream-json line means for the turn.
#[derive(Debug, PartialEq)]
enum Update {
    Session(String),
    Text(String),
    /// Usage of one model response, sent when it finishes.
    Usage(Usage),
    /// Completed content blocks. Claude Code sends a response's blocks as separate
    /// messages that share its `id`.
    Assistant {
        id: String,
        content: Vec<Value>,
    },
    ToolResults(Vec<Value>),
    Done(Outcome),
    /// The connection was lost, and another run takes over: what this one was in the middle
    /// of won't be finished.
    Again,
}

#[derive(Default)]
struct Parser {
    /// Usage reported when the current response started (the prompt side).
    started: Option<Usage>,
    /// Whether text was streamed this turn, so the next text block starts a new paragraph.
    texted: bool,
    /// The kind of failure Claude Code said a request met (`authentication_failed`,
    /// `rate_limit`, …), if one did.
    api_error: Option<String>,
    /// Calls to other servers' tools that have no result yet. Claude Code makes those
    /// itself, so tamale's bridge doesn't know of them.
    external: HashSet<String>,
}

impl Parser {
    fn sign(&mut self, event: &Value) -> Sign {
        let blocks = || event["message"]["content"].as_array().into_iter().flatten();
        let said = match event["type"].as_str().unwrap_or_default() {
            "stream_event" => Sign::Model,
            "assistant" if event["is_api_error_message"] != true => {
                self.external.extend(
                    blocks()
                        .filter(|block| block["type"] == "tool_use")
                        .filter(|block| {
                            !block["name"]
                                .as_str()
                                .is_some_and(|name| name.starts_with(mcp::TOOL_PREFIX))
                        })
                        .filter_map(|block| block["id"].as_str().map(str::to_string)),
                );
                Sign::Model
            }
            "user" => {
                for id in blocks().filter_map(|block| block["tool_use_id"].as_str()) {
                    self.external.remove(id);
                }
                Sign::Other
            }
            _ => Sign::Other,
        };
        match self.external.is_empty() {
            true => said,
            false => Sign::Tool,
        }
    }

    fn parse(&mut self, event: &Value) -> Option<Update> {
        // Subagent traffic; there are none without built-in tools, but don't mix it in.
        if !event["parent_tool_use_id"].is_null() {
            return None;
        }
        match event["type"].as_str()? {
            "system" if event["subtype"] == "init" => {
                Some(Update::Session(event["session_id"].as_str()?.to_string()))
            }
            "stream_event" => {
                let inner = &event["event"];
                match inner["type"].as_str()? {
                    "message_start" => {
                        self.started = Some(usage(&inner["message"]["usage"], Usage::new()));
                        None
                    }
                    "content_block_start"
                        if inner["content_block"]["type"] == "text" && self.texted =>
                    {
                        Some(Update::Text("\n\n".into()))
                    }
                    "content_block_delta" if inner["delta"]["type"] == "text_delta" => {
                        self.texted = true;
                        Some(Update::Text(inner["delta"]["text"].as_str()?.to_string()))
                    }
                    "message_delta" => {
                        let base = self.started.take().unwrap_or_default();
                        Some(Update::Usage(usage(&inner["usage"], base)))
                    }
                    _ => None,
                }
            }
            // What Claude Code says in the model's place when a request fails ("Not logged
            // in · Please run /login"). It isn't a reply: the run's result says the same, as
            // its error.
            "assistant" if event["is_api_error_message"] == true => {
                self.api_error = Some(event["error"].as_str().unwrap_or_default().to_string());
                None
            }
            "assistant" => Some(Update::Assistant {
                id: event["message"]["id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                content: event["message"]["content"].as_array()?.clone(),
            }),
            "user" => {
                let results: Vec<Value> = event["message"]["content"]
                    .as_array()?
                    .iter()
                    .filter(|block| block["type"] == "tool_result")
                    .cloned()
                    .collect();
                (!results.is_empty()).then_some(Update::ToolResults(results))
            }
            "result" => {
                let text = match event["result"].as_str() {
                    Some(text) => text.to_string(),
                    None => event["errors"]
                        .as_array()
                        .map(|errors| {
                            errors
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default(),
                };
                Some(Update::Done(Outcome {
                    is_error: event["is_error"].as_bool().unwrap_or(false),
                    text,
                    signed_out: self
                        .api_error
                        .as_deref()
                        .map(|kind| kind == "authentication_failed"),
                }))
            }
            _ => None,
        }
    }
}

/// Anthropic usage JSON; fields missing from `v` keep their value in `base`.
fn usage(v: &Value, base: Usage) -> Usage {
    let get = |key: &str, default: u64| v.get(key).and_then(Value::as_u64).unwrap_or(default);
    let mut u = base;
    u.input_tokens = get("input_tokens", base.input_tokens);
    u.output_tokens = get("output_tokens", base.output_tokens);
    u.cached_input_tokens = get("cache_read_input_tokens", base.cached_input_tokens);
    u.cache_creation_input_tokens = get(
        "cache_creation_input_tokens",
        base.cache_creation_input_tokens,
    );
    u.total_tokens = agent::context_size(&u);
    u
}

/// Turns stream updates into agent events and tamale's own history, so sessions, the
/// transcript and undo work as with the API backend.
struct Recorder<'a> {
    history: Vec<Message>,
    /// Tool names by call id, for the results.
    names: HashMap<String, String>,
    /// Id of the response the last assistant message came from.
    response: Option<String>,
    /// Calls still waiting for their result. History is only reported without any, so
    /// a snapshot never ends in an unanswered call (which the API rejects).
    pending: HashSet<String>,
    tx: &'a mpsc::UnboundedSender<AgentEvent>,
}

impl<'a> Recorder<'a> {
    fn new(history: Vec<Message>, tx: &'a mpsc::UnboundedSender<AgentEvent>) -> Self {
        Self {
            history,
            names: HashMap::new(),
            response: None,
            pending: HashSet::new(),
            tx,
        }
    }

    fn send(&self, event: AgentEvent) {
        let _ = self.tx.send(event);
    }

    fn snapshot(&self) {
        if self.pending.is_empty() {
            self.send(AgentEvent::History(self.history.clone()));
        }
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Session(id) => self.send(AgentEvent::Thread(id)),
            Update::Text(text) => self.send(AgentEvent::TextDelta(text)),
            Update::Usage(usage) => self.send(AgentEvent::Usage(usage)),
            Update::Assistant { id, content } => self.on_assistant(id, content),
            Update::ToolResults(results) => self.on_tool_results(results),
            Update::Again => {
                let lost = |id: &String| json!({ "tool_use_id": id, "content": cli::RESULT_LOST, "is_error": true });
                let results: Vec<Value> = self.pending.iter().map(lost).collect();
                if !results.is_empty() {
                    self.on_tool_results(results);
                }
                self.response = None;
            }
            Update::Done(_) => {}
        }
    }

    fn on_assistant(&mut self, id: String, blocks: Vec<Value>) {
        let mut content = Vec::new();
        for block in blocks {
            match block["type"].as_str() {
                Some("text") => {
                    let text = block["text"].as_str().unwrap_or_default();
                    if !text.trim().is_empty() {
                        content.push(AssistantContent::text(text));
                    }
                }
                Some("tool_use") => {
                    let call_id = block["id"].as_str().unwrap_or_default().to_string();
                    let name = tool_name(block["name"].as_str().unwrap_or_default());
                    let args = block["input"].clone();
                    self.send(AgentEvent::ToolCall {
                        name: name.clone(),
                        summary: tools::summarize(&name, &args),
                        description: tools::describe(&name, &args),
                    });
                    self.names.insert(call_id.clone(), name.clone());
                    self.pending.insert(call_id.clone());
                    content.push(AssistantContent::tool_call(call_id, name, args));
                }
                // Thinking stays in Claude Code's session; tamale doesn't display it.
                _ => {}
            }
        }
        if content.is_empty() {
            return;
        }
        let same_response = self.response.as_ref() == Some(&id);
        match self.history.last_mut() {
            Some(Message::Assistant { content: last, .. }) if same_response => {
                last.extend(content);
            }
            _ => self.history.push(Message::Assistant { id: None, content }),
        }
        self.response = Some(id);
        self.snapshot();
    }

    fn on_tool_results(&mut self, results: Vec<Value>) {
        let mut content = Vec::new();
        for result in results {
            let call_id = result["tool_use_id"].as_str().unwrap_or_default();
            self.pending.remove(call_id);
            let name = self.names.get(call_id).cloned().unwrap_or_default();
            let output = result_text(&result["content"]);
            let is_error = result["is_error"].as_bool().unwrap_or(false);
            self.send(AgentEvent::ToolResult {
                output: output.clone(),
                is_error,
            });
            content.push(UserContent::tool_result_from_wire(
                call_id,
                name,
                vec![ToolResultContent::text(output)],
            ));
        }
        self.history.push(Message::User { content });
        self.response = None;
        self.snapshot();
    }
}

fn tool_name(name: &str) -> String {
    name.strip_prefix(mcp::TOOL_PREFIX)
        .unwrap_or(name)
        .to_string()
}

/// A tool result's content: a string or a list of text blocks.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}
