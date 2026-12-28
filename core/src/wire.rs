//! The messages a session sends whoever is looking at it, and the ones it takes back: its
//! status, the tool call waiting for approval, the agent's questions, its entries. tamale's
//! server writes them (`src/web.rs`); the page and the desktop app (`web/`) and a tamale
//! driving a session on another machine (`src/remote.rs`) read them. They all use these
//! types, so no side can change a field alone. (The iPhone app is checked against samples
//! of them, see `src/web/fixtures.rs`.)
//!
//! The session at the other end may be an older or a newer tamale, so reading is lenient:
//! a missing field takes its default and an unknown one is ignored.

use serde::{Deserialize, Serialize};

/// The session's state besides its entries, as a status bar shows it.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Status {
    pub project: String,
    pub cwd: String,
    pub dirs: Vec<String>,
    pub model: String,
    pub backend: String,
    pub signed_in: bool,
    pub mode: String,
    pub effort: Option<String>,
    /// The levels of [`EFFORTS`] the backend takes for the model in use, where that isn't
    /// all of them: what a picker offers besides `default`. None of them, for a model that
    /// takes no effort.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    /// What the session says about effort with this model, where there's something to say:
    /// "This provider takes low, medium and high: xhigh and max are sent as high."
    #[serde(skip_serializing_if = "String::is_empty")]
    pub effort_note: String,
    pub thinking: String,
    pub running: bool,
    pub compacting: bool,
    /// Unix seconds when the current run began.
    pub since: Option<u64>,
    /// Unix seconds when the run's current step (model request, tool call, wait) began.
    pub step_since: Option<u64>,
    /// What the run is doing now (a tool's description, "Thinking", …), its kind (think,
    /// write, tool, subagent, wait, compact), its tool calls so far and its subagent's.
    pub step: String,
    pub step_kind: String,
    pub steps: usize,
    pub sub_steps: usize,
    pub context: u64,
    pub window: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost: f64,
    pub cost_partial: bool,
    pub goal: Option<String>,
    /// Where the goal stands, as the TUI shows it: `goal 3/20 · 4m`, `goal paused 3/20`, ….
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal_state: Option<String>,
    pub queued: Vec<String>,
    /// Whether this session is a tamale chef, which looks after the others.
    pub chef: bool,
    /// Whether it answers a chef's side questions (`ask`); older tamales don't.
    pub asks: bool,
    /// Whether it's a dev, which takes tickets and sees them through (its [`Dev`] says how
    /// the one it has is going).
    #[serde(skip_serializing_if = "is_false")]
    pub dev: bool,
    /// Whether it's the tamale factory, which hands tickets to devs (its [`Factory`] is the
    /// board).
    #[serde(skip_serializing_if = "is_false")]
    pub factory: bool,
    /// Whether it's this machine's pull requests (`tamale prs`): its [`Prs`] is the inbox.
    #[serde(skip_serializing_if = "is_false")]
    pub prs: bool,
    /// What a list of sessions calls this one, where that isn't what it was first asked: a
    /// dev is called by its ticket.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub listed_as: String,
    /// Where it stands beyond running or idle, in a few words, for a list that shows it
    /// among others ("T-3 · working", "1 for your verdict · 2 working", "Needs sign-in"),
    /// and whether that's waiting for the user.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "is_false")]
    pub needs: bool,
    /// The backend's sign-in needs making again, or is being made: what the page says
    /// about it, above the prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<SignIn>,
    /// There's no backend yet (no `ANTHROPIC_API_KEY`, and none configured): the page asks
    /// which to use, above the prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_needed: Option<BackendNeeded>,
    /// Where it stands with the user's tamale-hub, for the page's remote button. An older
    /// tamale doesn't say, and its page has no button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<Remote>,
}

/// A session and the user's tamale-hub (`/remote`): whether it's there for their other
/// machines and phone to open. The page turns it on and off with
/// `{"t":"remote","on":…}`, and with a `key` beside it where the session has none.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Remote {
    /// `off`, `connecting` or `on`.
    pub state: String,
    /// Whether the session has a hub key to connect with. The key itself is never sent.
    pub key: bool,
    /// The hub's site, `https://tamale-hub.com`: where it's on, and where a key is made.
    pub site: String,
    /// The link that opens this session through the hub, while it's connecting or on.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
}

impl Remote {
    pub fn on(&self) -> bool {
        self.state == "on"
    }

    pub fn connecting(&self) -> bool {
        self.state == "connecting"
    }
}

/// The effort levels, in the order a picker lists them, each with what it does. `default`
/// leaves the setting out, for the API to decide. The terminal's picker and the page's show
/// these same lines.
pub const EFFORTS: [(&str, &str); 6] = [
    ("default", "Let the API decide (omit the setting)"),
    ("low", "Fastest and cheapest, least thorough"),
    ("medium", "Balanced speed and thoroughness"),
    ("high", "Thorough"),
    ("xhigh", "Very thorough"),
    ("max", "Maximum thoroughness, slowest"),
];

impl Status {
    /// The effort in use, as [`EFFORTS`] names it.
    pub fn effort_level(&self) -> &str {
        self.effort.as_deref().unwrap_or("default")
    }

    /// The effort levels a picker offers for this session, with what each does: `default`,
    /// those the backend takes for the model, and the one in use if it's none of them (it
    /// was set, so it shows). The last of each row says whether the backend takes it.
    pub fn effort_choices(&self) -> Vec<(&'static str, &'static str, bool)> {
        let current = self.effort_level();
        EFFORTS
            .iter()
            .filter_map(|(level, desc)| {
                let taken = *level == "default"
                    || self
                        .efforts
                        .as_ref()
                        .is_none_or(|taken| taken.iter().any(|t| t == level));
                (taken || *level == current).then_some((*level, *desc, taken))
            })
            .collect()
    }
}

/// A session with no backend yet. The page lists the backends there are (`{"t":"backends"}`,
/// answered with [`BackendRow`]s) and has it use one (`{"t":"backend","id":…}`).
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct BackendNeeded {
    /// What's missing: "ANTHROPIC_API_KEY isn't set."
    pub text: String,
    /// Whether something that was asked waits for it, and goes out once one is chosen.
    pub waiting: bool,
}

/// One of the backends a session could use, as the page's backend picker lists it.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct BackendRow {
    /// What choosing it sends back: `api`, `provider:<name>`, `login:<kind>:<dir>`, `add:<kind>`,
    /// `update:<kind>`.
    pub id: String,
    /// "Claude Code · Max · me@home.dev", "Anthropic API", "Sign in to another Claude Code account…"
    pub label: String,
    /// More about it, in a few words: "not signed in", "needs ANTHROPIC_API_KEY".
    pub detail: String,
    /// Whether it's the one in use.
    pub current: bool,
    /// Whether it can be used without signing in or setting anything first.
    pub ready: bool,
    /// Whether it can be chosen from the page at all (an API with no key can't; some CLIs'
    /// sign-ins take a terminal).
    pub enabled: bool,
}

/// A CLI login's sign-in that ran out, isn't there, or is being made again. The page says
/// so and offers to sign in (`{"t":"sign_in","op":"start"}`): tamale runs the CLI's sign-in
/// where the session is, which opens a browser there, and passes on its `url` for someone
/// elsewhere, who sends back the code that page gives them (`op: "code"`).
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct SignIn {
    /// The CLI, as it's called: "Claude Code".
    pub name: String,
    /// What happened: "Claude Code's sign-in has expired."
    pub text: String,
    /// Whether something that was asked waits for it, and goes out once it's made.
    pub waiting: bool,
    /// Whether the page can start the sign-in. Some CLIs' take a terminal.
    pub here: bool,
    /// Whether a sign-in started from the page is under way.
    pub running: bool,
    /// Where to sign in, once the CLI has said.
    pub url: Option<String>,
    /// How the last attempt went wrong.
    pub error: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// A tool call waiting for an answer.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Approval {
    pub name: String,
    pub summary: String,
    pub description: String,
    pub always: Vec<String>,
}

/// One entry of the conversation, as an `entries` message carries it.
#[derive(Serialize, Deserialize, PartialEq, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Entry {
    User {
        #[serde(default)]
        text: String,
    },
    Assistant {
        /// The reply as the page shows it, its artifacts embedded.
        #[serde(default)]
        html: String,
        /// For viewers that render markdown themselves: the reply without its artifacts,
        /// and the artifacts to put where their markers are.
        #[serde(default)]
        md: String,
        #[serde(default)]
        artifacts: Vec<Artifact>,
    },
    Note {
        #[serde(default)]
        html: String,
        #[serde(default)]
        md: String,
    },
    Info {
        #[serde(default)]
        text: String,
    },
    Error {
        #[serde(default)]
        text: String,
    },
    Tool {
        #[serde(default)]
        name: String,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        description: String,
        /// `None` until the call has finished.
        #[serde(default)]
        output: Option<String>,
        /// Whether `output` is an error.
        #[serde(default)]
        error: bool,
        /// Whether `output` is only the start of a long one.
        #[serde(default)]
        cut: bool,
    },
    /// A kind this build doesn't know, from a newer tamale: shown as nothing. A session
    /// never sends it.
    #[serde(other)]
    Unknown,
}

impl Entry {
    pub fn kind(&self) -> &'static str {
        match self {
            Entry::User { .. } => "user",
            Entry::Assistant { .. } => "assistant",
            Entry::Note { .. } => "note",
            Entry::Info { .. } => "info",
            Entry::Error { .. } => "error",
            Entry::Tool { .. } => "tool",
            Entry::Unknown => "unknown",
        }
    }

    pub fn is_tool(&self) -> bool {
        matches!(self, Entry::Tool { .. })
    }
}

/// An artifact in an assistant's reply.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Artifact {
    /// What to ask for its document by, once it's finished.
    pub id: Option<String>,
    pub title: String,
    /// Whether its block has closed, rather than still being written.
    pub done: bool,
    pub hash: Option<String>,
}

/// One of the agent's `ask_user` questions. The agent writes these too, so a question
/// without its text, or an option without its label, doesn't read.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Question {
    pub question: String,
    /// A very short label for the question, shown in the question tabs.
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub options: Vec<Choice>,
    #[serde(default, alias = "multiSelect")]
    pub multi_select: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Choice {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// The agent's questions, waiting for answers.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Questions {
    pub description: String,
    pub questions: Vec<Question>,
}

/// The user's answer to one question, as `answer` sends it: the labels they picked, and
/// what they typed instead or as well.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Answer {
    pub chosen: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
}

impl Answer {
    pub fn is_empty(&self) -> bool {
        self.chosen.is_empty() && self.other.as_deref().is_none_or(|o| o.trim().is_empty())
    }
}

/// The sessions a chef looks after, as its kitchen panel lists them.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Kitchen {
    pub sessions: Vec<KitchenSession>,
    /// Why the list couldn't be had (no key, the hub's down), if it couldn't.
    pub problem: Option<String>,
    pub loading: bool,
}

#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct KitchenSession {
    /// The short id the chef and the user call it by.
    pub id: String,
    pub host: String,
    pub cwd: String,
    pub title: String,
    pub model: String,
    /// `working`, `approval`, `idle` or `offline`.
    pub state: String,
    pub viewers: usize,
    /// A factory's board at a glance, when the session is a factory and its board could be
    /// read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub factory: Option<KitchenFactory>,
}

impl KitchenSession {
    /// Whether it waits for the user: an approval, or a factory's tickets up for review.
    pub fn needs_user(&self) -> bool {
        self.state == "approval" || self.factory.as_ref().is_some_and(|f| f.review > 0)
    }
}

/// How many of a factory's tickets are at each step (see [`Ticket`]'s `status`).
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct KitchenFactory {
    pub backlog: usize,
    pub ready: usize,
    pub working: usize,
    pub review: usize,
    pub shipping: usize,
    pub done: usize,
    pub failed: usize,
}

impl KitchenFactory {
    /// The counts of `factory`'s board.
    pub fn of(factory: &Factory) -> Self {
        let mut counts = Self::default();
        for ticket in &factory.tickets {
            match ticket.status.as_str() {
                "backlog" => counts.backlog += 1,
                "ready" => counts.ready += 1,
                "working" => counts.working += 1,
                "review" => counts.review += 1,
                "shipping" => counts.shipping += 1,
                "done" => counts.done += 1,
                "failed" => counts.failed += 1,
                _ => {}
            }
        }
        counts
    }

    /// The counts there are, in a ticket's order: (count, status).
    pub fn parts(&self) -> Vec<(usize, &'static str)> {
        [
            (self.working, "working"),
            (self.review, "review"),
            (self.shipping, "shipping"),
            (self.ready, "ready"),
            (self.backlog, "backlog"),
            (self.failed, "failed"),
            (self.done, "done"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .collect()
    }

    /// One line, like `3 working · 1 review · 5 backlog`.
    pub fn line(&self) -> String {
        let parts = self.parts();
        if parts.is_empty() {
            return "no tickets".into();
        }
        parts
            .iter()
            .map(|(n, what)| format!("{n} {what}"))
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Where a dev is with its ticket (see tamale's `docs/factory.md`): what its own page
/// shows above the prompt, and what a factory moves the ticket's card by.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Dev {
    /// The ticket's id on the factory's board; empty for work typed into the dev itself.
    pub ticket: String,
    pub title: String,
    /// `idle`, `working`, `review`, `shipping`, `shipped` or `failed`.
    pub phase: String,
    /// Which attempt this is: 1 for the first worker, one more for each one after a no go.
    pub round: u32,
    /// The latest worker's branch and worktree, and the commit the ticket's work began at.
    pub branch: String,
    pub worktree: String,
    pub base: String,
    /// One line on what's up for review, or on how shipping went.
    pub headline: String,
    /// The review as the dev wrote it (markdown, its artifact in it), once it has.
    pub review: String,
    /// Whether the ticket ships without the user's review: the dev goes from its review
    /// straight to shipping, with no verdict to wait for.
    #[serde(skip_serializing_if = "is_false")]
    pub skip_review: bool,
}

/// A factory's board (see tamale's `docs/factory.md`): its tickets, the devs it hands them
/// to, and the dev sessions it could take on.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Factory {
    pub tickets: Vec<Ticket>,
    pub devs: Vec<FactoryDev>,
    /// Dev sessions running on the factory's machine that aren't on the board yet.
    pub available: Vec<FactoryDev>,
    /// Why the board's devs on other machines can't be reached (no key, the hub's down), if
    /// it has any and they can't.
    pub problem: Option<String>,
    /// Tickets taken off the board, which can be put back: the latest to go first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trash: Vec<Ticket>,
    /// The machine the factory runs on: the one its board is for.
    pub host: String,
}

/// A piece of work on the board.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Ticket {
    /// What it's called by, like `T-12`.
    pub id: String,
    pub title: String,
    pub project: String,
    /// The repositories (or directories) it touches.
    pub repos: Vec<String>,
    /// How big it is: `S`, `M`, `L`, or whatever was written.
    pub effort: String,
    pub description: String,
    /// How it ships once it's a go: a merge and a push, a deploy command, a pull request.
    pub ship_plan: String,
    /// What has to be true for it to be done.
    pub acceptance: String,
    /// Whether it ships as soon as its dev is done, without the user's go: off unless the
    /// user chose it for this ticket.
    #[serde(skip_serializing_if = "is_false")]
    pub skip_review: bool,
    /// The day the user planned it for, `YYYY-MM-DD` in the factory machine's own time zone;
    /// empty if none. A plan and nothing more: nothing starts because of it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub day: String,
    /// The description, the acceptance criteria and the ship plan as a page shows them:
    /// their markdown drawn. Empty where nothing is written, and from a board that's only
    /// read (a chef's, one on disk).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description_html: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub acceptance_html: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ship_plan_html: String,
    /// `backlog`, `ready`, `working`, `review`, `shipping`, `done` or `failed`.
    pub status: String,
    /// The dev it's assigned to, by its id on the board; empty if none.
    pub dev: String,
    /// Which attempt the dev is on.
    pub round: u32,
    /// The latest word on it: what's up for review, how shipping went, why it failed.
    pub note: String,
    /// Unix seconds.
    pub created: u64,
    pub updated: u64,
    /// When it went in the trash; 0 for one on the board.
    #[serde(skip_serializing_if = "is_zero")]
    pub trashed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    /// What its last run left, when that ended without shipping: starting it goes on from
    /// there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What's left of a ticket's run that ended without shipping: it failed, or was taken back
/// from its dev. It's kept with the ticket and sent along when the ticket is started again,
/// so a dev picks it up where it was, whether or not it's the one that had it.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Left {
    /// How it ended, in words.
    pub why: String,
    /// Where it was then: `working`, `review` or `shipping`.
    pub during: String,
    /// Which attempt that was: 0 if no worker had started.
    pub round: u32,
    /// The last worker's branch and worktree, and the commit the ticket's work began at.
    pub branch: String,
    pub worktree: String,
    pub base: String,
    /// What the user says to whoever picks it up: what they've fixed, what to do differently.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub say: String,
}

/// A calendar of the user's that a factory's page shows beside the tickets, as its replies
/// about calendars list it. The address it's read from is a secret and never sent.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Calendar {
    /// What it's removed by. It isn't given to another one after.
    pub id: u32,
    pub name: String,
    /// Where it's read from: the address's host, and nothing more of it.
    pub host: String,
    /// When it was last read, in Unix seconds; 0 if it never was.
    pub fetched: u64,
    /// Why it couldn't be read the last time, in words, if it couldn't. What it said before
    /// still shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Something in one of the user's calendars: one time it's on, for one that recurs.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Meeting {
    /// Its calendar's name.
    pub calendar: String,
    pub title: String,
    /// When it starts and ends, on the clocks of the factory's machine: `YYYY-MM-DDTHH:MM`.
    /// For an all-day one its first and its last day, `YYYY-MM-DD`: the same for one day.
    pub start: String,
    pub end: String,
    pub all_day: bool,
}

/// What a dev put up for a go or a no go.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Review {
    pub round: u32,
    pub headline: String,
    /// The dev's review as it wrote it, and as a page shows it (its artifacts to ask this
    /// session for).
    pub md: String,
    pub html: String,
    pub branch: String,
    /// Whether the change can be read here: its worktree is on the factory's machine.
    pub code: bool,
    /// What was asked of the dev about it, and what it said.
    pub asked: Vec<Asked>,
    /// The no goes so far, oldest first.
    pub feedback: Vec<String>,
}

/// A question put to a dev about its review. The dev answers from its whole conversation,
/// without the question joining it.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Asked {
    pub question: String,
    /// `None` until it has answered.
    pub answer: Option<String>,
    /// The answer as a page shows it.
    pub html: String,
    pub error: bool,
}

/// A dev on the board, or one that could be.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct FactoryDev {
    /// What the board calls it by, like `dev-2`; for one that isn't on it yet, its session's
    /// short id.
    pub id: String,
    pub name: String,
    pub host: String,
    pub cwd: String,
    pub model: String,
    /// `working`, `approval`, `idle` or `offline`, as in a [`KitchenSession`]; or `signin`:
    /// its backend's sign-in ran out, and it goes on once that's made again.
    pub state: String,
    /// What it's doing now, while it works.
    pub step: String,
    /// The ticket it has, and where it is with it (a [`Dev`]'s `phase`).
    pub ticket: String,
    pub phase: String,
    /// Whether it runs on the factory's machine.
    pub here: bool,
    /// Whether it isn't running and the factory can start it again, being on its machine.
    #[serde(skip_serializing_if = "is_false")]
    pub restart: bool,
    /// Why it can't be reached, if it can't.
    pub problem: Option<String>,
    /// The tickets it takes next, by id, in the order it takes them: each is ready and
    /// assigned to it, and the factory sends it when the one before has shipped.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<String>,
    /// Why nothing is being sent from its queue, if nothing is, in words: the user paused
    /// it, or a ticket of its failed or was taken back.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub held: String,
    /// Whether it's the user who paused it (so only they set it going again).
    #[serde(skip_serializing_if = "is_false")]
    pub paused: bool,
}

/// The pull requests a `tamale prs` session keeps an eye on (see tamale's `docs/prs.md`),
/// as a list shows them. What's said on one, and its reviewer's thread, is asked for when
/// it's opened ([`PullPage`]), and again when its `rev` changes.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Prs {
    /// Who `gh` is signed in as.
    pub me: String,
    pub pulls: Vec<Pull>,
    /// The repositories followed, as `owner/name`: each new pull request there comes in.
    pub repos: Vec<String>,
    /// Why GitHub couldn't be asked, if the last look failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// When GitHub last answered, in Unix seconds; 0 until it has.
    pub checked: u64,
    pub checking: bool,
}

/// A pull request in the list.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Pull {
    /// What it's called by: `owner/name#12`.
    pub id: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    /// `open`, `draft`, `merged` or `closed`.
    pub state: String,
    /// What the user marked it: `watch`, `ignore`, or nothing yet.
    pub mark: String,
    /// Where the list has it: `watching`, `needs` (it asks for the user, who hasn't marked
    /// it yet), `new`, `open`, `closed` or `ignored`.
    pub place: String,
    pub base: String,
    pub head: String,
    pub added: u64,
    pub removed: u64,
    pub files: u64,
    pub commits: u64,
    /// `passing`, `failing`, `pending`, or nothing where it has no checks.
    pub checks: String,
    /// `approved`, `changes` (asked for) or `required`, or nothing.
    pub decision: String,
    pub labels: Vec<String>,
    /// Whether the user's review is asked for, and whether the pull request is theirs.
    pub requested: bool,
    pub mine: bool,
    /// Whether it's never been opened here.
    pub unread: bool,
    /// What happened since it was last looked at, oldest first.
    pub news: Vec<News>,
    /// What on it asks for the user, looked at or not, oldest first. Nothing once they've
    /// marked it.
    pub calls: Vec<News>,
    /// Unix seconds.
    pub created: u64,
    pub updated: u64,
    /// `fetching`, `ready` or `failed`: its code, which is fetched when it's opened.
    pub code: String,
    /// How its reviewer stands: `working`, `done`, `failed`, or nothing with none started;
    /// and what it's doing now.
    pub reviewer: String,
    pub step: String,
    /// Changes whenever its page ([`PullPage`]) does.
    pub rev: u64,
}

/// Something that happened on a pull request.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct News {
    /// `tagged`, `reply` (in a thread the user is in), `comment`, `approved`, `changes`,
    /// `push`, `merged`, `closed`, or `reviewed` (its reviewer here answered).
    pub kind: String,
    pub who: String,
    /// The start of what was said, in a line.
    pub text: String,
    pub at: u64,
}

/// A pull request, opened: what its list entry doesn't carry.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct PullPage {
    pub id: String,
    pub rev: u64,
    /// The description, in GitHub's markdown.
    pub body: String,
    /// What was said and done on it, oldest first.
    pub talk: Vec<Said>,
    /// Whose review is asked for: people, and teams as `org/team`.
    pub reviewers: Vec<String>,
    /// When it was last looked at before this: what's after it is new. 0 the first time.
    pub since: u64,
    pub head_sha: String,
    /// Why its code couldn't be fetched, if it couldn't.
    pub code_problem: String,
    pub thread: Vec<Told>,
}

/// A comment, a review, a thread on a line, or a commit.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Said {
    /// `comment`, `review`, `thread` or `commit`.
    pub kind: String,
    pub who: String,
    pub at: u64,
    pub md: String,
    pub url: String,
    /// A review's: `approved`, `changes`, `commented` or `dismissed`.
    pub verdict: String,
    /// A thread's: where it is, and whether it's been resolved.
    pub path: String,
    pub line: u64,
    pub resolved: bool,
    pub replies: Vec<Said>,
    /// The line of it that tags the user, or a team of theirs. Empty when none does.
    pub tag: String,
    /// Whether the user wrote it.
    pub mine: bool,
}

impl Said {
    pub fn tagged(&self) -> bool {
        !self.tag.is_empty()
    }
}

/// What was asked of a pull request's reviewer, or what it said.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Told {
    /// Whether the user said it.
    pub user: bool,
    pub md: String,
    /// As a page shows it, its artifacts to ask this session for.
    pub html: String,
    pub error: bool,
    pub at: u64,
    /// The commit the pull request was at.
    pub sha: String,
}

/// A model a picker lists.
#[derive(Serialize, Deserialize, PartialEq, Default, Clone, Debug)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_reads_back_as_it_was_sent() {
        let status = Status {
            project: "tamale".into(),
            mode: "ask".into(),
            effort: Some("high".into()),
            running: true,
            since: Some(1_700_000_000),
            step_kind: "tool".into(),
            cost: 0.42,
            goal_state: Some("goal 2/20 · 4m".into()),
            queued: vec!["then run the tests".into()],
            asks: true,
            ..Status::default()
        };
        let sent = serde_json::to_string(&status).unwrap();
        assert_eq!(serde_json::from_str::<Status>(&sent).unwrap(), status);
    }

    #[test]
    fn remote_and_effort_limits_are_left_out_when_theres_nothing_to_say() {
        let plain = serde_json::to_string(&Status::default()).unwrap();
        for field in ["remote", "efforts", "effort_note"] {
            assert!(!plain.contains(field), "{field} in {plain}");
        }
        let status = Status {
            efforts: Some(vec!["low".into(), "high".into()]),
            effort_note: "Gemini takes low and high.".into(),
            remote: Some(Remote {
                state: "on".into(),
                key: true,
                site: "https://tamale-hub.com".into(),
                url: "https://tamale-hub.com/open/ab12".into(),
            }),
            ..Status::default()
        };
        let sent = serde_json::to_string(&status).unwrap();
        assert_eq!(serde_json::from_str::<Status>(&sent).unwrap(), status);
        assert!(status.remote.as_ref().is_some_and(Remote::on));
        // A session that's off says so without a link; an older one says nothing.
        let off: Status =
            serde_json::from_str(r#"{"remote":{"state":"off","site":"https://h"}}"#).unwrap();
        let remote = off.remote.unwrap();
        assert!(!remote.on() && !remote.connecting() && !remote.key && remote.url.is_empty());
        assert!(!serde_json::to_string(&remote).unwrap().contains("url"));
        let older: Status = serde_json::from_str(r#"{"model":"m"}"#).unwrap();
        assert!(older.remote.is_none() && older.efforts.is_none());
    }

    #[test]
    fn a_picker_offers_the_efforts_the_backend_takes_and_the_one_in_use() {
        let levels = |status: &Status| {
            status
                .effort_choices()
                .into_iter()
                .map(|(level, _, taken)| (level, taken))
                .collect::<Vec<_>>()
        };
        // All of them, in the table's order, when the session names no limit.
        let all = Status::default();
        assert_eq!(all.effort_level(), "default");
        assert_eq!(
            levels(&all),
            EFFORTS.map(|(level, _)| (level, true)).to_vec()
        );
        // Only those it takes, and the one that's set though it isn't taken as itself.
        let limited = Status {
            effort: Some("max".into()),
            efforts: Some(vec!["low".into(), "medium".into(), "high".into()]),
            ..Status::default()
        };
        assert_eq!(
            levels(&limited),
            [
                ("default", true),
                ("low", true),
                ("medium", true),
                ("high", true),
                ("max", false)
            ]
        );
        // A model that takes none: the default alone.
        let none = Status {
            efforts: Some(Vec::new()),
            ..Status::default()
        };
        assert_eq!(levels(&none), [("default", true)]);
        assert!(EFFORTS.iter().all(|(_, desc)| !desc.is_empty()));
    }

    #[test]
    fn what_another_version_sends_still_reads() {
        let status: Status =
            serde_json::from_str(r#"{"model":"m","running":true,"not_yet_known":1}"#).unwrap();
        assert_eq!(
            (status.model.as_str(), status.running, status.asks),
            ("m", true, false)
        );
        let entry: Entry =
            serde_json::from_str(r#"{"kind":"tool","name":"bash","output":"ok"}"#).unwrap();
        assert!(matches!(entry, Entry::Tool { ref name, output: Some(_), .. } if name == "bash"));
        // A kind from a newer tamale reads as one to leave out, rather than failing the lot.
        let entry: Entry = serde_json::from_str(r#"{"kind":"not_yet_known"}"#).unwrap();
        assert_eq!(entry, Entry::Unknown);
    }

    #[test]
    fn a_factory_in_the_kitchen_counts_its_tickets_and_an_older_kitchen_still_reads() {
        let ticket = |status: &str| Ticket {
            status: status.into(),
            ..Ticket::default()
        };
        let board = Factory {
            tickets: ["working", "working", "review", "backlog", "done", "odd"]
                .map(ticket)
                .to_vec(),
            ..Factory::default()
        };
        let counts = KitchenFactory::of(&board);
        assert_eq!(counts.line(), "2 working · 1 review · 1 backlog · 1 done");
        assert_eq!(KitchenFactory::default().line(), "no tickets");
        let session = KitchenSession {
            state: "idle".into(),
            factory: Some(counts),
            ..KitchenSession::default()
        };
        assert!(session.needs_user());
        let plain: KitchenSession = serde_json::from_str(r#"{"id":"a1","state":"idle"}"#).unwrap();
        assert!(plain.factory.is_none() && !plain.needs_user());
        assert!(!serde_json::to_string(&plain).unwrap().contains("factory"));
    }

    #[test]
    fn questions_read_in_either_spelling_and_answers_leave_out_what_wasnt_typed() {
        let q: Questions = serde_json::from_str(
            r#"{"description":"d","questions":[{"question":"q","options":[{"label":"a"}],"multiSelect":true}]}"#,
        )
        .unwrap();
        assert!(q.questions[0].multi_select);
        assert_eq!(q.questions[0].options[0].description, "");
        assert!(serde_json::from_str::<Question>(r#"{"header":"no question"}"#).is_err());

        let picked = Answer {
            chosen: vec!["a".into()],
            other: None,
        };
        assert_eq!(
            serde_json::to_string(&picked).unwrap(),
            r#"{"chosen":["a"]}"#
        );
        assert!(!picked.is_empty());
        let blank: Answer = serde_json::from_str(r#"{"other":"  "}"#).unwrap();
        assert!(blank.is_empty());
    }
}
