//! The client's side: `tamale attach` and friends. Paints the frames a server sends and
//! forwards input, and knows nothing of what's going on in the session.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, EventStream};
use crossterm::execute;
use futures::StreamExt;
use ratatui::backend::Backend;
use tamale_browser_protocol::Frame;
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::mpsc;

use super::{
    Bye, LoginCommand, PROTOCOL, Status, ToClient, ToServer, list, log_path, read_message,
    socket_path, write_message,
};
use crate::cli::{Cli, Command, Resume, Web};
use crate::screen::{install_panic_hook, resume_terminal, suspend_terminal};

/// How long a new server gets to start listening.
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// How long `tamale kill` waits for a session to save and exit.
const KILL_TIMEOUT: Duration = Duration::from_secs(10);

/// How much of a dead server's log to show.
const LOG_LINES: usize = 20;

/// `tamale ls`, `attach`, `kill` and `web`.
pub async fn run_command(command: &Command) -> Result<()> {
    match command {
        // Everything that's running, the standby among them and marked: the desktop app
        // reads this, and keeps the standby going.
        Command::List { json: true } => {
            println!("{}", serde_json::to_string(&super::list_all())?);
            Ok(())
        }
        Command::Web(Web::Standby) | Command::Standby { off: false } => standby().await,
        Command::Standby { off: true } => match super::running_standby() {
            Some(id) => {
                stop(id).await?;
                println!("Stopped the standby. `tamale standby` starts it again.");
                Ok(())
            }
            None => {
                println!("No standby is running.");
                Ok(())
            }
        },
        Command::Web(web) => {
            let id = match web {
                Web::Session(id) => *id,
                // Answered above: it has no page to give the address of.
                Web::Standby => bail!("tamale web standby runs on its own"),
                Web::New { remote: false } => start_server(std::iter::empty::<&str>()).await?,
                Web::New { remote: true } => {
                    // Said here, where whoever asked reads it, and not in a session
                    // nobody is looking at yet.
                    if std::env::var("TAMALE_HUB_KEY").map_or(true, |key| key.trim().is_empty()) {
                        bail!(
                            "A session on your hub needs a hub key: set TAMALE_HUB_KEY (one is made on the hub's site)."
                        );
                    }
                    start_server(["--remote"]).await?
                }
                // There's one to a machine: the one running, or a new one, which a session
                // asked to start it starts on its own backend.
                Web::Factory(from) => match super::running_factory() {
                    Some(id) => id,
                    None => match started_by(*from, ToServer::Factory).await? {
                        Some(id) => id,
                        None => start_factory(["factory"], &[]).await?,
                    },
                },
                // And so it is with its pull requests.
                Web::Prs(from) => match super::running_prs() {
                    Some(id) => id,
                    None => match started_by(*from, ToServer::Prs).await? {
                        Some(id) => id,
                        None => start_prs(["prs"], &[]).await?,
                    },
                },
            };
            println!("{}", web_address(id).await?);
            Ok(())
        }
        Command::List { json: false } => {
            let servers = list();
            if servers.is_empty() {
                println!("No sessions are running in the background.");
            } else {
                print_servers(&servers);
            }
            Ok(())
        }
        Command::Attach(Some(id)) => attach(*id).await,
        Command::Attach(None) => {
            let servers = nearest_servers();
            let id = match servers.as_slice() {
                [] => bail!("No sessions are running in the background."),
                [only] => only.id,
                several => match choose(several)? {
                    Some(id) => id,
                    None => return Ok(()),
                },
            };
            attach(id).await
        }
        Command::Update => crate::update::run().await,
        // Run before any of these (see `main`).
        Command::Tickets(_) => bail!("tamale tickets runs on its own"),
        Command::Kill(id) => {
            stop(*id).await?;
            println!("Ended session {id}. `tamale --continue` can pick it back up.");
            Ok(())
        }
    }
}

/// `tamale standby`, and `tamale web standby` as the desktop app runs it: makes sure this
/// machine's standby is running, starting it if it isn't. It's a background session in
/// your home directory that's on your hub from the start and in no list of sessions: what
/// your other machines ask for a session here, or the factory, when nothing else of this
/// machine's is connected to ask. There's one to a machine, so asking again finds it,
/// unless it was started by an older tamale than this: it would go on answering as that
/// one, so it's ended and a new one takes its place.
async fn standby() -> Result<()> {
    let running = super::running_standby();
    let old = running.filter(|id| {
        super::status_of(*id).is_some_and(|status| crate::update::outdated(&status.version))
    });
    if let Some(id) = running.filter(|_| old.is_none()) {
        println!("The standby is already running here (session {id}).");
        return Ok(());
    }
    // Said here, where whoever asked reads it: nobody looks at a standby.
    let key = std::env::var("TAMALE_HUB_KEY").unwrap_or_default();
    if key.trim().is_empty() {
        bail!(
            "A standby needs a hub key: set TAMALE_HUB_KEY (one is made on the hub's site). It's how your other machines reach this one."
        );
    }
    if tamale_hub_protocol::decode_key(key.trim()).is_none() {
        bail!("TAMALE_HUB_KEY isn't a key (thk_…): the standby can't connect with it.");
    }
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|home| home.is_dir());
    // Only now that a new one can be started.
    if let Some(old) = old {
        stop(old).await?;
    }
    let id = start_only(["--standby"], home.as_deref(), &[], super::running_standby).await?;
    println!(
        "Started the standby (session {id}): your other machines can start sessions on {} now. `tamale standby off` stops it.",
        crate::web::hostname()
    );
    Ok(())
}

/// The running session `--continue` attaches to instead of starting one: the latest from
/// this directory.
pub fn session_to_rejoin(cli: &Cli) -> Result<Option<u32>> {
    // There's one chef: `tamale chef` goes back to it wherever it was started. The same
    // goes for the factory, and for the machine's pull requests.
    if cli.chef {
        return Ok(super::running_chef());
    }
    if cli.factory {
        return Ok(super::running_factory());
    }
    if cli.prs {
        return Ok(super::running_prs());
    }
    if cli.resume != Some(Resume::Latest) {
        return Ok(None);
    }
    let cwd = crate::workspace::Workspace::current()?.cwd;
    Ok(list().into_iter().find(|s| s.cwd == cwd).map(|s| s.id))
}

/// The servers in this directory, or if there are none, all of them.
fn nearest_servers() -> Vec<Status> {
    let servers = list();
    let cwd = crate::workspace::Workspace::current().map(|w| w.cwd);
    let here: Vec<Status> = servers
        .iter()
        .filter(|s| cwd.as_ref().is_ok_and(|cwd| s.cwd == *cwd))
        .cloned()
        .collect();
    if here.is_empty() { servers } else { here }
}

fn print_servers(servers: &[Status]) {
    for line in server_lines(servers) {
        println!("{line}");
    }
}

pub(super) fn server_lines(servers: &[Status]) -> Vec<String> {
    servers
        .iter()
        .map(|s| {
            let attached = if s.attached { ", attached" } else { "" };
            let title = if s.title.is_empty() {
                "(new session)"
            } else {
                &s.title
            };
            let line = format!(
                "  {:<7} {} ({}{attached})  {}\n          {title}",
                s.id,
                s.state.label(),
                crate::session::ago(s.since),
                s.cwd.display(),
            );
            crate::secure::printable(&line).into_owned()
        })
        .collect()
}

/// Asks which of these to attach to; `None` means cancel.
fn choose(servers: &[Status]) -> Result<Option<u32>> {
    let count = servers.len();
    if count == 1 {
        println!("A session is still open:\n");
    } else {
        println!("{count} sessions are still open:\n");
    }
    print_servers(servers);
    println!();
    if count == 1 {
        print!("Enter to attach, n to cancel: ");
    } else {
        print!(
            "Session id to attach to (Enter for {}), n to cancel: ",
            servers[0].id
        );
    }
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(parse_choice(answer.trim(), servers))
}

fn parse_choice(answer: &str, servers: &[Status]) -> Option<u32> {
    if answer.is_empty() || answer.eq_ignore_ascii_case("y") {
        return servers.first().map(|s| s.id);
    }
    let id: u32 = answer.parse().ok()?;
    servers.iter().find(|s| s.id == id).map(|s| s.id)
}

/// Ends a session and waits for it to go.
pub async fn stop(id: u32) -> Result<()> {
    let path = socket_path(&super::dir()?, id);
    let mut stream = UnixStream::connect(&path)
        .await
        .map_err(|_| anyhow::anyhow!("No running session {id}; `tamale ls` lists them."))?;
    write_message(&mut stream, &ToServer::Quit).await?;
    // The connection stays open until the server exits.
    let wait = async {
        let _ = read_message::<ToClient>(&mut stream).await;
    };
    if tokio::time::timeout(KILL_TIMEOUT, wait).await.is_err() {
        bail!("Session {id} hasn't exited yet.");
    }
    Ok(())
}

/// Asks session `id` to serve its web page, if it isn't already, for the page's address.
pub async fn web_address(id: u32) -> Result<String> {
    let path = socket_path(&super::dir()?, id);
    let mut stream = UnixStream::connect(&path)
        .await
        .map_err(|_| anyhow::anyhow!("No running session {id}; `tamale ls` lists them."))?;
    write_message(&mut stream, &ToServer::Web).await?;
    match read_message::<ToClient>(&mut stream).await {
        Ok(Some(ToClient::Web(url))) => Ok(url),
        Ok(Some(ToClient::Refused(why))) => bail!(why),
        _ => bail!(
            "Session {id} was started by an older tamale, which can't serve its page this way. \
             Type /web in it instead."
        ),
    }
}

/// Asks session `from` to start the factory or the pull requests (`what`), which then run
/// on that session's backend, and gives their session's id. `None` with no session to ask, or one that can't be asked:
/// it has ended, or it's an older tamale, which doesn't know the question.
async fn started_by(from: Option<u32>, what: ToServer) -> Result<Option<u32>> {
    let Some(from) = from else { return Ok(None) };
    let path = socket_path(&super::dir()?, from);
    let Ok(mut stream) = UnixStream::connect(&path).await else {
        return Ok(None);
    };
    write_message(&mut stream, &what).await?;
    match read_message::<ToClient>(&mut stream).await {
        Ok(Some(ToClient::Started(factory))) => Ok(Some(factory)),
        Ok(Some(ToClient::Refused(why))) => bail!(why),
        _ => Ok(None),
    }
}

/// Starts a server with this command line's arguments and attaches to it. A chef or a
/// factory (`kind`) is the machine's only one.
pub async fn start_and_attach(kind: super::Kind) -> Result<()> {
    let args = std::env::args_os().skip(1);
    let id = if kind.chef {
        start_chef(args).await?
    } else if kind.factory {
        start_factory(args, &[]).await?
    } else if kind.prs {
        start_prs(args, &[]).await?
    } else {
        start_server(args).await?
    };
    attach(id).await
}

/// Starts a chef with `args`, or finds the one that started alongside it: a machine has
/// one (see [`super::hold_chef_lock`]), and the other gives way.
pub async fn start_chef<I, S>(args: I) -> Result<u32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    start_only(args, None, &[], super::running_chef).await
}

/// The same for the factory (see [`super::hold_factory_lock`]), with `envs` set: what
/// gives it the backend of the session that starts it (see `factory::backend_args`).
pub async fn start_factory<I, S>(args: I, envs: &[(&str, std::ffi::OsString)]) -> Result<u32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    start_only(args, None, envs, super::running_factory).await
}

/// And for the machine's pull requests (see [`super::hold_prs_lock`]).
pub async fn start_prs<I, S>(args: I, envs: &[(&str, std::ffi::OsString)]) -> Result<u32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    start_only(args, None, envs, super::running_prs).await
}

/// Starts a server (in `cwd`, or this directory) that's to be the machine's only one of
/// its kind, or finds the one `running` that started alongside it and got there first.
async fn start_only<I, S>(
    args: I,
    cwd: Option<&std::path::Path>,
    envs: &[(&str, std::ffi::OsString)],
    running: fn() -> Option<u32>,
) -> Result<u32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let failed = match start_server_in(args, cwd, envs).await {
        Ok(id) => return Ok(id),
        Err(e) => e,
    };
    // The one that got the lock may not be listening yet.
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Some(id) = running() {
            return Ok(id);
        }
        if Instant::now() > deadline {
            return Err(failed);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Starts a server with `args` (in this directory) and returns its id once it's listening.
pub async fn start_server<I, S>(args: I) -> Result<u32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    start_server_in(args, None, &[]).await
}

/// [`start_server`] in directory `cwd` (or this one), with `envs` set.
pub async fn start_server_in<I, S>(
    args: I,
    cwd: Option<&std::path::Path>,
    envs: &[(&str, std::ffi::OsString)],
) -> Result<u32>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let dir = super::dir()?;
    let exe = std::env::current_exe().context("couldn't find tamale's executable")?;
    let mut command = std::process::Command::new(exe);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.envs(envs.iter().map(|(k, v)| (k, v)));
    command
        .args(args)
        .arg("--server")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // In a session of its own, it doesn't get the terminal's hangup when that closes.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().context("couldn't start tamale's server")?;
    let id = child.id();
    let path = socket_path(&dir, id);
    let deadline = Instant::now() + START_TIMEOUT;
    while UnixStream::connect(&path).await.is_err() {
        if child.try_wait()?.is_some() {
            bail!("tamale's server didn't start.{}", log_tail(id));
        }
        if Instant::now() > deadline {
            bail!("tamale's server didn't start in time.{}", log_tail(id));
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(id)
}

/// The end of a server's log, as text to add to a message.
pub(crate) fn log_tail(id: u32) -> String {
    let Some(log) = super::dir()
        .ok()
        .and_then(|dir| std::fs::read_to_string(log_path(&dir, id)).ok())
    else {
        return String::new();
    };
    let lines: Vec<&str> = log.lines().collect();
    let tail = lines[lines.len().saturating_sub(LOG_LINES)..].join("\n");
    if tail.trim().is_empty() {
        String::new()
    } else {
        format!("\n\n{tail}")
    }
}

/// Why the client stopped.
enum Ending {
    Bye(Bye),
    Refused(String),
    /// The connection ended without a goodbye: the server died.
    Lost,
}

/// A connection to a server that has been told about this terminal.
struct Connection {
    writer: OwnedWriteHalf,
    messages: mpsc::UnboundedReceiver<ToClient>,
}

async fn connect(id: u32) -> Result<Connection> {
    let path = socket_path(&super::dir()?, id);
    let stream = UnixStream::connect(&path)
        .await
        .map_err(|_| anyhow::anyhow!("No running session {id}; `tamale ls` lists them."))?;
    let (mut reader, mut writer) = stream.into_split();
    let (cols, rows) = crossterm::terminal::size().context("couldn't read the terminal's size")?;
    let hello = ToServer::Hello {
        protocol: PROTOCOL,
        cols,
        rows,
    };
    write_message(&mut writer, &hello).await?;
    let (tx, messages) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(Some(message)) = read_message::<ToClient>(&mut reader).await {
            if tx.send(message).is_err() {
                return;
            }
        }
    });
    Ok(Connection { writer, messages })
}

/// Attaches this terminal to a running server until it's detached or the session ends.
pub async fn attach(mut id: u32) -> Result<()> {
    let mut connection = connect(id).await?;

    install_panic_hook();
    let mut terminal = resume_terminal(false)?;
    terminal.clear()?;
    // Going to another session keeps the terminal, so the screen just changes.
    let ending = loop {
        match session(&mut terminal, &mut connection).await {
            Ok(Ending::Bye(Bye::Switch(to))) => {
                match connect(to).await.and_then(|new| {
                    terminal.clear()?;
                    Ok(new)
                }) {
                    Ok(new) => {
                        connection = new;
                        id = to;
                    }
                    Err(e) => break Err(e),
                }
            }
            other => break other,
        }
    };
    suspend_terminal();

    match ending? {
        Ending::Bye(Bye::Detached) => {
            println!("Detached; the session keeps running. Back to it: tamale attach {id}");
        }
        Ending::Bye(Bye::Replaced) => println!("Session {id} was attached from another terminal."),
        Ending::Bye(Bye::Exited(None) | Bye::Switch(_)) => {}
        Ending::Bye(Bye::Exited(Some(error))) => bail!("{error}"),
        Ending::Refused(message) => bail!("{message}"),
        Ending::Lost => bail!("Session {id} stopped unexpectedly.{}", log_tail(id)),
    }
    Ok(())
}

async fn session(
    terminal: &mut ratatui::DefaultTerminal,
    connection: &mut Connection,
) -> Result<Ending> {
    let Connection { writer, messages } = connection;
    let mut events = EventStream::new();
    let mut mouse = false;
    loop {
        tokio::select! {
            event = events.next() => {
                let Some(event) = event else { continue };
                let message = match event? {
                    Event::Resize(cols, rows) => ToServer::Resize { cols, rows },
                    event => ToServer::Input(event),
                };
                if write_message(writer, &message).await.is_err() {
                    return Ok(Ending::Lost);
                }
            }
            message = messages.recv() => match message {
                None => return Ok(Ending::Lost),
                Some(ToClient::Frame(frame)) => paint(terminal, frame)?,
                Some(ToClient::Mouse(on)) => {
                    mouse = on;
                    if on {
                        execute!(std::io::stdout(), EnableMouseCapture)?;
                    } else {
                        execute!(std::io::stdout(), DisableMouseCapture)?;
                    }
                }
                Some(ToClient::Login(command)) => {
                    // The sign-in needs the keyboard to itself.
                    drop(events);
                    suspend_terminal();
                    let (success, status) = run_login(command).await;
                    *terminal = resume_terminal(mouse)?;
                    terminal.clear()?;
                    events = EventStream::new();
                    let done = ToServer::LoginDone { success, status };
                    if write_message(writer, &done).await.is_err() {
                        return Ok(Ending::Lost);
                    }
                }
                Some(ToClient::Bye(bye)) => return Ok(Ending::Bye(bye)),
                Some(ToClient::Refused(message)) => return Ok(Ending::Refused(message)),
                Some(ToClient::Web(_) | ToClient::Started(_)) => {}
            },
        }
    }
}

fn paint(terminal: &mut ratatui::DefaultTerminal, frame: Frame) -> Result<()> {
    let backend = terminal.backend_mut();
    if frame.clear {
        Backend::clear(backend)?;
    }
    let cells: Vec<_> = frame
        .cells
        .iter()
        .map(|cell| (cell.x, cell.y, cell.to_cell()))
        .collect();
    backend.draw(cells.iter().map(|(x, y, cell)| (*x, *y, cell)))?;
    match frame.cursor {
        Some(position) => {
            backend.set_cursor_position(position)?;
            backend.show_cursor()?;
        }
        None => backend.hide_cursor()?,
    }
    Backend::flush(backend)?;
    Ok(())
}

async fn run_login(login: LoginCommand) -> (bool, String) {
    let mut command = tokio::process::Command::new(&login.program);
    command.args(&login.args);
    for (name, value) in &login.envs {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return (false, format!("couldn't run {}: {e}", login.program)),
    };
    // Ctrl+C is meant for the sign-in, which shares this process group.
    loop {
        tokio::select! {
            status = child.wait() => {
                return match status {
                    Ok(status) => (status.success(), status.to_string()),
                    Err(e) => (false, e.to_string()),
                };
            }
            _ = tokio::signal::ctrl_c() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::State;

    #[test]
    fn the_session_list_shows_escape_sequences_as_text() {
        let lines = server_lines(&[Status {
            id: 7,
            cwd: "/tmp/\u{1b}[2Jrepo".into(),
            session_id: "s".into(),
            title: "hi\u{1b}]52;c;aGk=\u{7}".into(),
            state: State::Idle,
            attached: false,
            since: 0,
            sid: String::new(),
            chef: false,
            dev: false,
            factory: false,
            prs: false,
            worker: false,
            note: String::new(),
            needs: false,
            parent: String::new(),
            standby: false,
            version: String::new(),
        }]);
        assert!(
            !lines[0].contains('\u{1b}') && !lines[0].contains('\u{7}'),
            "{:?}",
            lines[0]
        );
        assert!(
            lines[0].contains("/tmp/[2Jrepo") && lines[0].contains("hi]52;c;aGk="),
            "{:?}",
            lines[0]
        );
    }
}
