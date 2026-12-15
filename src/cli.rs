//! Command-line parsing. Persistent defaults belong in `config`, not here.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::agent::{Effort, Thinking};
use crate::config::Settings;

#[cfg(test)]
mod tests;

pub const HELP: &str = "usage: tamale [--backend <kind>] [--add-dir <path>] [--config <path>] [--model <id>] [--effort <level>] [--thinking <mode>] [-c | -r] [--foreground] [--remote] [-p <prompt> [--yes]]
       tamale chef [off]
       tamale factory
       tamale prs
       tamale dev
       tamale ls [--json] | attach [<id>] | kill <id>
       tamale web <id> | web new [--remote] | web factory [<id>] | web prs [<id>] | web standby
       tamale standby [off]
       tamale tickets add < tickets.json | tickets list [<status>] | tickets show <id>
       tamale tickets edit <id> < fields.json | tickets rm <id>
       tamale --local [<address>]
       tamale update

chef              Talk to the tamale chef, which looks after all your sessions, on every
                  machine with your hub key (or go back to it if it's running).
chef off          Stop the chef, wherever it runs (it stays saved).
factory           Run the tamale factory: a board of tickets and the devs that work them
                  (or go back to it if it's running).
prs               Open your pull requests: an inbox of the ones on GitHub that have to do
                  with you, each with its change to read and a reviewer to ask about it.
                  It reads through the gh CLI and never writes to GitHub.
dev               Start a dev here: a session that takes a ticket, has a worker do it in a
                  git worktree, and ships it on your go.
ls                List the sessions running in the background.
attach [<id>]     Go back to a session running in the background.
kill <id>         End a session running in the background.
web <id>          Serve a background session's web page and print its address.
web new           Start a session in the background here and print its page's address.
                  With --remote it's on your hub from the start.
web factory       Print the factory's page's address, starting the factory if it isn't
                  running: on session <id>'s backend, given one.
web prs           The same for your pull requests.
standby           Keep this machine on your hub (TAMALE_HUB_KEY) so that your other
                  machines can start sessions and the factory here, whether or not any
                  session is running: starts the standby if it isn't running. The desktop
                  app does this itself while it's open (`web standby`); on a machine
                  without the app, run it at login.
standby off       Stop the standby.
tickets add       Write tickets onto this machine's factory board: a JSON array of them on
                  stdin (title, details, acceptance, ship_plan, repos, project, effort), or
                  {\"tickets\": [...], \"status\": \"ready\"}. \"skip_review\": true on one
                  has it ship as soon as its dev is done, without waiting for your go.
tickets list      List the board's tickets, or those in <status> (trash lists the trash).
tickets show <id> Print one ticket in full, with whether it waits for your review and
                  the dev's review once it's up.
tickets edit <id> Change a ticket: a JSON object on stdin with the fields to replace,
                  \"status\" (backlog, ready or done) to move it, and \"skip_review\"
                  (true or false) for whether it ships without your review.
tickets rm <id>   Move a ticket to the board's trash, where it stays 30 days.
update            Install the latest release of tamale, if this one is older. On a Mac
                  it brings Tamale.app up to date as well, when the app is installed.

-b, --backend      api (ANTHROPIC_API_KEY), claude-code (your Claude Code sign-in),
                   codex (your Codex sign-in), antigravity (your Antigravity sign-in),
                   or an OpenAI-compatible provider with its own key: deepseek, kimi, gemini, openrouter, xai, groq, mistral, zai,
                   openai, ollama, or one you add under [backend.providers].
--add-dir <path>   Include another directory in the agent's scope (repeatable).
--config <path>    Add a TOML settings file after user and project settings.
-m, --model <id>  Model ID (Anthropic, a Codex or Antigravity model on those, or the
                  provider's).
-e, --effort      low, medium, high, xhigh, max, or default (API decides).
--thinking        adaptive (on) or off.
-c, --continue    Go back to the most recent session in this directory, running or saved.
-r, --resume      Pick a saved session to resume.
--foreground      Run the session in this terminal's process, so it can't detach.
--remote          Put the session on your hub from the start (TAMALE_HUB_KEY), as /remote
                  does later, so your other machines can open it.
--local           Open the desktop app: the web UI in a window of its own, your sessions in
                  a list beside the one showing. From tamale's source it's built first, so
                  `cargo run --release -- --local` is all it takes. An address /web printed
                  opens that session.
-p, --print       Run one prompt non-interactively and exit.
-y, --yes         With -p, run tool calls that would otherwise need approval.
-V, --version     Print tamale's version.
-h, --help        Show this help.

Settings: built-in defaults < ~/.config/tamale/config.toml < project tamale.toml
          < --config < TAMALE_* environment variables < CLI flags.
The api backend requires ANTHROPIC_API_KEY (without it, tamale asks which backend to use);
claude-code requires the `claude` CLI,
codex the `codex` CLI and antigravity the `agy` CLI (tamale offers to sign in when they aren't). See config/default.toml for all settings.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    Latest,
    Pick,
}

/// Which session's page `tamale web` gives the address of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Web {
    /// A running one, by its id.
    Session(u32),
    /// A new one, started in the background here; `remote`, reachable through the hub
    /// from the start (`--remote`).
    New { remote: bool },
    /// The machine's factory, started if it isn't running: by this session, given one,
    /// so that it runs on that session's backend.
    Factory(Option<u32>),
    /// The same for the machine's pull requests.
    Prs(Option<u32>),
    /// Not a page at all: the machine's standby, started if it isn't running. It's under
    /// `web` with the rest of what the desktop app runs.
    Standby,
}

/// A subcommand, which works on sessions running in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `ls`, as JSON with `--json` (for the desktop app).
    List {
        json: bool,
    },
    Attach(Option<u32>),
    Kill(u32),
    /// `web <id>`, `web new` or `web factory [<id>]`: the address of a session's web page.
    Web(Web),
    /// Install the latest release (see `update`).
    Update,
    /// `tickets …`: this machine's factory board, for a script (see `tickets`).
    Tickets(Tickets),
    /// `standby`: starts this machine's standby if it isn't running; `standby off` stops it.
    Standby {
        off: bool,
    },
}

/// What `tamale tickets` does to this machine's board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tickets {
    /// Write the tickets on stdin.
    Add,
    /// List the tickets, or those in a status.
    List(Option<String>),
    /// Print one in full.
    Show(String),
    /// Change one, by the fields on stdin.
    Edit(String),
    /// Move one to the trash.
    Remove(String),
}

#[derive(Default, Debug)]
pub struct Cli {
    pub command: Option<Command>,
    /// Keep the session in this process instead of starting a server for it.
    pub foreground: bool,
    /// Be the server a client started (see `background`).
    pub server: bool,
    /// Be a worker, on the job in this directory (see `worker`).
    pub worker: Option<PathBuf>,
    /// Open the desktop app instead of a session (see `desktop`), with these arguments,
    /// which are its own.
    pub local: Option<Vec<String>>,
    pub additional_dirs: Vec<PathBuf>,
    pub config: Option<PathBuf>,
    pub print_prompt: Option<String>,
    pub resume: Option<Resume>,
    /// Go on with this saved session: how a factory starts a dev again where it left off.
    pub session: Option<String>,
    /// Be (or go back to) the tamale chef rather than a session in a project.
    pub chef: bool,
    /// `tamale chef off`: stop the chef, wherever it runs.
    pub chef_off: bool,
    /// Be (or go back to) the tamale factory, which hands tickets to devs.
    pub factory: bool,
    /// Be (or go back to) this machine's pull requests (see `prs`).
    pub prs: bool,
    /// Be a dev, which takes tickets and sees them through.
    pub dev: bool,
    /// Be this machine's standby (`--standby`, which `tamale standby` starts a server
    /// with): on the hub from the start, to be asked for sessions, and never one itself.
    pub standby: bool,
    /// Be reachable through the hub from the start, as `/remote` makes a session later:
    /// what a session started from another machine is, and a worker whose session is.
    pub remote: bool,
    /// Approve every call that would prompt in `-p` mode (deny rules still apply).
    pub yes: bool,
    pub help: bool,
    pub version: bool,
    backend: Option<String>,
    model: Option<String>,
    // Outer None means no flag; Some(None) explicitly resets the API default.
    effort: Option<Option<Effort>>,
    thinking: Option<Thinking>,
}

impl Cli {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut args = args.into_iter().peekable();
        let mut cli = Self { ..Self::default() };
        let session_id = |arg: &str| {
            arg.parse::<u32>()
                .with_context(|| format!("{arg:?} isn't a session id; `tamale ls` lists them"))
        };
        match args.peek().map(String::as_str) {
            Some("ls" | "list") => {
                args.next();
                let json = args.next_if(|a| a == "--json").is_some();
                cli.command = Some(Command::List { json });
            }
            Some("attach") => {
                args.next();
                let id = args.next().map(|id| session_id(&id)).transpose()?;
                cli.command = Some(Command::Attach(id));
            }
            Some("kill") => {
                args.next();
                let id = args.next().context("kill needs a session id")?;
                cli.command = Some(Command::Kill(session_id(&id)?));
            }
            Some("web") => {
                args.next();
                let target = args.next().context(
                    "web needs a session id (`tamale ls` lists them), new, factory, prs or standby",
                )?;
                let web = match target.as_str() {
                    "new" => Web::New {
                        remote: args.next_if(|arg| arg == "--remote").is_some(),
                    },
                    "factory" => {
                        let from = args.next_if(|arg| arg.parse::<u32>().is_ok());
                        Web::Factory(from.and_then(|id| id.parse().ok()))
                    }
                    "prs" => {
                        let from = args.next_if(|arg| arg.parse::<u32>().is_ok());
                        Web::Prs(from.and_then(|id| id.parse().ok()))
                    }
                    "standby" => Web::Standby,
                    id => Web::Session(session_id(id)?),
                };
                cli.command = Some(Command::Web(web));
            }
            Some("tickets" | "ticket") => {
                args.next();
                let what = args.next();
                let mut id = || {
                    let what = what.as_deref().unwrap_or_default();
                    args.next()
                        .with_context(|| format!("tickets {what} needs a ticket's id, like T-3"))
                };
                let tickets = match what.as_deref() {
                    Some("add" | "new") => Tickets::Add,
                    Some("list" | "ls") => Tickets::List(args.next_if(|arg| !arg.starts_with('-'))),
                    Some("show" | "read") => Tickets::Show(id()?),
                    Some("edit") => Tickets::Edit(id()?),
                    Some("rm" | "remove" | "delete") => Tickets::Remove(id()?),
                    _ => bail!(
                        "tickets needs add, list, show, edit or rm: `tamale tickets add < tickets.json`"
                    ),
                };
                cli.command = Some(Command::Tickets(tickets));
            }
            Some("update" | "upgrade") => {
                args.next();
                cli.command = Some(Command::Update);
            }
            Some("standby") => {
                args.next();
                let off = args.next_if(|arg| arg == "off" || arg == "stop").is_some();
                cli.command = Some(Command::Standby { off });
            }
            Some("chef") => {
                args.next();
                if matches!(args.peek().map(String::as_str), Some("off" | "stop")) {
                    args.next();
                    cli.chef_off = true;
                } else {
                    cli.chef = true;
                }
            }
            Some("factory") => {
                args.next();
                cli.factory = true;
            }
            Some("prs" | "pr") => {
                args.next();
                cli.prs = true;
            }
            Some("dev") => {
                args.next();
                cli.dev = true;
            }
            _ => {}
        }
        if cli.command.is_some()
            && let Some(extra) = args.next()
        {
            bail!("unexpected argument: {extra}");
        }
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--add-dir" => cli
                    .additional_dirs
                    .push(args.next().context("--add-dir needs a path")?.into()),
                "--config" => {
                    cli.config = Some(args.next().context("--config needs a path")?.into())
                }
                "-b" | "--backend" => {
                    cli.backend = Some(args.next().context("--backend needs a value")?)
                }
                "-m" | "--model" => cli.model = Some(args.next().context("--model needs a value")?),
                "-e" | "--effort" => {
                    cli.effort = Some(Effort::parse_setting(
                        &args.next().context("--effort needs a value")?,
                    )?)
                }
                "--thinking" => {
                    cli.thinking = Some(Thinking::parse_setting(
                        &args.next().context("--thinking needs a value")?,
                    )?)
                }
                "-y" | "--yes" => cli.yes = true,
                "--foreground" => cli.foreground = true,
                // Whatever follows is the app's.
                "--local" => cli.local = Some(args.by_ref().collect()),
                "--server" => cli.server = true,
                "--remote" => cli.remote = true,
                "--standby" => cli.standby = true,
                "--worker" => {
                    cli.worker = Some(args.next().context("--worker needs a directory")?.into())
                }
                "--session" => cli.session = Some(args.next().context("--session needs an id")?),
                "-c" | "--continue" => cli.resume = Some(Resume::Latest),
                "-r" | "--resume" => cli.resume = Some(Resume::Pick),
                "-p" | "--print" => {
                    cli.print_prompt = Some(args.next().context("--print needs a prompt")?)
                }
                "-V" | "--version" => {
                    cli.version = true;
                    return Ok(cli);
                }
                "-h" | "--help" => {
                    cli.help = true;
                    return Ok(cli);
                }
                other => bail!("unknown argument: {other}"),
            }
        }
        Ok(cli)
    }

    pub fn apply(&self, settings: &mut Settings) -> Result<()> {
        if let Some(backend) = &self.backend {
            settings.backend.select(backend).context("--backend")?;
        }
        if let Some(model) = &self.model {
            settings.model.name = model.clone();
        }
        if let Some(effort) = self.effort {
            settings.model.effort = effort;
        }
        if let Some(thinking) = self.thinking {
            settings.model.thinking = thinking;
        }
        Ok(())
    }
}
