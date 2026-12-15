//! Where the TUI is shown: the terminal tamale runs in, or with `--server`, whichever
//! terminal is attached to this process (see `background`).

use anyhow::Result;
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
    EventStream,
};
use crossterm::execute;
use crossterm::terminal::SetTitle;
use futures::StreamExt;
use std::io::Write;

use crate::app::App;
use crate::backend::Backend;
#[cfg(unix)]
use crate::background::{Host, HostEvent, LoginCommand};

/// What happened on a screen.
pub enum ScreenEvent {
    Input(Event),
    /// A terminal attached, which should take over from a browser tab.
    Attached,
    /// Nothing to act on, except for redrawing.
    Changed,
    /// Someone wants the web page's address (`tamale web`, the desktop app).
    #[cfg(unix)]
    Web(crate::background::WebReply),
    /// Someone wants this session to start the factory (`tamale web factory <id>`).
    #[cfg(unix)]
    Factory(crate::background::FactoryReply),
    /// The same for this machine's pull requests (`tamale web prs <id>`).
    #[cfg(unix)]
    Prs(crate::background::FactoryReply),
    Quit,
}

pub enum Screen {
    Local {
        terminal: ratatui::DefaultTerminal,
        /// `None` during a sign-in, so it can't steal the sign-in's keystrokes.
        events: Option<EventStream>,
    },
    #[cfg(unix)]
    Hosted(Host),
}

/// What the terminal's window/tab title says while tamale has the screen.
const TITLE: &str = "\u{1FAD4} tamale";

/// Saves the terminal's current title on its title stack (XTWINOPS 22) and shows ours.
/// Terminals without a title stack ignore the save and just take the new title.
fn push_title() {
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b[22;0t");
    let _ = execute!(out, SetTitle(TITLE));
}

/// Puts back whatever title `push_title` saved.
fn pop_title() {
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b[23;0t");
    // WezTerm has no title stack, so the pop does nothing there. A pane titled exactly
    // "wezterm" (its built-in default) shows the foreground process's name instead, which
    // is what the tab said before tamale started.
    if std::env::var("TERM_PROGRAM").is_ok_and(|p| p == "WezTerm") {
        let _ = execute!(out, SetTitle("wezterm"));
    }
    let _ = out.flush();
}

/// Restores terminal input modes even if we panic.
pub fn install_panic_hook() {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(
            std::io::stdout(),
            DisableBracketedPaste,
            DisableMouseCapture
        );
        pop_title();
        hook(info);
    }));
}

pub fn suspend_terminal() {
    let _ = execute!(
        std::io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture
    );
    pop_title();
    ratatui::restore();
}

pub fn resume_terminal(mouse: bool) -> Result<ratatui::DefaultTerminal> {
    let terminal = ratatui::init();
    push_title();
    execute!(std::io::stdout(), EnableBracketedPaste)?;
    if mouse {
        execute!(std::io::stdout(), EnableMouseCapture)?;
    }
    Ok(terminal)
}

impl Screen {
    /// Takes over the terminal tamale runs in.
    pub fn local(mouse: bool) -> Result<Self> {
        install_panic_hook();
        Ok(Self::Local {
            terminal: resume_terminal(mouse)?,
            events: Some(EventStream::new()),
        })
    }

    /// The next thing to happen. Cancel safe.
    pub async fn next(&mut self) -> Result<ScreenEvent> {
        match self {
            Self::Local { events, .. } => match events.as_mut() {
                Some(events) => match events.next().await {
                    Some(event) => Ok(ScreenEvent::Input(event?)),
                    None => std::future::pending().await,
                },
                None => std::future::pending().await,
            },
            #[cfg(unix)]
            Self::Hosted(host) => Ok(match host.next().await {
                HostEvent::Input(event) => ScreenEvent::Input(event),
                HostEvent::Attached => ScreenEvent::Attached,
                HostEvent::Changed => ScreenEvent::Changed,
                HostEvent::Web(reply) => ScreenEvent::Web(reply),
                HostEvent::Factory(reply) => ScreenEvent::Factory(reply),
                HostEvent::Prs(reply) => ScreenEvent::Prs(reply),
                HostEvent::Quit => ScreenEvent::Quit,
            }),
        }
    }

    pub fn draw(&mut self, render: impl FnOnce(&mut ratatui::Frame)) -> Result<()> {
        match self {
            Self::Local { terminal, .. } => {
                terminal.draw(render)?;
                Ok(())
            }
            #[cfg(unix)]
            Self::Hosted(host) => host.draw(render),
        }
    }

    /// Whether there's a terminal to run a sign-in in: a server has one only while someone
    /// is attached.
    pub fn has_terminal(&self) -> bool {
        match self {
            Self::Local { .. } => true,
            #[cfg(unix)]
            Self::Hosted(host) => host.attached(),
        }
    }

    /// Runs a sign-in in the terminal. The outer error means the terminal couldn't be
    /// taken back; the inner one is how the sign-in went.
    pub async fn login(&mut self, login: &mut Backend, mouse: bool) -> Result<Result<()>> {
        match self {
            Self::Local { terminal, events } => {
                *events = None;
                suspend_terminal();
                let result = login.login().await;
                *terminal = resume_terminal(mouse)?;
                *events = Some(EventStream::new());
                Ok(result)
            }
            #[cfg(unix)]
            Self::Hosted(host) => Ok(host_login(host, login).await),
        }
    }

    /// Keeps a server's client and listing up to date with the app. Called every time
    /// round the event loop.
    pub fn sync(&mut self, app: &mut App) {
        #[cfg(unix)]
        if let Self::Hosted(host) = self {
            if app.take_detach_request() {
                host.detach();
            }
            if let Some(to) = app.take_switch_request() {
                if !host.switch(to) {
                    // No terminal to take there: a page that's open goes instead.
                    app.went_without_terminal(to);
                } else if app.is_blank_session() {
                    // Nothing's happened here, so nothing's left behind to come back to.
                    app.should_quit = true;
                }
            }
            host.set_mouse(app.mouse_enabled());
            host.publish(app.listing());
        }
        #[cfg(not(unix))]
        let _ = app;
    }

    /// Whether a server has sat unused for so long that it should exit.
    pub fn expired(&mut self, in_use: bool) -> bool {
        match self {
            Self::Local { .. } => {
                let _ = in_use;
                false
            }
            #[cfg(unix)]
            Self::Hosted(host) => host.expired(in_use),
        }
    }

    /// Gives the terminal back, or tells the attached client that the session is over.
    pub async fn close(self, error: Option<String>) {
        match self {
            Self::Local { .. } => {
                let _ = error;
                suspend_terminal();
            }
            #[cfg(unix)]
            Self::Hosted(host) => host.finish(error).await,
        }
    }
}

#[cfg(unix)]
async fn host_login(host: &mut Host, login: &mut Backend) -> Result<()> {
    let command = login.login_command()?;
    let command = command.as_std();
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    let command = LoginCommand {
        program: text(command.get_program()),
        args: command.get_args().map(text).collect(),
        envs: command
            .get_envs()
            .map(|(name, value)| (text(name), value.map(text)))
            .collect(),
    };
    let (success, status) = host.login(command).await?;
    login.finish_login(success, &status).await
}
