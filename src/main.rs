mod agent;
mod app;
mod backend;
#[cfg(unix)]
mod background;
mod browser;
mod checkpoint;
mod chef;
mod cli;
mod clipboard;
mod config;
mod desktop;
mod dev;
mod diff;
mod dirs;
mod factory;
mod isolation;
mod permissions;
mod power;
mod prs;
#[cfg(unix)]
mod remote;
mod screen;
mod secure;
mod session;
mod syntax;
mod tickets;
mod tools;
mod update;
mod web;
mod worker;
mod workspace;

use std::time::Duration;

use anyhow::{Result, bail};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc;

use crate::app::{App, BrowserRequest, WebRequest};
use crate::backend::Backend;
use crate::screen::{Screen, ScreenEvent};

/// How often to check whether a server has sat unused for too long.
const EXPIRY_CHECK: Duration = Duration::from_secs(60);

/// Shortest time between syncs of the web UI.
const WEB_FRAME: Duration = Duration::from_millis(40);

fn main() -> Result<()> {
    let cli = cli::Cli::parse(std::env::args().skip(1))?;
    if cli.help {
        println!("{}", cli::HELP);
        return Ok(());
    }
    if cli.version {
        println!("tamale {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if let Some(args) = &cli.local {
        return desktop::run(args);
    }
    #[cfg(unix)]
    if cli.server {
        background::redirect_stderr()?;
    }
    session::make_storage_private();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(start(cli))
}

/// `tamale chef off`: stops the chef on this machine, or through the hub wherever it runs.
#[cfg(unix)]
async fn stop_chef(cli: &cli::Cli) -> Result<()> {
    let workspace = workspace::Workspace::current()?;
    let mut settings = config::Settings::load(&workspace.cwd, cli.config.as_deref())?;
    settings.apply_env(|name| std::env::var(name).ok())?;
    match chef::stop(&settings.hub).await {
        Ok(Some(stopped)) => {
            println!("{stopped} `tamale chef` starts it again.");
            Ok(())
        }
        Ok(None) => {
            println!("No tamale chef is running.");
            Ok(())
        }
        Err(e) => bail!(e),
    }
}

/// `tamale tickets …`: this machine's factory board, for a script. `add` and `edit` read
/// JSON on stdin.
async fn tickets_command(command: &cli::Tickets) -> Result<()> {
    use cli::Tickets;
    use serde_json::{Value, json};
    let stdin = |what: &str| -> Result<Value> {
        use std::io::Read;
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        serde_json::from_str(&text)
            .map_err(|e| anyhow::anyhow!("The {what} on stdin aren't JSON: {e}"))
    };
    let done = match command {
        Tickets::Add => {
            // A bare list, one ticket, or the tool's own arguments.
            let args = match stdin("tickets")? {
                read @ Value::Array(_) => json!({ "tickets": read }),
                read @ Value::Object(_) if read.get("title").is_some() => {
                    json!({ "tickets": [read] })
                }
                other => other,
            };
            tickets::create(&args, &std::env::current_dir()?).await
        }
        Tickets::List(status) => {
            tickets::read(&json!({ "status": status.as_deref().unwrap_or("") })).await
        }
        Tickets::Show(ticket) => tickets::read(&json!({ "ticket": ticket })).await,
        Tickets::Edit(ticket) => {
            let mut fields = stdin("fields")?;
            if !fields.is_object() {
                bail!("The fields on stdin are a JSON object, like {{\"status\": \"ready\"}}.");
            }
            fields["ticket"] = json!(ticket);
            tickets::edit(&fields).await
        }
        Tickets::Remove(ticket) => tickets::trash(ticket).await,
    };
    match done {
        Ok(said) => {
            println!("{}", said.trim_end());
            Ok(())
        }
        Err(e) => bail!(e),
    }
}

async fn start(cli: cli::Cli) -> Result<()> {
    if cli.command == Some(cli::Command::Update) {
        return update::run().await;
    }
    if let Some(cli::Command::Tickets(command)) = &cli.command {
        return tickets_command(command).await;
    }
    #[cfg(unix)]
    let (host, chef_lock, factory_lock, prs_lock, standby_lock) = {
        if let Some(command) = &cli.command {
            return background::client::run_command(command).await;
        }
        if cli.chef_off {
            return stop_chef(&cli).await;
        }
        // A standby is a server and nothing else: `tamale standby` is what starts one.
        if cli.standby && !cli.server {
            bail!("`tamale standby` starts this machine's standby.");
        }
        let in_background = !cli.server && !cli.foreground && cli.print_prompt.is_none();
        if in_background && let Some(id) = background::client::session_to_rejoin(&cli)? {
            return background::client::attach(id).await;
        }
        // One chef to a machine, decided before it's listening, so the one that doesn't
        // get to go on never shows up in the list.
        let chef_lock = (cli.chef && (cli.server || cli.foreground))
            .then(background::hold_chef_lock)
            .transpose()?;
        // And one factory, which is the only writer of its board.
        let factory_lock = (cli.factory && (cli.server || cli.foreground))
            .then(background::hold_factory_lock)
            .transpose()?;
        // And one that keeps its pull requests, the only writer of the inbox.
        let prs_lock = (cli.prs && (cli.server || cli.foreground))
            .then(background::hold_prs_lock)
            .transpose()?;
        // And one standby: one is all a machine needs to be asked.
        let standby_lock = cli
            .standby
            .then(background::hold_standby_lock)
            .transpose()?;
        // Listening before anything slow, so the client has something to connect to.
        let kind = background::Kind {
            chef: cli.chef,
            dev: cli.dev,
            factory: cli.factory,
            prs: cli.prs,
            worker: cli.worker.is_some(),
            standby: cli.standby,
        };
        let mut host = cli
            .server
            .then(|| background::Host::bind(kind))
            .transpose()?;
        // A worker is listed under the session that started it.
        if let (Some(host), Some(dir)) = (&mut host, &cli.worker)
            && let Ok(job) = worker::read_job(dir)
        {
            host.set_parent(job.parent);
        }
        (host, chef_lock, factory_lock, prs_lock, standby_lock)
    };
    #[cfg(unix)]
    let (_factory_lock, _prs_lock, _standby_lock) = (factory_lock, prs_lock, standby_lock);
    #[cfg(not(unix))]
    if cli.command.is_some() || cli.chef_off || cli.factory || cli.prs || cli.dev || cli.standby {
        bail!("Background sessions aren't available on this platform.");
    }
    let mut workspace = workspace::Workspace::current()?;
    for dir in &cli.additional_dirs {
        workspace.add_dir(dir)?;
    }
    let mut settings = config::Settings::load(&workspace.cwd, cli.config.as_deref())?;
    settings.apply_env(|name| std::env::var(name).ok())?;
    cli.apply(&mut settings)?;
    settings.validate()?;

    // A key has one chef: when it runs on another machine, `tamale chef` shows that one.
    #[cfg(unix)]
    if cli.chef
        && !cli.server
        && settings.hub.key_bytes().is_ok()
        && let Some(chef) = chef::running_elsewhere(&settings.hub).await
    {
        drop(chef_lock);
        let (mut app, rx) = App::new_with_channel(Backend::Unset, settings, workspace);
        app.load_prompt_history();
        app.open_remote_chef(chef);
        let mut screen = Screen::local(app.mouse_enabled())?;
        let result = run(&mut screen, (app, rx)).await;
        screen
            .close(result.as_ref().err().map(|e| format!("{e:#}")))
            .await;
        return result;
    }

    // Without a key the TUI asks for a backend; a `-p` run can't ask, so it fails below.
    let choose_backend = cli.print_prompt.is_none()
        && cli.worker.is_none()
        && settings.backend.missing_key().is_some();
    // A standby runs no turn, so it takes no backend, and is up with none set or signed in:
    // what it's asked to start goes by this machine's settings.
    let choose_backend = choose_backend && !cli.standby;
    let mut backend = if choose_backend || cli.standby {
        Backend::Unset
    } else {
        Backend::connect(&settings.backend).await?
    };
    // A provider's own model, unless one of its models was asked for.
    if let Some(model) = backend.model_after(&Backend::Unset, &settings.model.name)
        && backend::is_claude_model(&settings.model.name)
    {
        settings.model.name = model;
    }
    if !backend.signed_in() && !choose_backend && !cli.standby {
        let (name, login) = match &backend {
            Backend::Codex(_) => ("Codex", "codex login"),
            Backend::Antigravity(_) => ("Antigravity", "agy acp --login"),
            _ => ("Claude Code", "claude auth login"),
        };
        if cli.print_prompt.is_some() {
            bail!("{name} isn't signed in. Run `{login}` (or start tamale without -p to sign in).");
        }
        // The client signs in before starting a server, which has no terminal to do it in.
        #[cfg(unix)]
        if cli.server {
            bail!("{name} isn't signed in. Run `{login}`.");
        }
        eprintln!("{name} isn't signed in; starting `{login}`…");
        backend.login().await?;
    }
    if let Some(prompt) = cli.print_prompt {
        for note in &settings.ignored {
            eprintln!("{}", secure::printable(note));
        }
        let permissions = permissions::Policy::new(&settings.permissions, workspace.cwd.clone());
        let ctx =
            agent::TurnCtx::new(permissions.shared(), None).with_subagent(backend::Subagent {
                backend: backend.clone(),
                model: settings.model.name.clone(),
                config: settings.turn_config(0),
            });
        let turn = backend::Turn {
            model: settings.model.name.clone(),
            history: vec![rig_core::completion::Message::user(prompt.clone())],
            prompt,
            thread: None,
            config: settings.turn_config(0),
            workspace,
        };
        let mut awake = power::Awake::default();
        awake.keep(settings.agent.keep_awake);
        return print_mode(backend, turn, ctx, cli.yes).await;
    }

    #[cfg(unix)]
    if !cli.server && !cli.foreground {
        let kind = background::Kind {
            chef: cli.chef,
            dev: cli.dev,
            factory: cli.factory,
            prs: cli.prs,
            worker: cli.worker.is_some(),
            standby: false,
        };
        return background::client::start_and_attach(kind).await;
    }
    #[cfg(unix)]
    let screen = match host {
        Some(host) => Screen::Hosted(host),
        None => Screen::local(settings.ui.mouse)?,
    };
    #[cfg(not(unix))]
    let screen = Screen::local(settings.ui.mouse)?;
    let ignored = settings.ignored.clone();
    let (mut app, rx) = App::new_with_channel(backend, settings, workspace);
    app.load_prompt_history();
    if cli.standby {
        app.set_standby();
    } else {
        app.preload_diff();
    }
    // Before a session is resumed: a dev picks its ticket back up with it.
    if cli.dev {
        app.set_dev();
    }
    if cli.remote {
        app.set_remote_from_start();
    }
    match (&cli.session, cli.resume) {
        (Some(id), _) => app.resume(id),
        (None, Some(cli::Resume::Latest)) => {
            match session::list(Some(&std::env::current_dir()?)).first() {
                Some(latest) => app.resume(&latest.id),
                None => app.resume_command(None),
            }
        }
        (None, Some(cli::Resume::Pick)) => app.resume_command(None),
        (None, None) => {}
    }
    for note in ignored {
        app.on_web(Err(note));
    }
    if cli.chef {
        app.set_chef();
        app.refresh_kitchen();
    }
    if cli.factory {
        app.set_factory().map_err(|e| anyhow::anyhow!(e))?;
    }
    if cli.prs {
        app.set_prs().map_err(|e| anyhow::anyhow!(e))?;
    }
    if let Some(dir) = &cli.worker {
        app.start_worker(dir)?;
    }
    #[cfg(unix)]
    if !cli.chef && !cli.factory && !cli.prs && cli.worker.is_none() && !cli.standby {
        app.mention_open_sessions();
    }
    if choose_backend {
        app.ask_for_backend();
    }
    // A sign-in that's about to run out is said up front, not found out mid-work.
    app.warn_of_expiry();
    #[cfg(unix)]
    if matches!(screen, Screen::Hosted(_)) {
        app.set_detachable();
    }
    let mut screen = screen;
    let result = run(&mut screen, (app, rx)).await;
    screen
        .close(result.as_ref().err().map(|e| format!("{e:#}")))
        .await;
    result
}

async fn print_mode(
    backend: Backend,
    turn: backend::Turn,
    ctx: agent::TurnCtx,
    yes: bool,
) -> Result<()> {
    use agent::AgentEvent;
    use secure::printable;
    use std::io::{IsTerminal, Write};

    let (tx, mut rx) = mpsc::unbounded_channel();
    tokio::spawn(backend.run(turn, ctx, tx));
    // Piped, the reply stays exactly as written.
    let terminal = std::io::stdout().is_terminal();

    let mut failed = false;
    while let Some(ev) = rx.recv().await {
        match ev {
            AgentEvent::TextDelta(t) => {
                if terminal {
                    print!("{}", printable(&t));
                } else {
                    print!("{t}");
                }
                std::io::stdout().flush()?;
            }
            AgentEvent::ToolCall {
                name,
                summary,
                description,
            } => eprintln!(
                "\n⏺ {}  ({}: {})",
                printable(&description),
                printable(&name),
                printable(summary.lines().next().unwrap_or(""))
            ),
            AgentEvent::Retry {
                attempt,
                delay,
                error,
            } => eprintln!(
                "\n⟳ {}; retrying in {:.1}s (attempt {attempt})",
                printable(&error),
                delay.as_secs_f64()
            ),
            AgentEvent::Approve { name, reply, .. } => {
                let answer = if yes {
                    permissions::Approval::Allow
                } else {
                    eprintln!(
                        "  denied: {} needs approval (allow it in [permissions] or pass --yes)",
                        printable(&name)
                    );
                    permissions::Approval::Deny {
                        reason: Some(
                            "this non-interactive run only allows calls permitted by the \
[permissions] settings; it can't prompt for approval."
                                .into(),
                        ),
                    }
                };
                let _ = reply.send(answer);
            }
            AgentEvent::Compacting => eprintln!("\n⏺ compacting conversation…"),
            AgentEvent::Continuing(reason) => eprintln!("\n⟳ {}", printable(&reason)),
            AgentEvent::Error(e) => {
                eprintln!("\nerror: {}", printable(&e));
                failed = true;
            }
            AgentEvent::Done => break,
            _ => {}
        }
    }
    println!();
    if failed {
        std::process::exit(1);
    }
    Ok(())
}

/// Where the TUI is in use; the other screen shows a notice.
#[derive(Clone, Copy, PartialEq)]
enum Surface {
    Terminal,
    Browser,
}

struct Browser {
    server: browser::Server,
    /// Present while a tab is connected.
    terminal: Option<browser::WebTerminal>,
}

async fn browser_event(browser: &mut Option<Browser>) -> Option<browser::ClientEvent> {
    match browser {
        Some(browser) => browser.server.events.recv().await,
        None => std::future::pending().await,
    }
}

async fn web_event(web: &mut Option<web::Server>) -> Option<web::WebEvent> {
    match web {
        Some(web) => web.events.recv().await,
        None => std::future::pending().await,
    }
}

/// Starts or stops serving the web UI, as `/web` asked.
async fn web_request(app: &mut App, web: &mut Option<web::Server>, request: WebRequest) {
    match request {
        WebRequest::Open { lan } => {
            // Switching between local and LAN serving restarts on the other address, which
            // mustn't cost the session its hub connection.
            let mut reconnect = false;
            if let Some(server) = web.as_ref().filter(|w| w.lan != lan) {
                reconnect = server.hub_url().is_some();
                *web = None;
                app.set_hub_viewers(None);
            }
            if web.is_none() {
                let started = match web::Server::start(lan).await {
                    // Off any network, this machine can still use it.
                    Err(e) if lan => web::Server::start(false).await.inspect(|_| {
                        app.on_web(Ok(format!(
                            "Serving the web UI to this machine only ({e:#})."
                        )))
                    }),
                    started => started,
                };
                match started {
                    Ok(server) => *web = Some(server),
                    Err(e) => app.on_web(Err(format!("Couldn't serve the web UI: {e:#}"))),
                }
            }
            // The terminal shows the address instead of the conversation from now on.
            if let Some(server) = web {
                if reconnect {
                    match connect_hub(app, server) {
                        Ok(()) => app.set_hub_viewers(Some(0)),
                        Err(message) => app.on_web(Err(message)),
                    }
                }
                browser::open(&server.local_url);
                app.set_web_session(true);
            }
        }
        WebRequest::Remote { on: true } => {
            if connect_remote(app, web).await {
                app.set_web_session(true);
            }
        }
        // The terminal goes on showing the conversation, as with `[hub] connect = "auto"`.
        WebRequest::RemoteBehind => {
            connect_remote(app, web).await;
        }
        WebRequest::Remote { on: false } => {
            let disconnected = web.as_mut().is_some_and(|w| w.disconnect_hub());
            app.set_hub_viewers(None);
            app.on_web(if disconnected {
                Ok("Disconnected from the hub.".into())
            } else {
                Err("Not connected to a hub.".into())
            });
        }
        WebRequest::Close => {
            app.set_web_session(false);
            app.set_hub_viewers(None);
            app.on_web(match web.take() {
                Some(_) => Ok("Stopped serving the web UI; the session continues here.".into()),
                None => Err("The web UI isn't being served.".into()),
            })
        }
    }
}

/// Puts the session on the hub, serving the page for it if nothing does yet. False, with
/// the reason said, if it couldn't be.
async fn connect_remote(app: &mut App, web: &mut Option<web::Server>) -> bool {
    // Before anything opens: without a key there's nothing to connect with.
    if let Err(message) = app.settings_hub().key_bytes() {
        app.on_web(Err(format!(
            "{message}, or paste one here with /remote <key> to keep this session."
        )));
        return false;
    }
    if web.is_none() {
        match web::Server::start(false).await {
            Ok(server) => *web = Some(server),
            Err(e) => {
                app.on_web(Err(format!("Couldn't serve the web UI: {e:#}")));
                return false;
            }
        }
    }
    let Some(server) = web else { return false };
    if server.hub_url().is_none()
        && let Err(message) = connect_hub(app, server)
    {
        app.on_web(Err(message));
        return false;
    }
    app.set_hub_viewers(Some(server.remote_tabs()));
    app.set_hub_live(matches!(server.hub_state(), Some(web::HubState::Live(_))));
    true
}

/// Serves the web page, if it isn't already, for `tamale web` or the desktop app, and gives
/// its address. Unlike `/web`, the terminal goes on showing the conversation, and no
/// browser opens: whoever asked opens the page.
#[cfg(unix)]
async fn serve_web(web: &mut Option<web::Server>) -> Result<String, String> {
    if web.is_none() {
        let server = web::Server::start(false)
            .await
            .map_err(|e| format!("Couldn't serve the web UI: {e:#}"))?;
        *web = Some(server);
    }
    Ok(web.as_ref().expect("served above").local_url.clone())
}

/// Connects `server` to the hub in the settings.
fn connect_hub(app: &App, server: &mut web::Server) -> Result<(), String> {
    let hub = app.settings_hub();
    let key = hub.key_bytes()?;
    web::e2e::remove_old_pairing_key();
    server.connect_hub(
        &hub.url,
        &tamale_hub_protocol::auth_value(&key),
        app.hub_label(),
        hub.e2e.then(|| web::e2e::Keys::from_key(&key)),
    );
    Ok(())
}

/// With `[hub] connect = "auto"`, makes the session reachable through the hub from the
/// start, without taking over the terminal the way `/remote` does.
async fn connect_hub_on_start(app: &mut App, web: &mut Option<web::Server>) {
    let hub = app.settings_hub();
    if app.is_remote_only() {
        return;
    }
    // A chef is reachable from the start, so a phone can talk to it too. So are a factory,
    // for its board, the machine's pull requests, for the inbox, and a dev, which a factory on another machine reaches this way.
    // And one that was asked to be (`--remote`): started for another machine to open, or
    // a worker of a session that's there itself.
    // And a machine's standby, which is there to be reached and for nothing else.
    let from_start = app.is_chef()
        || app.is_factory()
        || app.is_prs()
        || app.is_dev()
        || app.remote_from_start()
        || app.is_standby();
    if hub.connect != config::HubConnect::Auto && !(from_start && hub.key.is_some()) {
        return;
    }
    // Without the hub a standby has nothing to be there for (see `end_if_standby`).
    let failed = |app: &mut App, message: String| {
        app.end_if_standby(&message);
        app.on_web(Err(message));
    };
    if let Err(message) = hub.key_bytes() {
        return failed(app, message);
    }
    match web::Server::start(false).await {
        Ok(mut server) => {
            if let Err(message) = connect_hub(app, &mut server) {
                return failed(app, message);
            }
            app.set_hub_viewers(Some(0));
            *web = Some(server);
        }
        Err(e) => failed(app, format!("Couldn't serve the web UI for the hub: {e:#}")),
    }
}

/// Tells the app how the session's connection to the hub stands, if it has one: what the
/// footer's Remote tab and the page's remote button show.
fn hub_standing(app: &mut App, web: &web::Server) {
    if web.hub_url().is_some() {
        app.set_hub_viewers(Some(web.remote_tabs()));
        app.set_web_viewers(web.web_remote_tabs());
        app.set_hub_live(matches!(web.hub_state(), Some(web::HubState::Live(_))));
    }
}

/// Keys pressed in the terminal during a web session, which only has a few.
async fn web_session_key(app: &mut App, web: &mut Option<web::Server>, event: &Event) {
    let Event::Key(key) = event else { return };
    if key.kind == KeyEventKind::Release {
        return;
    }
    let Some(server) = web else { return };
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.quit_or_detach();
        }
        KeyCode::Char('o') => browser::open(server.open_url()),
        KeyCode::Char('c') => {
            let url = server.share_url().to_string();
            tokio::spawn(async move { clipboard::write(&url).await });
        }
        // The hub stays connected behind the TUI, as with `[hub] connect = "auto"`. A server
        // on the network doesn't: nothing in the TUI would say it's still open to it.
        KeyCode::Esc | KeyCode::Char('q') => {
            if server.hub_url().is_some() && !server.lan {
                app.set_web_session(false);
            } else {
                web_request(app, web, WebRequest::Close).await;
            }
        }
        KeyCode::Char('x') if server.hub_url().is_some() => {
            let lan = server.lan;
            web_request(app, web, WebRequest::Remote { on: false }).await;
            if !lan {
                app.set_web_session(false);
            }
        }
        _ => {}
    }
}

async fn run(
    screen: &mut Screen,
    (mut app, mut rx): (App, mpsc::UnboundedReceiver<app::AppEvent>),
) -> Result<()> {
    let mut expiry = tokio::time::interval(EXPIRY_CHECK);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = true;
    let mut next_frame = tokio::time::Instant::now();
    let mut browser: Option<Browser> = None;
    let mut surface = Surface::Terminal;
    let mut web: Option<web::Server> = None;
    connect_hub_on_start(&mut app, &mut web).await;
    // The web UI syncs at most every `WEB_FRAME`, since it renders markdown to HTML.
    let mut web_dirty = false;
    let mut next_web = tokio::time::Instant::now();

    let mut awake = power::Awake::default();

    let result = async {
        while !app.should_quit {
            awake.keep(app.keeps_awake());
            screen.sync(&mut app);
            if app.should_quit {
                break;
            }
            // `/factory`, `/dev` or `/chef` from a page: the session it leads to is where
            // the page goes, as a terminal would.
            #[cfg(unix)]
            if let Some(to) = app.take_page_goto() {
                match &web {
                    Some(web) if web.tabs() > 0 => web.go_to(to),
                    _ => app.on_web(Err(format!(
                        "Attach in a terminal to go to that session: tamale attach {to}"
                    ))),
                }
                dirty = true;
            }
            if !screen.has_terminal() {
                // No terminal to sign in at: the web UI's page takes the user through it.
                if let Some(request) = app.take_login_request() {
                    app.sign_in_without_terminal(request);
                    dirty = true;
                }
            } else if let Some(mut request) = app.take_login_request() {
                // The sign-in prompt needs the real terminal (and its keyboard input).
                if let Some(Browser {
                    server,
                    terminal: Some(web),
                }) = &mut browser
                {
                    web.draw(|f| {
                        browser::draw_notice(f, "Finish signing in in the terminal tamale runs in.")
                    })?;
                    server.flush(web);
                }
                let result = screen
                    .login(&mut request.login, app.mouse_enabled())
                    .await?;
                app.on_login(request, result);
                dirty = true;
            }
            if let Some(request) = app.take_browser_request() {
                match request {
                    BrowserRequest::Open => {
                        if browser.is_none() {
                            match browser::Server::start().await {
                                Ok(server) => {
                                    browser = Some(Browser {
                                        server,
                                        terminal: None,
                                    })
                                }
                                Err(e) => app.on_browser(Err(format!(
                                    "Couldn't serve tamale to a browser: {e:#}"
                                ))),
                            }
                        }
                        if let Some(Browser { server, .. }) = &browser {
                            browser::open(&server.url);
                            app.on_browser(Ok(format!(
                                "Serving tamale at {} (opening it in your browser). Keys pressed \
                                 in the tab or here switch between them; /browser off stops it.",
                                server.url
                            )));
                        }
                    }
                    BrowserRequest::Close => {
                        app.on_browser(match browser.take() {
                            Some(_) => Ok("Stopped serving tamale to the browser.".into()),
                            None => Err("tamale isn't being served to a browser.".into()),
                        });
                        surface = Surface::Terminal;
                    }
                }
                dirty = true;
            }
            if let Some(request) = app.take_web_request() {
                web_request(&mut app, &mut web, request).await;
                dirty = true;
            }
            web_dirty |= dirty;
            tokio::select! {
                ev = screen.next() => {
                    match ev? {
                        ScreenEvent::Input(ev) => {
                            if web.is_some() && app.is_web_session() {
                                web_session_key(&mut app, &mut web, &ev).await;
                            } else if surface == Surface::Terminal {
                                app.on_event(ev);
                            } else if browser::takes_over(&ev) {
                                surface = Surface::Terminal;
                            }
                        }
                        ScreenEvent::Attached => surface = Surface::Terminal,
                        ScreenEvent::Changed => {}
                        #[cfg(unix)]
                        ScreenEvent::Web(reply) => {
                            let _ = reply.send(serve_web(&mut web).await);
                        }
                        #[cfg(unix)]
                        ScreenEvent::Factory(reply) => app.start_factory_for(reply),
                        #[cfg(unix)]
                        ScreenEvent::Prs(reply) => app.start_prs_for(reply),
                        ScreenEvent::Quit => app.should_quit = true,
                    }
                    dirty = true;
                }
                _ = expiry.tick() => {
                    let watched = web.as_ref().is_some_and(|w| w.tabs() > 0)
                        || browser.as_ref().is_some_and(|b| b.terminal.is_some());
                    // A standby is there for when it's asked, however long that takes, and
                    // the inbox for when something comes in.
                    let stays = app.is_standby() || app.is_prs();
                    if screen.expired(app.is_running() || watched || stays) {
                        app.should_quit = true;
                    }
                }
                Some(ev) = browser_event(&mut browser) => {
                    let Some(browser) = &mut browser else { continue };
                    match ev {
                        browser::ClientEvent::Connected(cols, rows) => {
                            browser.terminal = Some(browser::terminal(cols, rows));
                            surface = Surface::Browser;
                        }
                        browser::ClientEvent::Resize(cols, rows) => {
                            if let Some(web) = &mut browser.terminal {
                                web.backend_mut().resize(cols, rows);
                            }
                        }
                        browser::ClientEvent::Input(_) if web.is_some() && app.is_web_session() => {}
                        browser::ClientEvent::Input(ev) => {
                            if surface == Surface::Browser {
                                app.on_event(ev);
                            } else if browser::takes_over(&ev) {
                                surface = Surface::Browser;
                            }
                        }
                        browser::ClientEvent::Disconnected => {
                            browser.terminal = None;
                            surface = Surface::Terminal;
                        }
                    }
                    dirty = true;
                }
                Some(ev) = web_event(&mut web) => {
                    match ev {
                        web::WebEvent::Connected(id) => {
                            if let Some(web) = &mut web {
                                hub_standing(&mut app, web);
                                web.sync(app.web_view());
                                web.welcome(id);
                            }
                        }
                        web::WebEvent::Older { id, before } => {
                            if let Some(web) = &web {
                                web.older(id, before);
                            }
                        }
                        web::WebEvent::Disconnected => {}
                        web::WebEvent::Hub(result) => app.on_web(result),
                        web::WebEvent::Send(text) => app.web_send(text),
                        web::WebEvent::TerminalSend(text) => app.terminal_send(text),
                        web::WebEvent::Interrupt => app.web_interrupt(),
                        web::WebEvent::Approve(choice, reason) => app.web_approve(choice, reason),
                        web::WebEvent::Answer(answers) => app.web_answer(answers),
                        web::WebEvent::Remote { on, key } => app.web_remote(on, &key),
                        web::WebEvent::Close => app.should_quit = true,
                        web::WebEvent::ChefTaken(why) => app.on_chef_taken(why),
                        web::WebEvent::Models { tab, seq } => {
                            if let Some(web) = &web {
                                let replier = web.replier();
                                if let Some(kept) = app.web_models_kept(seq) {
                                    replier.send(tab, kept.to_string());
                                }
                                let models = app.web_models(seq);
                                tokio::spawn(async move {
                                    replier.send(tab, models.await.to_string());
                                });
                            }
                        }
                        web::WebEvent::Backends { tab, seq } => {
                            if let Some(web) = &web {
                                let replier = web.replier();
                                tokio::spawn(app.web_backends(seq, move |reply| {
                                    replier.send(tab, reply.to_string());
                                }));
                            }
                        }
                        web::WebEvent::Backend(id) => app.web_choose_backend(&id),
                        web::WebEvent::Mcp { tab, seq, toggle } => {
                            if let Some(web) = &web {
                                let replier = web.replier();
                                let (now, later) = app.web_mcp(seq, toggle);
                                replier.send(tab, now.to_string());
                                if let Some(later) = later {
                                    tokio::spawn(async move {
                                        replier.send(tab, later.await.to_string());
                                    });
                                }
                            }
                        }
                        web::WebEvent::Ticket {
                            id,
                            title,
                            text,
                            skip_review,
                            left,
                        } => app.take_ticket(id, title, text, skip_review, left),
                        web::WebEvent::TicketBack { id } => app.ticket_taken_back(&id),
                        web::WebEvent::Verdict { go, feedback } => app.verdict(go, &feedback),
                        web::WebEvent::SignIn { op, code } => match op.as_str() {
                            "start" => app.web_sign_in(),
                            "code" => app.web_sign_in_code(&code),
                            "cancel" => app.web_sign_in_cancel(),
                            "check" => app.web_sign_in_check(),
                            _ => {}
                        },
                        web::WebEvent::Start { tab, seq, what, dir } => {
                            if let Some(web) = &web {
                                let replier = web.replier();
                                let reply = app.web_start(seq, &what, &dir);
                                tokio::spawn(async move {
                                    replier.send(tab, reply.await.to_string());
                                });
                            }
                        }
                        web::WebEvent::FactoryOp { tab, seq, request } => {
                            if let Some(web) = &web {
                                let replier = web.replier();
                                let reply = app.factory_op(seq, request);
                                tokio::spawn(async move {
                                    replier.send(tab, reply.await.to_string());
                                });
                            }
                        }
                        web::WebEvent::PrsOp { tab, seq, request } => {
                            if let Some(web) = &web {
                                let replier = web.replier();
                                let reply = app.prs_op(seq, request, replier.clone());
                                tokio::spawn(async move {
                                    replier.send(tab, reply.await.to_string());
                                });
                            }
                        }
                        web::WebEvent::Ask { tab, id, question } => {
                            if let Some(web) = &web {
                                let replier = web.replier();
                                let answer = app.side_question(question);
                                tokio::spawn(async move {
                                    let (text, error) = answer.await;
                                    let reply = serde_json::json!({
                                        "t": "answer", "id": id, "text": text, "error": error,
                                    });
                                    replier.send(tab, reply.to_string());
                                });
                            }
                        }
                    }
                    dirty = true;
                }
                Some(ev) = rx.recv() => {
                    app.on_app_event(ev);
                    // Preserve event order while amortizing a burst of streamed tokens
                    // over one frame. Bound the batch so keyboard input stays responsive.
                    for _ in 0..255 {
                        let Ok(ev) = rx.try_recv() else { break };
                        app.on_app_event(ev);
                    }
                    dirty = true;
                }
                _ = tick.tick(), if app.is_busy() => {
                    app.on_tick();
                    dirty = true;
                }
                _ = tokio::time::sleep_until(next_web), if web_dirty && web.is_some() => {
                    if let Some(web) = &mut web {
                        hub_standing(&mut app, web);
                        web.sync(app.web_view());
                    }
                    web_dirty = false;
                    next_web = tokio::time::Instant::now() + WEB_FRAME;
                }
                _ = tokio::time::sleep_until(next_frame), if dirty => {
                    if let Some(w) = &web {
                        hub_standing(&mut app, w);
                    }
                    let session = web
                        .as_ref()
                        .filter(|_| app.is_web_session())
                        .map(|w| (w.url.as_str(), w.hub_state(), w.tabs()));
                    draw(screen, &mut browser, surface, session, &mut app)?;
                    dirty = false;
                    next_frame = tokio::time::Instant::now() + Duration::from_millis(16);
                }
            }
        }
        Ok(())
    }
    .await;
    app.save_session();
    if let Some(web) = &mut web {
        web.end().await;
    }
    app.finish_saves().await;
    match app.exit_error.take() {
        Some(problem) if result.is_ok() => Err(anyhow::anyhow!(problem)),
        _ => result,
    }
}

/// Draws the TUI on the screen in use and a notice on the other. During a web session
/// (its address and open tabs in `session`) the terminal shows only that.
fn draw(
    screen: &mut Screen,
    browser: &mut Option<Browser>,
    surface: Surface,
    session: Option<(&str, Option<web::HubState<'_>>, usize)>,
    app: &mut App,
) -> Result<()> {
    if let Some((url, remote, tabs)) = session {
        screen.draw(|f| app.draw_web_session(f, url, remote, tabs))?;
        if let Some(Browser {
            server,
            terminal: Some(web),
        }) = browser
        {
            web.draw(|f| browser::draw_notice(f, "tamale is in use in the web UI (/web)."))?;
            server.flush(web);
        }
        return Ok(());
    }
    let Some(Browser {
        server,
        terminal: Some(web),
    }) = browser
    else {
        screen.draw(|f| app.draw(f))?;
        return Ok(());
    };
    if surface == Surface::Browser {
        web.draw(|f| app.draw(f))?;
        screen.draw(|f| {
            browser::draw_notice(
                f,
                "tamale is in use in a browser tab. Press any key to use it here.",
            )
        })?;
    } else {
        screen.draw(|f| app.draw(f))?;
        web.draw(|f| {
            browser::draw_notice(
                f,
                "tamale is in use in the terminal. Press any key or click to use it here.",
            )
        })?;
    }
    server.flush(web);
    Ok(())
}
