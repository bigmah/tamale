//! A CLI login that stopped working. Claude Code's sign-in runs out after some weeks
//! (`claude auth status` says when), and any login can be signed out behind tamale's back;
//! a turn then fails at once, with what the CLI says about it.
//!
//! tamale says what happened in its own words, has the user sign in again, and then asks
//! again what was asked, so the conversation carries on as if the turn had only been slow:
//!
//! - With a terminal attached, the sign-in starts there, as `/login` does.
//! - Without one (a session open only in the web UI or the desktop app), the page says so
//!   and offers to sign in: tamale runs the CLI's sign-in itself, which opens a browser on
//!   this machine, and passes on its link and the code it asks for, for someone elsewhere.
//! - A dev has nobody watching, so it waits, and picks its ticket back up by itself once the
//!   sign-in has been made again anywhere on its machine.
//!
//! Before it gets that far, a sign-in about to run out is announced, once a session.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::backends::LoginRequest;
use super::{App, AppEvent};
use crate::backend::{Backend, Kind};
use crate::session::{self, Entry};

/// How far ahead a sign-in about to run out is announced.
const WARN_AHEAD: u64 = 3 * 24 * 3600;

/// How often a dev waiting for its sign-in looks whether it has been made again.
const WATCH_EVERY: Duration = Duration::from_secs(45);

/// How long a sign-in started from the page waits for someone to finish it.
#[cfg(unix)]
const WEB_LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// What is asked of the model after a sign-in that ran out part of the way through a turn.
const CARRY_ON: &str = "The sign-in ran out while you were working, and has been made again. \
Carry on from where you stopped.";

/// What a turn was asked, kept while it runs to ask it again if the sign-in has run out.
pub(super) struct Sent {
    pub prompt: String,
    /// How long the history was once it was asked: longer since means the turn got
    /// somewhere before it failed.
    pub history: usize,
    /// The backend's own conversation before it was asked.
    pub thread: Option<String>,
}

/// The backend's sign-in was refused: what waits for it to be made again.
pub(super) struct Due {
    /// What to ask again then.
    again: Option<Sent>,
    /// Whether the sign-in is still to be started, once the failed turn is over.
    ask: bool,
    /// How the last attempt to sign in went wrong.
    error: Option<String>,
    /// Looks now and then whether the sign-in was made again elsewhere (for a dev).
    watch: Option<Stopped>,
}

/// A task that ends with what holds it.
pub(super) struct Stopped(JoinHandle<()>);

impl Drop for Stopped {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Why the sign-in is being read again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Check {
    /// A turn was just refused: to show how things stand.
    Refused,
    /// The user says they've signed in.
    Asked,
    /// A dev looking whether someone has.
    Watch,
    /// A turn is over, and the sign-in may be about to run out.
    Expiry,
}

/// A sign-in the page is taking the user through (see [`App::start_web_login`]).
pub(super) struct WebLogin {
    request: LoginRequest,
    /// Where to sign in, once the CLI has said.
    url: Option<String>,
    /// Takes the code the sign-in page gives someone who isn't at this machine.
    #[cfg_attr(not(unix), allow(dead_code))]
    codes: mpsc::UnboundedSender<String>,
    _task: Stopped,
}

/// How a sign-in started from the page is going.
pub enum WebLoginStep {
    Url(String),
    /// It ended: the login as it stands now, and whether it's signed in.
    Done(Box<Backend>, Result<(), String>),
}

impl App {
    /// A turn is about to be asked `prompt` (already in the history).
    pub(super) fn asked(&mut self, prompt: &str, thread: Option<String>) {
        self.sent = Some(Sent {
            prompt: prompt.to_string(),
            history: self.history.len(),
            thread,
        });
    }

    /// The conversation isn't what it was when something was asked (it was cleared, rewound,
    /// swapped for another): nothing is asked again.
    pub(super) fn forget_sent(&mut self) {
        self.sent = None;
        if let Some(due) = &mut self.sign_in_due {
            due.again = None;
        }
    }

    /// A turn failed because the backend's sign-in was refused, with what the CLI `said`.
    pub(super) fn on_signed_out(&mut self, said: String) {
        self.turn_failed = true;
        let again = self.sent.take();
        if let Some(sent) = &again
            && self.history.len() == sent.history
        {
            // Nothing came of it, so the CLI's own conversation is as it was before.
            self.thread = sent.thread.clone();
        }
        let what = self.lapse(&said);
        let next = if self.is_worker() {
            "Sign in again on this machine (/login in a tamale session there), then have this \
             done again."
        } else if again.is_some() {
            "Sign in again (/login), and this carries on from here."
        } else {
            "Sign in again with /login."
        };
        self.entries.push(Entry::Error(format!("{what} {next}")));
        // What was typed meanwhile would only fail too: it goes back to the input box.
        self.return_queued();
        self.sign_in_due = Some(Due {
            again,
            ask: !self.is_worker(),
            error: None,
            watch: None,
        });
        self.check_sign_in(Check::Refused);
    }

    /// What happened to the sign-in, going by when it was to run out and what the CLI said.
    fn lapse(&self, said: &str) -> String {
        let name = self.backend.kind().cli_name();
        let lower = said.to_lowercase();
        let ran_out = self
            .backend
            .sign_in_expires()
            .is_some_and(|at| at <= session::now());
        if ran_out || lower.contains("expire") {
            format!("{name}'s sign-in has expired.")
        } else if said.trim().is_empty() || lower.contains("not logged in") {
            format!("{name} isn't signed in any more.")
        } else {
            let said = said.trim().trim_end_matches('.');
            format!("{name}'s sign-in was refused ({said}).")
        }
    }

    /// The failed turn is over: starts the sign-in it needs (the event loop runs it where
    /// there's a terminal), and has a dev watch for one made elsewhere.
    pub(super) fn sign_in_after_turn(&mut self) {
        if self.is_running() {
            return;
        }
        let dev = self.is_dev();
        let tx = self.tx.clone();
        let Some(due) = &mut self.sign_in_due else {
            // All is well: say so if that's about to change.
            if !self.expiry_warned && self.expires_within(WARN_AHEAD) {
                self.check_sign_in(Check::Expiry);
            }
            return;
        };
        if dev && due.watch.is_none() {
            due.watch = Some(Stopped(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(WATCH_EVERY).await;
                    if tx.send(AppEvent::SignInWatch).is_err() {
                        break;
                    }
                }
            })));
        }
        if std::mem::take(&mut due.ask) && self.login_request.is_none() {
            self.login_request = Some(LoginRequest {
                login: self.backend.clone(),
                adding: false,
                auto: true,
            });
        }
    }

    /// Whether a turn stopped for want of a sign-in that hasn't been made again yet.
    pub(super) fn waits_for_sign_in(&self) -> bool {
        self.sign_in_due.is_some()
    }

    fn expires_within(&self, seconds: u64) -> bool {
        self.backend
            .sign_in_expires()
            .is_some_and(|at| at <= session::now() + seconds)
    }

    /// Reads the backend's sign-in again, as it may have changed behind tamale's back.
    pub(super) fn check_sign_in(&mut self, why: Check) {
        if !self.backend.kind().is_login() {
            return;
        }
        let mut login = self.backend.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match login.refresh().await {
                Ok(()) => Ok(Box::new(login)),
                Err(e) => Err(format!("{e:#}")),
            };
            let _ = tx.send(AppEvent::SignIn(why, result));
        });
    }

    /// A dev waiting for its sign-in looks whether it has been made again.
    pub(super) fn on_sign_in_watch(&mut self) {
        if self.sign_in_due.is_some() && self.web_login.is_none() && !self.is_running() {
            self.check_sign_in(Check::Watch);
        }
    }

    pub(super) fn on_sign_in_checked(&mut self, why: Check, result: Result<Box<Backend>, String>) {
        let login = match result {
            Ok(login) => *login,
            Err(e) => {
                if why == Check::Asked {
                    self.entries
                        .push(Entry::Error(format!("Couldn't check the sign-in: {e}")));
                }
                return;
            }
        };
        if !login.same_login(&self.backend) {
            return;
        }
        let before = (self.backend.signed_in(), self.backend.sign_in_expires());
        let now = (login.signed_in(), login.sign_in_expires());
        self.remember_login(login.clone());
        self.backend = login;
        self.tell_factory_backend();
        let name = self.backend.kind().cli_name();
        match why {
            Check::Refused | Check::Expiry => {}
            Check::Asked if !now.0 => self
                .entries
                .push(Entry::Error(format!("{name} still isn't signed in."))),
            Check::Asked => self.made_elsewhere(),
            // Only a sign-in that changed is news: one that reads as fine, and was still
            // refused, would be asked and refused again for ever.
            Check::Watch if now.0 && now != before => self.made_elsewhere(),
            Check::Watch => {}
        }
        self.warn_of_expiry();
    }

    /// The sign-in was made again somewhere else: in a terminal, or another session.
    fn made_elsewhere(&mut self) {
        if self.sign_in_due.is_some() {
            let name = self.backend.kind().cli_name();
            self.entries
                .push(Entry::Info(format!("{name} is signed in again.")));
        }
        self.signed_in_again();
        self.send_held();
    }

    /// Says, once a session, that the sign-in is about to run out.
    pub fn warn_of_expiry(&mut self) {
        let Some(at) = self.backend.sign_in_expires() else {
            return;
        };
        let now = session::now();
        // In the middle of a reply it would cut the reply in two: after the turn, then.
        if self.expiry_warned || self.is_running() || self.is_worker() || at <= now {
            return;
        }
        if at - now > WARN_AHEAD {
            return;
        }
        self.expiry_warned = true;
        let name = self.backend.kind().cli_name();
        self.entries.push(Entry::Info(format!(
            "{name}'s sign-in runs out {}. /login makes it again; until then nothing changes.",
            until(at - now)
        )));
    }

    /// The sign-in has been made again: what it stopped is asked again.
    pub(super) fn signed_in_again(&mut self) {
        let Some(due) = self.sign_in_due.take() else {
            return;
        };
        let Some(sent) = due.again else {
            return;
        };
        if self.is_running() || !self.backend.signed_in() {
            return;
        }
        if self.history.len() == sent.history && !self.checkpoints.is_empty() {
            self.entries
                .push(Entry::Info("Asking again what the sign-in stopped.".into()));
            self.send_again(sent);
        } else {
            // It got part of the way, and that's in the conversation.
            self.send_prompt_as(CARRY_ON.into(), CARRY_ON.into());
        }
    }

    /// Runs the last turn again: its prompt is in the conversation already.
    fn send_again(&mut self, sent: Sent) {
        let number = self.checkpoints.last().map_or(1, |turn| turn.turn);
        self.queued = crate::agent::Steering::default();
        let ctx = self.turn_ctx(number);
        let turn = self.backend_turn(sent.prompt.clone());
        let atx = self.start_turn();
        self.sent = Some(sent);
        self.task = Some(tokio::spawn(self.backend.clone().run(turn, ctx, atx)));
    }

    /// A sign-in didn't go through: kept for the page, with how to try again.
    pub(super) fn sign_in_failed(&mut self, error: &str) {
        let Some(due) = &mut self.sign_in_due else {
            return;
        };
        due.error = Some(error.to_string());
        if due.again.is_some() {
            self.entries.push(Entry::Info(
                "What you asked is kept: /login tries again, and it goes out once you're \
                 signed in."
                    .into(),
            ));
        }
    }

    // ------------------------------------------------- without a terminal

    /// A sign-in is wanted and there's no terminal to run it in. One nobody asked for waits
    /// for someone to (the page offers it); one that was asked for runs from the page.
    pub fn sign_in_without_terminal(&mut self, request: LoginRequest) {
        if request.auto {
            return;
        }
        self.start_web_login(request);
    }

    /// The page asked to sign in.
    pub fn web_sign_in(&mut self) {
        if self.web_login.is_some() {
            return;
        }
        if !self.backend.kind().is_login() {
            self.login();
            return;
        }
        if self.is_running() {
            self.entries.push(Entry::Error(
                "Can't sign in while the agent is running (interrupt it first).".into(),
            ));
            return;
        }
        // A sign-in the event loop was about to start in a terminal is this one.
        self.login_request = None;
        self.start_web_login(LoginRequest {
            login: self.backend.clone(),
            adding: false,
            auto: false,
        });
    }

    /// The page says the sign-in was made elsewhere (in a terminal, or another session).
    pub fn web_sign_in_check(&mut self) {
        self.check_sign_in(Check::Asked);
    }

    /// The code the sign-in page gave someone who isn't at this machine.
    pub fn web_sign_in_code(&mut self, code: &str) {
        if let Some(web) = &self.web_login
            && !code.trim().is_empty()
        {
            let _ = web.codes.send(code.trim().to_string());
        }
    }

    /// Gives up a sign-in started from the page.
    pub fn web_sign_in_cancel(&mut self) {
        if let Some(web) = self.web_login.take() {
            self.entries.push(Entry::Info(format!(
                "{} sign-in cancelled.",
                web.request.login.kind().cli_name()
            )));
        }
    }

    /// Runs the CLI's sign-in without a terminal, for the page to take the user through. It
    /// opens a browser on this machine, which is all it takes for someone sitting at it;
    /// for someone elsewhere it prints a link, and reads the code that page gives them.
    fn start_web_login(&mut self, request: LoginRequest) {
        if self.web_login.is_some() {
            return;
        }
        let name = request.login.kind().cli_name();
        // The others' sign-ins ask their questions of a terminal.
        if request.login.kind() != Kind::ClaudeCode || cfg!(not(unix)) {
            self.on_login(
                request,
                Err(anyhow::anyhow!(
                    "Signing in to {name} takes a terminal: attach to this session in one \
                     (`tamale attach`) and run /login."
                )),
            );
            return;
        }
        #[cfg(unix)]
        {
            let command = match request.login.login_command() {
                Ok(command) => command,
                Err(e) => return self.on_login(request, Err(e)),
            };
            let (codes, taken) = mpsc::unbounded_channel();
            let tx = self.tx.clone();
            let mut login = request.login.clone();
            let task = tokio::spawn(async move {
                let result = match run_sign_in(command, taken, &tx).await {
                    Ok((success, status)) => login.finish_login(success, &status).await,
                    Err(e) => Err(e),
                };
                let result = result.map_err(|e| format!("{e:#}"));
                let _ = tx.send(AppEvent::WebLogin(WebLoginStep::Done(
                    Box::new(login),
                    result,
                )));
            });
            self.entries
                .push(Entry::Info(format!("Signing in to {name}…")));
            self.web_login = Some(WebLogin {
                request,
                url: None,
                codes,
                _task: Stopped(task),
            });
        }
    }

    pub(super) fn on_web_login(&mut self, step: WebLoginStep) {
        match step {
            WebLoginStep::Url(url) => {
                if let Some(web) = &mut self.web_login {
                    web.url = Some(url);
                }
            }
            WebLoginStep::Done(login, result) => {
                let Some(web) = self.web_login.take() else {
                    return;
                };
                let request = LoginRequest {
                    login: *login,
                    ..web.request
                };
                self.on_login(request, result.map_err(anyhow::Error::msg));
            }
        }
    }

    /// What the page says about the sign-in, if there's anything to say: it ran out, isn't
    /// there, or is being made.
    pub(super) fn sign_in_view(&self) -> Option<tamale_core::wire::SignIn> {
        // One under way may be for a login that isn't the backend yet: an account being
        // added, or the first one chosen.
        let kind = match &self.web_login {
            Some(web) => web.request.login.kind(),
            None => self.backend.kind(),
        };
        if !kind.is_login() {
            return None;
        }
        let name = kind.cli_name();
        let due = self.sign_in_due.as_ref();
        let running = self.web_login.is_some();
        if due.is_none() && !running && self.backend.signed_in() {
            return None;
        }
        let ran_out = self
            .backend
            .sign_in_expires()
            .is_some_and(|at| at <= session::now());
        let text = if running {
            format!("Signing in to {name}…")
        } else if ran_out {
            format!("{name}'s sign-in has expired.")
        } else if due.is_some() {
            format!("{name} needs you to sign in again.")
        } else {
            format!("{name} isn't signed in.")
        };
        Some(tamale_core::wire::SignIn {
            name: name.to_string(),
            text,
            waiting: due.is_some_and(|due| due.again.is_some()) || self.holds_for_backend(),
            // The others' sign-ins take a terminal.
            here: kind == Kind::ClaudeCode && cfg!(unix),
            running,
            url: self.web_login.as_ref().and_then(|web| web.url.clone()),
            error: due.and_then(|due| due.error.clone()),
        })
    }
}

/// How long until then, in words: "in 2 days", "in 5 hours", "within the hour".
fn until(seconds: u64) -> String {
    let hours = seconds / 3600;
    match hours {
        0 => "within the hour".into(),
        1 => "in an hour".into(),
        2..=47 => format!("in {hours} hours"),
        _ => format!("in {} days", hours / 24),
    }
}

/// The address to sign in at, once the CLI has printed all of it.
#[cfg_attr(not(unix), allow(dead_code))]
fn sign_in_url(said: &str) -> Option<String> {
    let rest = &said[said.find("https://")?..];
    let end = rest.find(char::is_whitespace)?;
    Some(rest[..end].to_string())
}

/// Runs a CLI's sign-in with no terminal: passes on the address it prints, gives it the
/// codes that come in, and says how it exited.
#[cfg(unix)]
async fn run_sign_in(
    mut command: tokio::process::Command,
    mut codes: mpsc::UnboundedReceiver<String>,
    tx: &mpsc::UnboundedSender<AppEvent>,
) -> anyhow::Result<(bool, String)> {
    use anyhow::Context;
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("couldn't start the sign-in")?;
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take().context("the sign-in has no output")?;
    let mut said = String::new();
    let mut buffer = [0u8; 2048];
    let (mut found, mut open, mut listening) = (false, true, true);
    let deadline = tokio::time::sleep(WEB_LOGIN_TIMEOUT);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            status = child.wait() => {
                let status = status?;
                return Ok((status.success(), status.to_string()));
            }
            read = stdout.read(&mut buffer), if open => match read {
                Ok(0) | Err(_) => open = false,
                Ok(n) => {
                    said.push_str(&String::from_utf8_lossy(&buffer[..n]));
                    if !found && let Some(url) = sign_in_url(&said) {
                        found = true;
                        let _ = tx.send(AppEvent::WebLogin(WebLoginStep::Url(url)));
                    }
                }
            },
            code = codes.recv(), if listening => match (code, &mut stdin) {
                (Some(code), Some(stdin)) => {
                    let _ = stdin.write_all(format!("{code}\n").as_bytes()).await;
                    let _ = stdin.flush().await;
                }
                _ => listening = false,
            },
            _ = &mut deadline => anyhow::bail!("nobody finished signing in, so it was given up"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_address_is_read_once_its_all_there() {
        let said = "Opening browser to sign in…\nIf the browser didn't open, visit:\n\
                    https://claude.ai/oauth/authorize?code=abc";
        // Still being printed.
        assert_eq!(sign_in_url(said), None);
        assert_eq!(
            sign_in_url(&format!("{said}\nPaste code here if prompted > ")).as_deref(),
            Some("https://claude.ai/oauth/authorize?code=abc")
        );
        assert_eq!(sign_in_url("Opening browser to sign in…\n"), None);
    }

    #[test]
    fn says_how_long_the_sign_in_has() {
        assert_eq!(until(20 * 60), "within the hour");
        assert_eq!(until(3600 + 5), "in an hour");
        assert_eq!(until(5 * 3600), "in 5 hours");
        assert_eq!(until(47 * 3600), "in 47 hours");
        assert_eq!(until(2 * 24 * 3600 + 3600), "in 2 days");
    }
}
