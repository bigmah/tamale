//! Conversation state and agent event handling. Input, commands, sessions and drawing
//! live in child modules so each responsibility can be changed independently.

mod activity;
mod approval;
mod artifact;
mod backends;
#[cfg(unix)]
mod background;
mod chef;
mod commands;
mod dev;
mod diff;
mod dir_browser;
mod factory;
mod goal;
mod help;
mod input;
mod markdown;
mod mcp;
mod prompts;
mod prs;
mod question;
#[cfg(unix)]
mod remote;
mod rewind;
mod sessions;
mod sign_in;
mod slash;
#[cfg(test)]
mod tests;
mod transcript;
mod view;
mod vim;
mod web;
mod worker;

use rig_core::completion::Message;
use rig_core::providers::anthropic;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::agent::{self, AgentEvent};
use crate::backend::{self, Backend};
use crate::checkpoint::{self, HistoryMark, Recorder};
use crate::config::Settings;
use crate::permissions::{self, Policy};
use crate::session::{self, Entry};
use crate::workspace::Workspace;
use view::fmt_tokens;

const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const TOOL_PREVIEW_LINES: usize = 6;
/// In quiet mode, only the last few calls of a consecutive run of tool calls are shown.
const QUIET_TOOL_CALLS: usize = 5;
/// In quiet mode, the raw call shown after a step's description is truncated to this many characters.
const QUIET_SUMMARY_CHARS: usize = 50;
/// Lines scrolled per mouse wheel notch.
const WHEEL_LINES: usize = 3;

pub enum AppEvent {
    /// An agent event tagged with the turn it belongs to.
    Agent(u64, AgentEvent),
    Models(Result<Vec<ModelInfo>, String>),
    ClipboardCopied(Result<(), String>),
    ClipboardPasted(Result<String, String>),
    SessionSaved(String, Result<(), String>),
    /// A backend requested with `/backend` is ready (or couldn't be set up).
    Backend(Result<Backend, String>),
    /// `claude mcp list`'s statuses for `/mcp`, or why there are none.
    McpHealth(Result<Vec<(String, String)>, String>),
    /// CLI logins found for the backend picker, and CLIs that couldn't be listed.
    Logins(Vec<Backend>, Vec<String>),
    /// The backend's sign-in, read again (see `app/sign_in.rs`): the login as it stands, or
    /// why it couldn't be read.
    SignIn(sign_in::Check, Result<Box<Backend>, String>),
    /// Time for a dev waiting on its sign-in to look whether it has been made again.
    SignInWatch,
    /// How a sign-in started from the web UI's page is going.
    WebLogin(sign_in::WebLoginStep),
    /// An added CLI account was removed (its label), or why it couldn't be.
    LoginRemoved(Result<String, String>),
    /// A CLI updated from the backend picker: its version before and after, or why it
    /// couldn't be.
    CliUpdated(crate::backend::Kind, Result<(String, String), String>),
    /// A `/diff` load finished (tagged with the viewer's load generation).
    Diff(u64, Result<Vec<crate::diff::FileDiff>, String>),
    /// The size of the uncommitted changes, while the viewer shows something else (tagged as
    /// `Diff` is).
    DiffCounts(u64, diff::Counts),
    /// The branches the viewer picks from.
    DiffRefs(Result<crate::diff::history::Refs, String>),
    /// A branch's commits (tagged with which read of them it was), after the first so many.
    DiffLog(u64, usize, Result<crate::diff::history::Log, String>),
    /// A session stopped from `/sessions` has gone (its id), or why it hasn't.
    #[cfg(unix)]
    SessionStopped(u32, Result<(), String>),
    /// The hub's list of sessions, for an open `/sessions`.
    #[cfg(unix)]
    HubSessions(Result<Vec<crate::remote::HubSession>, String>),
    /// A session stopped through the hub from `/sessions` has gone, or why it hasn't.
    #[cfg(unix)]
    HubSessionClosed(crate::remote::HubSession, Result<(), String>),
    /// News of the session being driven, tagged with which time it was opened.
    #[cfg(unix)]
    Remote(u64, crate::remote::Event),
    /// Time for a `/goal`'s scheduled retry (its id).
    GoalRetry(u64),
    /// Time for a chef to look at its kitchen again.
    KitchenTick,
    /// The hub's list of sessions, as a chef's kitchen shows it.
    Kitchen(Result<Vec<crate::web::KitchenSession>, String>),
    /// The chef `/chef` started (its server's id), or why it couldn't.
    #[cfg(unix)]
    ChefStarted(Result<u32, String>),
    /// A chef online on another machine, which `/chef` opens instead of starting one.
    #[cfg(unix)]
    ChefElsewhere(Option<crate::remote::HubSession>),
    /// Time to look again at whether the chef is running, for the footer's Chef tab.
    #[cfg(unix)]
    ChefTick,
    /// Whether the chef is running, from that look.
    #[cfg(unix)]
    ChefRunning(bool),
    /// `/chef off` finished: what stopped (`None` if no chef was running), or why it couldn't.
    #[cfg(unix)]
    ChefStopped(Result<Option<String>, String>),
    /// A factory's board changed (`None`), or has something to say.
    Factory(Option<Result<String, String>>),
    /// The inbox of pull requests changed (`None`), or has something to say.
    Prs(Option<Result<String, String>>),
    /// The session `/factory`, `/prs` or `/dev` started (its server's id), or why it couldn't.
    #[cfg(unix)]
    Started(Result<u32, String>),
}

/// What `/browser` and `/web` ask the event loop to do.
pub enum BrowserRequest {
    Open,
    Close,
}

/// The footer's tabs: what's reached most often comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterTab {
    Sessions,
    Remote,
    Web,
    Diff,
    /// The tamale chef, which looks after every session (see `crate::chef`).
    Chef,
    /// The backend, on the row below the tabs: Enter picks another.
    Backend,
    /// The model, beside the backend: Enter picks another.
    Model,
}

impl FooterTab {
    /// Whether this is on the footer's lower row, with the backend and model.
    fn is_lower(self) -> bool {
        matches!(self, Self::Backend | Self::Model)
    }
}

/// What `/web` and `/remote` asked of the event loop.
pub enum WebRequest {
    /// Serve the web UI; with `lan`, to other devices on the local network too.
    Open {
        lan: bool,
    },
    /// Connect to (or with `on: false` disconnect from) the `[hub]` tamale-hub.
    Remote {
        on: bool,
    },
    /// Connect to the hub and leave the terminal on the conversation: what a page's remote
    /// button asks, whose user isn't at the terminal to read a link there.
    RemoteBehind,
    Close,
}

/// A model the pickers list, in the terminal and in the web UI.
pub use tamale_core::wire::Model as ModelInfo;

/// A session as a list of this machine's shows it (see [`App::listing`]).
#[cfg(unix)]
pub struct Listing {
    pub cwd: std::path::PathBuf,
    pub session_id: String,
    pub title: String,
    pub state: crate::background::State,
    pub note: String,
    pub needs: bool,
}

/// How long a model list is offered before its backend is asked again. A session can run
/// for days, and what its backend lists changes under it: a model comes out, a CLI is
/// brought up to date.
const MODELS_KEPT: std::time::Duration = std::time::Duration::from_secs(60);

/// Used when the live model list can't be fetched.
const FALLBACK_MODELS: &[(&str, &str)] = &[
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ("claude-haiku-5-5", "Claude Haiku 5.5"),
    ("claude-fable-5-2", "Claude Fable 5.2"),
    (anthropic::completion::CLAUDE_OPUS_4_8, "Claude Opus 4.8"),
    (
        anthropic::completion::CLAUDE_SONNET_4_6,
        "Claude Sonnet 4.6",
    ),
    (anthropic::completion::CLAUDE_HAIKU_4_5, "Claude Haiku 4.5"),
];

/// Choices shown in the effort picker, in order. `None` means "API default". What each
/// does is the page's line for it too (`tamale_core::wire::EFFORTS`, in this order).
const EFFORT_CHOICES: [(Option<agent::Effort>, &str); 6] = [
    (None, tamale_core::wire::EFFORTS[0].1),
    (Some(agent::Effort::Low), tamale_core::wire::EFFORTS[1].1),
    (Some(agent::Effort::Medium), tamale_core::wire::EFFORTS[2].1),
    (Some(agent::Effort::High), tamale_core::wire::EFFORTS[3].1),
    (Some(agent::Effort::XHigh), tamale_core::wire::EFFORTS[4].1),
    (Some(agent::Effort::Max), tamale_core::wire::EFFORTS[5].1),
];

fn effort_label(effort: Option<agent::Effort>) -> &'static str {
    effort.map_or("default", |e| e.as_str())
}

#[derive(Default)]
struct ModelPicker {
    filter: String,
    selected: usize,
    /// The effort picked beside the model with ←/→, as a row of [`EFFORT_CHOICES`]: Enter
    /// sets it with the model, Esc leaves both as they were.
    effort: usize,
}

struct ResumePicker {
    sessions: Vec<session::Meta>,
    filter: String,
    selected: usize,
}

impl ResumePicker {
    fn filtered(&self) -> Vec<&session::Meta> {
        let filter = self.filter.to_lowercase();
        self.sessions
            .iter()
            .filter(|s| s.title.to_lowercase().contains(&filter) || s.id.starts_with(&filter))
            .collect()
    }
}

pub struct App {
    backend: Backend,
    /// The backend's own conversation for `history` (a Claude Code session, Codex
    /// thread or Antigravity conversation), cleared
    /// whenever `history` is rewritten so the next turn starts a fresh one.
    thread: Option<String>,
    /// CLI logins (Claude Code, Codex and Antigravity) known so far; the backend picker
    /// refreshes them.
    logins: Vec<Backend>,
    /// CLIs being updated from the backend picker.
    updating: Vec<backend::Kind>,
    /// Set by `/login` and the picker; the event loop suspends the TUI to run the sign-in.
    login_request: Option<backends::LoginRequest>,
    /// What was asked before there was a backend to ask, sent once one is chosen.
    held: Vec<backends::Held>,
    /// What the turn in progress was asked, to ask it again if the sign-in has run out.
    sent: Option<sign_in::Sent>,
    /// The backend's sign-in was refused: what waits for it to be made again.
    sign_in_due: Option<sign_in::Due>,
    /// A sign-in the web UI's page is taking the user through.
    web_login: Option<sign_in::WebLogin>,
    /// Whether this session has said that the sign-in is about to run out.
    expiry_warned: bool,
    /// Set by `/browser`; the event loop starts or stops serving the TUI to a browser.
    browser_request: Option<BrowserRequest>,
    /// Set by `/web`; the event loop starts or stops serving the web UI.
    web_request: Option<WebRequest>,
    /// Where the footer's tabs were last drawn, so a click on one opens it.
    tab_areas: Vec<(FooterTab, ratatui::layout::Rect)>,
    /// The footer tab picked with ←/→ after ↓ past the prompt's last line moved the
    /// keyboard there; Enter opens it. `None` while the keyboard is in the prompt.
    tab_focus: Option<FooterTab>,
    settings: Settings,
    tx: mpsc::UnboundedSender<AppEvent>,
    /// `None` until the list has been fetched.
    models: Option<Vec<ModelInfo>>,
    /// When the backend was last asked for `models`: after [`MODELS_KEPT`], a picker that
    /// opens asks again.
    models_at: Option<std::time::Instant>,
    picker: Option<ModelPicker>,
    /// Selected row of the effort picker; `Some` while it is open.
    effort_picker: Option<usize>,
    backend_picker: Option<backends::Picker>,
    mcp_picker: Option<mcp::Picker>,
    mcp: mcp::Mcp,
    /// Your own settings file, where `/mcp` saves which servers tamale uses.
    config_file: Option<std::path::PathBuf>,
    resume_picker: Option<ResumePicker>,
    #[cfg(unix)]
    sessions_picker: Option<background::SessionsPicker>,
    /// A session on another machine being driven, in place of this one on screen.
    #[cfg(unix)]
    remote_view: Option<remote::RemoteView>,
    #[cfg(unix)]
    remote_generation: u64,
    /// The session the terminal should go to.
    #[cfg(unix)]
    switch_request: Option<u32>,
    /// The session a page should go to, with no terminal attached to take there.
    #[cfg(unix)]
    page_goto: Option<u32>,
    rewind_picker: Option<rewind::Picker>,
    /// The `/add-dir` file tree browser, while it is open.
    dir_browser: Option<dir_browser::Browser>,
    /// The `/diff` viewer, while it is open.
    diff: Option<diff::Viewer>,
    /// Whether the Diff tab is showing instead of the chat.
    diff_open: bool,
    /// The artifact viewer, which keeps its place while it's closed.
    artifact: artifact::Viewer,
    /// The tool call waiting for the user's approval.
    approval: Option<approval::Prompt>,
    /// The model's `ask_user` questions, waiting for answers.
    question: Option<question::Prompt>,
    /// Shared with running turns, so mode changes apply to the next tool call.
    permissions: permissions::Shared,
    /// Turns that can be undone, oldest first.
    checkpoints: Vec<checkpoint::Turn>,
    /// Id of the current session, used as its file name when saving.
    session_id: String,
    session_created: u64,
    /// Whether a save failure has been reported (to avoid repeating it on every save).
    save_error_shown: bool,
    /// The startup note about other open sessions, true only then, so it's never saved.
    open_sessions_note: Option<String>,
    history: Vec<Message>,
    entries: Vec<Entry>,
    transcript: transcript::Transcript,
    workspace: Workspace,
    /// CLI directories also apply when choosing a saved session later.
    startup_dirs: Vec<std::path::PathBuf>,
    session_writer: Option<session::Writer>,
    input: String,
    cursor: usize,
    /// What completes the `/command` being typed.
    slash: slash::SlashMenu,
    /// Vim-style editing of the prompt, while it's on (`/vim`).
    vim: Option<vim::Vim>,
    /// Whether the prompt box is drawn taller (Ctrl+T), for writing longer prompts.
    prompt_expanded: bool,
    /// Big pastes shown collapsed in the prompt: each placeholder and the text it stands for.
    pastes: Vec<(String, String)>,
    /// Pastes collapsed so far, so placeholders stay unique.
    paste_count: usize,
    /// Messages typed while the agent runs, shared with the running turn (see `agent::Steering`).
    queued: agent::Steering,
    /// Earlier prompts for ↑/↓ recall, oldest first.
    prompts: prompts::Prompts,
    scroll_back: usize,
    turn: u64,
    task: Option<JoinHandle<()>>,
    /// Scroll offset of the help popup; `Some` while it is open.
    help_scroll: Option<usize>,
    help_page: usize,
    /// Size of the context window used by the most recent request.
    context_tokens: u64,
    /// Session totals. `input_tokens` includes cache reads and writes.
    input_tokens: u64,
    cached_tokens: u64,
    output_tokens: u64,
    /// Estimated session cost in USD; `cost_partial` is set if some usage had unknown pricing.
    cost: f64,
    cost_partial: bool,
    /// Whether the running task is currently compacting the conversation.
    compacting: bool,
    /// The `/goal` being worked toward, if any.
    goal: Option<goal::Goal>,
    /// Whether the running turn reported an error.
    turn_failed: bool,
    /// Assistant entry created by the in-flight request, dropped if the request is retried.
    attempt_entry: Option<usize>,
    /// The entry the `artifact` tool put its artifact in, while it's the last one: what the
    /// model says next is an entry of its own, not more of that one.
    shown_artifact: Option<usize>,
    tick: usize,
    /// When the current run began, for the activity animation and elapsed time.
    busy_since: Option<std::time::Instant>,
    /// When the run's current step began (a model request, a tool call, a wait for the
    /// user), so a long run shows how long it has been on this step, not just in total.
    step_since: Option<std::time::Instant>,
    /// Whether `/web` has taken over: replies are written for the web UI (see
    /// `web::ARTIFACT_PROMPT`) and the terminal only shows the session's address.
    web_session: bool,
    /// The last prompt came from a page (a browser's, the desktop app's or the phone's),
    /// which is where its reply is read.
    page_prompts: bool,
    /// Viewers connected through a tamale-hub, while connected to one.
    hub_viewers: Option<usize>,
    /// Whether the hub connection is up, rather than still being tried.
    hub_live: bool,
    /// How many of those viewers show artifacts.
    web_viewers: usize,
    /// Whether the last prompt came from another terminal, so isn't written for the web UI.
    plain_prompts: bool,
    /// A reply being continued in place after a token limit cut it off inside a code
    /// block: its entry and its length before the continuation.
    joining: Option<(usize, usize)>,
    pub should_quit: bool,
    /// Running as a server: a client can leave while the session goes on.
    detachable: bool,
    detach_requested: bool,
    /// Set when this session is a tamale chef.
    chef: Option<chef::ChefState>,
    /// Set when this session is a worker another session started (see `crate::worker`).
    worker_job: Option<worker::WorkerJob>,
    /// Set when this session is a dev, which sees tickets through (see `crate::dev`).
    dev: Option<dev::DevState>,
    /// Set when this session is the tamale factory (see `crate::factory`).
    factory: Option<factory::FactoryState>,
    /// Set when this session keeps the machine's pull requests (see `crate::prs`).
    prs: Option<std::sync::Arc<crate::prs::Desk>>,
    /// Whether `/chef` is starting one, or looking for one first.
    chef_starting: bool,
    /// Whether the key's chef is running (here or elsewhere), as last looked; `None` until
    /// the first look. What the footer's Chef tab says.
    chef_running: Option<bool>,
    /// Whether a look for the chef, or a stop, is under way.
    chef_checking: bool,
    chef_stopping: bool,
    /// Only here to show a session on another machine (`tamale chef` when the chef runs
    /// elsewhere): leaving it leaves tamale.
    remote_only: bool,
    /// On the hub from the start (`--remote`), where its settings alone wouldn't put it.
    remote_from_start: bool,
    /// This machine's standby (`tamale standby`): on the hub to be asked for sessions, and
    /// not one itself.
    standby: bool,
    /// Why the session ended, when it ended because of a problem.
    pub exit_error: Option<String>,
}

impl App {
    pub fn new_with_channel(
        backend: Backend,
        settings: Settings,
        workspace: Workspace,
    ) -> (Self, mpsc::UnboundedReceiver<AppEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self::new(backend, settings, workspace, tx), rx)
    }

    fn new(
        backend: Backend,
        settings: Settings,
        workspace: Workspace,
        tx: mpsc::UnboundedSender<AppEvent>,
    ) -> Self {
        let permissions = Policy::new(&settings.permissions, workspace.cwd.clone()).shared();
        let logins = match &backend {
            Backend::Api(_) | Backend::Compat(_) | Backend::Unset => Vec::new(),
            login => vec![login.clone()],
        };
        let vim = settings.ui.vim.then(vim::Vim::default);
        Self {
            backend,
            thread: None,
            logins,
            updating: Vec::new(),
            login_request: None,
            held: Vec::new(),
            sent: None,
            sign_in_due: None,
            web_login: None,
            expiry_warned: false,
            browser_request: None,
            web_request: None,
            tab_areas: Vec::new(),
            tab_focus: None,
            settings,
            tx,
            models: None,
            models_at: None,
            picker: None,
            effort_picker: None,
            backend_picker: None,
            mcp_picker: None,
            mcp: mcp::Mcp::default(),
            config_file: crate::config::user_config_file(),
            resume_picker: None,
            #[cfg(unix)]
            sessions_picker: None,
            #[cfg(unix)]
            remote_view: None,
            #[cfg(unix)]
            remote_generation: 0,
            #[cfg(unix)]
            switch_request: None,
            #[cfg(unix)]
            page_goto: None,
            rewind_picker: None,
            dir_browser: None,
            diff: None,
            diff_open: false,
            artifact: artifact::Viewer::default(),
            approval: None,
            question: None,
            permissions,
            checkpoints: Vec::new(),
            session_id: session::new_id(),
            session_created: session::now(),
            save_error_shown: false,
            open_sessions_note: None,
            history: Vec::new(),
            entries: vec![Entry::Info(
                "Welcome! Type a request and press Enter. /help for commands.".into(),
            )],
            transcript: transcript::Transcript::default(),
            startup_dirs: workspace.additional_dirs.clone(),
            workspace,
            session_writer: None,
            input: String::new(),
            cursor: 0,
            slash: slash::SlashMenu::default(),
            vim,
            prompt_expanded: false,
            pastes: Vec::new(),
            paste_count: 0,
            queued: agent::Steering::default(),
            prompts: prompts::Prompts::default(),
            scroll_back: 0,
            turn: 0,
            task: None,
            help_scroll: None,
            help_page: 10,
            context_tokens: 0,
            input_tokens: 0,
            cached_tokens: 0,
            output_tokens: 0,
            cost: 0.0,
            cost_partial: false,
            compacting: false,
            goal: None,
            turn_failed: false,
            attempt_entry: None,
            shown_artifact: None,
            tick: 0,
            busy_since: None,
            step_since: None,
            web_session: false,
            page_prompts: false,
            hub_viewers: None,
            hub_live: false,
            web_viewers: 0,
            plain_prompts: false,
            joining: None,
            should_quit: false,
            detachable: false,
            detach_requested: false,
            chef: None,
            worker_job: None,
            dev: None,
            factory: None,
            prs: None,
            chef_starting: false,
            chef_running: None,
            chef_checking: false,
            chef_stopping: false,
            remote_only: false,
            remote_from_start: false,
            standby: false,
            exit_error: None,
        }
    }

    pub fn mouse_enabled(&self) -> bool {
        self.settings.ui.mouse
    }

    /// Whether this tamale only shows a session on another machine (see `open_remote_chef`).
    pub fn is_remote_only(&self) -> bool {
        self.remote_only
    }

    /// The session is to be on the hub from the start (`--remote`).
    pub fn set_remote_from_start(&mut self) {
        self.remote_from_start = true;
    }

    pub fn remote_from_start(&self) -> bool {
        self.remote_from_start
    }

    /// This is the machine's standby: what your other machines ask for a session here, or
    /// the factory (`web_start`), when nothing else of this machine's is on the hub to ask.
    /// It runs no turn and is in no list of sessions; its label says what it is.
    pub fn set_standby(&mut self) {
        self.standby = true;
    }

    pub fn is_standby(&self) -> bool {
        self.standby
    }

    /// A standby that can't be on the hub (`why`) is no use to anyone, and nobody is
    /// looking at it to read why: it ends, so that what keeps it running sees it gone.
    /// Any other session goes on.
    pub fn end_if_standby(&mut self, why: &str) {
        if self.standby {
            self.exit_error = Some(why.to_string());
            self.should_quit = true;
        }
    }

    /// Loads earlier prompts from this directory for ↑ recall, and saves new ones.
    pub fn load_prompt_history(&mut self) {
        self.prompts = prompts::Prompts::load(&self.workspace.cwd);
    }

    pub fn is_running(&self) -> bool {
        self.task.is_some()
    }

    /// Whether the machine is to stay awake for this session (`agent.keep_awake`): a turn is
    /// running that doesn't wait for the user.
    pub fn keeps_awake(&self) -> bool {
        self.settings.agent.keep_awake && self.is_running() && !self.waiting_for_user()
    }

    /// Whether the turn waits for the user: a tool call to approve or questions to answer.
    fn waiting_for_user(&self) -> bool {
        self.approval.is_some() || self.question.is_some()
    }

    #[cfg(unix)]
    pub fn set_detachable(&mut self) {
        self.detachable = true;
        if !self.is_chef() {
            self.watch_chef();
        }
    }

    /// Whether the terminal should be let go of, since the last time this was asked.
    #[cfg(unix)]
    pub fn take_detach_request(&mut self) -> bool {
        std::mem::take(&mut self.detach_requested)
    }

    /// What Ctrl+C does when it isn't clearing anything: leaves a turn running if it can,
    /// and otherwise ends the session.
    pub fn quit_or_detach(&mut self) {
        if self.detachable && self.is_running() {
            self.detach_requested = true;
        } else {
            self.should_quit = true;
        }
    }

    /// What `tamale ls` and the desktop app's list show about this session: its directory,
    /// id, what it's called, its state, and where it stands.
    #[cfg(unix)]
    pub fn listing(&self) -> Listing {
        use crate::background::State;
        let state = if self.waiting_for_user() {
            State::NeedsApproval
        } else if self.is_running() {
            State::Running
        } else {
            State::Idle
        };
        let (note, needs) = self.standing();
        Listing {
            cwd: self.workspace.cwd.clone(),
            session_id: self.session_id.clone(),
            title: self.listed_as().unwrap_or_else(|| self.session_title()),
            state,
            note,
            needs,
        }
    }

    /// What a list of sessions calls this one, where that isn't what it was first asked: a
    /// dev is called by the ticket it has.
    fn listed_as(&self) -> Option<String> {
        self.dev_ticket_title()
    }

    /// Where the session stands beyond running or idle, in a few words, for the lists that
    /// show it among others (a hub's page, the desktop app's list, `tamale ls`), and whether
    /// it's the user it waits for: a dev's ticket and how far it is, a factory's board, a
    /// sign-in that ran out. Nothing for an ordinary session that's just working or idle.
    fn standing(&self) -> (String, bool) {
        if matches!(self.backend, Backend::Unset) {
            return ("Needs a backend".into(), true);
        }
        let signed_out = self.backend.kind().is_login() && !self.backend.signed_in();
        if self.waits_for_sign_in() || signed_out {
            return ("Needs sign-in".into(), true);
        }
        if let Some(standing) = self.dev_standing() {
            return standing;
        }
        match (&self.factory_tools(), &self.prs) {
            (Some(shop), _) => shop.standing(),
            (None, Some(desk)) => desk.standing(),
            (None, None) => (String::new(), false),
        }
    }

    /// Whether something on screen is animating (spinners).
    pub fn is_busy(&self) -> bool {
        #[cfg(unix)]
        if self.sessions_picker.is_some() || self.remote_view.is_some() {
            return true;
        }
        self.is_running()
            || (self.picker.is_some() && self.models.is_none())
            || self
                .backend_picker
                .as_ref()
                .is_some_and(|p| p.loading || !self.updating.is_empty())
            || (self.mcp_picker.is_some() && self.mcp_checking())
            || self.diff_loading()
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        #[cfg(unix)]
        self.refresh_sessions_picker();
    }

    fn submit(&mut self) {
        let text = self.expand_pastes(self.input.trim());
        if text.is_empty() {
            return;
        }
        self.input.clear();
        self.cursor = 0;
        self.prune_pastes();
        self.plain_prompts = false;
        self.page_prompts = false;
        self.submit_text(text);
    }

    /// Sends a prompt or runs a slash command, typed here or in the web UI.
    fn submit_text(&mut self, text: String) {
        // Recall is saved to disk, which a hub key mustn't be.
        if text.starts_with("/remote thk_") {
            self.prompts.add("/remote");
        } else {
            self.prompts.add(&text);
        }
        self.scroll_back = 0;

        if text.starts_with('/') {
            self.command(&text);
            return;
        }
        self.note_for_goal(&text);
        if self.is_running() {
            // Delivered with the next tool result, or sent when the turn ends.
            self.queued.lock().unwrap().push(text);
            return;
        }
        self.send_user_prompt(text);
    }

    /// Messages still queued, oldest first.
    fn queued_messages(&self) -> Vec<String> {
        self.queued.lock().unwrap().clone()
    }

    /// Sends messages queued during a turn that ended before they could be delivered.
    fn send_queued(&mut self) {
        let queued = std::mem::take(&mut *self.queued.lock().unwrap());
        if !queued.is_empty() {
            self.send_user_prompt(queued.join("\n\n"));
        }
    }

    /// Sends what the user typed, which also resumes a paused `/goal`.
    fn send_user_prompt(&mut self, text: String) {
        if self.refuse_without_backend(&text, None) {
            return;
        }
        let mut prompt = text.clone();
        if self.writes_for_web() {
            prompt.push_str(crate::web::ARTIFACT_PROMPT);
        }
        if let Some(reminder) = self.resume_goal_with_message() {
            prompt.push_str(&reminder);
        }
        self.send_prompt_as(text, prompt);
    }

    /// Sends `prompt` to the model while showing (and keeping for `/undo`) `shown`.
    fn send_prompt_as(&mut self, shown: String, prompt: String) {
        if self.refuse_without_backend(&shown, Some(&prompt)) {
            return;
        }
        let thread = self.thread.clone();
        let ctx = self.begin_turn_as(shown, prompt.clone());
        let turn = self.backend_turn(prompt.clone());
        let atx = self.start_turn();
        self.asked(&prompt, thread);
        self.task = Some(tokio::spawn(self.backend.clone().run(turn, ctx, atx)));
    }

    fn backend_turn(&self, prompt: String) -> backend::Turn {
        backend::Turn {
            model: self.settings.model.name.clone(),
            history: self.history.clone(),
            prompt,
            thread: self.thread.clone(),
            config: agent::TurnConfig {
                web_ui: self.writes_for_web(),
                role: self.role(),
                ..self.settings.turn_config(self.context_tokens)
            },
            workspace: self.workspace.clone(),
        }
    }

    /// What this session's agent is there for.
    fn role(&self) -> agent::Role {
        if self.is_chef() {
            agent::Role::Chef
        } else if self.is_factory() {
            agent::Role::Factory
        } else if self.is_prs() {
            agent::Role::Prs
        } else if self.is_worker() {
            agent::Role::Worker
        } else if self.is_dev() {
            agent::Role::Dev
        } else {
            agent::Role::Coder
        }
    }

    /// Adds the prompt to the conversation and starts a checkpoint for the turn.
    #[cfg(test)]
    fn begin_turn(&mut self, text: String) -> agent::TurnCtx {
        self.begin_turn_as(text.clone(), text)
    }

    fn begin_turn_as(&mut self, shown: String, text: String) -> agent::TurnCtx {
        let turn = self.checkpoints.last().map_or(1, |t| t.turn + 1);
        self.checkpoints.push(checkpoint::Turn {
            turn,
            prompt: shown.clone(),
            entries_len: self.entries.len(),
            history: Some(HistoryMark {
                len: self.history.len(),
                merged: match self.history.last() {
                    Some(Message::User { content }) => Some(content.len()),
                    _ => None,
                },
            }),
        });
        self.entries.push(Entry::User(shown));
        // Consecutive user turns (e.g. after an interrupt) are merged into one message.
        agent::push_user_text(&mut self.history, text);
        self.save_session();
        // A fresh queue per turn: an interrupted turn's task can't take later messages.
        self.queued = agent::Steering::default();
        self.turn_ctx(turn)
    }

    /// What a run of checkpoint `turn` works with: the permissions, where its changes are
    /// recorded for `/undo`, and the tools this kind of session has.
    fn turn_ctx(&self, turn: u64) -> agent::TurnCtx {
        let ctx = agent::TurnCtx::new(
            self.permissions.clone(),
            session::checkpoint_dir(&self.session_id, turn).map(Recorder::new),
        )
        .with_subagent(backend::Subagent {
            backend: self.backend.clone(),
            model: self.settings.model.name.clone(),
            config: self.settings.turn_config(0),
        })
        .with_steering(self.queued.clone())
        // The guide is in the instructions of a turn whose reply is written for a page.
        .with_artifacts(self.writes_for_web());
        if let Some(kitchen) = self.kitchen_tools() {
            return ctx.with_chef(kitchen).interactive();
        }
        if let Some(shop) = self.factory_tools() {
            return ctx.with_factory(shop).interactive();
        }
        if let Some(desk) = self.prs_tools() {
            return ctx.with_prs(desk).interactive();
        }
        match self.role() {
            // No one is there to answer a worker's questions, and workers don't nest.
            agent::Role::Worker => ctx,
            agent::Role::Dev => {
                // On a ticket the factory gave it: it waits for a network too.
                crate::power::expect_answers();
                ctx.interactive().with_workers().for_dev()
            }
            _ => ctx.interactive().with_workers(),
        }
    }

    fn compact(&mut self, instructions: Option<String>) {
        if self.is_running() {
            self.entries.push(Entry::Error(
                "Can't compact while the agent is running (Esc to interrupt first).".into(),
            ));
            return;
        }
        if self.history.is_empty() {
            self.entries
                .push(Entry::Info("Nothing to compact yet.".into()));
            return;
        }
        let turn = self.backend_turn(String::new());
        let atx = self.start_turn();
        self.task = Some(tokio::spawn(self.backend.clone().compact(
            turn,
            instructions,
            atx,
        )));
    }

    /// Starts a new turn and returns the sender the agent task should report to.
    fn start_turn(&mut self) -> mpsc::UnboundedSender<AgentEvent> {
        self.turn += 1;
        self.compacting = false;
        self.turn_failed = false;
        self.attempt_entry = None;
        self.joining = None;
        // Whatever waited for a sign-in is overtaken by this.
        self.sent = None;
        self.sign_in_due = None;
        let turn = self.turn;
        let (atx, mut arx) = mpsc::unbounded_channel();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = arx.recv().await {
                if tx.send(AppEvent::Agent(turn, ev)).is_err() {
                    break;
                }
            }
        });
        atx
    }

    fn interrupt(&mut self) {
        self.approval = None;
        self.question = None;
        if let Some(task) = self.task.take() {
            task.abort();
            self.entries.push(Entry::Info("Interrupted.".into()));
            self.pause_goal("interrupted");
            self.dev_turn_ended(false);
            self.save_session();
            self.worker_interrupted();
        }
        self.return_queued();
    }

    /// Undelivered messages go back to the input box rather than being lost.
    fn return_queued(&mut self) {
        let queued = std::mem::take(&mut *self.queued.lock().unwrap());
        if !queued.is_empty() {
            let mut text = queued.join("\n\n");
            if !self.input.trim().is_empty() {
                text.push_str("\n\n");
                text.push_str(&self.input);
            }
            self.input = text;
            self.cursor = self.input.len();
        }
    }

    pub fn on_app_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::Agent(turn, ev) => self.on_agent(turn, ev),
            AppEvent::Models(result) => self.on_models(result),
            AppEvent::Backend(result) => self.on_backend(result),
            AppEvent::Logins(logins, errors) => self.on_logins(logins, errors),
            AppEvent::SignIn(why, result) => self.on_sign_in_checked(why, result),
            AppEvent::SignInWatch => self.on_sign_in_watch(),
            AppEvent::WebLogin(step) => self.on_web_login(step),
            AppEvent::McpHealth(result) => self.on_mcp_health(result),
            AppEvent::LoginRemoved(result) => self.on_login_removed(result),
            AppEvent::CliUpdated(kind, result) => self.on_cli_updated(kind, result),
            AppEvent::Diff(generation, result) => self.on_diff(generation, result),
            AppEvent::DiffCounts(generation, counts) => self.on_diff_counts(generation, counts),
            AppEvent::DiffRefs(result) => self.on_diff_refs(result),
            AppEvent::DiffLog(asked, skip, result) => self.on_diff_log(asked, skip, result),
            AppEvent::SessionSaved(id, result) => self.on_session_saved(&id, result),
            #[cfg(unix)]
            AppEvent::SessionStopped(id, result) => self.on_session_stopped(id, result),
            #[cfg(unix)]
            AppEvent::HubSessions(result) => self.on_hub_sessions(result),
            #[cfg(unix)]
            AppEvent::HubSessionClosed(session, result) => {
                self.on_hub_session_closed(session, result)
            }
            #[cfg(unix)]
            AppEvent::Remote(generation, event) => self.on_remote_event(generation, event),
            AppEvent::GoalRetry(id) => self.on_goal_retry(id),
            AppEvent::KitchenTick => self.refresh_kitchen(),
            AppEvent::Kitchen(result) => self.on_kitchen(result),
            #[cfg(unix)]
            AppEvent::ChefStarted(result) => self.on_chef_started(result),
            #[cfg(unix)]
            AppEvent::ChefElsewhere(chef) => self.on_chef_elsewhere(chef),
            #[cfg(unix)]
            AppEvent::ChefTick => self.check_chef(),
            #[cfg(unix)]
            AppEvent::ChefRunning(running) => {
                self.chef_checking = false;
                self.chef_running = Some(running);
            }
            #[cfg(unix)]
            AppEvent::ChefStopped(result) => self.on_chef_stopped(result),
            AppEvent::Factory(said) => self.on_factory(said),
            AppEvent::Prs(said) => self.on_prs(said),
            #[cfg(unix)]
            AppEvent::Started(started) => self.on_started(started),
            AppEvent::ClipboardPasted(Ok(text)) => self.on_paste(&text),
            AppEvent::ClipboardCopied(Ok(())) => self
                .entries
                .push(Entry::Info("Copied to clipboard.".into())),
            AppEvent::ClipboardPasted(Err(error)) | AppEvent::ClipboardCopied(Err(error)) => {
                self.entries
                    .push(Entry::Error(format!("Clipboard: {error}")));
            }
        }
    }

    fn on_agent(&mut self, turn: u64, event: AgentEvent) {
        if turn != self.turn {
            return;
        }
        if matches!(event, AgentEvent::Compacted { .. }) {
            // Earlier messages become a summary, even if the turn was just interrupted
            // (its summary snapshot may still arrive). Undo can still restore files.
            for turn in &mut self.checkpoints {
                turn.history = None;
            }
            self.thread = None;
        }
        if let AgentEvent::Steered(messages) = event {
            // Shown even if the turn was just interrupted: the model has already seen them.
            self.attempt_entry = None;
            let text = messages.join("\n\n");
            if let Some(turn) = self.checkpoints.last_mut() {
                // `/undo` puts these back in the input box with the turn's prompt.
                turn.prompt.push_str("\n\n");
                turn.prompt.push_str(&text);
            }
            self.entries.push(Entry::User(text));
            self.save_session();
            return;
        }
        if let AgentEvent::Thread(id) = event {
            // Kept even after an interrupt: the session holds what was said so far.
            self.thread = Some(id);
            return;
        }
        if !self.is_running() {
            // Turn was interrupted; only keep consistent history snapshots.
            if let AgentEvent::History(h) = event {
                self.history = h;
                self.save_session();
            }
            return;
        }
        // An artifact the tool showed is whole: only while it's still the last entry does
        // it keep the next words out.
        let last = self.entries.len().checked_sub(1);
        self.shown_artifact = self.shown_artifact.filter(|i| Some(*i) == last);
        let streaming = matches!(self.entries.last(), Some(Entry::Assistant(_)))
            && self.shown_artifact.is_none();
        let new_step = match &event {
            // Streaming into the reply that's already shown continues the step.
            AgentEvent::TextDelta(_) => self.joining.is_none() && !streaming,
            AgentEvent::History(_)
            | AgentEvent::Usage(_)
            | AgentEvent::SubagentUsage(_)
            | AgentEvent::WorkerStarted { .. }
            | AgentEvent::Artifact(_)
            | AgentEvent::Dev(_) => false,
            _ => true,
        };
        if new_step {
            self.step_since = Some(std::time::Instant::now());
        }
        match event {
            AgentEvent::TextDelta(delta) if self.joining.is_some() => {
                let (i, _) = self.joining.unwrap();
                if let Some(Entry::Assistant(text)) = self.entries.get_mut(i) {
                    text.push_str(&delta);
                }
                if i + 1 == self.entries.len() {
                    self.transcript.append_to(i);
                } else {
                    self.transcript.invalidate_from(i);
                }
            }
            AgentEvent::TextDelta(delta) => match self.entries.last_mut() {
                Some(Entry::Assistant(text)) if streaming => {
                    text.push_str(&delta);
                    self.transcript.append_to(self.entries.len() - 1);
                }
                _ => {
                    self.attempt_entry = Some(self.entries.len());
                    self.entries.push(Entry::Assistant(delta));
                }
            },
            // Kept as a reply keeps one, so the terminal, the page and every other viewer
            // show it as they show those. Its call is the entry before, still running.
            AgentEvent::Artifact(document) => {
                self.attempt_entry = None;
                self.joining = None;
                self.shown_artifact = Some(self.entries.len());
                self.entries
                    .push(Entry::Assistant(crate::web::fenced_artifact(&document)));
            }
            AgentEvent::ToolCall {
                name,
                summary,
                description,
            } => {
                self.attempt_entry = None;
                self.joining = None;
                self.entries.push(Entry::Tool {
                    name,
                    summary,
                    description,
                    output: None,
                })
            }
            AgentEvent::Retry {
                attempt,
                delay,
                error,
            } => {
                // A failed attempt at continuing a joined reply drops only what it added.
                if let Some((i, len)) = self.joining
                    && let Some(Entry::Assistant(text)) = self.entries.get_mut(i)
                    && text.len() > len
                {
                    text.truncate(len);
                    self.transcript.invalidate_from(i);
                }
                if let Some(i) = self.attempt_entry.take()
                    && matches!(self.entries.get(i), Some(Entry::Assistant(_)))
                {
                    self.transcript.invalidate_from(i);
                    self.entries.remove(i);
                }
                self.entries.push(Entry::Info(format!(
                    "⟳ {error} — retrying in {:.1}s (attempt {attempt})",
                    delay.as_secs_f64()
                )));
            }
            AgentEvent::Compacting => {
                self.compacting = true;
                self.attempt_entry = None;
                self.entries
                    .push(Entry::Info("Compacting conversation…".into()));
            }
            AgentEvent::Continuing(reason) => {
                self.attempt_entry = None;
                // A reply cut off inside a code block (usually an artifact) continues in the
                // same entry, so the block is whole; see `agent::CONTINUE_IN_FENCE`.
                match self.entries.last() {
                    Some(Entry::Assistant(text)) if agent::ends_in_open_fence(text) => {
                        self.joining = Some((self.entries.len() - 1, text.len()));
                    }
                    _ => self.entries.push(Entry::Info(reason)),
                }
            }
            AgentEvent::Approve {
                name,
                summary,
                description,
                always,
                reply,
            } => {
                self.approval = Some(approval::Prompt::new(
                    name,
                    summary,
                    description,
                    always,
                    reply,
                ))
            }
            AgentEvent::Ask {
                description,
                questions,
                reply,
            } => self.question = Some(question::Prompt::new(description, questions, reply)),
            AgentEvent::Compacted {
                usage,
                before,
                after,
            } => {
                self.compacting = false;
                self.add_usage(&usage);
                self.context_tokens = after;
                self.entries.push(Entry::Info(format!(
                    "Conversation compacted ({} → {} tokens).",
                    fmt_tokens(before),
                    fmt_tokens(after)
                )));
            }
            AgentEvent::ToolResult {
                mut output,
                is_error,
            } => {
                // Delivered user messages are shown as their own entries.
                if let Some(i) = output.find(agent::STEERING_MARKER) {
                    output.truncate(i);
                }
                if let Some((i, Entry::Tool { output: slot, .. })) = self
                    .entries
                    .iter_mut()
                    .enumerate()
                    .rev()
                    .find(|(_, e)| matches!(e, Entry::Tool { output: None, .. }))
                {
                    *slot = Some((output, is_error));
                    self.transcript.invalidate_from(i);
                }
                // An open diff viewer follows the agent's edits.
                self.reload_diff();
            }
            AgentEvent::History(h) => {
                self.attempt_entry = None;
                self.history = h;
                self.save_session();
            }
            AgentEvent::Usage(u) => {
                self.add_usage(&u);
                self.context_tokens = agent::context_size(&u);
            }
            AgentEvent::SubagentUsage(u) => self.add_usage(&u),
            AgentEvent::Error(e) => {
                self.turn_failed = true;
                self.entries.push(Entry::Error(e))
            }
            AgentEvent::SignedOut(said) => self.on_signed_out(said),
            AgentEvent::Thread(_) | AgentEvent::Steered(_) => {}
            AgentEvent::WorkerStarted {
                branch,
                worktree,
                base,
            } => self.on_worker_started(branch, worktree, base),
            AgentEvent::Dev(note) => self.on_dev_note(note),
            AgentEvent::GoalChecked { answer, failed } => {
                self.on_goal_checked(answer, failed);
                self.save_session();
                // Messages typed while the checker ran, unless a goal turn took them.
                if !self.is_running() {
                    self.send_queued();
                }
            }
            AgentEvent::Done => {
                self.task = None;
                self.approval = None;
                self.question = None;
                self.compacting = false;
                self.dev_turn_ended(!self.turn_failed);
                self.save_session();
                self.reload_diff();
                self.send_queued();
                if !self.is_running() {
                    self.after_goal_turn(self.turn_failed);
                }
                self.dev_went_idle();
                self.worker_finished();
                self.sign_in_after_turn();
                // The next of what waited for a backend, if more than one thing did.
                self.send_held();
            }
        }
    }

    /// What the run is doing now, as every client shows it.
    fn activity_step(&self) -> activity::Step {
        let waiting = if self.approval.is_some() {
            Some("Waiting for your approval")
        } else if self.question.is_some() {
            Some("Waiting for your answer")
        } else {
            None
        };
        activity::step(&self.entries, waiting, self.compacting)
    }

    fn add_usage(&mut self, u: &rig_core::completion::Usage) {
        self.input_tokens += u.input_tokens + u.cached_input_tokens + u.cache_creation_input_tokens;
        self.cached_tokens += u.cached_input_tokens;
        self.output_tokens += u.output_tokens;
        match agent::cost(&self.settings.model.name, u) {
            Some(c) => self.cost += c,
            None => self.cost_partial = true,
        }
    }
}
