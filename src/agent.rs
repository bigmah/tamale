//! Agent turns and conversation compaction.

pub mod models;
mod prompt;
mod reasoning;
mod request;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rig_core::completion::message::{ReasoningContent, ToolResultContent, UserContent};
use rig_core::completion::{
    AssistantContent, CompletionModel, FinishReason, Message, ToolDefinition, Usage,
};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::checkpoint::Recorder;
use crate::permissions::{self, Approval, Decision};
use crate::workspace::Workspace;
use crate::{config::AgentSettings, tools};
pub use models::{context_size, cost};
pub(crate) use prompt::COMPACT_PROMPT;
pub(crate) use prompt::{system_prompt, system_prompt_for};
pub use reasoning::{Dialect, Effort, Reasoning, THINKING_BINDING_BETA, Thinking};
use request::request;

pub enum AgentEvent {
    TextDelta(String),
    ToolCall {
        name: String,
        /// Raw arguments, condensed (path or command).
        summary: String,
        /// What the step is for, in words (see `tools::describe`).
        description: String,
    },
    ToolResult {
        output: String,
        is_error: bool,
    },
    /// The latest tool call needs the user's approval. `always` lists the session rules
    /// "always allow" would add (empty if none can cover the call).
    Approve {
        name: String,
        summary: String,
        description: String,
        always: Vec<String>,
        reply: oneshot::Sender<Approval>,
    },
    /// The model asked the user questions (the `ask_user` tool) and waits for the reply.
    /// Dropping `reply` interrupts the question; the model is told it went unanswered.
    Ask {
        description: String,
        questions: Vec<tools::ask::Question>,
        reply: oneshot::Sender<tools::ask::Reply>,
    },
    /// A request failed transiently and will be retried. Text streamed during the failed
    /// attempt should be discarded.
    Retry {
        attempt: u32,
        delay: Duration,
        error: String,
    },
    /// The response stopped early; another request will continue the same task.
    Continuing(String),
    Compacting,
    /// The history was replaced by a summary. `before` is the context size that was summarized,
    /// `after` the size of the summary (tokens).
    Compacted {
        usage: Usage,
        before: u64,
        after: u64,
    },
    /// A consistent snapshot of the conversation, safe to resume from.
    History(Vec<Message>),
    /// The backend's own conversation id for the history (a Claude Code session), so the
    /// next turn can continue it instead of resending the history.
    Thread(String),
    Usage(Usage),
    /// Usage of a subagent's request: counted in the totals, not as the context size.
    SubagentUsage(Usage),
    Error(String),
    /// The turn failed because the backend's sign-in was refused: it expired, or was signed
    /// out. With what the CLI said. The app says so in its own words, and has the user
    /// sign in again (see `app/sign_in.rs`).
    SignedOut(String),
    /// Queued user messages were delivered to the model with a tool result.
    Steered(Vec<String>),
    /// The `worker` tool started a worker: its branch, its worktree and the commit it
    /// began at. A dev keeps them for the review (see [`crate::dev`]).
    WorkerStarted {
        branch: String,
        worktree: std::path::PathBuf,
        base: String,
    },
    /// One of a dev's own tools ran: where its ticket stands now.
    Dev(crate::dev::Note),
    /// The `artifact` tool showed an artifact: its OpenUI Lang document, which the
    /// conversation keeps as a reply keeps one (see [`crate::web::fenced_artifact`]).
    Artifact(String),
    /// The `/goal` checker's final answer, sent instead of `Done` when it finishes.
    GoalChecked {
        answer: String,
        failed: bool,
    },
    Done,
}

/// Per-turn tool state: what may run without asking, where file snapshots go, and how to
/// start subagents.
pub struct TurnCtx {
    pub permissions: permissions::Shared,
    /// `None` when the turn isn't checkpointed (e.g. `-p` runs, which aren't saved).
    /// Shared with the turn's subagents, so `/undo` covers their changes too.
    pub checkpoint: Option<Arc<Mutex<Recorder>>>,
    /// `None` refuses the `agent` tool (in subagents, so they don't nest).
    pub subagent: Option<crate::backend::Subagent>,
    /// Messages the user typed while the turn runs. They're delivered with the next tool
    /// result; whatever is left when the turn ends is sent as the next prompt.
    pub steering: Option<Steering>,
    /// Whether someone is there to answer `ask_user` questions (not in `-p` runs, subagents
    /// or the goal checker).
    pub interactive: bool,
    /// In a tamale chef's turns, what its tools reach sessions with (see [`crate::chef`]).
    pub chef: Option<Arc<crate::chef::Kitchen>>,
    /// Whether the turn may start a worker (see [`crate::worker`]): not in workers,
    /// subagents, `-p` runs or a chef.
    pub workers: bool,
    /// Whether it's a dev's turn, which has a dev's tools (see [`crate::dev`]).
    pub dev: bool,
    /// In a tamale factory's turns, the board and the devs its tools work on (see
    /// [`crate::factory`]).
    pub factory: Option<Arc<crate::factory::Shop>>,
    /// In the turns of this machine's pull requests, the inbox its tools work on (see
    /// [`crate::prs`]).
    pub prs: Option<Arc<crate::prs::Desk>>,
    /// In a pull request's reviewer, the only tools it has and the only place they reach
    /// (see [`crate::prs::reviewer`]).
    pub fence: Option<crate::prs::reviewer::Fence>,
    /// Whether the turn can show an artifact (the `artifact` tool), and if so whether its
    /// instructions carry the artifact guide, which the tool hands over when they don't.
    /// `None` where there's no conversation for one to go in: subagents, `-p` runs, turns
    /// run apart from the conversation.
    pub artifacts: Option<bool>,
}

/// Messages queued by the user during a turn, shared between the UI and the running turn.
pub type Steering = Arc<Mutex<Vec<String>>>;

/// Separates a tool's output from user messages delivered with it. The UI cuts the tool
/// result at this marker (the messages are shown as user entries instead).
pub const STEERING_MARKER: &str = "\n\n<user-message-during-turn>";

/// Appends queued user messages to a tool result so the model sees them at the next step,
/// on every backend (CLI backends receive tool results through MCP).
pub fn deliver_steering(output: &mut String, messages: &[String]) {
    output.push_str(STEERING_MARKER);
    output.push_str(
        "\nThe user sent the following while you were working. It takes priority over your \
current plan: take it into account, then continue (or stop if they ask you to).\n",
    );
    output.push_str(&messages.join("\n\n"));
    output.push_str("\n</user-message-during-turn>");
}

impl TurnCtx {
    pub fn new(permissions: permissions::Shared, checkpoint: Option<Recorder>) -> Self {
        Self {
            permissions,
            checkpoint: checkpoint.map(|r| Arc::new(Mutex::new(r))),
            subagent: None,
            steering: None,
            interactive: false,
            chef: None,
            workers: false,
            dev: false,
            factory: None,
            prs: None,
            fence: None,
            artifacts: None,
        }
    }

    /// Lets the model show artifacts in the conversation. `guided` is whether the turn's
    /// instructions carry the artifact guide (`TurnConfig::web_ui`).
    pub fn with_artifacts(mut self, guided: bool) -> Self {
        self.artifacts = Some(guided);
        self
    }

    /// Makes the turn a dev's: it has a dev's tools as well as a coding agent's.
    pub fn for_dev(mut self) -> Self {
        self.dev = true;
        self
    }

    /// Makes the turn a factory's: its tools work on the board in `shop`.
    pub fn with_factory(mut self, shop: Arc<crate::factory::Shop>) -> Self {
        self.factory = Some(shop);
        self
    }

    /// Makes the turn this machine's pull requests': its tools work on the inbox in `desk`.
    pub fn with_prs(mut self, desk: Arc<crate::prs::Desk>) -> Self {
        self.prs = Some(desk);
        self
    }

    /// Holds the turn to what `fence` allows, whatever the model calls.
    pub fn fenced(mut self, fence: crate::prs::reviewer::Fence) -> Self {
        self.fence = Some(fence);
        self
    }

    /// Makes the turn a chef's: its tools reach the sessions through `kitchen`.
    pub fn with_chef(mut self, kitchen: Arc<crate::chef::Kitchen>) -> Self {
        self.chef = Some(kitchen);
        self
    }

    /// Lets the model start workers.
    pub fn with_workers(mut self) -> Self {
        self.workers = true;
        self
    }

    /// Lets the model ask the user questions.
    pub fn interactive(mut self) -> Self {
        self.interactive = true;
        self
    }

    pub fn with_subagent(mut self, subagent: crate::backend::Subagent) -> Self {
        self.subagent = Some(subagent);
        self
    }

    pub fn with_steering(mut self, steering: Steering) -> Self {
        self.steering = Some(steering);
        self
    }

    /// Asks the policy (and, if needed, the user) whether the call may run. `Err` is the
    /// tool result explaining why not.
    async fn authorize(
        &self,
        name: &str,
        args: &Value,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> Result<(), String> {
        let decision = self.permissions.lock().unwrap().check(name, args);
        let always = match decision {
            Decision::Allow => return Ok(()),
            Decision::Deny(rule) => {
                // Only someone who is there can be asked.
                let next = if self.interactive {
                    "use another approach or ask the user"
                } else {
                    "use another approach, or say in your final reply what the rule stopped"
                };
                return Err(format!(
                    "Blocked by the permission rule `{rule}`. Don't retry this call; {next}."
                ));
            }
            Decision::ReadOnly => {
                return Err(format!(
                    "Blocked: the session is in read-only permission mode, so `{name}` can't run. \
You may read, search and browse, but not edit files, run commands or message sessions. \
Don't retry; describe the change you would make instead, or ask the user to switch modes."
                ));
            }
            Decision::Ask { always } => always,
        };
        let (reply, answer) = oneshot::channel();
        let _ = tx.send(AgentEvent::Approve {
            name: name.into(),
            summary: tools::summarize(name, args),
            description: tools::describe(name, args),
            always,
            reply,
        });
        match answer.await {
            Ok(Approval::Allow) => Ok(()),
            Ok(Approval::Deny {
                reason: Some(reason),
            }) => Err(format!("The user denied this tool call and said: {reason}")),
            Ok(Approval::Deny { reason: None }) | Err(_) => Err(
                "The user denied this tool call. Don't retry it; adjust your approach or ask \
the user how to proceed."
                    .into(),
            ),
        }
    }

    /// Asks whether a call tamale doesn't run itself may go ahead: a tool of a CLI backend's
    /// own MCP server, which the CLI runs once this says yes. `Err` says why not.
    pub(crate) async fn authorize_external(
        &self,
        name: &str,
        args: &Value,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> Result<(), String> {
        self.authorize(name, args, tx).await
    }

    /// Authorizes, checkpoints and runs one tool call. Returns the output and whether it is
    /// an error, either of which goes back to the model as the tool result.
    pub(crate) async fn call_tool(
        &mut self,
        name: &str,
        args: Value,
        workspace: &Workspace,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        let (mut output, is_error) = self.run_tool(name, args, workspace, tx).await;
        let queued = self
            .steering
            .as_ref()
            .map(|s| std::mem::take(&mut *s.lock().unwrap()))
            .unwrap_or_default();
        if !queued.is_empty() {
            deliver_steering(&mut output, &queued);
            let _ = tx.send(AgentEvent::Steered(queued));
        }
        (output, is_error)
    }

    async fn run_tool(
        &mut self,
        name: &str,
        args: Value,
        workspace: &Workspace,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        // Before anything else, so that no tool is a way around it.
        if let Some(fence) = self.fence.clone() {
            let args = match fence.confine(name, args) {
                Ok(args) => args,
                Err(why) => return (why, true),
            };
            if let Err(denied) = self.authorize(name, &args, tx).await {
                return (denied, true);
            }
            return match tools::execute(name, args).await {
                Ok(out) => (fence.shown(out), false),
                Err(e) => (fence.shown(format!("Error: {e:#}")), true),
            };
        }
        if name == tools::AGENT {
            return self.run_subagent(args, workspace, tx).await;
        }
        if name == tools::ASK_USER {
            return self.ask_user(&args, tx).await;
        }
        // Every kind of session can show an artifact, the ones with only their own tools too.
        if name == crate::web::ARTIFACT_TOOL {
            return self.show_artifact(&args, tx).await;
        }
        // A chef has only its own tools, and they're only a chef's: a model that calls one
        // from history (or invents it) is told so instead of running it.
        match (&self.chef, crate::chef::is_tool(name)) {
            (Some(kitchen), true) => {
                let kitchen = kitchen.clone();
                return match self.authorize(name, &args, tx).await {
                    Err(denied) => (denied, true),
                    Ok(()) => kitchen.call(name, &args).await,
                };
            }
            (Some(_), false) => {
                return (
                    format!(
                        "Error: {name} isn't available to the tamale chef. Ask a session to do it instead (message_session), if the user wants that."
                    ),
                    true,
                );
            }
            (None, true) => {
                return (
                    format!("Error: {name} is only available to the tamale chef."),
                    true,
                );
            }
            (None, false) => {}
        }
        // A factory has only its own tools too, and they're only a factory's.
        match (&self.factory, crate::factory::is_tool(name)) {
            (Some(shop), true) => {
                let shop = shop.clone();
                return match self.authorize(name, &args, tx).await {
                    Err(denied) => (denied, true),
                    Ok(()) => shop.call(name, &args).await,
                };
            }
            (Some(_), false) => {
                return (
                    format!(
                        "Error: {name} isn't available to the tamale factory. A dev does the work: write a ticket and start it."
                    ),
                    true,
                );
            }
            (None, true) => {
                return (
                    format!("Error: {name} is only available to the tamale factory."),
                    true,
                );
            }
            (None, false) => {}
        }
        // So has the session that keeps this machine's pull requests.
        match (&self.prs, crate::prs::is_tool(name)) {
            (Some(desk), true) => {
                let desk = desk.clone();
                return match self.authorize(name, &args, tx).await {
                    Err(denied) => (denied, true),
                    Ok(()) => desk.call(name, &args).await,
                };
            }
            (Some(_), false) => {
                return (
                    format!(
                        "Error: {name} isn't available here. A pull request's code is read by its reviewer: ask_reviewer."
                    ),
                    true,
                );
            }
            (None, true) => {
                return (
                    format!("Error: {name} is only available to tamale prs."),
                    true,
                );
            }
            (None, false) => {}
        }
        if crate::dev::is_tool(name) {
            return self.run_dev_tool(name, &args, tx).await;
        }
        if name == crate::worker::TOOL {
            return self.run_worker(args, workspace, tx).await;
        }
        // Tickets on this machine's factory's board, which it keeps itself.
        if crate::tickets::is_tool(name) {
            if let Err(denied) = self.authorize(name, &args, tx).await {
                return (denied, true);
            }
            return match crate::tickets::call(name, &args, &workspace.cwd).await {
                Ok(out) => (out, false),
                Err(e) => (format!("Error: {e}"), true),
            };
        }
        let result = match self.authorize(name, &args, tx).await {
            Err(denied) => Err(denied),
            Ok(()) => match self.before_execute(name, &args, workspace) {
                Err(e) => Err(format!(
                    "Error: couldn't save a checkpoint, so the call was not run: {e:#}"
                )),
                Ok(()) => tools::execute(name, args)
                    .await
                    .map_err(|e| format!("Error: {e:#}")),
            },
        };
        match result {
            Ok(out) => (out, false),
            Err(out) => (out, true),
        }
    }

    /// Runs the `agent` tool: a fresh agent with this turn's permissions and checkpoint.
    async fn run_subagent(
        &self,
        args: Value,
        workspace: &Workspace,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        let Some(subagent) = &self.subagent else {
            return (
                "Error: subagents can't start subagents. Do the work yourself.".into(),
                true,
            );
        };
        if let Err(denied) = self.authorize(tools::AGENT, &args, tx).await {
            return (denied, true);
        }
        let ctx = TurnCtx {
            permissions: self.permissions.clone(),
            checkpoint: self.checkpoint.clone(),
            subagent: None,
            steering: None,
            interactive: false,
            chef: None,
            workers: false,
            dev: false,
            factory: None,
            prs: None,
            fence: None,
            artifacts: None,
        };
        subagent.run(&args, ctx, workspace, tx).await
    }

    /// Runs one of a dev's own tools, which only say where its ticket stands: the app
    /// keeps that, and hears of it through `tx`.
    async fn run_dev_tool(
        &self,
        name: &str,
        args: &Value,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        if !self.dev {
            return (format!("Error: {name} is only available to a dev."), true);
        }
        if let Err(denied) = self.authorize(name, args, tx).await {
            return (denied, true);
        }
        match crate::dev::note(name, args) {
            Ok((note, answer)) => {
                let _ = tx.send(AgentEvent::Dev(note));
                (answer.to_string(), false)
            }
            Err(problem) => (problem, true),
        }
    }

    /// Runs the `artifact` tool: hands over the artifact guide, or checks the document and
    /// has the conversation show it.
    async fn show_artifact(
        &self,
        args: &Value,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        let Some(guided) = self.artifacts else {
            return (
                "Error: an artifact can't be shown from here (a subagent, a -p run or a side \
                 question), since no one reads this conversation as a page. Put what it would \
                 have shown in your reply instead."
                    .into(),
                true,
            );
        };
        if let Err(denied) = self.authorize(crate::web::ARTIFACT_TOOL, args, tx).await {
            return (denied, true);
        }
        match crate::web::artifact_call(args, guided) {
            crate::web::ArtifactCall::Show { document, answer } => {
                let _ = tx.send(AgentEvent::Artifact(document));
                (answer, false)
            }
            crate::web::ArtifactCall::Answer { text, is_error } => (text, is_error),
        }
    }

    /// Runs the `worker` tool: a session of its own, in a worktree, that this call waits for.
    async fn run_worker(
        &self,
        args: Value,
        workspace: &Workspace,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        let Some(subagent) = self.subagent.as_ref().filter(|_| self.workers) else {
            return (
                "Error: workers can't be started here (in a worker, a subagent or a -p run). \
                 Do the work yourself."
                    .into(),
                true,
            );
        };
        if let Err(denied) = self.authorize(crate::worker::TOOL, &args, tx).await {
            return (denied, true);
        }
        let mode = self.permissions.lock().unwrap().mode;
        crate::worker::run(&args, subagent, mode, workspace, tx).await
    }

    /// Runs the `ask_user` tool: shows the questions and waits for the user's answers.
    async fn ask_user(
        &self,
        args: &Value,
        tx: &mpsc::UnboundedSender<AgentEvent>,
    ) -> (String, bool) {
        if !self.interactive {
            return (
                "Error: no one can answer questions here (a non-interactive run or a \
subagent). Make a reasonable assumption, say which one, and continue."
                    .into(),
                true,
            );
        }
        let questions = match tools::ask::parse(args) {
            Ok(questions) => questions,
            Err(e) => return (format!("Error: {e:#}"), true),
        };
        if let Err(denied) = self.authorize(tools::ASK_USER, args, tx).await {
            return (denied, true);
        }
        let (reply, answer) = oneshot::channel();
        let _ = tx.send(AgentEvent::Ask {
            description: tools::describe(tools::ASK_USER, args),
            questions: questions.clone(),
            reply,
        });
        match answer.await {
            Ok(reply) => (tools::ask::format_reply(&questions, &reply), false),
            Err(_) => (
                "The user dismissed the questions without answering.".into(),
                true,
            ),
        }
    }

    /// Snapshots files a call is about to change.
    fn before_execute(
        &mut self,
        name: &str,
        args: &Value,
        workspace: &Workspace,
    ) -> anyhow::Result<()> {
        let Some(recorder) = &self.checkpoint else {
            return Ok(());
        };
        let mut recorder = recorder.lock().unwrap();
        if let Some(path) = tools::write_target(name, args) {
            recorder.before_write(&workspace.cwd.join(path))?;
        } else if name == "bash" {
            // Commands can't be reverted; counting them lets /undo say so.
            let _ = recorder.command_ran();
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct TurnConfig {
    pub context_window: u64,
    /// Context size of the most recent request, used to decide when to auto-compact.
    pub context_tokens: u64,
    pub reasoning: Reasoning,
    pub limits: AgentSettings,
    /// Whether replies are for the `/web` UI, so the system prompt carries the artifact guide.
    pub web_ui: bool,
    /// What the session's agent is there for, which decides its instructions and tools.
    pub role: Role,
}

/// What a session's agent is there for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    /// A coding agent in a project.
    #[default]
    Coder,
    /// The tamale chef, which looks after the other sessions (see [`crate::chef`]): it has
    /// only its own tools.
    Chef,
    /// A worker, carrying out a spec on its own (see [`crate::worker`]): a coding agent
    /// without questions or workers.
    Worker,
    /// A dev, which sees a ticket through (see [`crate::dev`]): a coding agent with a dev's
    /// tools as well.
    Dev,
    /// The tamale factory, which hands tickets to devs (see [`crate::factory`]): it has
    /// only its own tools.
    Factory,
    /// This machine's pull requests (see [`crate::prs`]): it has only its own tools.
    Prs,
    /// A pull request's reviewer (see [`crate::prs::reviewer`]): it can only read, and only
    /// that pull request's code.
    Reviewer,
}

impl Role {
    /// Whether the role comes with tools of its own in place of a coding agent's, so the
    /// tools of a CLI backend's own MCP servers have no place in it either.
    pub fn own_tools_only(self) -> bool {
        matches!(
            self,
            Self::Chef | Self::Factory | Self::Prs | Self::Reviewer
        )
    }
}

/// The system prompt for a turn, by the role it's in.
pub fn instructions(workspace: &Workspace, config: &TurnConfig) -> String {
    match config.role {
        Role::Chef => crate::chef::system_prompt(workspace, config.web_ui),
        Role::Worker => crate::worker::system_prompt(workspace),
        Role::Dev => crate::dev::system_prompt(workspace, config.web_ui),
        Role::Factory => crate::factory::system_prompt(workspace, config.web_ui),
        Role::Prs => crate::prs::system_prompt(workspace, config.web_ui),
        Role::Reviewer => crate::prs::reviewer::system_prompt(config.web_ui),
        Role::Coder => system_prompt(workspace, config.web_ui),
    }
}

impl TurnConfig {
    pub(crate) fn should_compact(&self) -> bool {
        // Widen before multiplying so large context-window overrides can't overflow.
        self.context_tokens as u128 * 100
            >= self.context_window as u128 * self.limits.auto_compact_percent as u128
    }
}

/// Runs until the model finishes, continuing truncated responses and tool steps.
pub async fn run<M>(
    model: M,
    mut history: Vec<Message>,
    config: TurnConfig,
    workspace: Workspace,
    mut ctx: TurnCtx,
    tx: mpsc::UnboundedSender<AgentEvent>,
) where
    M: CompletionModel + Clone,
{
    if let Err(e) = run_inner(model, &mut history, config, &workspace, &mut ctx, &tx).await {
        let _ = tx.send(AgentEvent::Error(format!("{e:#}")));
    }
    let _ = tx.send(AgentEvent::Done);
}

/// Summarizes the history (the `/compact` command).
pub async fn compact<M>(
    model: M,
    history: Vec<Message>,
    instructions: Option<String>,
    config: TurnConfig,
    workspace: Workspace,
    tx: mpsc::UnboundedSender<AgentEvent>,
) where
    M: CompletionModel + Clone,
{
    let result = async {
        if history.is_empty() {
            anyhow::bail!("nothing to compact");
        }
        let history = compact_history(
            &model,
            &self::instructions(&workspace, &config),
            &tools::definitions_for(config.role),
            &history,
            instructions.as_deref(),
            config,
            &tx,
        )
        .await?;
        let _ = tx.send(AgentEvent::History(history));
        Ok(())
    }
    .await;
    if let Err(e) = result {
        let _ = tx.send(AgentEvent::Error(format!("compaction failed: {e:#}")));
    }
    let _ = tx.send(AgentEvent::Done);
}

async fn run_inner<M>(
    model: M,
    history: &mut Vec<Message>,
    mut config: TurnConfig,
    workspace: &Workspace,
    ctx: &mut TurnCtx,
    tx: &mpsc::UnboundedSender<AgentEvent>,
) -> anyhow::Result<()>
where
    M: CompletionModel + Clone,
{
    let preamble = instructions(workspace, &config);
    let tool_defs = tools::definitions_for(config.role);
    let mut force_compact = false;
    let mut empty_responses = 0;

    loop {
        if force_compact || (config.should_compact() && history.len() > 1) {
            *history =
                compact_history(&model, &preamble, &tool_defs, history, None, config, tx).await?;
            config.context_tokens = 0;
            force_compact = false;
            let _ = tx.send(AgentEvent::History(history.clone()));
        }

        let response = request(&model, &preamble, &tool_defs, history, config, true, tx).await?;
        config.context_tokens = context_size(&response.usage);
        let _ = tx.send(AgentEvent::Usage(response.usage));
        let continuation = continuation(response.finish_reason.as_ref())?;

        let content: Vec<AssistantContent> = response
            .choice
            .into_iter()
            .filter(|c| !matches!(c, AssistantContent::Text(t) if t.text.trim().is_empty()))
            .collect();
        if let Some(continuation) = continuation {
            force_compact = matches!(continuation, Continuation::ContextLimit);
            let cut_in_fence = matches!(continuation, Continuation::TokenLimit)
                && ends_in_open_fence(&response_text(&content));
            let prompt = if cut_in_fence {
                Some(CONTINUE_IN_FENCE)
            } else {
                continuation.prompt()
            };
            append_continuation(history, content, prompt);
            let _ = tx.send(AgentEvent::History(history.clone()));
            let _ = tx.send(AgentEvent::Continuing(continuation.status().into()));
            continue;
        }

        let calls: Vec<_> = content
            .iter()
            .filter_map(|c| match c {
                AssistantContent::ToolCall(tc) => Some(tc.clone()),
                _ => None,
            })
            .collect();

        if calls.is_empty()
            && !content
                .iter()
                .any(|c| matches!(c, AssistantContent::Text(_)))
        {
            empty_responses += 1;
            if empty_responses > 1 {
                anyhow::bail!("the model repeatedly returned no answer or tool calls");
            }
            append_continuation(
                history,
                content,
                Some(
                    "Your last response contained no answer or tool call. Continue the user's \
task using tools as needed. If the task is complete, provide the final answer.",
                ),
            );
            let _ = tx.send(AgentEvent::History(history.clone()));
            let _ = tx.send(AgentEvent::Continuing(
                "Model returned no answer; continuing…".into(),
            ));
            continue;
        }
        empty_responses = 0;
        history.push(Message::Assistant { id: None, content });

        if calls.is_empty() {
            let _ = tx.send(AgentEvent::History(history.clone()));
            return Ok(());
        }

        let mut results = Vec::with_capacity(calls.len());
        for call in calls {
            let name = call.function.name.clone();
            let args = call.function.arguments.clone();
            let _ = tx.send(AgentEvent::ToolCall {
                name: name.clone(),
                summary: tools::summarize(&name, &args),
                description: tools::describe(&name, &args),
            });

            let (output, is_error) = ctx.call_tool(&name, args, workspace, tx).await;
            let _ = tx.send(AgentEvent::ToolResult {
                output: output.clone(),
                is_error,
            });
            results.push(UserContent::tool_result_for(
                call.id.clone(),
                call.provider.clone(),
                name,
                vec![ToolResultContent::text(output)],
            ));
        }
        history.push(Message::User { content: results });
        let _ = tx.send(AgentEvent::History(history.clone()));
    }
}

/// Asks the model to summarize `history` and returns the replacement history.
///
/// Uses the same preamble and tools as normal requests so the cached prefix is reused (and
/// because Anthropic requires tool definitions when the history contains tool calls).
async fn compact_history<M>(
    model: &M,
    preamble: &str,
    tool_defs: &[ToolDefinition],
    history: &[Message],
    instructions: Option<&str>,
    config: TurnConfig,
    tx: &mpsc::UnboundedSender<AgentEvent>,
) -> anyhow::Result<Vec<Message>>
where
    M: CompletionModel + Clone,
{
    let _ = tx.send(AgentEvent::Compacting);
    let mut prompt = COMPACT_PROMPT.to_string();
    if let Some(extra) = instructions.filter(|s| !s.trim().is_empty()) {
        prompt.push_str(&format!(
            "\n\nAdditional instructions from the user: {extra}"
        ));
    }
    let mut messages = history.to_vec();
    push_user_text(&mut messages, prompt);

    let mut usage = Usage::default();
    let mut before = None;
    let mut summary = String::new();
    loop {
        let response = request(model, preamble, tool_defs, &messages, config, false, tx).await?;
        before.get_or_insert(context_size(&response.usage) - response.usage.output_tokens);
        usage += response.usage;
        for content in &response.choice {
            if let AssistantContent::Text(t) = content {
                summary.push_str(&t.text);
            }
        }
        match continuation(response.finish_reason.as_ref())? {
            Some(Continuation::ContextLimit) => {
                anyhow::bail!("context window filled while compacting; original history was kept");
            }
            Some(reason) => {
                append_continuation(
                    &mut messages,
                    response.choice,
                    Some(
                        "Continue the conversation summary from where it was cut off. \
Respond with the remaining summary only; do not call tools or resume the task yet.",
                    ),
                );
                let _ = tx.send(AgentEvent::Continuing(reason.status().into()));
            }
            None => break,
        }
    }
    if summary.trim().is_empty() {
        anyhow::bail!("the model returned an empty summary");
    }

    let _ = tx.send(AgentEvent::Compacted {
        before: before.unwrap_or_default(),
        after: usage.output_tokens,
        usage,
    });
    Ok(summary_history(&summary))
}

/// The history that replaces a compacted conversation.
pub(crate) fn summary_history(summary: &str) -> Vec<Message> {
    vec![Message::user(format!(
        "This session continues a previous conversation that was compacted to save context. \
Summary of the conversation so far:\n\n{}\n\n\
Continue from where it left off; if a task was in progress, carry on with it.",
        summary.trim()
    ))]
}

/// Asks for the rest of a reply cut off inside a fenced block (typically an HTML artifact),
/// so the two halves join into one block (the UI shows them as one reply).
const CONTINUE_IN_FENCE: &str = "Your previous response hit the output token limit in the \
middle of a fenced code block. Continue it from the exact character where it stopped, as if \
there had been no interruption: no preamble, no repeated text, and don't open a new fence; \
the first thing you write is the next character of the block. Close the block when it's done, \
then finish the reply.";

/// The text of a response, joined.
fn response_text(content: &[AssistantContent]) -> String {
    content
        .iter()
        .filter_map(|c| match c {
            AssistantContent::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect()
}

/// Whether markdown `text` ends inside a fenced code block that was never closed.
pub(crate) fn ends_in_open_fence(text: &str) -> bool {
    let mut open: Option<(char, usize)> = None;
    for line in text.lines() {
        let line = line.trim_start();
        let Some(mark) = line.chars().next().filter(|c| *c == '`' || *c == '~') else {
            continue;
        };
        let run = line.chars().take_while(|c| *c == mark).count();
        if run < 3 {
            continue;
        }
        match open {
            None => open = Some((mark, run)),
            Some((m, n)) if m == mark && run >= n && line[run..].trim().is_empty() => open = None,
            Some(_) => {}
        }
    }
    open.is_some()
}

enum Continuation {
    TokenLimit,
    ContextLimit,
    Paused,
}

impl Continuation {
    fn status(&self) -> &'static str {
        match self {
            Self::TokenLimit => "Response reached its token limit; continuing…",
            Self::ContextLimit => "Context window filled; compacting and continuing…",
            Self::Paused => "Model paused its turn; continuing…",
        }
    }

    fn prompt(&self) -> Option<&'static str> {
        match self {
            Self::TokenLimit | Self::ContextLimit => Some(
                "Your previous response was cut off at a token or context limit. Continue \
the user's task from where you left off without repeating completed work. No tool calls \
from the cut-off response were executed; reissue any needed calls in smaller steps. \
Keep working until the task is complete or you encounter a concrete blocker.",
            ),
            // Anthropic resumes paused server tools with the assistant content as-is.
            Self::Paused => None,
        }
    }
}

fn continuation(reason: Option<&FinishReason>) -> anyhow::Result<Option<Continuation>> {
    Ok(match reason {
        Some(FinishReason::Length) => Some(Continuation::TokenLimit),
        Some(FinishReason::Other(reason)) if reason == "pause_turn" => Some(Continuation::Paused),
        Some(FinishReason::Other(reason)) if reason == "model_context_window_exceeded" => {
            Some(Continuation::ContextLimit)
        }
        Some(FinishReason::ContentFilter) => anyhow::bail!("the model declined this request"),
        Some(FinishReason::Other(reason)) => {
            anyhow::bail!("the model stopped unexpectedly: {reason}");
        }
        _ => None,
    })
}

/// Keep usable output, but never replay or execute a possibly truncated tool call.
/// Unsigned thinking can also be incomplete and is rejected by Anthropic on replay.
fn append_continuation(
    history: &mut Vec<Message>,
    mut content: Vec<AssistantContent>,
    prompt: Option<&str>,
) {
    content.retain_mut(|c| match c {
        AssistantContent::ToolCall(_) => false,
        AssistantContent::Text(t) => !t.text.trim().is_empty(),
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
    if !content.is_empty() {
        history.push(Message::Assistant { id: None, content });
    }
    if let Some(prompt) = prompt {
        // When no assistant content survived, merge into the last user message.
        // Tool results must stay first in that message for Anthropic's API.
        push_user_text(history, prompt.into());
    }
}

/// The text of the last reply in `history`.
pub fn final_text(history: &[Message]) -> String {
    match history.last() {
        Some(Message::Assistant { content, .. }) => content
            .iter()
            .filter_map(|c| match c {
                AssistantContent::Text(t) => Some(t.text.trim()),
                _ => None,
            })
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// Appends text as a user turn, merging into a trailing user message (consecutive user
/// messages aren't allowed).
pub fn push_user_text(history: &mut Vec<Message>, text: String) {
    match history.last_mut() {
        Some(Message::User { content }) => content.push(UserContent::text(text)),
        _ => history.push(Message::user(text)),
    }
}
