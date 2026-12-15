//! Sessions that outlive their terminal, like a small `dtach`.
//!
//! `tamale` starts a server, itself run again with `--server` in a session of its own, and
//! attaches to it over a Unix socket. The server owns the conversation, the agent and the
//! tools, and draws the TUI to a [`crate::browser::FrameBackend`]; the client only paints
//! frames and forwards input. So leaving the client leaves the work running, and
//! `tamale attach` picks it up again. One client is attached at a time.
//!
//! Each server keeps three files in [`dir`], named after its pid: `<id>.sock`, `<id>.json`
//! (its [`Status`], for `tamale ls` and the like) and `<id>.log` (its stderr, which the
//! client shows if the server dies). A server that's gone is noticed by nothing listening
//! on its socket, and swept up by [`list`].

pub mod client;
mod server;
#[cfg(test)]
mod tests;

use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tamale_browser_protocol::{self as protocol, Frame};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub use server::{FactoryReply, Host, HostEvent, WebReply, redirect_stderr};

/// Bump when the messages below (or `Frame`, or crossterm's `Event`) change, so a client
/// and a server from different builds refuse each other instead of misreading bytes.
const PROTOCOL: u32 = 2;

/// Largest message read from the socket.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// From client to server. `Hello` and `Quit` stay the first two variants, so they read the
/// same across protocol versions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToServer {
    /// The first message of an attaching client, with its terminal's size.
    Hello {
        protocol: u32,
        cols: u16,
        rows: u16,
    },
    /// Ends the session, attached or not (`tamale kill`).
    Quit,
    Resize {
        cols: u16,
        rows: u16,
    },
    Input(crossterm::event::Event),
    /// How a [`ToClient::Login`] went.
    LoginDone {
        success: bool,
        status: String,
    },
    /// Instead of `Hello`: asks the session to serve its web page, if it isn't already, and
    /// answer with the page's address ([`ToClient::Web`]), for `tamale web` and the desktop
    /// app. The session's terminal, if one is attached, goes on as it was.
    Web,
    /// Instead of `Hello`: asks the session to start this machine's factory, as `/factory`
    /// typed in it would, and answer with the factory's id ([`ToClient::Started`]). The
    /// factory then runs on that session's backend: for `tamale web factory <id>`, which
    /// the desktop app runs with the session it has on screen.
    Factory,
    /// The same for this machine's pull requests, as `/prs` would, for `tamale web prs
    /// <id>`. Last, so that an older session still reads the others.
    Prs,
}

/// From server to client. `Refused` stays the first variant; see [`ToServer`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToClient {
    Refused(String),
    Frame(Frame),
    /// Turns mouse capture on or off.
    Mouse(bool),
    /// Suspends the TUI to run an interactive sign-in, which needs the real terminal.
    Login(LoginCommand),
    Bye(Bye),
    /// The answer to [`ToServer::Web`]: the page's address, with its token.
    Web(String),
    /// The answer to [`ToServer::Factory`]: the factory's id.
    Started(u32),
}

/// Why the server let a client go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Bye {
    /// The user detached; the session goes on.
    Detached,
    /// Another terminal attached; the session goes on.
    Replaced,
    /// The session ended, with an error if it failed.
    Exited(Option<String>),
    /// The user picked another session, with this id, to go to.
    Switch(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoginCommand {
    pub program: String,
    pub args: Vec<String>,
    /// Variables to set, or with `None` to remove.
    pub envs: Vec<(String, Option<String>)>,
}

/// What a server is up to, and its `<id>.json`, rewritten whenever any of that changes:
/// what `tamale ls --json` prints and the desktop app's list reads.
pub use tamale_core::local::{State, Status};

/// Where servers keep their files. Only this user can enter it, which is what guards the
/// sockets: whoever connects can drive the agent.
pub fn dir() -> Result<PathBuf> {
    let dir = crate::session::dir()
        .context("couldn't find a data directory (HOME isn't set)")?
        .join(".servers");
    ensure_private(&dir)?;
    Ok(dir)
}

/// What a server's session is besides a session in a project, as its listing says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kind {
    pub chef: bool,
    pub dev: bool,
    pub factory: bool,
    /// This machine's pull requests (`tamale prs`).
    pub prs: bool,
    pub worker: bool,
    /// This machine's standby: no session to show, but what answers when another machine
    /// asks this one to start something (see [`running_standby`]).
    pub standby: bool,
}

/// What makes a machine's chef its only one: held for as long as the chef runs, so one
/// started alongside it can't take it. Two starting at once both find no chef in
/// [`list`]; this decides which goes on.
pub fn hold_chef_lock() -> Result<std::fs::File> {
    hold_lock_in(&dir()?, "chef")
}

/// The same for a machine's factory, which is the only writer of its board.
pub fn hold_factory_lock() -> Result<std::fs::File> {
    hold_lock_in(&dir()?, "factory")
}

/// And for its pull requests: the only writer of the inbox.
pub fn hold_prs_lock() -> Result<std::fs::File> {
    hold_lock_in(&dir()?, "prs")
}

/// And for its standby: one is all it takes to be asked.
pub fn hold_standby_lock() -> Result<std::fs::File> {
    hold_lock_in(&dir()?, "standby")
}

/// Takes the lock that makes a machine's `what` (`chef`, `factory`, `prs` or `standby`) its only
/// one.
fn hold_lock_in(dir: &Path, what: &str) -> Result<std::fs::File> {
    let path = dir.join(format!("{what}.lock"));
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("couldn't open {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        // The standby isn't somewhere to go: asking for it again finds it running.
        Err(std::fs::TryLockError::WouldBlock) if what == "standby" => {
            bail!("a tamale standby is already running on this machine")
        }
        Err(std::fs::TryLockError::WouldBlock) if what == "prs" => {
            bail!("your pull requests are already open on this machine; `tamale prs` goes to them")
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            bail!("a tamale {what} is already running on this machine; `tamale {what}` goes to it")
        }
        Err(std::fs::TryLockError::Error(e)) => {
            Err(e).with_context(|| format!("couldn't lock {}", path.display()))
        }
    }
}

/// The chef running here, other than this process.
pub fn running_chef() -> Option<u32> {
    list()
        .into_iter()
        .find(|s| s.chef && s.id != std::process::id())
        .map(|s| s.id)
}

/// The factory running here, other than this process.
pub fn running_factory() -> Option<u32> {
    list()
        .into_iter()
        .find(|s| s.factory && s.id != std::process::id())
        .map(|s| s.id)
}

/// The session that keeps this machine's pull requests, other than this process.
pub fn running_prs() -> Option<u32> {
    list()
        .into_iter()
        .find(|s| s.prs && s.id != std::process::id())
        .map(|s| s.id)
}

/// This machine's standby, if it's running: the session it keeps on the hub so that your
/// other machines can ask it for a session or its factory whether or not anything else
/// runs here. It's in no list of sessions ([`list`] leaves it out), since it isn't one to
/// go to.
pub fn running_standby() -> Option<u32> {
    standby_among(&list_all(), std::process::id())
}

/// The standby among `servers`, other than process `me`.
fn standby_among(servers: &[Status], me: u32) -> Option<u32> {
    servers
        .iter()
        .find(|s| s.standby && s.id != me)
        .map(|s| s.id)
}

fn ensure_private(dir: &Path) -> Result<()> {
    crate::secure::private_dir(dir).with_context(|| format!("securing {}", dir.display()))
}

fn socket_path(dir: &Path, id: u32) -> PathBuf {
    dir.join(format!("{id}.sock"))
}

fn status_path(dir: &Path, id: u32) -> PathBuf {
    dir.join(format!("{id}.json"))
}

fn log_path(dir: &Path, id: u32) -> PathBuf {
    dir.join(format!("{id}.log"))
}

fn remove_files(dir: &Path, id: u32, log: bool) {
    let _ = std::fs::remove_file(socket_path(dir, id));
    let _ = std::fs::remove_file(status_path(dir, id));
    if log {
        let _ = std::fs::remove_file(log_path(dir, id));
    }
}

/// The sessions still alive, most recently active first: what `tamale ls`, `/sessions` and
/// everything else that shows or counts sessions goes by. The machine's standby isn't one
/// of them (see [`list_all`]).
pub fn list() -> Vec<Status> {
    shown(list_all())
}

/// Every server still alive, the standby among them, marked: what `tamale ls --json`
/// prints, for the desktop app, which keeps the standby running.
pub fn list_all() -> Vec<Status> {
    dir().map(|dir| list_in(&dir)).unwrap_or_default()
}

/// `servers` without the standby.
fn shown(servers: Vec<Status>) -> Vec<Status> {
    servers.into_iter().filter(|s| !s.standby).collect()
}

fn list_in(dir: &Path) -> Vec<Status> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut servers: Vec<Status> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|entry| {
            let status: Status = serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
            // A connection without a `Hello` doesn't disturb the server.
            if std::os::unix::net::UnixStream::connect(socket_path(dir, status.id)).is_ok() {
                Some(status)
            } else {
                remove_files(dir, status.id, true);
                None
            }
        })
        .collect();
    servers.sort_by(|a, b| b.since.cmp(&a.since).then(b.id.cmp(&a.id)));
    servers
}

/// Server `id`'s status while it's listening. Unlike [`list`], a dead server's files are
/// left alone, so its log can still be read.
pub fn status_of(id: u32) -> Option<Status> {
    let dir = dir().ok()?;
    let status: Status =
        serde_json::from_slice(&std::fs::read(status_path(&dir, id)).ok()?).ok()?;
    std::os::unix::net::UnixStream::connect(socket_path(&dir, id))
        .is_ok()
        .then_some(status)
}

/// The other server that has this conversation open, if any. Two writers would overwrite
/// each other's saves.
pub fn running_session(session_id: &str) -> Option<Status> {
    list_all()
        .into_iter()
        .find(|s| s.session_id == session_id && s.id != std::process::id())
}

async fn write_message<T: Serialize>(
    writer: &mut (impl AsyncWrite + Unpin),
    message: &T,
) -> io::Result<()> {
    let bytes = protocol::encode(message);
    let mut buffer = Vec::with_capacity(bytes.len() + 4);
    buffer.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    buffer.extend_from_slice(&bytes);
    writer.write_all(&buffer).await?;
    writer.flush().await
}

/// The next message, or `None` at the end of the stream. Not cancel safe.
async fn read_message<T: DeserializeOwned>(
    reader: &mut (impl AsyncRead + Unpin),
) -> io::Result<Option<T>> {
    let mut length = [0; 4];
    match reader.read_exact(&mut length).await {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too long",
        ));
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).await?;
    protocol::decode(&bytes)
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable message"))
}
