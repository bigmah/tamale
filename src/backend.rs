//! Where inference comes from. The agent's tools, permissions, checkpoints, history and
//! UI are the same for every backend; only the model calls differ.
//!
//! - [`Backend::Api`]: the Anthropic API with `ANTHROPIC_API_KEY` (the agent loop in
//!   [`crate::agent`]).
//! - [`Backend::ClaudeCode`]: a signed-in Claude Code CLI run headlessly with `-p`, which
//!   calls tamale's tools through a local MCP bridge.
//! - [`Backend::Codex`]: a signed-in Codex CLI run headlessly with `codex exec`, through
//!   the same bridge.
//! - [`Backend::Antigravity`]: a signed-in Antigravity CLI (`agy`) run headlessly with
//!   stream-json, through the same bridge.
//! - [`Backend::Compat`]: any OpenAI-compatible API (DeepSeek, Kimi, Gemini, OpenRouter,
//!   …) with its own API key, through the same agent loop.
//! - [`Backend::Unset`]: none chosen yet, while the TUI asks which to use.

pub mod antigravity;
pub mod claude_code;
mod cli;
pub mod codex;
pub mod compat;
pub mod logins;
mod mcp;
mod subagent;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rig_core::client::{CompletionClient, ModelListingClient};
use rig_core::completion::Message;
use rig_core::providers::anthropic;
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::agent::{self, AgentEvent, TurnConfig, TurnCtx};
use crate::workspace::Workspace;
pub use antigravity::Antigravity;
pub use claude_code::ClaudeCode;
use cli::Cli;
pub use codex::Codex;
pub use compat::{Compat, ProviderSettings};
pub use subagent::Subagent;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Api,
    ClaudeCode,
    Codex,
    Antigravity,
    /// An OpenAI-compatible provider, named in [`BackendSettings::provider`].
    Compat,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "api" | "anthropic" => Some(Self::Api),
            "claude-code" | "claude_code" | "claude" | "cc" => Some(Self::ClaudeCode),
            "codex" | "codex-cli" | "codex_cli" => Some(Self::Codex),
            "antigravity" | "antigravity-cli" | "antigravity_cli" | "agy" => {
                Some(Self::Antigravity)
            }
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Compat => "openai-compatible",
        }
    }

    /// The CLI behind a login backend, for messages.
    pub fn cli_name(self) -> &'static str {
        match self {
            Self::Api => "Anthropic API",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Compat => "OpenAI-compatible API",
        }
    }

    /// Whether it's a CLI backend, with logins to sign in to.
    pub fn is_login(self) -> bool {
        matches!(self, Self::ClaudeCode | Self::Codex | Self::Antigravity)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(from = "RawBackendSettings")]
pub struct BackendSettings {
    pub kind: Kind,
    /// With [`Kind::Compat`], the name of the provider in `providers`.
    pub provider: String,
    /// OpenAI-compatible providers by name, selected with their name as `kind`.
    pub providers: BTreeMap<String, ProviderSettings>,
    /// The Claude Code executable, for the `claude-code` backend.
    pub claude_path: PathBuf,
    /// More Claude Code config directories (`CLAUDE_CONFIG_DIR`), each with its own
    /// login, offered in the backend picker when signed in.
    pub claude_config_dirs: Vec<PathBuf>,
    /// The Codex executable, for the `codex` backend.
    pub codex_path: PathBuf,
    /// More Codex home directories (`CODEX_HOME`), each with its own login, offered in
    /// the backend picker when signed in.
    pub codex_homes: Vec<PathBuf>,
    /// The Antigravity CLI executable (`agy`), for the `antigravity` backend.
    pub antigravity_path: PathBuf,
    /// The CLIs' own MCP servers tamale lets them use.
    pub mcp: McpSettings,
}

/// `[backend.mcp]`: which of a CLI's own MCP servers its runs may use, by the name the CLI
/// knows them by. Every call to their tools is still approved by tamale.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpSettings {
    /// Servers of the Claude Code login (`claude mcp add`), for the `claude-code` backend.
    #[serde(default)]
    pub claude: Vec<String>,
}

/// `[backend]` as written: `kind` is a backend or a provider's name.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBackendSettings {
    kind: String,
    claude_path: PathBuf,
    claude_config_dirs: Vec<PathBuf>,
    codex_path: PathBuf,
    codex_homes: Vec<PathBuf>,
    antigravity_path: PathBuf,
    #[serde(default)]
    providers: BTreeMap<String, ProviderSettings>,
    #[serde(default)]
    mcp: McpSettings,
}

impl From<RawBackendSettings> for BackendSettings {
    fn from(raw: RawBackendSettings) -> Self {
        let (kind, provider) = parse_selection(&raw.kind);
        Self {
            kind,
            provider,
            providers: raw.providers,
            claude_path: raw.claude_path,
            claude_config_dirs: raw.claude_config_dirs,
            codex_path: raw.codex_path,
            codex_homes: raw.codex_homes,
            antigravity_path: raw.antigravity_path,
            mcp: raw.mcp,
        }
    }
}

/// A backend's name, or else a provider's (checked against the providers later).
fn parse_selection(s: &str) -> (Kind, String) {
    match Kind::parse(s) {
        Some(kind) => (kind, String::new()),
        None => (Kind::Compat, s.trim().to_ascii_lowercase()),
    }
}

impl BackendSettings {
    /// Selects a backend by name: `api`, `claude-code`, `codex`, `antigravity` or a provider.
    pub fn select(&mut self, name: &str) -> Result<()> {
        let (kind, provider) = parse_selection(name);
        if kind == Kind::Compat {
            self.provider_settings(&provider)?;
        }
        self.kind = kind;
        self.provider = provider;
        Ok(())
    }

    /// The provider called `name`, or an error naming the backends there are.
    pub fn provider_settings(&self, name: &str) -> Result<&ProviderSettings> {
        self.providers.get(name).with_context(|| {
            let names: Vec<&str> = self.providers.keys().map(String::as_str).collect();
            format!(
                "unknown backend: {name} (use api, claude-code, codex, antigravity or a provider: {})",
                names.join(", ")
            )
        })
    }

    /// The environment variable the configured backend needs and doesn't have, if any.
    pub fn missing_key(&self) -> Option<String> {
        match self.kind {
            Kind::Api => (!api_key_set()).then(|| "ANTHROPIC_API_KEY".to_string()),
            Kind::Compat => self
                .providers
                .get(&self.provider)
                .filter(|p| !p.key_set())
                .map(|p| p.api_key_env.clone()),
            Kind::ClaudeCode | Kind::Codex | Kind::Antigravity => None,
        }
    }
}

/// Whether `name` is an Anthropic model, which only the Anthropic backends serve.
pub fn is_claude_model(name: &str) -> bool {
    let name = name.trim();
    name.is_empty() || name.starts_with("claude") || name.starts_with("anthropic/")
}

/// Everything a turn needs; the API backend ignores `prompt` and `thread`.
pub struct Turn {
    pub model: String,
    /// The conversation, ending with the newest prompt.
    pub history: Vec<Message>,
    /// The newest prompt on its own (the last text of `history`).
    pub prompt: String,
    /// A backend-side conversation that already holds `history` (a Claude Code session
    /// Codex thread or Antigravity conversation).
    pub thread: Option<String>,
    pub config: TurnConfig,
    pub workspace: Workspace,
}

/// What a backend makes of the effort setting for a model (see [`Backend::efforts`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Efforts {
    /// The levels it takes as themselves; `None` for all of them. Another one that's set
    /// is left out or sent as one of these.
    pub taken: Option<Vec<agent::Effort>>,
    /// Why, in a line; empty where every level is taken.
    pub note: &'static str,
}

impl Efforts {
    pub fn takes(&self, effort: Option<agent::Effort>) -> bool {
        match (effort, &self.taken) {
            (Some(effort), Some(taken)) => taken.contains(&effort),
            _ => true,
        }
    }
}

#[derive(Clone)]
pub enum Backend {
    Api(anthropic::Client),
    ClaudeCode(ClaudeCode),
    Codex(Codex),
    Antigravity(Antigravity),
    Compat(Compat),
    /// Nothing to run turns with yet: the API was configured without a key, and the TUI
    /// asks for a backend. Its kind stays [`Kind::Api`], as in the settings.
    Unset,
}

/// Whether the API backend can be used.
pub fn api_key_set() -> bool {
    std::env::var("ANTHROPIC_API_KEY").is_ok()
}

impl Backend {
    /// Sets up the configured backend. A signed-out CLI is returned as is, so the caller
    /// can offer to sign in.
    pub async fn connect(settings: &BackendSettings) -> Result<Self> {
        match settings.kind {
            Kind::Api => {
                if !api_key_set() {
                    bail!(
                        "ANTHROPIC_API_KEY is not set (or use your Claude Code sign-in with \
the claude-code backend)"
                    );
                }
                Ok(Self::Api(
                    api_client().context("creating Anthropic client")?,
                ))
            }
            Kind::ClaudeCode => Ok(Self::ClaudeCode(
                ClaudeCode::connect(settings.claude_path.clone(), None)
                    .await?
                    .with_mcp(&settings.mcp.claude),
            )),
            Kind::Codex => Ok(Self::Codex(
                Codex::connect(settings.codex_path.clone(), None).await?,
            )),
            Kind::Antigravity => Ok(Self::Antigravity(
                Antigravity::connect(settings.antigravity_path.clone()).await?,
            )),
            Kind::Compat => {
                let provider = settings.provider_settings(&settings.provider)?;
                Ok(Self::Compat(Compat::connect(&settings.provider, provider)?))
            }
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Api(_) | Self::Unset => Kind::Api,
            Self::ClaudeCode(_) => Kind::ClaudeCode,
            Self::Codex(_) => Kind::Codex,
            Self::Antigravity(_) => Kind::Antigravity,
            Self::Compat(_) => Kind::Compat,
        }
    }

    /// Where inference comes from, for the status bar.
    pub fn label(&self) -> String {
        match self {
            Self::Api(_) => "Anthropic API".into(),
            Self::Unset => "no backend".into(),
            Self::ClaudeCode(cc) => cc.label(),
            Self::Codex(codex) => codex.label(),
            Self::Antigravity(antigravity) => antigravity.label(),
            Self::Compat(compat) => compat.label.clone(),
        }
    }

    /// The label plus the signed-in account, to tell logins apart.
    pub fn label_with_account(&self) -> String {
        match self {
            Self::Api(_) | Self::Compat(_) | Self::Antigravity(_) | Self::Unset => self.label(),
            Self::ClaudeCode(cc) => cc.label_with_account(),
            Self::Codex(codex) => codex.label_with_account(),
        }
    }

    pub fn email(&self) -> Option<&str> {
        match self {
            Self::Api(_) | Self::Compat(_) | Self::Antigravity(_) | Self::Unset => None,
            Self::ClaudeCode(cc) => cc.account.email.as_deref(),
            Self::Codex(codex) => codex.account.email.as_deref(),
        }
    }

    /// The directory a CLI login lives in; `None` is the CLI's default.
    pub fn login_dir(&self) -> Option<&Path> {
        match self {
            // Antigravity has one login, in the system keychain.
            Self::Api(_) | Self::Compat(_) | Self::Antigravity(_) | Self::Unset => None,
            Self::ClaudeCode(cc) => cc.config_dir.as_deref(),
            Self::Codex(codex) => codex.home.as_deref(),
        }
    }

    /// Whether both are the same login (the same CLI and directory, or the same
    /// provider), signed in or not.
    pub fn same_login(&self, other: &Backend) -> bool {
        match (self, other) {
            (Self::Compat(a), Self::Compat(b)) => a.name == b.name,
            _ => self.kind() == other.kind() && self.login_dir() == other.login_dir(),
        }
    }

    /// The model to switch to on becoming the backend after `previous`, when the
    /// current one (`name`) is another provider's.
    pub fn model_after(&self, previous: &Backend, name: &str) -> Option<String> {
        match self {
            Self::Compat(compat) if !self.same_login(previous) => {
                Some(compat.default_model.clone()).filter(|m| m != name)
            }
            Self::Compat(_) => None,
            _ if matches!(previous, Self::Compat(_)) && !is_claude_model(name) => {
                Some(crate::config::Settings::default().model.name)
            }
            _ => None,
        }
    }

    /// Whether both are signed in to the same account of the same CLI.
    pub fn same_account(&self, other: &Backend) -> bool {
        match (self, other) {
            (Self::ClaudeCode(a), Self::ClaudeCode(b)) => a.same_account(b),
            (Self::Codex(a), Self::Codex(b)) => a.same_account(b),
            (Self::Antigravity(a), Self::Antigravity(b)) => a.same_account(b),
            _ => false,
        }
    }

    /// Runs a CLI's interactive sign-in in this terminal.
    pub async fn login(&mut self) -> Result<()> {
        match self {
            Self::Api(_) => {
                bail!("the API backend uses ANTHROPIC_API_KEY; there's nothing to sign in to")
            }
            Self::Compat(compat) => bail!("{}", compat.no_login()),
            Self::Unset => bail!("no backend is selected; pick one with /backend"),
            Self::ClaudeCode(cc) => cc.login().await,
            Self::Codex(codex) => codex.login().await,
            Self::Antigravity(antigravity) => antigravity.login().await,
        }
    }

    /// The interactive sign-in `login` runs, for running it in another process's terminal.
    #[cfg(unix)]
    pub fn login_command(&self) -> Result<tokio::process::Command> {
        match self {
            Self::Api(_) => {
                bail!("the API backend uses ANTHROPIC_API_KEY; there's nothing to sign in to")
            }
            Self::Compat(compat) => bail!("{}", compat.no_login()),
            Self::Unset => bail!("no backend is selected; pick one with /backend"),
            Self::ClaudeCode(cc) => Ok(cc.login_command()),
            Self::Codex(codex) => codex.login_command(),
            Self::Antigravity(antigravity) => Ok(antigravity.login_command()),
        }
    }

    /// Takes in the outcome of a `login_command`, and how it exited.
    #[cfg(unix)]
    pub async fn finish_login(&mut self, success: bool, status: &str) -> Result<()> {
        match self {
            Self::Api(_) | Self::Compat(_) | Self::Unset => Ok(()),
            Self::ClaudeCode(cc) => cc.finish_login(success, status).await,
            Self::Codex(codex) => codex.finish_login(success, status).await,
            Self::Antigravity(antigravity) => antigravity.finish_login(success, status).await,
        }
    }

    /// The model a turn will use, for the status bar.
    pub fn model_label(&self, name: &str) -> String {
        match self {
            Self::Codex(_) => codex::model(name).unwrap_or("codex default").to_string(),
            Self::Antigravity(antigravity) => antigravity.model_label(name),
            Self::Compat(compat) => compat.model(name).to_string(),
            _ => name.to_string(),
        }
    }

    /// What this backend makes of the effort setting with model `name`, for the pickers:
    /// the same rules its turns are run by (see `compat_config`, [`agent::Reasoning`]
    /// and `antigravity`'s `effort`).
    pub fn efforts(&self, name: &str) -> Efforts {
        use agent::Effort::{High, Low, Medium};
        let (taken, note) = match self {
            Self::Compat(compat) if !compat.is_gemini() => (
                Some(vec![Low, Medium, High]),
                "This provider takes low, medium and high: xhigh and max are sent as high.",
            ),
            Self::Compat(compat)
                if agent::models::gemini_generation(compat.model(name)).is_none_or(|g| g < 3) =>
            {
                (
                    Some(Vec::new()),
                    "This model takes no effort: Gemini's thinking level begins with Gemini 3.",
                )
            }
            Self::Compat(_) => (
                Some(vec![Low, High]),
                "Gemini takes low and high: anything above low is sent as high.",
            ),
            Self::Antigravity(antigravity) => match antigravity.efforts(name) {
                Some(taken) if taken.is_empty() => (
                    Some(taken),
                    "This model's name says its effort: pick another of its names with /model to change it.",
                ),
                Some(taken) => (
                    Some(taken),
                    "Antigravity has this model at these levels: another is run at the closest below it.",
                ),
                None => (None, ""),
            },
            Self::Api(_) | Self::ClaudeCode(_) | Self::Codex(_) | Self::Unset => (None, ""),
        };
        // Every level taken is nothing to say.
        match taken.filter(|taken| taken.len() < agent::Effort::ALL.len()) {
            Some(taken) => Efforts {
                taken: Some(taken),
                note,
            },
            None => Efforts::default(),
        }
    }

    /// Reads a CLI login's sign-in again: it may have run out, or been made again in a
    /// terminal or another session since. The other backends have nothing to read.
    pub async fn refresh(&mut self) -> Result<()> {
        match self {
            Self::Api(_) | Self::Compat(_) | Self::Unset => Ok(()),
            Self::ClaudeCode(cc) => cc.refresh().await,
            Self::Codex(codex) => codex.refresh().await,
            Self::Antigravity(antigravity) => antigravity.refresh().await,
        }
    }

    /// When the sign-in runs out and has to be made again, in Unix seconds, if it does and
    /// the CLI says when (Claude Code does).
    pub fn sign_in_expires(&self) -> Option<u64> {
        match self {
            Self::ClaudeCode(cc) => cc.account.expires(),
            _ => None,
        }
    }

    /// Whether requests can be made: the API backend checked its key at startup.
    pub fn signed_in(&self) -> bool {
        match self {
            Self::Api(_) | Self::Compat(_) => true,
            Self::Unset => false,
            Self::ClaudeCode(cc) => cc.account.logged_in,
            Self::Codex(codex) => codex.account.logged_in,
            Self::Antigravity(antigravity) => antigravity.account.logged_in,
        }
    }

    pub async fn run(self, turn: Turn, ctx: TurnCtx, tx: mpsc::UnboundedSender<AgentEvent>) {
        match self {
            Self::Api(client) => {
                let model = api_model(&client, &turn.model);
                let history = signed_reasoning_only(turn.history);
                let config = api_config(&turn.model, turn.config);
                agent::run(model, history, config, turn.workspace, ctx, tx).await
            }
            Self::Compat(compat) => {
                let config = compat_config(&compat, &turn.model, turn.config);
                match compat.completion_model(&turn.model) {
                    compat::Model::OpenAi(model) => {
                        agent::run(model, turn.history, config, turn.workspace, ctx, tx).await
                    }
                    compat::Model::Gemini(model) => {
                        agent::run(model, turn.history, config, turn.workspace, ctx, tx).await
                    }
                }
            }
            Self::Unset => no_backend(&tx),
            Self::ClaudeCode(cc) => cc.run(turn, ctx, tx).await,
            Self::Codex(codex) => codex.run(turn, ctx, tx).await,
            Self::Antigravity(antigravity) => antigravity.run(turn, ctx, tx).await,
        }
    }

    pub async fn compact(
        self,
        turn: Turn,
        instructions: Option<String>,
        tx: mpsc::UnboundedSender<AgentEvent>,
    ) {
        match self {
            Self::Api(client) => {
                let model = api_model(&client, &turn.model);
                agent::compact(
                    model,
                    signed_reasoning_only(turn.history),
                    instructions,
                    api_config(&turn.model, turn.config),
                    turn.workspace,
                    tx,
                )
                .await
            }
            Self::Compat(compat) => {
                let config = compat_config(&compat, &turn.model, turn.config);
                match compat.completion_model(&turn.model) {
                    compat::Model::OpenAi(model) => {
                        agent::compact(
                            model,
                            turn.history,
                            instructions,
                            config,
                            turn.workspace,
                            tx,
                        )
                        .await
                    }
                    compat::Model::Gemini(model) => {
                        agent::compact(
                            model,
                            turn.history,
                            instructions,
                            config,
                            turn.workspace,
                            tx,
                        )
                        .await
                    }
                }
            }
            Self::Unset => no_backend(&tx),
            Self::ClaudeCode(cc) => cc.compact(turn, instructions, tx).await,
            Self::Codex(codex) => codex.compact(turn, instructions, tx).await,
            Self::Antigravity(antigravity) => antigravity.compact(turn, instructions, tx).await,
        }
    }

    /// Available models as (id, display name). Empty means "use the built-in list".
    pub async fn list_models(&self) -> Result<Vec<(String, String)>, String> {
        match self {
            Self::Api(client) => api_models(client).await,
            // Claude Code has no model listing, but it accepts the API's model ids: with an
            // API key they're the API's list, so a model that comes out is offered at once.
            Self::ClaudeCode(_) if api_key_set() => {
                let client = api_client().map_err(|e| format!("{e:#}"))?;
                api_models(&client).await
            }
            Self::ClaudeCode(_) | Self::Unset => Ok(Vec::new()),
            Self::Codex(codex) => codex.list_models().await.map_err(|e| format!("{e:#}")),
            Self::Antigravity(antigravity) => antigravity
                .list_models()
                .await
                .map_err(|e| format!("{e:#}")),
            Self::Compat(compat) => compat.list_models().await.map_err(|e| format!("{e:#}")),
        }
    }
}

/// The Anthropic client, from `ANTHROPIC_API_KEY` and `ANTHROPIC_BASE_URL`. It's what
/// `Client::from_env` makes, with the beta the requests' thinking settings need.
fn api_client() -> Result<anthropic::Client> {
    let mut builder = anthropic::Client::builder()
        .api_key(std::env::var("ANTHROPIC_API_KEY")?)
        .anthropic_beta(agent::THINKING_BINDING_BETA);
    if let Ok(url) = std::env::var("ANTHROPIC_BASE_URL") {
        builder = builder.base_url(url);
    }
    Ok(builder.build()?)
}

/// The Anthropic API's models (`/v1/models`) as (id, display name).
async fn api_models(client: &anthropic::Client) -> Result<Vec<(String, String)>, String> {
    client
        .list_models()
        .await
        .map(|list| {
            list.data
                .into_iter()
                .map(|m| (m.id.clone(), m.name.unwrap_or(m.id)))
                .collect()
        })
        .map_err(|e| e.to_string())
}

fn no_backend(tx: &mpsc::UnboundedSender<AgentEvent>) {
    let _ = tx.send(AgentEvent::Error(
        "No backend is selected; pick one with /backend.".into(),
    ));
    let _ = tx.send(AgentEvent::Done);
}

fn api_model(client: &anthropic::Client, name: &str) -> anthropic::completion::CompletionModel {
    client
        .completion_model(name.to_string())
        .with_prompt_caching()
}

/// A turn's settings for the Anthropic API, as the model accepts them.
fn api_config(model: &str, mut config: TurnConfig) -> TurnConfig {
    config.reasoning = config.reasoning.for_model(model);
    config
}

/// A turn's settings for an OpenAI-compatible provider: its reasoning parameters and
/// output limit.
fn compat_config(compat: &Compat, model: &str, mut config: TurnConfig) -> TurnConfig {
    if compat.is_gemini() {
        config.reasoning.dialect = agent::Dialect::Gemini;
        // `thinkingLevel` is Gemini 3's and later; earlier models reject it.
        if agent::models::gemini_generation(compat.model(model)).is_none_or(|g| g < 3) {
            config.reasoning.effort = None;
        }
    } else {
        config.reasoning.dialect = agent::Dialect::OpenAi;
    }
    config.limits.max_tokens = compat.max_tokens(config.limits.max_tokens);
    config.limits.compact_max_tokens = compat.max_tokens(config.limits.compact_max_tokens);
    config
}

/// Drops reasoning without a signature (from another provider), which Anthropic rejects.
fn signed_reasoning_only(mut history: Vec<Message>) -> Vec<Message> {
    use rig_core::completion::{AssistantContent, message::ReasoningContent};
    for message in &mut history {
        if let Message::Assistant { content, .. } = message {
            let mut kept = content.clone();
            kept.retain_mut(|c| match c {
                AssistantContent::Reasoning(r) => {
                    r.content.retain(|block| match block {
                        ReasoningContent::Text { signature, .. } => {
                            signature.as_ref().is_some_and(|s| !s.is_empty())
                        }
                        _ => true,
                    });
                    !r.content.is_empty()
                }
                _ => true,
            });
            // A message has to keep some content.
            if !kept.is_empty() {
                *content = kept;
            }
        }
    }
    history
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use rig_core::completion::AssistantContent;

    /// Against the real API: `cargo test changed_system_prompt -- --ignored`, with
    /// `ANTHROPIC_API_KEY`.
    #[tokio::test]
    #[ignore]
    async fn a_conversation_goes_on_after_a_changed_system_prompt() {
        let backend = Backend::Api(api_client().unwrap());
        let mut settings = Settings::default();
        settings.agent.max_tokens = 16_000;
        settings.model.effort = Some(agent::Effort::Max);
        let mut history = Vec::new();
        let mut thought = false;
        // The artifact guide is in the system prompt while a page is watching.
        for (web_ui, prompt) in [
            (
                false,
                "Without tools: how many positive integers below 500 have exactly 6 divisors? Check it carefully.",
            ),
            (true, "And exactly 10? A short answer, still without tools."),
        ] {
            agent::push_user_text(&mut history, prompt.into());
            let turn = Turn {
                model: "claude-opus-5-6".into(),
                history: history.clone(),
                prompt: prompt.into(),
                thread: None,
                config: TurnConfig {
                    web_ui,
                    ..settings.turn_config(0)
                },
                workspace: Workspace::current().unwrap(),
            };
            let policy =
                crate::permissions::Policy::new(&settings.permissions, std::env::temp_dir());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let ctx = TurnCtx::new(policy.shared(), None);
            backend.clone().run(turn, ctx, tx).await;
            while let Some(event) = rx.recv().await {
                match event {
                    AgentEvent::History(new) => history = new,
                    AgentEvent::Error(e) => panic!("web_ui {web_ui}: {e}"),
                    _ => {}
                }
            }
            thought |= history.iter().any(|m| {
                matches!(m, Message::Assistant { content, .. }
                    if content.iter().any(|c| matches!(c, AssistantContent::Reasoning(_))))
            });
            assert!(thought, "no thinking to send back, so nothing was tested");
        }
    }
}
