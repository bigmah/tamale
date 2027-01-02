use super::view::{USER_BG, fill_user_bands, render_entry, render_quiet};
use super::*;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};
use ratatui::text::Line;

#[test]
fn paste_inserts_multiline_unicode_at_cursor_without_submitting() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.input = "before after".into();
    app.cursor = 7;
    app.on_event(Event::Paste("café\r\n世界\r/paste\n".into()));
    assert_eq!(app.input, "before café\n世界\n/paste\nafter");
    assert_eq!(app.cursor, "before café\n世界\n/paste\n".len());
    assert!(app.history.is_empty());
    assert!(!app.is_running());

    app.on_app_event(AppEvent::ClipboardPasted(Ok("more\r\n".into())));
    assert_eq!(app.input, "before café\n世界\n/paste\nmore\nafter");
    let input = app.input.clone();
    app.on_app_event(AppEvent::ClipboardPasted(Err("unavailable".into())));
    assert_eq!(app.input, input);
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
}

#[test]
fn paste_targets_picker_filter_and_ignores_help() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.picker = Some(ModelPicker {
        filter: "claude-".into(),
        selected: 3,
        ..ModelPicker::default()
    });
    app.on_event(Event::Paste("sonnet".into()));
    let picker = app.picker.as_ref().unwrap();
    assert_eq!(picker.filter, "claude-sonnet");
    assert_eq!(picker.selected, 0);
    assert!(app.input.is_empty());

    app.picker = None;
    app.resume_picker = Some(ResumePicker {
        sessions: vec![],
        filter: String::new(),
        selected: 1,
    });
    app.on_event(Event::Paste("fix\r\nbug".into()));
    assert_eq!(app.resume_picker.as_ref().unwrap().filter, "fix bug");
    assert!(app.input.is_empty());
    app.resume_picker = None;
    app.help_scroll = Some(0);
    app.on_event(Event::Paste("ignored".into()));
    assert!(app.input.is_empty());
    app.help_scroll = None;
    app.effort_picker = Some(0);
    app.on_event(Event::Paste("ignored".into()));
    assert!(app.input.is_empty());
}

#[test]
fn copy_preserves_reply_text_and_selects_conversation_messages() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    assert_eq!(app.copy_text(false), None);
    assert_eq!(app.copy_text(true), None);
    app.entries.push(Entry::User("show code".into()));
    app.entries.push(Entry::Assistant("old reply".into()));
    let reply = "```rust\nlet café = 1;\n```\n";
    app.entries.push(Entry::Assistant(reply.into()));
    app.entries.push(Entry::Info("status".into()));
    app.entries.push(Entry::Assistant(String::new()));
    assert_eq!(app.copy_text(false).as_deref(), Some(reply));
    let all = app.copy_text(true).unwrap();
    assert!(all.contains("You:\nshow code\n\nAssistant:\nold reply"));
    assert!(all.contains(reply));
    assert!(!all.contains("status"));
}

#[test]
fn thinking_command_toggles_and_accepts_explicit_modes() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    assert_eq!(app.settings.model.thinking, agent::Thinking::Adaptive);
    app.command("/thinking");
    assert_eq!(app.settings.model.thinking, agent::Thinking::Off);
    app.command("/thinking");
    assert_eq!(app.settings.model.thinking, agent::Thinking::Adaptive);
    app.command("/thinking off");
    assert_eq!(app.settings.model.thinking, agent::Thinking::Off);
    app.command("/thinking on");
    assert_eq!(app.settings.model.thinking, agent::Thinking::Adaptive);
    app.command("/thinking typo");
    assert_eq!(app.settings.model.thinking, agent::Thinking::Adaptive);
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
}

#[tokio::test]
async fn add_dir_lists_scope_and_accepts_spaces_and_quotes_during_a_turn() {
    let root = std::env::temp_dir().join(format!("tamale-add-dir-{}", session::new_id()));
    std::fs::create_dir_all(root.join("project")).unwrap();
    std::fs::create_dir_all(root.join("shared files")).unwrap();
    std::fs::create_dir_all(root.join("other files")).unwrap();
    let workspace = Workspace {
        cwd: root.join("project"),
        additional_dirs: Vec::new(),
    };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.command("/add-dir list");
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("No additional directories"))
    );
    app.command("/add-dir ../shared files");
    assert_eq!(
        app.workspace.additional_dirs,
        [root.join("shared files").canonicalize().unwrap()]
    );
    app.command("/add-dir \"../shared files\"");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("already in scope")));
    assert_eq!(app.workspace.additional_dirs.len(), 1);
    app.command("/add-dir ../missing");
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
    assert_eq!(app.workspace.additional_dirs.len(), 1);

    let in_flight = app.workspace.clone();
    app.task = Some(tokio::spawn(std::future::pending()));
    app.command("/add-dir '../other files'");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("next message")));
    assert_eq!(in_flight.additional_dirs.len(), 1);
    assert_eq!(app.workspace.additional_dirs.len(), 2);
    app.interrupt();
    app.command("/clear");
    assert_eq!(app.workspace.additional_dirs.len(), 2);
    app.command("/add-dir list");
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("shared files") && t.contains("other files"))
    );

    // /rm-dir takes one back out: by its path, quoted or not, or by its folder's name.
    app.command("/rm-dir");
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("shared files") && t.contains("/rm-dir <path>"))
    );
    assert_eq!(app.workspace.additional_dirs.len(), 2);
    app.command("/rm-dir \"../shared files\"");
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("Removed directory from scope") && t.contains("shared files"))
    );
    assert_eq!(
        app.workspace.additional_dirs,
        [root.join("other files").canonicalize().unwrap()]
    );
    for not_there in ["/rm-dir ../shared files", "/rm-dir .", "/rm-dir ../missing"] {
        app.command(not_there);
        assert!(
            matches!(app.entries.last(), Some(Entry::Error(_))),
            "{not_there}"
        );
    }
    assert_eq!(app.workspace.additional_dirs.len(), 1);
    // During a turn, as adding one: the turn keeps the scope it started with.
    let in_flight = app.workspace.clone();
    app.task = Some(tokio::spawn(std::future::pending()));
    app.command("/rm-dir other files");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("next message")));
    assert_eq!(in_flight.additional_dirs.len(), 1);
    assert!(app.workspace.additional_dirs.is_empty());
    app.interrupt();
    assert_eq!(app.workspace.cwd, root.join("project"));
    std::fs::remove_dir_all(root).unwrap();
}

/// Tests that save sessions point `TAMALE_SESSIONS_DIR` at their own directory; this
/// keeps them from running at the same time.
static SESSIONS_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A sessions directory of its own for a test that saves one only in passing (sending a
/// prompt does), so it lands neither among another test's nor among the user's: held until
/// the test ends, then removed.
struct OwnSessions {
    dir: std::path::PathBuf,
    _env: tokio::sync::MutexGuard<'static, ()>,
}

async fn own_sessions() -> OwnSessions {
    let env = SESSIONS_ENV.lock().await;
    let dir = std::env::temp_dir().join(format!("tamale-sessions-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", &dir) };
    OwnSessions { dir, _env: env }
}

impl Drop for OwnSessions {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn sessions_are_saved_and_resumed() {
    let _env = SESSIONS_ENV.lock().await;
    let dir = std::env::temp_dir().join(format!("tamale-resume-test-{}", session::new_id()));
    for name in ["startup", "shared", "later", "removed"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", &dir) };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let mut workspace = Workspace::current().unwrap();
    workspace.add_dir(&dir.join("startup")).unwrap();
    let (mut app, _rx) =
        App::new_with_channel(client, test_settings("claude-sonnet-4-6"), workspace);
    app.command("/resume");
    assert!(app.resume_picker.is_none());

    app.entries.push(Entry::User("fix the bug\nmore".into()));
    app.entries.push(Entry::Assistant("done".into()));
    app.history = vec![Message::user("fix the bug"), Message::assistant("done")];
    app.context_tokens = 1234;
    app.save_session();
    let first = app.session_id.clone();
    // Adding a directory after a prompt immediately updates the saved scope.
    app.command(&format!("/add-dir {}", dir.join("shared").display()));
    app.command(&format!("/add-dir {}", dir.join("removed").display()));
    std::fs::remove_dir(dir.join("removed")).unwrap();

    app.command("/clear");
    assert_ne!(app.session_id, first);
    assert!(app.history.is_empty());
    app.command(&format!("/add-dir {}", dir.join("later").display()));

    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    app.command("/resume");
    let picker = app.resume_picker.as_ref().expect("picker opens");
    assert_eq!(picker.sessions.len(), 1);
    assert_eq!(picker.sessions[0].title, "fix the bug");
    app.on_event(key(KeyCode::Enter));
    assert!(app.resume_picker.is_none());
    assert_eq!(app.session_id, first);
    assert_eq!(app.history.len(), 2);
    assert_eq!(app.context_tokens, 1234);
    assert_eq!(
        app.workspace.additional_dirs,
        [
            dir.join("startup").canonicalize().unwrap(),
            dir.join("shared").canonicalize().unwrap()
        ]
    );
    assert!(app.entries.iter().any(|e| matches!(e, Entry::Error(t) if t.contains("Couldn't restore scoped directory") && t.contains("removed"))));
    assert!(
        app.entries
            .iter()
            .any(|e| matches!(e, Entry::User(t) if t.starts_with("fix")))
    );
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("Resumed")));

    // The current session is excluded, and numeric/id arguments work.
    app.command("/resume 1");
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
    app.command("/clear");
    app.command(&format!("/resume {}", &first[..first.len() - 2]));
    assert_eq!(app.session_id, first);

    app.save_session();
    app.command("/clear");
    let second = app.session_id.clone();
    app.entries.push(Entry::User("another session".into()));
    app.history = vec![Message::user("another session")];
    for n in 0..100 {
        app.context_tokens = n;
        app.save_session();
    }
    app.finish_saves().await;
    assert_eq!(session::load(&first).unwrap().history.len(), 2);
    assert_eq!(
        session::load(&first).unwrap().additional_dirs,
        app.workspace.additional_dirs
    );
    let latest = session::load(&second).unwrap();
    assert_eq!(latest.context_tokens, 99);
    assert_eq!(latest.history, app.history);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn backend_and_model_are_picked_from_the_footer() {
    use super::FooterTab;
    use crossterm::event::{MouseButton, MouseEvent};
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    app.models = Some(vec![]);
    let lines = screen_lines(&mut app, 120, 30);
    let row = &lines[29];
    assert!(
        row.starts_with(" backend Anthropic API ▾  model claude-sonnet-4-6 ▾  │ ctx "),
        "{row}"
    );
    assert!(row.contains("· $0.00 "), "{row}");
    for gone in ["thinking", "auto", "↑0", "↓0"] {
        assert!(!row.contains(gone), "{gone} in {row}");
    }

    // ↓ twice from the prompt reaches the backend, → the model; Enter opens its picker.
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.tab_focus, Some(FooterTab::Backend));
    app.on_event(key(KeyCode::Left));
    assert_eq!(
        app.tab_focus,
        Some(FooterTab::Backend),
        "nothing further left"
    );
    app.on_event(key(KeyCode::Right));
    assert_eq!(app.tab_focus, Some(FooterTab::Model));
    app.on_event(key(KeyCode::Right));
    assert_eq!(
        app.tab_focus,
        Some(FooterTab::Model),
        "nothing further right"
    );
    app.on_event(key(KeyCode::Enter));
    assert!(app.picker.is_some());
    assert_eq!(app.tab_focus, None, "back in the prompt once picked");
    app.on_event(key(KeyCode::Esc));
    assert!(app.picker.is_none());

    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Enter));
    assert!(app.backend_picker.is_some());
    assert_eq!(app.tab_focus, None);
    app.on_event(key(KeyCode::Esc));
    assert!(app.backend_picker.is_none());

    // Each can be clicked, too.
    let click = |column| {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: 29,
            modifiers: KeyModifiers::NONE,
        })
    };
    screen_lines(&mut app, 120, 30);
    app.on_event(click(30));
    assert!(app.picker.is_some());
    app.on_event(key(KeyCode::Esc));
    screen_lines(&mut app, 120, 30);
    app.on_event(click(12));
    assert!(app.backend_picker.is_some());
}

#[test]
fn footer_tabs_open_by_click_or_by_down_arrows_enter() {
    use super::{FooterTab, WebRequest};
    use crossterm::event::{MouseButton, MouseEvent};
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    app.settings.hub.key = Some(tamale_hub_protocol::encode_key(&[1; 32]));
    let lines = screen_lines(&mut app, 100, 30);
    let footer = &lines[28];
    assert!(
        footer.starts_with(" ≡ Sessions  ⇄ Remote off │ ◉ Web "),
        "{footer}"
    );

    let click = |column, row| {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    app.on_event(click(26, 28));
    assert!(
        app.take_web_request().is_none(),
        "a click elsewhere does nothing"
    );
    app.on_event(click(30, 28));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Open { lan: true })
    ));
    app.on_event(click(15, 28));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: true })
    ));

    // In the prompt ← and → move the cursor; ↓ past its last line focuses the first tab.
    type_text(&mut app, "hi");
    app.on_event(key(KeyCode::Left));
    assert!(app.take_web_request().is_none());
    assert_eq!(app.cursor, 1);
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.tab_focus, Some(FooterTab::Sessions));
    // Holding ↓ through the history goes on to the backend, but doesn't open anything.
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.tab_focus, Some(FooterTab::Backend));
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.tab_focus, Some(FooterTab::Backend));
    assert!(app.sessions_picker.is_none() && app.backend_picker.is_none());
    // ↑ goes back up to the tabs.
    app.on_event(key(KeyCode::Up));
    assert_eq!(app.tab_focus, Some(FooterTab::Sessions));
    // → only highlights Remote; Enter opens it.
    app.on_event(key(KeyCode::Right));
    assert_eq!(app.tab_focus, Some(FooterTab::Remote));
    assert!(app.take_web_request().is_none());
    app.on_event(key(KeyCode::Enter));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: true })
    ));
    // Web works the same way, and without a repository it's the last one.
    app.on_event(key(KeyCode::Right));
    assert_eq!(app.tab_focus, Some(FooterTab::Web));
    assert!(app.take_web_request().is_none());
    app.on_event(key(KeyCode::Enter));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Open { lan: true })
    ));
    app.on_event(key(KeyCode::Right));
    assert_eq!(app.tab_focus, Some(FooterTab::Web), "nothing further right");
    for _ in 0..3 {
        app.on_event(key(KeyCode::Left));
    }
    assert_eq!(
        app.tab_focus,
        Some(FooterTab::Sessions),
        "nothing further left"
    );
    // ↑, Esc and typing all go back to the prompt; typing still types.
    app.on_event(key(KeyCode::Up));
    assert_eq!(app.tab_focus, None);
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Esc));
    assert_eq!(app.tab_focus, None);
    app.on_event(key(KeyCode::Down));
    type_text(&mut app, "!");
    assert_eq!(app.tab_focus, None);
    assert_eq!(app.input, "h!i");
    app.input.clear();
    app.cursor = 0;

    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    )));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Open { lan: true })
    ));
    app.command("/web");
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Open { lan: true })
    ));
    app.command("/web local");
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Open { lan: false })
    ));
    for command in ["/remote", "/remote on"] {
        app.command(command);
        assert!(matches!(
            app.take_web_request(),
            Some(WebRequest::Remote { on: true })
        ));
    }
    app.command("/remote off");
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: false })
    ));
    // A key given here is used for this run, and connects, keeping the conversation.
    let key = tamale_hub_protocol::encode_key(&[7; 32]);
    app.command(&format!("/remote {key}"));
    assert_eq!(app.settings.hub.key_bytes(), Ok([7; 32]));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: true })
    ));
    app.command("/remote thk_nope");
    assert!(app.take_web_request().is_none());
    assert_eq!(app.settings.hub.key_bytes(), Ok([7; 32]));
    // Not while connected with another one.
    app.set_hub_viewers(Some(0));
    app.command(&format!(
        "/remote {}",
        tamale_hub_protocol::encode_key(&[8; 32])
    ));
    assert!(app.take_web_request().is_none());
    assert_eq!(app.settings.hub.key_bytes(), Ok([7; 32]));
    app.set_hub_viewers(None);
    // Keys come from the hub's site, so `pair` and `rekey` went with the pairing key.
    for command in [
        "/remote nonsense",
        "/remote pair",
        "/remote rekey",
        "/web remote",
    ] {
        app.command(command);
        assert!(app.take_web_request().is_none(), "{command}");
    }
}

#[test]
fn the_remote_tab_says_whether_the_hub_is_connected_and_stays_clickable() {
    use super::WebRequest;
    use crossterm::event::{MouseButton, MouseEvent};
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    let footer = |app: &mut App| screen_lines(app, 100, 30)[28].clone();
    // Without a key, it says so before anyone counts on reaching the session.
    assert!(footer(&mut app).contains("⇄ Remote no key"));
    app.settings.hub.key = Some(tamale_hub_protocol::encode_key(&[1; 32]));
    assert!(footer(&mut app).contains("⇄ Remote off"));
    // Still being tried isn't reachable yet.
    app.set_hub_viewers(Some(0));
    assert!(footer(&mut app).contains("⇄ Remote connecting"));
    app.set_hub_live(true);
    let on = footer(&mut app);
    assert!(on.starts_with(" ≡ Sessions  ⇄ Remote on │ ◉ Web "), "{on}");
    // The narrower tab is still where a click lands, on it and on Web beside it.
    let click = |column| {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: 28,
            modifiers: KeyModifiers::NONE,
        })
    };
    app.on_event(click(15));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: true })
    ));
    app.on_event(click(28));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Open { .. })
    ));
    app.set_hub_viewers(Some(2));
    assert!(footer(&mut app).contains("⇄ Remote on · 2 viewing"));
    app.set_hub_viewers(None);
    assert!(
        footer(&mut app).contains("⇄ Remote off"),
        "a stale live doesn't count"
    );
}

#[test]
fn the_web_session_screen_shows_what_became_of_the_hub() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    let screen_at = |url: &str, remote| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 60)).unwrap();
        terminal
            .draw(|f| app.draw_web_session(f, url, remote, 0))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..60)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let screen = |remote| screen_at("http://127.0.0.1:1/?t=x", remote);
    use crate::web::HubState;
    let refused = screen(Some(HubState::Connecting(Some(
        "The hub refused this session".into(),
    ))));
    assert!(
        refused.contains("The hub refused this session"),
        "{refused}"
    );
    assert!(!refused.contains("anywhere through the hub"));
    assert!(screen(Some(HubState::Connecting(None))).contains("Connecting to the hub"));
    let live = screen(Some(HubState::Live("https://hub.example/open/ab")));
    assert!(live.contains("https://hub.example/open/ab"), "{live}");
    assert!(
        live.contains("back to the session"),
        "esc says what it does"
    );
    assert!(live.contains("turn remote off"), "{live}");
    let local = screen(None);
    assert!(!local.contains("hub"));
    assert!(local.contains("stop serving"), "{local}");
    assert!(!local.contains("turn remote off"), "{local}");
    // On the network, esc still closes it: the TUI wouldn't show it's open.
    let lan = screen_at(
        "http://192.168.1.2:1/?t=x",
        Some(HubState::Live("https://hub.example/open/ab")),
    );
    assert!(lan.contains("stop serving"), "{lan}");
}

#[test]
fn mouse_wheel_scrolls_chat_help_and_pickers() {
    use crossterm::event::MouseEvent;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    assert!(
        app.settings.ui.mouse,
        "wheel scrolling must work without /mouse on"
    );
    let wheel = |kind| {
        Event::Mouse(MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        })
    };
    app.on_event(wheel(MouseEventKind::ScrollUp));
    app.on_event(wheel(MouseEventKind::ScrollUp));
    assert_eq!(app.scroll_back, 2 * WHEEL_LINES);
    app.on_event(wheel(MouseEventKind::ScrollDown));
    assert_eq!(app.scroll_back, WHEEL_LINES);
    // Pasting must leave the viewport alone and never submit the prompt; copying
    // must still return the full reply while scrolled up.
    app.entries
        .push(Entry::Assistant("A reply worth copying".into()));
    app.on_event(Event::Paste("first line\r\nsecond line".into()));
    assert_eq!(app.input, "first line\nsecond line");
    assert_eq!(app.scroll_back, WHEEL_LINES);
    assert!(app.history.is_empty());
    assert_eq!(
        app.copy_text(false).as_deref(),
        Some("A reply worth copying")
    );
    app.on_event(wheel(MouseEventKind::ScrollDown));
    app.on_event(wheel(MouseEventKind::ScrollDown));
    assert_eq!(app.scroll_back, 0);

    app.command("/help");
    app.on_event(wheel(MouseEventKind::ScrollDown));
    assert_eq!(app.help_scroll, Some(WHEEL_LINES));
    assert_eq!(app.scroll_back, 0);
    app.help_scroll = None;

    app.command("/effort");
    app.on_event(wheel(MouseEventKind::ScrollDown));
    assert_eq!(app.effort_picker, Some(1));
    app.on_event(wheel(MouseEventKind::ScrollUp));
    app.on_event(wheel(MouseEventKind::ScrollUp));
    assert_eq!(app.effort_picker, Some(0));
}

#[test]
fn the_model_picker_sets_the_effort_that_goes_with_the_model() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let mut settings = test_settings("claude-sonnet-4-6");
    settings.model.effort = Some(agent::Effort::Medium);
    let (mut app, _rx) = App::new_with_channel(client, settings, Workspace::current().unwrap());
    let models = |ids: &[&str]| {
        ids.iter()
            .map(|id| ModelInfo {
                id: id.to_string(),
                name: id.to_string(),
            })
            .collect::<Vec<_>>()
    };
    app.models = Some(models(&["claude-opus-5-5", "claude-sonnet-4-6"]));
    app.models_at = Some(std::time::Instant::now());
    app.command("/model");
    // It opens on the model and the effort in use, and says which keys are the effort's.
    let picker = app.picker.as_ref().unwrap();
    assert_eq!((picker.selected, picker.effort), (1, 2));
    let shown = screen(&mut app);
    assert!(
        shown.contains("Effort:  default  low  medium  high  xhigh  max"),
        "{shown}"
    );
    assert!(shown.contains("←/→ effort"), "{shown}");
    // ←/→ stop at the ends; Tab goes round. Nothing changes until Enter.
    app.on_event(key(KeyCode::Right));
    app.on_event(key(KeyCode::Right));
    assert_eq!(app.picker.as_ref().unwrap().effort, 4);
    for _ in 0..4 {
        app.on_event(key(KeyCode::Right));
    }
    assert_eq!(app.picker.as_ref().unwrap().effort, 5);
    app.on_event(key(KeyCode::Tab));
    assert_eq!(app.picker.as_ref().unwrap().effort, 0);
    app.on_event(key(KeyCode::BackTab));
    app.on_event(key(KeyCode::Left));
    assert_eq!(app.picker.as_ref().unwrap().effort, 4);
    assert_eq!(app.settings.model.effort, Some(agent::Effort::Medium));
    // The arrows leave the filter and the model picked alone.
    assert_eq!(app.picker.as_ref().unwrap().selected, 1);
    assert!(app.picker.as_ref().unwrap().filter.is_empty());
    // Enter takes the model and the effort together.
    app.on_event(key(KeyCode::Up));
    app.on_event(key(KeyCode::Enter));
    assert!(app.picker.is_none());
    assert_eq!(app.settings.model.name, "claude-opus-5-5");
    assert_eq!(app.settings.model.effort, Some(agent::Effort::XHigh));

    // On the model in use, Enter changes the effort alone; Esc changes neither.
    app.command("/model");
    app.on_event(key(KeyCode::Left));
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.settings.model.name, "claude-opus-5-5");
    assert_eq!(app.settings.model.effort, Some(agent::Effort::High));
    app.command("/model");
    app.on_event(key(KeyCode::Left));
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Esc));
    assert_eq!(app.settings.model.name, "claude-opus-5-5");
    assert_eq!(app.settings.model.effort, Some(agent::Effort::High));
    // A model picked without touching the effort keeps the effort there was.
    app.command("/model");
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.settings.model.name, "claude-sonnet-4-6");
    assert_eq!(app.settings.model.effort, Some(agent::Effort::High));
}

#[test]
fn ctrl_g_opens_the_effort_picker_which_marks_the_level_in_use() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let mut settings = test_settings("claude-sonnet-4-6");
    settings.model.effort = Some(agent::Effort::High);
    let (mut app, _rx) = App::new_with_channel(client, settings, Workspace::current().unwrap());
    let ctrl_g = || Event::Key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
    type_text(&mut app, "half a prompt");
    app.on_event(ctrl_g());
    assert_eq!(app.effort_picker, Some(3));
    assert_eq!(app.input, "half a prompt");
    let lines = screen_lines(&mut app, 100, 30);
    let row = |what: &str| {
        lines
            .iter()
            .find(|line| line.contains(what))
            .unwrap_or_else(|| panic!("no {what} in {lines:#?}"))
            .clone()
    };
    assert!(row("Select effort").contains("claude-sonnet-4-6"));
    assert!(
        row("Thorough  ").contains("● 4 high"),
        "{}",
        row("Thorough  ")
    );
    assert!(row("Thorough  ").contains("(current)"));
    // Every description starts in the same column.
    let column = |what: &str| row(what).find(what).unwrap();
    assert_eq!(column("Let the API decide"), column("Maximum thoroughness"));
    // The API takes every level, so there's nothing to say about any.
    assert!(!lines.iter().any(|line| line.contains("not taken here")));
    app.on_event(key(KeyCode::Char('2')));
    assert_eq!(app.effort_picker, None);
    assert_eq!(app.settings.model.effort, Some(agent::Effort::Low));
    // In vim's Normal mode too, where a plain g is a motion.
    app.command("/vim on");
    app.on_event(key(KeyCode::Esc));
    app.on_event(ctrl_g());
    assert_eq!(app.effort_picker, Some(1));
    app.on_event(key(KeyCode::Esc));
    // The footer has the effort beside the model it goes with.
    let footer = screen_lines(&mut app, 120, 30)[29].clone();
    assert!(
        footer.contains("claude-sonnet-4-6 ▾  effort low │ ctx"),
        "{footer}"
    );
}

#[test]
fn a_backend_that_takes_only_some_efforts_says_so_in_the_picker_and_to_the_page() {
    let (mut app, _rx) = App::new_with_channel(
        compat_backend("http://127.0.0.1:9/v1/"),
        test_settings("served-model"),
        Workspace::current().unwrap(),
    );
    let efforts = app.backend.efforts("served-model");
    assert_eq!(
        efforts.taken,
        Some(vec![
            agent::Effort::Low,
            agent::Effort::Medium,
            agent::Effort::High
        ])
    );
    assert!(efforts.takes(None) && efforts.takes(Some(agent::Effort::High)));
    assert!(!efforts.takes(Some(agent::Effort::Max)));
    app.command("/effort");
    let shown = screen_lines(&mut app, 100, 30).join("\n");
    assert!(
        shown.contains("This provider takes low, medium and high"),
        "{shown}"
    );
    assert_eq!(shown.matches("(not taken here)").count(), 2, "{shown}");
    app.on_event(key(KeyCode::Esc));
    // The page is told which it can offer, and why; and the choices' own lines are the
    // ones this picker shows.
    let status = app.web_view().status;
    assert_eq!(
        status.efforts,
        Some(vec!["low".to_string(), "medium".into(), "high".into()])
    );
    assert!(status.effort_note.contains("sent as high"));
    let offered: Vec<&str> = status.effort_choices().iter().map(|c| c.0).collect();
    assert_eq!(offered, ["default", "low", "medium", "high"]);
    for ((effort, desc), (level, line)) in EFFORT_CHOICES.iter().zip(tamale_core::wire::EFFORTS) {
        assert_eq!((effort_label(*effort), *desc), (level, line));
    }
    // The Anthropic API takes them all, and its page is told nothing.
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    let status = app.web_view().status;
    assert_eq!((&status.efforts, status.effort_note.as_str()), (&None, ""));
    assert_eq!(status.effort_choices().len(), 6);
}

#[test]
fn a_page_is_told_where_the_session_stands_with_the_hub_and_can_change_it() {
    use super::WebRequest;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    let remote = |app: &App| app.web_view().status.remote.unwrap();
    // No key: off, and nothing to connect with. The hub's site is where a key is made.
    let now = remote(&app);
    assert_eq!(
        (now.state.as_str(), now.key, now.url.as_str()),
        ("off", false, "")
    );
    assert_eq!(now.site, "https://tamale-hub.com");
    // Pressed without one, the session says what's missing (the event loop does, which
    // has the hub's connection): it's asked to connect behind the terminal.
    app.web_remote(true, "");
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::RemoteBehind)
    ));
    // A key pasted in the page is this run's, and never comes back.
    app.web_remote(true, "thk_nope");
    assert!(app.take_web_request().is_none());
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("isn't a key")));
    let key = tamale_hub_protocol::encode_key(&[7; 32]);
    app.web_remote(true, &format!(" {key} "));
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::RemoteBehind)
    ));
    assert_eq!(app.settings.hub.key_bytes(), Ok([7; 32]));
    let now = remote(&app);
    assert_eq!((now.state.as_str(), now.key), ("off", true));
    assert!(
        !serde_json::to_string(&app.web_view().status)
            .unwrap()
            .contains("thk_")
    );
    // Connecting, then on, with the link that opens it through the hub.
    app.set_hub_viewers(Some(0));
    app.set_hub_live(false);
    let now = remote(&app);
    assert_eq!(now.state, "connecting");
    assert_eq!(now.url, crate::web::hub_link("wss://tamale-hub.com"));
    assert!(now.url.starts_with("https://tamale-hub.com/open/"));
    app.set_hub_live(true);
    assert!(remote(&app).on());
    // Pressed again while it's on: nothing more to do.
    app.web_remote(true, "");
    assert!(app.take_web_request().is_none());
    // Off is `/remote off`.
    app.web_remote(false, "");
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: false })
    ));
    app.set_hub_viewers(None);
    assert_eq!(remote(&app).state, "off");
    // `/remote` typed in a page connects without the terminal's screen for it too, and
    // the rest of the command is the terminal's.
    app.web_send("/remote".into());
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::RemoteBehind)
    ));
    app.web_send("/remote on".into());
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::RemoteBehind)
    ));
    app.web_send("/remote off".into());
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: false })
    ));
    app.command("/remote");
    assert!(matches!(
        app.take_web_request(),
        Some(WebRequest::Remote { on: true })
    ));
}

#[test]
fn effort_command_opens_picker_and_arrows_select() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    app.command("/effort");
    assert_eq!(app.effort_picker, Some(0));
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.effort_picker, None);
    assert_eq!(app.settings.model.effort, Some(agent::Effort::Medium));

    // Reopening starts on the current level; Esc cancels without changes.
    app.command("/effort");
    assert_eq!(app.effort_picker, Some(2));
    app.on_event(key(KeyCode::Up));
    app.on_event(key(KeyCode::Esc));
    assert_eq!(app.settings.model.effort, Some(agent::Effort::Medium));

    // Number keys jump straight to a level.
    app.command("/effort");
    app.on_event(key(KeyCode::Char('6')));
    assert_eq!(app.settings.model.effort, Some(agent::Effort::Max));

    app.command("/effort default");
    assert_eq!(app.settings.model.effort, None);
}

#[test]
fn quiet_mode_collapses_tool_calls_and_verbose_toggles() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    assert!(!app.settings.ui.verbose);
    let tool = |n: usize| Entry::Tool {
        name: "bash".into(),
        summary: format!("cmd {n}"),
        description: format!("Step {n}"),
        output: Some(("line a\nline b".into(), false)),
    };
    let entries: Vec<Entry> = (0..7).map(tool).collect();
    let text = |lines: &[Line]| -> Vec<String> { lines.iter().map(|l| l.to_string()).collect() };

    let mut quiet = Vec::new();
    render_quiet(&entries, 80, &mut quiet);
    let quiet = text(&quiet);
    assert!(quiet[0].contains("2 earlier steps"));
    assert!(
        quiet
            .iter()
            .any(|l| l.contains("Step 6") && l.contains("bash cmd 6"))
    );
    assert!(
        !quiet
            .iter()
            .any(|l| l.contains("cmd 1") || l.contains("line a"))
    );

    let mut verbose = Vec::new();
    for e in &entries {
        render_entry(e, true, 80, &mut verbose);
    }
    assert!(text(&verbose).iter().any(|l| l.contains("line a")));

    app.command("/verbose");
    assert!(app.settings.ui.verbose);
    app.command("/verbose off");
    assert!(!app.settings.ui.verbose);
    app.command("/verbose on");
    assert!(app.settings.ui.verbose);
}

fn test_settings(model: &str) -> Settings {
    let mut settings = Settings::default();
    settings.model.name = model.into();
    settings
}

#[test]
fn configured_settings_reach_status_and_runtime_commands() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let mut settings = test_settings("configured-model");
    settings.model.context_window = Some(500_000);
    settings.model.thinking = agent::Thinking::Off;
    settings.model.effort = Some(agent::Effort::Low);
    settings.ui.mouse = false;
    settings.ui.verbose = true;
    let (mut app, _rx) = App::new_with_channel(client, settings, Workspace::current().unwrap());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 24)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    for expected in ["configured-model", "500k", "effort low", "verbose"] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    // Thinking and the default permission mode aren't worth a place in the footer.
    assert!(!text.contains("thinking"), "{text}");
    assert!(!text.contains(" auto "), "{text}");
    assert!(!app.settings.ui.mouse);
    app.command("/verbose off");
    app.command("/thinking on");
    app.command("/effort high");
    app.command("/model another-model");
    assert!(!app.settings.ui.verbose);
    let turn = app.settings.turn_config(0);
    assert_eq!(turn.reasoning.thinking, agent::Thinking::Adaptive);
    assert_eq!(turn.reasoning.effort, Some(agent::Effort::High));
    assert_eq!(turn.context_window, 500_000);
}

/// Run with `cargo test --release perf_transcript -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn perf_transcript() {
    use std::time::Instant;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    for i in 0..1000 {
        app.entries.push(Entry::User(format!(
            "Request {i}: inspect the implementation"
        )));
        app.entries.push(Entry::Assistant(
            "# Findings\nThe implementation uses `cached data` and **styled text**. ".repeat(10),
        ));
    }
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    let start = Instant::now();
    terminal.draw(|f| app.draw(f)).unwrap();
    println!("transcript cold draw: {:?}", start.elapsed());
    let start = Instant::now();
    for _ in 0..100 {
        terminal.draw(|f| app.draw(f)).unwrap();
    }
    println!(
        "transcript unchanged draw: {:?}/frame",
        start.elapsed() / 100
    );
    let start = Instant::now();
    for _ in 0..100 {
        app.on_event(Event::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
        )));
        terminal.draw(|f| app.draw(f)).unwrap();
    }
    println!("transcript typing: {:?}/frame", start.elapsed() / 100);
    app.task = Some(tokio::spawn(std::future::pending()));
    app.on_app_event(AppEvent::Agent(
        app.turn,
        AgentEvent::TextDelta("a long streamed response with `code`\n".repeat(5000)),
    ));
    terminal.draw(|f| app.draw(f)).unwrap();
    let start = Instant::now();
    for _ in 0..100 {
        app.on_app_event(AppEvent::Agent(
            app.turn,
            AgentEvent::TextDelta("more streamed `code`\n".into()),
        ));
        terminal.draw(|f| app.draw(f)).unwrap();
    }
    println!("transcript streaming: {:?}/frame", start.elapsed() / 100);
    app.task.take().unwrap().abort();
}

#[tokio::test]
async fn continuation_keeps_completed_text_when_the_next_request_retries() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.task = Some(tokio::spawn(std::future::pending()));
    app.on_agent(
        app.turn,
        AgentEvent::TextDelta("Completed first chunk".into()),
    );
    app.on_agent(app.turn, AgentEvent::Continuing("Continuing…".into()));
    assert!(app.is_running());
    app.on_agent(
        app.turn,
        AgentEvent::TextDelta("Failed second chunk".into()),
    );
    app.on_agent(
        app.turn,
        AgentEvent::Retry {
            attempt: 1,
            delay: std::time::Duration::ZERO,
            error: "timeout".into(),
        },
    );
    assert!(
        app.entries
            .iter()
            .any(|e| matches!(e, Entry::Assistant(t) if t == "Completed first chunk"))
    );
    assert!(
        !app.entries
            .iter()
            .any(|e| matches!(e, Entry::Assistant(t) if t == "Failed second chunk"))
    );
    app.task.take().unwrap().abort();
}

#[tokio::test]
async fn agent_events_refresh_cached_text_tools_retries_and_clear() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.task = Some(tokio::spawn(std::future::pending()));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let mut screen = |app: &mut App| {
        terminal.draw(|frame| app.draw(frame)).unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    app.on_agent(app.turn, AgentEvent::TextDelta("partial response".into()));
    assert!(screen(&mut app).contains("partial response"));
    app.on_agent(
        app.turn,
        AgentEvent::TextDelta("\n```rust\nlet x = 1;\n```".into()),
    );
    assert!(screen(&mut app).contains("let x = 1;"));
    app.on_agent(
        app.turn,
        AgentEvent::Retry {
            attempt: 1,
            delay: std::time::Duration::ZERO,
            error: "try again".into(),
        },
    );
    let retried = screen(&mut app);
    assert!(!retried.contains("partial response"));
    assert!(retried.contains("try again"));
    app.on_agent(
        app.turn,
        AgentEvent::ToolCall {
            name: "bash".into(),
            summary: "test".into(),
            description: "Run tests".into(),
        },
    );
    assert!(screen(&mut app).contains("Run tests"));
    app.on_agent(
        app.turn,
        AgentEvent::ToolResult {
            output: "test output".into(),
            is_error: true,
        },
    );
    app.command("/verbose on");
    assert!(screen(&mut app).contains("test output"));
    app.on_agent(app.turn, AgentEvent::TextDelta("final response".into()));
    assert!(screen(&mut app).contains("final response"));
    app.on_agent(app.turn, AgentEvent::Done);
    app.command("/clear");
    let cleared = screen(&mut app);
    assert!(!cleared.contains("final response"));
    assert!(cleared.contains("Conversation cleared"));
}

#[tokio::test]
async fn undo_and_rewind_restore_files_and_conversation() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-undo-test-{}", session::new_id()));
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: work.clone(),
        additional_dirs: Vec::new(),
    };
    let (mut app, _rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.command("/undo");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("Nothing to undo")));

    let existing = work.join("main.rs");
    let created = work.join("new.rs");
    std::fs::write(&existing, "original").unwrap();
    // What the agent does during a turn: snapshot, then write.
    let first = app.begin_turn("edit main".into()).checkpoint.unwrap();
    first.lock().unwrap().before_write(&existing).unwrap();
    std::fs::write(&existing, "edited").unwrap();
    first.lock().unwrap().command_ran().unwrap();
    app.history.push(Message::assistant("edited main"));
    app.entries.push(Entry::Assistant("edited main".into()));
    let second = app.begin_turn("add a file".into()).checkpoint.unwrap();
    second.lock().unwrap().before_write(&created).unwrap();
    std::fs::write(&created, "new").unwrap();
    app.history.push(Message::assistant("added"));
    app.entries.push(Entry::Assistant("added".into()));

    app.command("/undo");
    assert!(!created.exists());
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "edited");
    assert_eq!(app.history.len(), 2);
    assert_eq!(app.input, "add a file");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("1 file restored")));
    assert_eq!(app.checkpoints.len(), 1);

    // An interrupted turn's follow-up prompt merges into the same user message.
    app.input.clear();
    app.history.push(Message::user("interrupted"));
    app.begin_turn("follow-up".into());
    app.command("/rewind");
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Enter));
    assert!(app.rewind_picker.is_none());
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "original");
    assert!(app.history.is_empty());
    assert_eq!(app.input, "edit main");
    let note = app
        .entries
        .iter()
        .rev()
        .find_map(|e| match e {
            Entry::Info(t) => Some(t.clone()),
            _ => None,
        })
        .unwrap();
    assert!(
        note.contains("1 file restored; 1 shell command not reverted"),
        "{note}"
    );
    assert!(app.checkpoints.is_empty());

    // Rewinding only the follow-up keeps the interrupted prompt.
    app.input.clear();
    app.history = vec![Message::user("interrupted")];
    app.begin_turn("follow-up".into());
    app.command("/undo");
    assert_eq!(app.history, [Message::user("interrupted")]);

    // After compaction, only files are restored.
    app.begin_turn("later".into());
    app.on_agent(
        app.turn,
        AgentEvent::Compacted {
            usage: Default::default(),
            before: 10,
            after: 1,
        },
    );
    let len = app.history.len();
    app.command("/undo");
    assert_eq!(app.history.len(), len);
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("not rewound")));
    app.finish_saves().await;
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn approval_prompt_answers_and_mode_cycles() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let open = |app: &mut App, ready: bool| {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let mut prompt = approval::Prompt::new(
            "bash".into(),
            "cargo test".into(),
            "Run tests".into(),
            vec!["bash:cargo test*".into()],
            reply,
        );
        if ready {
            prompt.shown -= std::time::Duration::from_secs(1);
        }
        app.approval = Some(prompt);
        answer
    };

    // Keys typed right as the prompt opens don't answer it.
    let mut answer = open(&mut app, false);
    app.on_event(key(KeyCode::Char('y')));
    assert!(app.approval.is_some() && answer.try_recv().is_err());

    let mut answer = open(&mut app, true);
    app.on_event(key(KeyCode::Char('a')));
    assert!(matches!(
        answer.try_recv(),
        Ok(permissions::Approval::Allow)
    ));
    assert!(app.approval.is_none());
    let decision = app
        .permissions
        .lock()
        .unwrap()
        .check("bash", &serde_json::json!({"command": "cargo test -q"}));
    assert_eq!(decision, permissions::Decision::Allow);

    let mut answer = open(&mut app, true);
    app.on_event(key(KeyCode::Char('n')));
    app.on_event(Event::Paste("try ".into()));
    for c in "make".chars() {
        app.on_event(key(KeyCode::Char(c)));
    }
    assert!(app.input.is_empty());
    app.on_event(key(KeyCode::Enter));
    assert!(matches!(
        answer.try_recv(),
        Ok(permissions::Approval::Deny { reason: Some(r) }) if r == "try make"
    ));

    // Esc closes the prompt, which denies the call.
    let mut answer = open(&mut app, true);
    app.on_event(key(KeyCode::Esc));
    assert!(app.approval.is_none());
    assert!(answer.try_recv().is_err());

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
    let screen =
        |app: &mut App, terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>| {
            terminal.draw(|frame| app.draw(frame)).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
    let _answer = open(&mut app, true);
    let text = screen(&mut app, &mut terminal);
    assert!(
        text.contains("Allow bash?") && text.contains("cargo test") && text.contains("Run tests")
    );
    app.approval = None;

    // The default mode goes unsaid; the others are shown.
    assert!(!screen(&mut app, &mut terminal).contains(" auto "));
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::BackTab,
        KeyModifiers::SHIFT,
    )));
    assert!(screen(&mut app, &mut terminal).contains(" read-only "));
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::BackTab,
        KeyModifiers::SHIFT,
    )));
    assert!(screen(&mut app, &mut terminal).contains(" ask "));
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::BackTab,
        KeyModifiers::SHIFT,
    )));
    assert!(screen(&mut app, &mut terminal).contains(" accept-edits "));
    app.command("/permissions auto");
    assert_eq!(
        app.permissions.lock().unwrap().mode,
        permissions::Mode::Auto
    );
    app.command("/permissions");
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("Permission mode: auto"))
    );
}

#[test]
fn status_shows_the_backend_below_the_tabs_even_with_a_long_cwd() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let mut workspace = Workspace::current().unwrap();
    workspace.cwd = std::path::PathBuf::from(format!("/{}", "deep/".repeat(40)));
    let (mut app, _rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.settings.hub.key = Some(tamale_hub_protocol::encode_key(&[1; 32]));
    let backend = ratatui::backend::TestBackend::new(80, 12);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.draw(f)).unwrap();
    let buffer = terminal.backend().buffer();
    let row: String = (0..80)
        .map(|x| buffer[(x, 10)].symbol().to_string())
        .collect();
    assert!(
        row.starts_with(" ≡ Sessions  ⇄ Remote off │ ◉ Web "),
        "the tabs stay: {row}"
    );
    assert!(row.contains("…") && row.ends_with("deep/ "), "{row}");
    let below: String = (0..80)
        .map(|x| buffer[(x, 11)].symbol().to_string())
        .collect();
    assert!(
        below.starts_with(" backend Anthropic API ▾  model test-model ▾"),
        "{below}"
    );

    // Too narrow for all of it: the most used tabs and the keys' hint are what's left.
    let backend = ratatui::backend::TestBackend::new(34, 12);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.draw(f)).unwrap();
    let buffer = terminal.backend().buffer();
    let row = |y| {
        (0..34)
            .map(|x| buffer[(x, y)].symbol().to_string())
            .collect::<String>()
    };
    assert!(
        row(10).starts_with(" ≡ Sessions  ⇄ Remote off"),
        "{}",
        row(10)
    );
    assert!(
        row(11).ends_with("shift+tab mode · ↓ tabs · /help "),
        "{}",
        row(11)
    );

    // Stats give way whole, not cut off by the hint, and the context outlasts the cost.
    let mut row = |width| {
        let backend = ratatui::backend::TestBackend::new(width, 12);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..width)
            .map(|x| buffer[(x, 11)].symbol().to_string())
            .collect::<String>()
    };
    let narrower = row(95);
    assert!(narrower.contains("│ ctx 0/200k 0% "), "{narrower}");
    assert!(!narrower.contains("$"), "{narrower}");
    let wide = row(110);
    assert!(wide.contains("│ ctx 0/200k 0% · $0.00 "), "{wide}");
}

fn login(email: &str, dir: Option<&str>) -> Backend {
    let mut cc = backend::ClaudeCode::signed_out("claude".into(), dir.map(Into::into));
    cc.account = serde_json::from_value(serde_json::json!({
        "loggedIn": true, "authMethod": "claude.ai", "subscriptionType": "max",
        "email": email, "orgId": format!("org-{email}"),
    }))
    .unwrap();
    Backend::ClaudeCode(cc)
}

fn codex_login(email: &str, dir: Option<&str>) -> Backend {
    let mut codex = backend::Codex::signed_out("codex".into(), dir.map(Into::into));
    codex.account = backend::codex::Account {
        logged_in: true,
        auth_method: Some("chatgpt".into()),
        plan: Some("plus".into()),
        email: Some(email.into()),
        account_id: Some(format!("acct-{email}")),
    };
    Backend::Codex(codex)
}

#[tokio::test]
async fn antigravity_has_one_login_in_the_picker() {
    use backend::Kind;
    use backends::Choice;
    let client = anthropic::Client::new("test-key").unwrap();
    let (mut app, _rx) = App::new_with_channel(
        Backend::Api(client),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.settings.backend.providers.clear();
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let mut agy = backend::Antigravity::signed_out("agy".into());
    agy.account.logged_in = true;
    let antigravity = Backend::Antigravity(agy);

    // Listed after the other CLIs' logins, with no row to add another account.
    app.command("/backend");
    app.on_app_event(AppEvent::Logins(
        vec![
            antigravity.clone(),
            codex_login("me@home.dev", None),
            login("me@home.dev", None),
        ],
        vec![],
    ));
    let choices = app.backend_choices();
    assert_eq!(
        choices,
        [
            Choice::Api,
            Choice::Login(2),
            Choice::Login(1),
            Choice::Login(0),
            Choice::AddLogin(Kind::ClaudeCode),
            Choice::AddLogin(Kind::Codex),
            Choice::Update(Kind::ClaudeCode),
            Choice::Update(Kind::Codex),
        ]
    );
    app.on_key(key(KeyCode::Char('4')));
    assert!(app.is_current(Choice::Login(0)));
    assert_eq!(app.settings.backend.kind, Kind::Antigravity);
    assert_eq!(app.backend_label(), "Antigravity");
    app.command("/backend agy");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.starts_with("Already using")));

    // Signing it out is Antigravity's own business.
    app.command("/backend");
    app.on_key(key(KeyCode::Char('d')));
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("/logout")));
    assert_eq!(app.logins.len(), 3);
    app.on_key(key(KeyCode::Esc));

    // `/login` signs in to it again.
    app.command("/login");
    let request = app.take_login_request().unwrap();
    assert_eq!(request.login.kind(), Kind::Antigravity);
}

#[tokio::test]
async fn backend_switches_keep_the_conversation_and_drop_the_old_thread() {
    use backend::Kind;
    use backends::{Choice, LoginRequest};
    let client = anthropic::Client::new("test-key").unwrap();
    let (mut app, _rx) = App::new_with_channel(
        Backend::Api(client.clone()),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    // Which providers have keys depends on the environment.
    app.settings.backend.providers.clear();
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let personal = login("me@home.dev", None);
    let work = login("me@work.dev", Some("/tmp/tamale-test-work"));

    // The picker opens on the current backend while logins are checked.
    app.command("/backend");
    assert!(app.backend_picker.as_ref().unwrap().loading);
    let adds = [
        Choice::AddLogin(Kind::ClaudeCode),
        Choice::AddLogin(Kind::Codex),
    ];
    assert_eq!(app.backend_choices(), [&[Choice::Api][..], &adds].concat());
    app.on_app_event(AppEvent::Logins(
        vec![personal.clone(), work.clone()],
        vec![],
    ));
    let picker = app.backend_picker.as_ref().unwrap();
    assert!(!picker.loading);
    assert_eq!(picker.selected, 0);
    assert_eq!(
        app.backend_choices(),
        [
            &[Choice::Api, Choice::Login(0), Choice::Login(1)][..],
            &adds,
            // Only Claude Code is installed, so only it can be updated.
            &[Choice::Update(Kind::ClaudeCode)],
        ]
        .concat()
    );
    app.on_key(key(KeyCode::Char('x')));
    assert!(app.input.is_empty(), "keys don't reach the prompt");
    app.on_key(key(KeyCode::End));
    app.on_key(key(KeyCode::Down));
    assert_eq!(
        app.backend_picker.as_ref().unwrap().selected,
        5,
        "stops at the last row"
    );

    // Each login is its own backend; the footer names the account.
    app.history = vec![Message::user("earlier")];
    app.thread = Some("old-session".into());
    app.models = Some(vec![]);
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Enter));
    assert!(app.backend_picker.is_none());
    assert!(app.is_current(Choice::Login(0)));
    assert!(app.thread.is_none() && app.models.is_none());
    assert_eq!(app.history.len(), 1);
    assert_eq!(app.backend_label(), "Claude Code · Max · me@home.dev");
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("conversation continues"))
    );

    // Logins tamale didn't add can't be removed from the picker.
    app.command("/backend");
    app.on_app_event(AppEvent::Logins(
        vec![personal.clone(), work.clone()],
        vec![],
    ));
    assert_eq!(app.backend_picker.as_ref().unwrap().selected, 1);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Char('d')));
    assert!(
        matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("claude auth logout"))
    );
    assert_eq!(app.logins.len(), 2);
    app.on_key(key(KeyCode::Char('3')));
    assert!(app.is_current(Choice::Login(1)));

    // Adding an account that's already known switches to it instead of duplicating it.
    let request = LoginRequest {
        login: login("me@home.dev", Some("/tmp/tamale-test-new")),
        adding: true,
        auto: false,
    };
    app.on_login(request, Ok(()));
    assert!(
        matches!(&app.entries[app.entries.len() - 2], Entry::Info(t) if t.contains("already signed in"))
    );
    assert!(app.is_current(Choice::Login(0)));
    assert_eq!(app.logins.len(), 2);

    // A new account is added and used.
    let request = LoginRequest {
        login: login("me@side.dev", Some("/tmp/tamale-test-side")),
        adding: true,
        auto: false,
    };
    app.on_login(request, Ok(()));
    assert_eq!(app.logins.len(), 3);
    assert!(app.is_current(Choice::Login(2)));
    assert!(app.take_login_request().is_none());

    // Codex logins are listed after Claude Code's; the same email on another CLI is
    // another account. Listing one CLI keeps the other's logins.
    let codex = codex_login("me@home.dev", None);
    app.command("/backend");
    app.on_app_event(AppEvent::Logins(
        vec![codex.clone()],
        vec!["Claude Code: boom".into()],
    ));
    assert!(
        matches!(&app.entries[app.entries.len() - 1], Entry::Error(e) if e.contains("Claude Code: boom"))
    );
    assert_eq!(app.logins.len(), 4);
    let choices = app.backend_choices();
    assert_eq!(choices[4], Choice::Login(3));
    app.on_key(key(KeyCode::Char('5')));
    assert!(app.is_current(Choice::Login(3)));
    assert_eq!(app.settings.backend.kind, Kind::Codex);
    assert_eq!(app.backend_label(), "Codex · Plus");
    app.command("/backend codex");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.starts_with("Already using")));
    app.command("/backend");
    app.on_key(key(KeyCode::Char('d')));
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("codex logout")));
    app.on_key(key(KeyCode::Esc));
    app.command("/backend");
    app.on_key(key(KeyCode::Char('4')));
    assert!(app.is_current(Choice::Login(2)));

    // Direct switches.
    app.command("/backend gpt");
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
    app.on_app_event(AppEvent::Backend(
        Err("ANTHROPIC_API_KEY is not set".into()),
    ));
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("Couldn't switch")));
    assert!(app.is_current(Choice::Login(2)));
    app.on_app_event(AppEvent::Backend(Ok(Backend::Api(client))));
    assert_eq!(app.settings.backend.kind, backend::Kind::Api);
    assert_eq!(app.backend_label(), "Anthropic API");
    app.command("/backend api");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.starts_with("Already using")));
}

#[tokio::test]
async fn without_a_backend_prompts_open_the_picker_and_stay_in_the_input() {
    use backend::Kind;
    use backends::Choice;

    // The prompt that waits for a backend is sent once there is one, which saves a session.
    let _sessions = own_sessions().await;

    let (mut app, _rx) = App::new_with_channel(
        Backend::Unset,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    assert!(app.logins.is_empty());
    assert_eq!(app.backend_label(), "no backend");
    assert!(!app.is_current(Choice::Api));

    app.ask_for_backend();
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("Choose a backend")));
    assert!(app.backend_picker.is_some());
    app.on_event(key(KeyCode::Esc));
    assert!(app.backend_picker.is_none());

    // A prompt doesn't start a turn or join the history; it waits in the input.
    type_text(&mut app, "hello");
    app.on_event(key(KeyCode::Enter));
    assert!(!app.is_running());
    assert!(app.history.is_empty());
    assert_eq!(app.input, "hello");
    assert!(app.backend_picker.is_some());
    app.on_event(key(KeyCode::Esc));

    // Neither does a goal, and none is left behind.
    app.input.clear();
    app.cursor = 0;
    app.command("/goal ship it");
    assert!(app.goal.is_none());
    assert!(!app.is_running());
    assert_eq!(app.input, "/goal ship it");
    app.on_event(key(KeyCode::Esc));

    // The API row is a real switch, not "already using".
    let before = app.entries.len();
    app.command("/backend api");
    assert_eq!(app.entries.len(), before);

    // Choosing a backend makes it current, and what was asked before goes out: the first
    // now, the next once its turn is over.
    assert!(app.holds_for_backend());
    let client = anthropic::Client::new("test-key").unwrap();
    app.on_app_event(AppEvent::Backend(Ok(Backend::Api(client))));
    assert!(app.is_current(Choice::Api));
    assert_eq!(app.settings.backend.kind, Kind::Api);
    assert_eq!(app.backend_label(), "Anthropic API");
    assert!(app.is_running());
    assert!(
        app.entries
            .iter()
            .any(|e| matches!(e, Entry::User(t) if t == "hello"))
    );
    assert_eq!(app.held.len(), 1);
    assert_eq!(app.input, "/goal ship it");
}

#[tokio::test]
async fn a_ticket_sent_to_a_dev_without_a_backend_starts_once_one_is_chosen() {
    let (mut app, _rx) = App::new_with_channel(
        Backend::Unset,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_dev();
    assert_eq!(app.standing(), ("Needs a backend".to_string(), true));
    let needed = app.backend_needed_view().unwrap();
    assert!(!needed.waiting);

    // The factory's ticket can't start, but isn't lost.
    app.take_ticket(
        "T-1".into(),
        "Say hi".into(),
        "# Ticket T-1".into(),
        false,
        None,
    );
    assert!(!app.is_running());
    assert!(app.history.is_empty());
    assert!(app.backend_needed_view().unwrap().waiting);

    // A backend chosen on the dev's page: the ticket starts, with nothing more to do.
    let client = anthropic::Client::new("test-key").unwrap();
    app.on_app_event(AppEvent::Backend(Ok(Backend::Api(client))));
    assert!(app.is_running());
    assert!(!app.holds_for_backend());
    assert!(app.backend_needed_view().is_none());
    assert!(app.input.is_empty());
    assert!(
        app.entries
            .iter()
            .any(|e| matches!(e, Entry::User(t) if t == "# Ticket T-1"))
    );
}

#[test]
fn the_pages_backend_picker_lists_what_there_is() {
    let settings = test_settings("test-model");
    let rows = backends::web_rows(&Backend::Unset, &[], &[], &[], &settings.backend);
    // Claude Code isn't installed: it says so, and can't be chosen.
    let claude = &rows[0];
    assert_eq!(claude.label, "Claude Code");
    assert!(!claude.enabled && claude.detail.contains("isn't installed"));
    let api = rows.iter().find(|r| r.id == "api").unwrap();
    assert_eq!(api.enabled, backend::api_key_set());
    assert!(!api.current);
    // Without a Claude Code login there's no other account to add.
    assert!(!rows.iter().any(|r| r.id.starts_with("add:")));

    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let rows = backends::web_rows(&client, &[], &[], &[], &settings.backend);
    assert!(rows.iter().find(|r| r.id == "api").unwrap().current);

    // Until it has been asked, nothing says it isn't installed.
    let waiting = [backend::Kind::ClaudeCode];
    let rows = backends::web_rows(&client, &[], &waiting, &[], &settings.backend);
    assert!(!rows.iter().any(|r| r.label == "Claude Code"));
}

#[tokio::test]
async fn the_page_is_told_of_each_backend_as_its_cli_answers() {
    let dir = std::env::temp_dir().join(format!("tamale-clis-{}", session::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Two CLIs that aren't installed, and one that takes its time to say who's signed in.
    let slow = dir.join("claude");
    std::fs::write(
        &slow,
        "#!/bin/sh\nsleep 0.4\necho '{\"loggedIn\":true,\"email\":\"me@home.dev\"}'\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut settings = test_settings("test-model");
    settings.backend.claude_path = slow;
    settings.backend.codex_path = dir.join("no-codex");
    settings.backend.antigravity_path = dir.join("no-agy");
    settings.backend.claude_config_dirs = Vec::new();
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: dir.clone(),
        additional_dirs: Vec::new(),
    };
    let (app, _rx) = App::new_with_channel(client, settings, workspace);
    let (tx, mut told) = tokio::sync::mpsc::unbounded_channel();
    let asking = app.web_backends(7, move |reply| {
        let _ = tx.send(reply);
    });
    // What's known is said before anything is asked.
    let first = told.try_recv().unwrap();
    assert!(first["checking"] == true && first["seq"] == 7);
    let has_claude = |reply: &serde_json::Value| {
        let rows = reply["rows"].as_array().unwrap();
        rows.iter()
            .any(|r| r["id"].as_str().unwrap().starts_with("login:claude-code"))
    };
    assert!(!has_claude(&first));
    asking.await;
    let mut replies = Vec::new();
    while let Ok(reply) = told.try_recv() {
        replies.push(reply);
    }
    assert_eq!(replies.len(), 3);
    assert!(replies[..2].iter().all(|r| r["checking"] == true));
    let last = replies.last().unwrap();
    assert!(last["checking"] == false && has_claude(last));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn the_backend_picker_updates_a_cli_to_its_latest_release() {
    use backend::Kind;
    use backends::Choice;
    let dir = std::env::temp_dir().join(format!("tamale-update-{}", session::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A Codex that's 0.1.0 until it's updated, and a Claude Code whose update fails.
    let codex = dir.join("codex");
    std::fs::write(
        &codex,
        format!(
            "#!/bin/sh\nv={0}/version\ncase \"$1\" in\n\
--version) echo \"codex-cli $(cat \"$v\" 2>/dev/null || echo 0.1.0)\" ;;\n\
update) echo 0.2.0 > \"$v\"; echo updated ;;\nesac\n",
            dir.display()
        ),
    )
    .unwrap();
    let claude = dir.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\ncase \"$1\" in\n--version) echo '2.0.0 (Claude Code)' ;;\n\
update) echo 'checking…'; echo 'no network' >&2; exit 1 ;;\nesac\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    for cli in [&codex, &claude] {
        std::fs::set_permissions(cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut settings = test_settings("test-model");
    settings.backend.codex_path = codex;
    settings.backend.claude_path = claude;
    settings.backend.providers.clear();
    let (mut app, mut rx) = App::new_with_channel(
        codex_login("me@home.dev", None),
        settings,
        Workspace::current().unwrap(),
    );
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let updated = async |rx: &mut mpsc::UnboundedReceiver<AppEvent>| loop {
        match rx.recv().await {
            Some(AppEvent::CliUpdated(kind, result)) => break (kind, result),
            Some(_) => continue,
            None => panic!("no update came"),
        }
    };

    // Each installed CLI has a row to update it; picking it keeps the picker open.
    app.command("/backend");
    app.on_app_event(AppEvent::Logins(
        vec![codex_login("me@home.dev", None), login("me@home.dev", None)],
        vec![],
    ));
    let choices = app.backend_choices();
    assert_eq!(
        &choices[choices.len() - 2..],
        [
            Choice::Update(Kind::ClaudeCode),
            Choice::Update(Kind::Codex)
        ]
    );
    app.on_key(key(KeyCode::End));
    app.models_at = Some(std::time::Instant::now());
    app.on_key(key(KeyCode::Enter));
    assert!(app.backend_picker.is_some() && app.is_updating(Kind::Codex));
    assert!(app.is_busy());
    // Asked again meanwhile, it isn't run twice.
    app.on_key(key(KeyCode::Enter));
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("already being")));
    let (kind, result) = updated(&mut rx).await;
    app.on_app_event(AppEvent::CliUpdated(kind, result));
    assert!(!app.is_updating(Kind::Codex));
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("0.1.0 → 0.2.0")));
    // It's the current backend: its models are asked for again.
    assert!(app.models_are_old());

    // Up to date already, from the page's picker.
    app.web_choose_backend("update:codex");
    let (kind, result) = updated(&mut rx).await;
    app.on_app_event(AppEvent::CliUpdated(kind, result));
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("up to date (0.2.0)")));

    // A failed update says why.
    app.web_choose_backend("update:claude-code");
    let (kind, result) = updated(&mut rx).await;
    app.on_app_event(AppEvent::CliUpdated(kind, result));
    assert!(
        matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("Couldn't update Claude Code") && e.contains("no network"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_pages_backend_picker_offers_updates_of_installed_clis() {
    let settings = test_settings("test-model");
    let logins = [codex_login("me@home.dev", None)];
    let rows = backends::web_rows(&Backend::Unset, &logins, &[], &[], &settings.backend);
    let update = rows.iter().find(|r| r.id == "update:codex").unwrap();
    assert!(update.enabled && update.label == "Update Codex");
    assert!(!rows.iter().any(|r| r.id == "update:claude-code"));
    let busy = [backend::Kind::Codex];
    let rows = backends::web_rows(&Backend::Unset, &logins, &[], &busy, &settings.backend);
    let update = rows.iter().find(|r| r.id == "update:codex").unwrap();
    assert!(!update.enabled && update.detail == "Updating…");
}

#[test]
fn a_cli_version_is_read_from_what_it_says() {
    use backend::logins::version_of;
    assert_eq!(version_of("codex-cli 0.180.0\n"), "0.180.0");
    assert_eq!(version_of("2.1.358 (Claude Code)\n"), "2.1.358");
    assert_eq!(version_of("dev build\n"), "dev build");
}

#[tokio::test]
async fn add_dir_browser_walks_the_tree_and_adds_the_highlighted_directory() {
    let root = std::env::temp_dir().join(format!("tamale-browse-{}", session::new_id()));
    for dir in ["project", "shared/nested", "zeta", ".hidden"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    std::fs::write(root.join("file.txt"), "").unwrap();
    let workspace = Workspace {
        cwd: root.join("project"),
        additional_dirs: Vec::new(),
    };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(client, test_settings("test-model"), workspace);

    // It opens on the project's parent with the project highlighted; files and hidden
    // directories aren't listed.
    app.command("/add-dir");
    let browser = app.dir_browser.as_ref().unwrap();
    assert_eq!(browser.filtered(), ["project", "shared", "zeta"]);
    assert_eq!(browser.highlighted(), root.join("project"));

    let shown = screen(&mut app);
    assert!(shown.contains("Add directory to scope"), "{shown}");
    assert!(
        shown.contains("project/  in scope") && shown.contains("zeta/"),
        "{shown}"
    );

    // `/` starts a filter (keys stay out of the prompt); → opens, ← goes back up.
    let keys = |app: &mut App, text: &str| {
        for c in text.chars() {
            app.on_event(key(KeyCode::Char(c)));
        }
    };
    keys(&mut app, "/sha");
    assert!(app.dir_browser.as_ref().unwrap().filtering());
    app.on_event(key(KeyCode::Right));
    assert!(app.input.is_empty());
    let browser = app.dir_browser.as_ref().unwrap();
    assert_eq!(browser.filtered(), ["nested"]);
    assert_eq!(
        browser.highlighted(),
        root.join("shared"),
        "row 0 is the directory itself"
    );
    app.on_event(key(KeyCode::Left));
    assert_eq!(
        app.dir_browser.as_ref().unwrap().highlighted(),
        root.join("shared")
    );
    // A filter starting with `.` shows hidden directories; Esc clears it and stops filtering.
    keys(&mut app, ".");
    assert_eq!(app.dir_browser.as_ref().unwrap().filtered(), [".hidden"]);
    app.on_event(key(KeyCode::Esc));
    let browser = app.dir_browser.as_ref().unwrap();
    assert!(!browser.filtering());
    assert_eq!(browser.filtered(), ["project", "shared", "zeta"]);

    // Out of the filter, keys move as in vim: j/k, gg/G, h/l, and `.` toggles hidden.
    keys(&mut app, "gg");
    assert_eq!(app.dir_browser.as_ref().unwrap().highlighted(), root);
    keys(&mut app, "jj");
    assert_eq!(
        app.dir_browser.as_ref().unwrap().highlighted(),
        root.join("shared")
    );
    keys(&mut app, "Gk");
    assert_eq!(
        app.dir_browser.as_ref().unwrap().highlighted(),
        root.join("shared")
    );
    keys(&mut app, ".");
    assert_eq!(
        app.dir_browser.as_ref().unwrap().filtered(),
        [".hidden", "project", "shared", "zeta"]
    );
    assert_eq!(
        app.dir_browser.as_ref().unwrap().highlighted(),
        root.join("shared"),
        "the selection stays put"
    );
    keys(&mut app, ".lh");
    assert_eq!(
        app.dir_browser.as_ref().unwrap().highlighted(),
        root.join("shared")
    );

    // Enter keeps a filter and goes back to moving; Enter again adds and closes.
    keys(&mut app, "/sha");
    app.on_event(key(KeyCode::Enter));
    assert!(
        app.dir_browser.is_some(),
        "the first Enter only ends the filter"
    );
    keys(&mut app, "lj");
    app.on_event(key(KeyCode::Enter));
    assert!(app.dir_browser.is_none());
    assert_eq!(
        app.workspace.additional_dirs,
        [root.join("shared/nested").canonicalize().unwrap()]
    );

    // q closes too.
    app.command("/add-dir");
    keys(&mut app, "q");
    assert!(app.dir_browser.is_none());

    // Esc cancels without adding anything; a page asking gets the scope listed instead.
    app.command("/add-dir");
    app.on_event(key(KeyCode::Esc));
    assert!(app.dir_browser.is_none());
    assert_eq!(app.workspace.additional_dirs.len(), 1);
    app.web_send("/add-dir".into());
    assert!(app.dir_browser.is_none());
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("nested")));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn add_dir_browser_moves_the_selection_not_the_list() {
    let root = std::env::temp_dir().join(format!("tamale-scroll-{}", session::new_id()));
    for i in 0..60 {
        std::fs::create_dir_all(root.join(format!("d{i:02}"))).unwrap();
    }
    let workspace = Workspace {
        cwd: root.join("d00"),
        additional_dirs: Vec::new(),
    };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.command("/add-dir");
    // The first row shown, and the row the selection is on.
    let view = |app: &mut App| {
        screen(app);
        let browser = app.dir_browser.as_ref().unwrap();
        (browser.offset, browser.selected)
    };
    app.on_event(key(KeyCode::Char('g')));
    app.on_event(key(KeyCode::Char('g')));
    let (top, _) = view(&mut app);
    assert_eq!(top, 0);
    let height = app.dir_browser.as_ref().unwrap().height;
    assert!(height > 8, "{height}");

    // Going down, the list stays still until the selection is a few rows from the bottom.
    for _ in 0..height - 4 {
        app.on_event(key(KeyCode::Char('j')));
        assert_eq!(view(&mut app).0, 0);
    }
    app.on_event(key(KeyCode::Char('j')));
    assert_eq!(view(&mut app).0, 1, "then it scrolls a row at a time");
    for _ in 0..10 {
        app.on_event(key(KeyCode::Char('j')));
    }
    let (offset, selected) = view(&mut app);
    assert_eq!(selected - offset, height - 4);

    // Back up, the selection moves over the list rather than dragging it along.
    for i in 1..height - 7 {
        app.on_event(key(KeyCode::Char('k')));
        assert_eq!(view(&mut app), (offset, selected - i));
    }

    // Going up a directory centres the one just left.
    app.on_event(key(KeyCode::Char('G')));
    app.on_event(key(KeyCode::Char('l')));
    app.on_event(key(KeyCode::Char('h')));
    let (offset, selected) = view(&mut app);
    assert_eq!(selected, 60);
    assert!(offset > 0 && selected - offset > 3, "{offset} {selected}");
    let _ = std::fs::remove_dir_all(root);
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn type_text(app: &mut App, text: &str) {
    app.on_event(Event::Paste(text.into()));
}

#[test]
fn up_and_down_move_between_lines_then_recall_prompts() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.prompts.add("first");
    app.prompts.add("multi\nline");
    type_text(&mut app, "draft");

    app.on_event(key(KeyCode::Up));
    assert_eq!(app.input, "multi\nline");
    assert_eq!(app.cursor, 0);
    app.on_event(key(KeyCode::Up));
    assert_eq!(app.input, "first");
    app.on_event(key(KeyCode::Up));
    assert_eq!(app.input, "first", "stays at the oldest prompt");
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.input, "multi\nline");
    assert_eq!(app.cursor, app.input.len());
    // Inside a multi-line prompt, ↑ moves up a line (keeping the column) before recalling.
    app.on_event(key(KeyCode::Up));
    assert_eq!(app.input, "multi\nline");
    assert_eq!(app.cursor, "line".len());
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.cursor, "multi\nline".len());
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.input, "draft", "the unsent draft comes back");
}

#[tokio::test]
async fn messages_typed_during_a_turn_are_queued_delivered_and_restored() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-steer-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let _ = app.begin_turn("do the thing".into());
    app.task = Some(tokio::spawn(std::future::pending()));

    type_text(&mut app, "also check the docs");
    app.on_event(key(KeyCode::Enter));
    assert!(app.input.is_empty());
    assert_eq!(app.queued_messages(), ["also check the docs"]);
    assert!(screen(&mut app).contains("queued also check the docs"));

    // The turn takes the queue with the next tool result (what `TurnCtx::call_tool` does).
    let mut output = "tool output".to_string();
    let delivered = std::mem::take(&mut *app.queued.lock().unwrap());
    agent::deliver_steering(&mut output, &delivered);
    app.on_agent(
        app.turn,
        AgentEvent::ToolCall {
            name: "bash".into(),
            summary: "ls".into(),
            description: "List files".into(),
        },
    );
    app.on_agent(app.turn, AgentEvent::Steered(delivered));
    app.on_agent(
        app.turn,
        AgentEvent::ToolResult {
            output,
            is_error: false,
        },
    );
    assert!(matches!(&app.entries[app.entries.len() - 2],
        Entry::Tool { output: Some((out, false)), .. } if out == "tool output"));
    assert!(matches!(app.entries.last(), Some(Entry::User(t)) if t == "also check the docs"));
    assert_eq!(
        app.checkpoints.last().unwrap().prompt,
        "do the thing\n\nalso check the docs"
    );
    assert!(!screen(&mut app).contains("queued"));

    // Undelivered messages go back to the input box on interrupt.
    type_text(&mut app, "never mind");
    app.on_event(key(KeyCode::Enter));
    type_text(&mut app, "half-typed");
    app.on_event(key(KeyCode::Esc));
    assert!(!app.is_running());
    assert!(app.queued_messages().is_empty());
    assert_eq!(app.input, "never mind\n\nhalf-typed");
    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn messages_left_in_the_queue_are_sent_when_the_turn_ends() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-queue-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let _ = app.begin_turn("first".into());
    app.task = Some(tokio::spawn(std::future::pending()));
    app.queued.lock().unwrap().push("second".into());
    app.queued.lock().unwrap().push("third".into());
    app.on_agent(app.turn, AgentEvent::Done);

    assert!(app.is_running(), "the queued messages start the next turn");
    assert!(app.queued_messages().is_empty());
    assert!(matches!(app.entries.last(), Some(Entry::User(t)) if t == "second\n\nthird"));
    assert_eq!(app.checkpoints.len(), 2);
    app.task.take().unwrap().abort();
    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

/// An app on a test backend for `/goal` tests, with helpers for what its turns do.
pub(super) fn goal_app() -> App {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app
}

fn goal_reply(app: &mut App, text: &str) {
    app.on_agent(app.turn, AgentEvent::TextDelta(text.into()));
    app.on_agent(app.turn, AgentEvent::Done);
}

/// A turn that uses a tool, as one making progress does.
fn goal_work(app: &mut App, text: &str) {
    app.on_agent(
        app.turn,
        AgentEvent::ToolCall {
            name: "bash".into(),
            summary: "cargo test".into(),
            description: "Run the tests".into(),
        },
    );
    goal_reply(app, text);
}

fn goal_checked(app: &mut App, answer: &str, failed: bool) {
    app.on_agent(
        app.turn,
        AgentEvent::GoalChecked {
            answer: answer.into(),
            failed,
        },
    );
}

#[tokio::test]
async fn goals_continue_until_the_checker_confirms_them() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-goal-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let mut app = goal_app();

    app.command("/goal all tests pass");
    assert!(app.is_running());
    assert!(matches!(app.entries.last(), Some(Entry::User(t)) if t == "/goal all tests pass"));
    assert!(format!("{:?}", app.history).contains("Work toward the goal above"));
    assert!(screen(&mut app).contains("goal 1/20 all tests pass"));

    // The end of a turn starts the checker, which doesn't add to the conversation.
    goal_reply(&mut app, "All tests pass now.");
    assert!(app.is_running());
    assert!(app.goal.as_ref().unwrap().checking);
    assert_eq!(app.checkpoints.len(), 1);
    assert!(screen(&mut app).contains("goal checking 1/20"));
    // Its steps show in the transcript.
    app.on_agent(
        app.turn,
        AgentEvent::ToolCall {
            name: "bash".into(),
            summary: "cargo test".into(),
            description: "↳ Run the tests".into(),
        },
    );

    // Not met: the agent continues with the checker's findings.
    goal_checked(&mut app, "`parse` still fails.\n[goal not met]", false);
    assert!(app.is_running());
    assert_eq!(app.checkpoints.len(), 2);
    assert!(matches!(app.entries.last(), Some(Entry::User(t)) if t.contains("turn 2 of 20")));
    assert!(format!("{:?}", app.history).contains("`parse` still fails."));
    assert!(
        app.goal
            .as_ref()
            .unwrap()
            .last_check
            .as_ref()
            .unwrap()
            .contains("`parse`")
    );

    // Blocked pauses without checking; resume continues, counting on.
    goal_reply(&mut app, "Which database should I use?\n[goal blocked]");
    assert!(!app.is_running());
    assert!(app.goal.as_ref().unwrap().paused);
    app.command("/goal resume");
    assert!(app.is_running());
    assert_eq!(app.goal.as_ref().unwrap().turns, 3);
    assert_eq!(app.goal.as_ref().unwrap().run_turns, 1);

    // An interrupt pauses too, also while checking.
    goal_work(&mut app, "Done.");
    assert!(app.goal.as_ref().unwrap().checking);
    app.interrupt();
    let goal = app.goal.as_ref().unwrap();
    assert!(goal.paused && !goal.checking);
    app.command("/goal");
    assert!(matches!(app.entries.last(), Some(Entry::Info(t))
        if t.contains("paused") && t.contains("3 turns") && t.contains("Last check:")));
    app.command("/goal resume");

    goal_work(&mut app, "All 42 tests pass.");
    goal_checked(
        &mut app,
        "Ran cargo test: 42 passed.\n\n**[goal met]**",
        false,
    );
    assert!(!app.is_running());
    assert!(app.goal.is_none());
    let n = app.entries.len();
    assert!(matches!(&app.entries[n - 2], Entry::Info(t)
        if t.starts_with("✓ Goal achieved after 4 turns")));
    assert!(matches!(&app.entries[n - 1], Entry::Note(t) if t.contains("42 passed")));
    assert!(!screen(&mut app).contains("◎ goal"));

    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn goals_retry_errors_then_pause() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-goal-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let mut app = goal_app();

    // A turn refused for want of a sign-in isn't: trying again wouldn't help.
    app.command("/goal ship it");
    app.on_agent(app.turn, AgentEvent::SignedOut("Not logged in".into()));
    app.on_agent(app.turn, AgentEvent::Done);
    let goal = app.goal.as_ref().unwrap();
    assert!(!goal.paused && goal.retry.is_none());
    app.command("/goal clear");

    // A failed turn is retried later, or now with /goal resume.
    app.command("/goal ship it");
    app.on_agent(app.turn, AgentEvent::Error("overloaded".into()));
    app.on_agent(app.turn, AgentEvent::Done);
    assert!(!app.is_running());
    let goal = app.goal.as_ref().unwrap();
    assert!(!goal.paused && goal.retry.is_some());
    assert!(matches!(app.entries.last(), Some(Entry::Info(t))
        if t.contains("(overloaded)") && t.contains("Retrying in 1m (1/3)")));
    assert!(screen(&mut app).contains("goal retrying 1/20 in"));
    app.command("/goal resume");
    assert!(app.is_running());
    assert!(app.goal.as_ref().unwrap().retry.is_none());

    // So is a failed check, until the retries run out.
    goal_work(&mut app, "Shipped.");
    for _ in 0..3 {
        goal_checked(&mut app, "Error: the subagent failed: overloaded", true);
        assert!(!app.is_running());
        assert!(app.goal.as_ref().unwrap().retry.is_some());
        app.command("/goal resume");
        assert!(app.goal.as_ref().unwrap().checking);
    }
    goal_checked(&mut app, "Error: the subagent failed: overloaded", true);
    let goal = app.goal.as_ref().unwrap();
    assert!(goal.paused && goal.retry.is_none());
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("failed 4 times")));

    // A checker without a verdict pauses.
    app.command("/goal resume");
    goal_work(&mut app, "Shipped.");
    goal_checked(&mut app, "Hmm, not sure.", false);
    assert!(app.goal.as_ref().unwrap().paused);
    app.command("/goal clear");
    assert!(app.goal.is_none());

    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn goals_pause_when_stuck_and_resume_with_a_message() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-goal-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let mut app = goal_app();

    // Turns without tool calls, again and again, pause the goal as stuck.
    app.command("/goal the docs are clear");
    for _ in 0..2 {
        goal_reply(&mut app, "I think they're clear.");
        goal_checked(&mut app, "They aren't.\n[goal not met]", false);
    }
    goal_reply(&mut app, "I think they're clear.");
    assert!(!app.is_running());
    assert!(app.goal.as_ref().unwrap().paused);
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("looks stuck")));

    // A message resumes it, with the goal recalled for the model.
    app.input = "Rewrite the intro first.".into();
    app.cursor = app.input.len();
    app.on_event(key(KeyCode::Enter));
    assert!(app.is_running());
    assert!(!app.goal.as_ref().unwrap().paused);
    assert!(matches!(app.entries.last(), Some(Entry::User(t)) if t == "Rewrite the intro first."));
    assert!(format!("{:?}", app.history).contains("resumes the paused goal"));
    assert_eq!(
        app.goal.as_ref().unwrap().notes,
        ["Rewrite the intro first."]
    );

    // Messages typed while the checker runs go along with the continuation.
    goal_work(&mut app, "Rewrote the intro.");
    assert!(app.goal.as_ref().unwrap().checking);
    app.input = "Keep it short.".into();
    app.cursor = app.input.len();
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.queued_messages(), ["Keep it short."]);
    goal_checked(&mut app, "The outro is unclear.\n[goal not met]", false);
    assert!(app.is_running());
    assert!(matches!(app.entries.last(), Some(Entry::User(t)) if t == "Keep it short."));
    let history = format!("{:?}", app.history);
    assert!(history.contains("Keep it short.") && history.contains("The outro is unclear."));

    // /goal pause holds it: a message doesn't resume it, /goal resume does.
    app.command("/goal pause");
    goal_work(&mut app, "Fixed the outro.");
    assert!(!app.is_running(), "a paused goal isn't checked");
    app.input = "What's left?".into();
    app.cursor = app.input.len();
    app.on_event(key(KeyCode::Enter));
    assert!(app.goal.as_ref().unwrap().held);
    goal_reply(&mut app, "Nothing much.");
    assert!(!app.is_running());
    app.command("/goal resume");
    assert!(app.is_running() && !app.goal.as_ref().unwrap().paused);
    // The checker hears what the user asked for, but not what was said while held.
    assert_eq!(
        app.goal.as_ref().unwrap().notes,
        ["Rewrite the intro first.", "Keep it short."]
    );

    // Pausing while checking stops the checker.
    goal_work(&mut app, "Done.");
    assert!(app.goal.as_ref().unwrap().checking);
    app.command("/goal pause");
    assert!(!app.is_running());
    assert!(!app.goal.as_ref().unwrap().checking);

    // A new goal replaces the old one.
    app.command("/goal the README is clear");
    assert!(app.entries.iter().any(|e| matches!(e, Entry::Info(t)
        if t == "Replaced goal: the docs are clear")));
    assert_eq!(app.goal.as_ref().unwrap().condition, "the README is clear");

    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn goals_stop_at_the_turn_limit() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-goal-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let mut app = goal_app();

    app.command("/goal ship it");
    for _ in 0..super::goal::MAX_TURNS {
        goal_work(&mut app, "Working on it.");
        goal_checked(&mut app, "Not yet.\n[goal not met]", false);
    }
    assert!(!app.is_running());
    let goal = app.goal.as_ref().unwrap();
    assert!(goal.paused);
    assert_eq!(goal.turns, super::goal::MAX_TURNS);
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("20 turns")));

    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn goals_are_saved_and_restored_paused() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-goal-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let mut app = goal_app();

    app.command("/goal all tests pass");
    goal_work(&mut app, "Fixed one.");
    goal_checked(&mut app, "Two still fail.\n[goal not met]", false);
    let id = app.session_id.clone();
    let saved = app.saved_goal().unwrap();
    assert_eq!(saved.condition, "all tests pass");
    assert_eq!(saved.turns, 2);
    assert_eq!(
        saved.last_check.as_deref(),
        Some("Two still fail.\n[goal not met]")
    );
    app.task.take().unwrap().abort();
    app.finish_saves().await;

    let mut app = goal_app();
    app.resume(&id);
    let goal = app.goal.as_ref().expect("the goal comes back");
    assert!(goal.paused && !goal.held);
    assert_eq!((goal.condition.as_str(), goal.turns), ("all tests pass", 2));
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.starts_with("Goal restored")));
    assert!(screen(&mut app).contains("goal paused · 2 turns all tests pass"));
    app.command("/goal resume");
    assert!(app.is_running());
    assert_eq!(app.goal.as_ref().unwrap().turns, 3);
    app.task.take().unwrap().abort();

    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

fn screen(app: &mut App) -> String {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

fn screen_lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect()
}

#[tokio::test]
async fn diff_viewer_browses_files_hunks_and_follows_edits() {
    let work = std::env::temp_dir().join(format!("tamale-diff-view-{}", session::new_id()));
    std::fs::create_dir_all(work.join("src/app")).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    let body: String = (1..=40).map(|i| format!("line {i}\n")).collect();
    std::fs::write(work.join("src/app/view.rs"), &body).unwrap();
    std::fs::write(work.join("README.md"), "hello\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    std::fs::write(
        work.join("src/app/view.rs"),
        body.replace("line 3\n", "line three\n")
            .replace("line 30\n", "line 30\nline 30.5\n"),
    )
    .unwrap();
    std::fs::write(work.join("notes.txt"), "new\n").unwrap();

    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: work.clone(),
        additional_dirs: Vec::new(),
    };
    let (mut app, mut rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.command("/diff");
    assert!(app.is_busy());
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    assert!(!app.is_busy());

    let lines = screen_lines(&mut app, 110, 24);
    let text = lines.join("\n");
    println!("{text}");
    assert!(
        text.contains("working tree vs HEAD · 2 files +3 −1"),
        "{text}"
    );
    assert!(
        text.contains("src/app/"),
        "directory chains are merged:\n{text}"
    );
    assert!(text.contains("U notes.txt"), "{text}");
    // The first file in tree order (directories first) is shown.
    assert!(text.contains("view.rs modified"), "{text}");
    assert!(text.contains("@@ -1,6 +1,6 @@"), "{text}");
    assert!(text.contains("  3     - line 3"), "{text}");
    assert!(text.contains("      3 + line three"), "{text}");
    assert!(text.contains(" 2 hunks "), "{text}");
    // Changed lines are tinted across the pane, not just under their text.
    let row = lines
        .iter()
        .position(|l| l.contains("+ line three"))
        .unwrap() as u16;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 24)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    assert_eq!(terminal.backend().buffer()[(100, row)].bg, diff::ADDED_BG);

    // In a short pane, n walks the hunks and then moves on to the next file.
    let small = screen_lines(&mut app, 110, 12).join("\n");
    assert!(small.contains("hunk 1/2"), "{small}");
    app.on_event(key(KeyCode::Char('n')));
    assert!(
        screen_lines(&mut app, 110, 12)
            .join("\n")
            .contains("hunk 2/2")
    );
    app.on_event(key(KeyCode::Char('n')));
    let text = screen_lines(&mut app, 110, 24).join("\n");
    assert!(text.contains("notes.txt untracked"), "{text}");
    assert!(text.contains("+ new"), "{text}");

    // Collapsing a directory hides its files but keeps the shown diff.
    app.on_event(key(KeyCode::Home));
    app.on_event(key(KeyCode::Left));
    let text = screen_lines(&mut app, 110, 24).join("\n");
    assert!(
        text.contains("▸ src/app/") && !text.contains("M view.rs"),
        "{text}"
    );

    // Edits show up after a refresh, and the selected file stays selected.
    std::fs::write(work.join("README.md"), "hello\nworld\n").unwrap();
    app.on_event(key(KeyCode::Char('r')));
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    let text = screen_lines(&mut app, 110, 24).join("\n");
    assert!(text.contains("3 files +4 −1"), "{text}");
    assert!(text.contains("notes.txt untracked"), "{text}");

    app.on_event(key(KeyCode::Char('q')));
    assert!(!app.diff_open);
    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn diff_outside_a_repository_reports_an_error() {
    let work = std::env::temp_dir().join(format!("tamale-no-repo-{}", session::new_id()));
    std::fs::create_dir_all(&work).unwrap();
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: work.clone(),
        additional_dirs: Vec::new(),
    };
    let (mut app, mut rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.command("/diff");
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    assert!(!app.diff_open);
    assert!(
        matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("not inside a git repository"))
    );
    // Without a repository there is no Diff tab.
    assert!(app.tab_spans().is_none());
    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn arrow_keys_switch_between_chat_and_diff_tabs() {
    let work = std::env::temp_dir().join(format!("tamale-diff-tabs-{}", session::new_id()));
    std::fs::create_dir_all(work.join("src")).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(work.join("top.txt"), "one\n").unwrap();
    std::fs::write(work.join("src/lib.rs"), "fn a() {}\n").unwrap();

    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: work.clone(),
        additional_dirs: Vec::new(),
    };
    let (mut app, mut rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.preload_diff();
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    assert!(!app.diff_open, "preloading stays on the chat");
    let footer = screen_lines(&mut app, 100, 30)[28].clone();
    assert!(footer.contains(" ◉ Web  ± Diff 2 +2 −0 "), "{footer}");

    // In the prompt → only moves the cursor, even when empty; from the tabs it reaches Diff.
    type_text(&mut app, "hi");
    app.on_event(key(KeyCode::Left));
    app.on_event(key(KeyCode::Right));
    assert!(!app.diff_open);
    assert_eq!(app.cursor, 2);
    app.input.clear();
    app.cursor = 0;
    app.on_event(key(KeyCode::Right));
    assert!(!app.diff_open);
    app.on_event(key(KeyCode::Down));
    // → highlights Diff, last of the tabs, without opening it; Enter opens it.
    for _ in 0..4 {
        app.on_event(key(KeyCode::Right));
    }
    assert_eq!(app.tab_focus, Some(super::FooterTab::Diff));
    assert!(!app.diff_open);
    app.on_event(key(KeyCode::Enter));
    assert!(app.diff_open);
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    let text = screen_lines(&mut app, 100, 30).join("\n");
    assert!(text.contains(" ←  Chat  Diff "), "{text}");

    // ← walks out of the diff pane, up the tree, then back to the chat.
    app.on_event(key(KeyCode::Tab));
    app.on_event(key(KeyCode::Left));
    app.on_event(key(KeyCode::Left));
    assert!(app.diff_open, "first ← selects the parent directory");
    app.on_event(key(KeyCode::Left));
    assert!(app.diff_open, "then folds it");
    app.on_event(key(KeyCode::Left));
    assert!(!app.diff_open);
    // Back on the chat Diff stays highlighted, so Enter reopens it with the selection kept.
    assert_eq!(app.tab_focus, Some(super::FooterTab::Diff));
    app.on_event(key(KeyCode::Enter));
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    let text = screen_lines(&mut app, 100, 30).join("\n");
    assert!(text.contains("▸ src/"), "{text}");
    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn diff_viewer_expands_unchanged_lines() {
    let work = std::env::temp_dir().join(format!("tamale-diff-expand-{}", session::new_id()));
    std::fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    let mut body: String = (1..=40).map(|i| format!("line {i}\n")).collect();
    body.insert_str(0, "fn main() {\n");
    std::fs::write(work.join("a.rs"), &body).unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    std::fs::write(
        work.join("a.rs"),
        body.replace("line 3\n", "line three\n")
            .replace("line 35\n", "line thirty-five\n"),
    )
    .unwrap();

    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: work.clone(),
        additional_dirs: Vec::new(),
    };
    let (mut app, mut rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.command("/diff");
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    app.on_event(key(KeyCode::Tab));
    // n moves the cursor to the next hunk, whose row holds the gap above it.
    app.on_event(key(KeyCode::Char('n')));
    let text = screen_lines(&mut app, 110, 60).join("\n");
    // Lines 8–32 are hidden between the changes, 40–41 after them.
    assert!(
        text.contains("↕ 25 unchanged lines  @@ -33,7 +33,7 @@ line 31  ⏎ expand"),
        "{text}"
    );
    assert!(text.contains("↕ 2 unchanged lines"), "{text}");
    assert!(!text.contains("line 17"), "{text}");

    // A large gap opens next to the changes on both sides first.
    app.on_event(key(KeyCode::Enter));
    let text = screen_lines(&mut app, 110, 60).join("\n");
    assert!(
        text.contains("line 16") && text.contains("line 22"),
        "{text}"
    );
    assert!(
        text.contains("↕ 5 unchanged lines  @@") && !text.contains("line 19"),
        "{text}"
    );
    app.on_event(key(KeyCode::Char('n')));
    app.on_event(key(KeyCode::Enter));
    let text = screen_lines(&mut app, 110, 60).join("\n");
    assert!(text.contains(" 20  20   line 19"), "{text}");
    assert!(text.contains("↕ 2 unchanged lines"), "{text}");
    // The cursor moves onto a gap with j/k too.
    app.on_event(key(KeyCode::Char('G')));
    let text = screen_lines(&mut app, 110, 60).join("\n");
    assert!(text.contains("↕ 2 unchanged lines  ⏎ expand"), "{text}");

    // Expansions survive a reload; E toggles the whole file and back.
    app.on_event(key(KeyCode::Char('r')));
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    assert!(
        screen_lines(&mut app, 110, 60)
            .join("\n")
            .contains("line 17")
    );
    app.on_event(key(KeyCode::Char('E')));
    let text = screen_lines(&mut app, 110, 60).join("\n");
    assert!(text.contains("line 17") && !text.contains("↕"), "{text}");
    app.on_event(key(KeyCode::Char('E')));
    let text = screen_lines(&mut app, 110, 60).join("\n");
    assert!(
        !text.contains("line 17") && text.contains("↕ 25 unchanged lines"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn visual_selection_in_the_diff_quotes_lines_into_the_prompt() {
    let work = std::env::temp_dir().join(format!("tamale-diff-visual-{}", session::new_id()));
    std::fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(work.join("a.rs"), "one\ntwo\nthree\nfour\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    std::fs::write(work.join("a.rs"), "one\n2\nthree\nfour\n").unwrap();

    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: work.clone(),
        additional_dirs: Vec::new(),
    };
    let (mut app, mut rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    app.command("/diff");
    let event = rx.recv().await.unwrap();
    app.on_app_event(event);
    app.on_event(key(KeyCode::Tab));
    // Rows: header, one, -two, +2, three, four. Select from "one" through "+2".
    app.on_event(key(KeyCode::Char('j')));
    app.on_event(key(KeyCode::Char('V')));
    app.on_event(key(KeyCode::Char('j')));
    app.on_event(key(KeyCode::Char('j')));
    let text = screen_lines(&mut app, 100, 30).join("\n");
    assert!(text.contains("-- VISUAL LINE --"), "{text}");
    assert!(text.contains("3 rows selected"), "{text}");
    // Esc leaves visual mode rather than the tab.
    app.on_event(key(KeyCode::Esc));
    assert!(app.diff_open);
    assert!(
        !screen_lines(&mut app, 100, 30)
            .join("\n")
            .contains("VISUAL")
    );

    app.on_event(key(KeyCode::Char('v')));
    app.on_event(key(KeyCode::Char('k')));
    app.on_event(key(KeyCode::Char('k')));
    app.input = "Context first".into();
    app.on_event(key(KeyCode::Enter));
    assert!(!app.diff_open, "asking returns to the chat");
    assert_eq!(
        app.input,
        "Context first\n\nIn `a.rs` (lines 1–2):\n```diff\n one\n-two\n+2\n```\n\n"
    );
    assert_eq!(app.cursor, app.input.len());
    assert!(
        app.history.is_empty(),
        "nothing is sent until you add a question"
    );
    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test]
async fn web_sessions_ask_for_artifacts_but_show_the_prompt_as_typed() {
    let _env = SESSIONS_ENV.lock().await;
    let root = std::env::temp_dir().join(format!("tamale-web-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", root.join("sessions")) };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let last_prompt = |app: &App| match app.history.last() {
        Some(Message::User { content }) => format!("{:?}", content.iter().last()),
        _ => String::new(),
    };

    app.set_web_session(true);
    app.web_send("how does sync work?".into());
    assert!(matches!(app.entries.last(), Some(Entry::User(t)) if t == "how does sync work?"));
    assert!(last_prompt(&app).contains("info string is exactly `openui`"));
    app.task.take().unwrap().abort();
    app.on_agent(app.turn, AgentEvent::Done);

    // The desktop app's page opens a session without that: it's read in a page all the same.
    app.set_web_session(false);
    app.web_send("and now?".into());
    assert!(last_prompt(&app).contains("info string is exactly `openui`"));
    app.task.take().unwrap().abort();
    app.on_agent(app.turn, AgentEvent::Done);

    // What's typed in the terminal is read there.
    app.input = "and here?".into();
    app.submit();
    assert!(!last_prompt(&app).contains("info string is exactly `openui`"));
    app.task.take().unwrap().abort();
    app.on_agent(app.turn, AgentEvent::Done);

    // Back in the TUI with a phone still watching through the hub, it gets artifacts too.
    app.set_hub_viewers(Some(1));
    app.set_web_viewers(1);
    app.web_send("from the phone".into());
    assert!(last_prompt(&app).contains("info string is exactly `openui`"));
    app.task.take().unwrap().abort();
    app.on_agent(app.turn, AgentEvent::Done);

    // Another terminal driving it gets ordinary replies, even with the phone there.
    app.terminal_send("from a terminal".into());
    assert!(!last_prompt(&app).contains("info string is exactly `openui`"));
    app.task.take().unwrap().abort();
    app.on_agent(app.turn, AgentEvent::Done);

    // And the phone gets its artifacts back with its next prompt.
    app.web_send("from the phone again".into());
    assert!(last_prompt(&app).contains("info string is exactly `openui`"));
    app.task.take().unwrap().abort();
    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_reply_cut_off_inside_a_code_block_continues_in_the_same_entry() {
    let (mut app, _rx) = App::new_with_channel(
        Backend::Api(anthropic::Client::new("test-key").unwrap()),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.task = Some(tokio::spawn(std::future::pending()));
    let delta =
        |app: &mut App, text: &str| app.on_agent(app.turn, AgentEvent::TextDelta(text.into()));
    delta(&mut app, "Here.\n\n```openui\nroot = TextContent(\"he");
    app.on_agent(app.turn, AgentEvent::Continuing("Continuing…".into()));
    delta(&mut app, "llo\")\n```");
    app.on_agent(
        app.turn,
        AgentEvent::Retry {
            attempt: 1,
            delay: std::time::Duration::ZERO,
            error: "timeout".into(),
        },
    );
    delta(&mut app, "llo\")\n```\n");
    let replies: Vec<&String> = app
        .entries
        .iter()
        .filter_map(|e| match e {
            Entry::Assistant(t) => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(
        replies,
        ["Here.\n\n```openui\nroot = TextContent(\"hello\")\n```\n"]
    );

    // Cut off outside a code block, the continuation is a reply of its own.
    app.on_agent(app.turn, AgentEvent::Continuing("Continuing…".into()));
    assert!(matches!(app.entries.last(), Some(Entry::Info(_))));
}

#[tokio::test]
async fn ctrl_c_detaches_a_running_turn_only_on_a_server() {
    let ctrl_c = || Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_detachable();

    // Running: leaves the turn going.
    app.task = Some(tokio::spawn(std::future::pending()));
    app.on_event(ctrl_c());
    assert!(app.take_detach_request());
    assert!(!app.take_detach_request());
    assert!(app.is_running() && !app.should_quit);

    // Also from an approval prompt, which stays up for whoever comes back.
    let (reply, _answer) = tokio::sync::oneshot::channel();
    app.approval = Some(approval::Prompt::new(
        "bash".into(),
        "cargo test".into(),
        "Run tests".into(),
        vec![],
        reply,
    ));
    app.on_event(ctrl_c());
    assert!(app.take_detach_request());
    assert!(app.approval.is_some() && app.is_running());
    app.approval = None;
    app.task.take().unwrap().abort();

    // Idle: clears the input, then quits, since nothing would be left running.
    app.input = "draft".into();
    app.on_event(ctrl_c());
    assert!(app.input.is_empty() && !app.take_detach_request() && !app.should_quit);
    app.on_event(ctrl_c());
    assert!(app.should_quit && !app.take_detach_request());
}

#[tokio::test]
async fn ctrl_c_interrupts_a_running_turn_in_the_foreground() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.task = Some(tokio::spawn(std::future::pending()));
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    )));
    assert!(!app.is_running());
    assert!(!app.take_detach_request() && !app.should_quit);

    type_text(&mut app, "/detach");
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    assert!(!app.take_detach_request());
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
}

#[test]
fn startup_mentions_only_sessions_there_are_to_go_back_to() {
    use crate::background::{State, Status};
    let status = |id, cwd: &str, title: &str, attached| Status {
        id,
        cwd: cwd.into(),
        session_id: format!("s{id}"),
        title: title.into(),
        state: State::Idle,
        attached,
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
    };
    let note = |sessions: &[Status]| {
        background::open_sessions_note(sessions, std::path::Path::new("/project"))
    };
    let elsewhere = status(1, "/other", "elsewhere", false);
    let attached = status(2, "/project", "attached", true);
    let empty = status(3, "/project", "", false);
    assert_eq!(note(&[elsewhere, attached, empty]), None);

    let waiting = status(4, "/project", "fix the bug", false);
    let one = note(std::slice::from_ref(&waiting)).unwrap();
    assert!(one.contains("(idle)") && one.contains("fix the bug") && one.contains("/sessions"));

    let many = note(&[waiting, status(5, "/project", "another", false)]).unwrap();
    assert!(many.starts_with("2 other sessions") && many.contains("/sessions"));
}

#[tokio::test]
async fn the_startup_note_stays_out_of_saves_but_rewinding_still_lines_up() {
    let _sessions = own_sessions().await;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let before = app.entries.len();
    app.entries.push(Entry::Info("1 open".into()));
    app.open_sessions_note = Some("1 open".into());
    app.begin_turn_as("hi".into(), "hi".into());
    let (entries, checkpoints) = app.entries_to_save();
    assert_eq!(entries.len(), app.entries.len() - 1);
    assert!(
        !entries
            .iter()
            .any(|e| matches!(e, Entry::Info(t) if t == "1 open"))
    );
    assert_eq!(
        checkpoints[0].entries_len,
        app.checkpoints[0].entries_len - 1
    );
    assert!(before <= checkpoints[0].entries_len);
}

#[tokio::test]
async fn sessions_picker_joins_stops_and_keeps_its_place() {
    use crate::background::{State, Status};
    let status = |id, state| Status {
        id,
        cwd: "/project".into(),
        session_id: format!("s{id}"),
        title: format!("title {id}"),
        state,
        attached: false,
        since: 0,
        sid: format!("sid{id}"),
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
    };
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_detachable();
    let open = |app: &mut App| {
        app.sessions_picker = Some(background::SessionsPicker {
            sessions: vec![status(1, State::Running), status(2, State::Idle)],
            ..Default::default()
        });
    };

    // A session mid-turn takes a second `x`, and anything else calls that off. The stop
    // itself goes to a session that isn't there, which only reports back.
    open(&mut app);
    app.on_event(key(KeyCode::Char('x')));
    let picker = app.sessions_picker.as_ref().unwrap();
    assert_eq!(picker.confirming, Some(background::Row::Local(1)));
    assert!(picker.stopping.is_empty());
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Up));
    let picker = app.sessions_picker.as_ref().unwrap();
    assert_eq!(picker.confirming, None);
    app.on_event(key(KeyCode::Char('x')));
    app.on_event(key(KeyCode::Char('x')));
    assert_eq!(app.sessions_picker.as_ref().unwrap().stopping, [1]);

    // An idle one goes at the first.
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Char('x')));
    assert_eq!(app.sessions_picker.as_ref().unwrap().stopping, [1, 2]);

    // The selection follows its session through a refresh, and a gone one is forgotten.
    let picker = app.sessions_picker.as_mut().unwrap();
    picker.update(vec![status(3, State::Idle), status(2, State::Idle)]);
    assert_eq!(picker.selected, 1);
    assert_eq!(picker.stopping, [2]);
    picker.update(vec![]);
    assert_eq!(picker.selected, 0);
    let empty = screen(&mut app);
    assert!(empty.contains("No other sessions are open"), "{empty}");

    // Enter closes the picker and asks to go there.
    open(&mut app);
    app.on_event(key(KeyCode::Down));
    let screen_text = screen(&mut app);
    assert!(screen_text.contains("title 2"), "{screen_text}");
    app.on_event(key(KeyCode::Enter));
    assert!(app.sessions_picker.is_none());
    assert_eq!(app.take_switch_request(), Some(2));
    assert_eq!(app.take_switch_request(), None);
    assert!(app.is_blank_session());

    // In the foreground there's no switching, only directions.
    app.detachable = false;
    open(&mut app);
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.take_switch_request(), None);
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
}

#[cfg(unix)]
#[tokio::test]
async fn sessions_tab_lists_both_kinds_and_drives_a_remote_one() {
    use crate::background::{State, Status};
    use crate::remote::{Event as RemoteEvent, HubSession, Incoming};
    use crate::web::{Approval, Status as Remote};
    let hub_session = |sid: &str, host: &str, title: &str| HubSession {
        sid: sid.into(),
        host: host.into(),
        cwd: "~/x".into(),
        title: title.into(),
        e2e: true,
        online: true,
        ..Default::default()
    };
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let mut settings = test_settings("test-model");
    settings.hub.key = Some(tamale_hub_protocol::encode_key(&[1; 32]));
    // Nothing listens there, which only means retrying.
    settings.hub.url = "ws://127.0.0.1:1".into();
    let (mut app, _rx) = App::new_with_channel(client, settings, Workspace::current().unwrap());

    // The tab comes first, by click or by arrows.
    let footer = screen_lines(&mut app, 100, 30)[28].clone();
    assert!(footer.contains("≡ Sessions"), "{footer}");
    let column = footer.chars().position(|c| c == '≡').unwrap() as u16;
    app.on_event(Event::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column,
        row: 28,
        modifiers: KeyModifiers::NONE,
    }));
    assert!(app.sessions_picker.is_some());
    app.sessions_picker = None;
    app.on_event(key(KeyCode::Down));
    assert_eq!(app.tab_focus, Some(super::FooterTab::Sessions));
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.tab_focus, None);

    // Both kinds, and a session on this machine isn't listed twice.
    let picker = app.sessions_picker.as_mut().unwrap();
    picker.sessions = vec![Status {
        id: 1,
        cwd: "/project".into(),
        session_id: "s1".into(),
        title: "local one".into(),
        state: State::Idle,
        attached: false,
        since: 0,
        sid: "aa".into(),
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
    }];
    app.on_app_event(AppEvent::HubSessions(Ok(vec![
        hub_session("aa", "this-box", "local one"),
        hub_session("bb", "far-box", "far away"),
        hub_session(crate::web::sid(), "this-box", "this very session"),
    ])));
    let shown = screen(&mut app);
    assert!(
        shown.contains("This machine") && shown.contains("local one"),
        "{shown}"
    );
    assert!(
        shown.contains("far away") && shown.contains("far-box"),
        "{shown}"
    );
    assert!(
        !shown.contains("this-box") && !shown.contains("this very"),
        "{shown}"
    );

    // A draft waits while the other session has the prompt.
    app.input = "my draft".into();
    app.cursor = app.input.len();
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Enter));
    assert!(app.remote_view.is_some());
    assert!(app.sessions_picker.is_none());
    assert_eq!(app.input, "");
    let generation = app.remote_generation;

    // What the session sends shows; what an old connection sends doesn't.
    let entries = |from, items| RemoteEvent::Message(Incoming::Entries { from, items });
    app.on_app_event(AppEvent::Remote(generation, RemoteEvent::Live));
    app.on_app_event(AppEvent::Remote(
        generation,
        entries(
            0,
            vec![
                Entry::User("hello there".into()),
                Entry::Assistant("general".into()),
            ],
        ),
    ));
    app.on_app_event(AppEvent::Remote(
        generation - 1,
        entries(0, vec![Entry::User("stale".into())]),
    ));
    let shown = screen(&mut app);
    assert!(
        shown.contains("hello there") && shown.contains("general"),
        "{shown}"
    );
    assert!(!shown.contains("stale"), "{shown}");
    assert!(
        shown.contains("connected") && shown.contains("far-box"),
        "{shown}"
    );
    assert!(
        app.entries.iter().all(|e| !matches!(e, Entry::User(_))),
        "this session's are its own"
    );
    app.on_app_event(AppEvent::Remote(
        generation,
        entries(1, vec![Entry::Assistant("kenobi".into())]),
    ));
    let shown = screen(&mut app);
    assert!(
        shown.contains("kenobi") && !shown.contains("general"),
        "{shown}"
    );

    // Its artifacts open here, and what they send goes to it.
    app.on_app_event(AppEvent::Remote(
        generation,
        entries(
            1,
            vec![Entry::Assistant(
                "kenobi\n\n```openui\nroot = Button(\"High ground\", \"jump\")\n```".into(),
            )],
        ),
    ));
    type_text(&mut app, "/artifacts");
    app.on_event(key(KeyCode::Enter));
    let shown = screen(&mut app);
    assert!(
        shown.contains("[ High ground ]") && !shown.contains("kenobi"),
        "{shown}"
    );
    app.on_event(key(KeyCode::Tab));
    app.on_event(key(KeyCode::Enter));
    assert!(!app.artifact_open(), "sent, and back to the chat");
    assert!(
        app.entries.iter().all(|e| !matches!(e, Entry::User(_))),
        "it isn't this session's to answer"
    );

    // Sent text leaves the prompt; approvals show and take the keyboard.
    type_text(&mut app, "do it");
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.input, "");
    app.on_app_event(AppEvent::Remote(
        generation,
        RemoteEvent::Message(Incoming::Approval(Some(Approval {
            name: "bash".into(),
            summary: "rm -rf target".into(),
            description: "Run a command".into(),
            always: Vec::new(),
        }))),
    ));
    let shown = screen(&mut app);
    assert!(
        shown.contains("rm -rf target") && shown.contains("Approve on far-box"),
        "{shown}"
    );
    type_text(&mut app, "x");
    assert_eq!(app.input, "", "typing goes to the prompt's keys");

    // Esc interrupts a working session and only then comes back; ctrl+c always does.
    app.on_app_event(AppEvent::Remote(
        generation,
        RemoteEvent::Message(Incoming::Approval(None)),
    ));
    app.on_app_event(AppEvent::Remote(
        generation,
        RemoteEvent::Message(Incoming::Status(Box::new(Remote {
            running: true,
            ..Default::default()
        }))),
    ));
    app.on_event(key(KeyCode::Esc));
    assert!(app.remote_view.is_some(), "esc interrupts while it works");
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    )));
    assert!(app.remote_view.is_none());
    assert!(!app.should_quit, "leaving it doesn't quit this session");
    assert_eq!(app.input, "my draft");

    // A session that isn't encrypted isn't opened.
    app.open_remote_view(HubSession {
        e2e: false,
        ..hub_session("cc", "old-box", "")
    });
    assert!(app.remote_view.is_none());
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("old-box")));

    // `x` stops one through the hub: a second `x` if it's working, never an offline one.
    app.open_sessions_picker();
    app.sessions_picker.as_mut().unwrap().sessions.clear();
    let busy = HubSession {
        busy: true,
        ..hub_session("dd", "busy-box", "working")
    };
    let offline = HubSession {
        online: false,
        ..hub_session("ee", "gone-box", "")
    };
    app.on_app_event(AppEvent::HubSessions(Ok(vec![busy.clone(), offline])));
    app.on_event(key(KeyCode::Char('x')));
    let picker = app.sessions_picker.as_ref().unwrap();
    assert_eq!(picker.confirming, Some(background::Row::Hub("dd".into())));
    assert!(picker.closing.is_empty());
    app.on_event(key(KeyCode::Char('x')));
    assert_eq!(app.sessions_picker.as_ref().unwrap().closing, ["dd"]);
    assert!(screen(&mut app).contains("stopping…"));
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Char('x')));
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("offline")));

    // Once it's gone it leaves the list, and the selection stays in it.
    app.on_app_event(AppEvent::HubSessionClosed(busy, Ok(())));
    let picker = app.sessions_picker.as_ref().unwrap();
    assert!(picker.closing.is_empty());
    assert_eq!((picker.rows().len(), picker.selected), (1, 0));
    assert!(matches!(app.entries.last(), Some(Entry::Info(e)) if e.contains("“working”")));
}

#[tokio::test]
async fn question_prompt_picks_toggles_types_and_submits() {
    use crate::tools::ask::{self, Answer, Reply};
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let questions = ask::parse(&serde_json::json!({
        "questions": [
            {
                "question": "Which database?",
                "header": "DB",
                "options": [
                    { "label": "Postgres", "description": "The safe choice" },
                    { "label": "SQLite" }
                ]
            },
            {
                "question": "Which features?",
                "header": "Features",
                "options": [{ "label": "Auth" }, { "label": "Logs" }, { "label": "Metrics" }],
                "multi_select": true
            }
        ]
    }))
    .unwrap();
    let open = |app: &mut App, questions: Vec<ask::Question>, ready: bool| {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let mut prompt = question::Prompt::new("Ask about the setup".into(), questions, reply);
        if ready {
            prompt.shown -= std::time::Duration::from_secs(1);
        }
        app.question = Some(prompt);
        answer
    };

    // Keys typed right as the questions open don't answer them.
    let mut answer = open(&mut app, questions.clone(), false);
    app.on_event(key(KeyCode::Char('1')));
    assert!(app.question.as_ref().unwrap().answers[0].is_empty());
    assert!(answer.try_recv().is_err());

    let mut answer = open(&mut app, questions.clone(), true);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    let screen =
        |app: &mut App, terminal: &mut ratatui::Terminal<ratatui::backend::TestBackend>| {
            terminal.draw(|frame| app.draw(frame)).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
    let text = screen(&mut app, &mut terminal);
    assert!(
        text.contains("Which database?") && text.contains("The safe choice"),
        "{text}"
    );
    assert!(text.contains("Type something else") && text.contains("Submit"));
    assert!(text.contains("answer the agent's questions"));

    // A single choice moves on to the next question.
    app.on_event(key(KeyCode::Down));
    app.on_event(key(KeyCode::Enter));
    assert_eq!(app.question.as_ref().unwrap().current, 1);
    // Multiple choice: toggle two, untoggle one, and type something else too.
    app.on_event(key(KeyCode::Char(' ')));
    app.on_event(key(KeyCode::Char('3')));
    app.on_event(key(KeyCode::Char('2')));
    app.on_event(key(KeyCode::Char('2')));
    app.on_event(key(KeyCode::Char('4')));
    assert!(app.question.as_ref().unwrap().typing);
    app.on_event(Event::Paste("rate ".into()));
    for c in "limitzz".chars() {
        app.on_event(key(KeyCode::Char(c)));
    }
    // Backspace, as DEL or as the ^H many terminals send (crossterm's Ctrl+H).
    app.on_event(key(KeyCode::Backspace));
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Char('h'),
        KeyModifiers::CONTROL,
    )));
    app.on_event(key(KeyCode::Char('s')));
    assert!(app.input.is_empty());
    app.on_event(key(KeyCode::Enter));
    // The review page lists the answers; Enter sends them.
    let text = screen(&mut app, &mut terminal);
    assert!(
        text.contains("Review your answers") && text.contains("Auth, Metrics"),
        "{text}"
    );
    app.on_event(key(KeyCode::Enter));
    assert!(app.question.is_none());
    assert_eq!(
        answer.try_recv().unwrap(),
        Reply::Answers(vec![
            Answer {
                chosen: vec!["SQLite".into()],
                other: None
            },
            Answer {
                chosen: vec!["Auth".into(), "Metrics".into()],
                other: Some("rate limits".into()),
            },
        ])
    );

    // A single question is sent as soon as it's answered, here in the user's own words.
    let mut answer = open(&mut app, questions[..1].to_vec(), true);
    app.on_event(key(KeyCode::Char('3')));
    for c in "MySQL".chars() {
        app.on_event(key(KeyCode::Char(c)));
    }
    app.on_event(key(KeyCode::Enter));
    assert_eq!(
        answer.try_recv().unwrap(),
        Reply::Answers(vec![Answer {
            chosen: vec![],
            other: Some("MySQL".into())
        }])
    );

    // A message from the web UI answers in words; slash commands don't.
    let mut answer = open(&mut app, questions.clone(), true);
    app.web_send("/help".into());
    assert!(app.question.is_some());
    app.web_send("whatever is simplest".into());
    assert_eq!(
        answer.try_recv().unwrap(),
        Reply::Text("whatever is simplest".into())
    );

    // The iPhone app's picker sends one answer per question, each saying something.
    let mut answer = open(&mut app, questions.clone(), true);
    let view = app.web_view();
    assert_eq!(view.question.as_ref().unwrap().questions, questions);
    let unit = |label: &str| Answer {
        chosen: vec![label.into()],
        other: None,
    };
    app.web_answer(vec![unit("SQLite")]);
    app.web_answer(vec![unit("SQLite"), Answer::default()]);
    assert!(app.question.is_some());
    app.web_answer(vec![unit("SQLite"), unit("Auth")]);
    assert_eq!(
        answer.try_recv().unwrap(),
        Reply::Answers(vec![unit("SQLite"), unit("Auth")])
    );

    // Esc dismisses the questions (and interrupts the turn).
    let mut answer = open(&mut app, questions, true);
    app.on_event(key(KeyCode::Esc));
    assert!(app.question.is_none());
    assert!(answer.try_recv().is_err());
}

#[tokio::test]
async fn big_pastes_collapse_in_the_prompt_and_expand_when_sent() {
    let _sessions = own_sessions().await;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let wall: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    app.input = "look: ".into();
    app.cursor = app.input.len();
    app.on_event(Event::Paste(wall.clone()));
    assert_eq!(app.input, "look: [Pasted text #1 +19 lines]");
    assert_eq!(app.cursor, app.input.len());

    // A long single line collapses too, with its length.
    app.on_event(Event::Paste(" ".into()));
    let long = "x".repeat(1500);
    app.on_event(Event::Paste(long.clone()));
    assert_eq!(
        app.input,
        "look: [Pasted text #1 +19 lines] [Pasted text #2 1500 chars]"
    );

    // Backspace removes a placeholder whole.
    app.on_event(key(KeyCode::Backspace));
    assert_eq!(app.input, "look: [Pasted text #1 +19 lines] ");
    app.on_event(key(KeyCode::Backspace));
    assert_eq!(app.expand_pastes(&app.input), format!("look: {wall}"));

    // Small pastes go in as they are.
    app.on_event(Event::Paste(" small\npaste".into()));
    assert_eq!(app.input, "look: [Pasted text #1 +19 lines] small\npaste");

    // Sending expands it; the prompt and stored pastes are cleared.
    app.on_event(key(KeyCode::Enter));
    assert!(app.input.is_empty());
    assert!(app.pastes.is_empty());
    assert_eq!(
        app.prompts.prev(""),
        Some(format!("look: {wall} small\npaste"))
    );
}

#[tokio::test]
async fn a_chef_shows_its_kitchen_beside_a_welcome() {
    let _sessions = own_sessions().await;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_chef();
    let session =
        |id: &str, host: &str, cwd: &str, title: &str, state: &str| crate::web::KitchenSession {
            id: id.into(),
            host: host.into(),
            cwd: cwd.into(),
            title: title.into(),
            model: "claude-opus-5-5".into(),
            state: String::from(state),
            viewers: 0,
            factory: None,
        };
    app.on_app_event(AppEvent::Kitchen(Ok(vec![
        session(
            "a1b2c3",
            "laptop",
            "~/dev/api",
            "add rate limits to the public API",
            "working",
        ),
        session("d4e5f6", "vps-1", "~/web", "fix the login page", "idle"),
        session("0a9b8c", "laptop", "~/dev/tamale", "", "approval"),
        crate::web::KitchenSession {
            factory: Some(crate::web::wire::KitchenFactory {
                working: 3,
                review: 1,
                backlog: 5,
                ..Default::default()
            }),
            ..session("f00d42", "mini", "~", "Factory", "idle")
        },
    ])));
    let lines = screen_lines(&mut app, 120, 40);
    let text = lines.join("\n");
    if std::env::var_os("SHOW_SCREEN").is_some() {
        println!("{text}");
    }
    assert!(text.contains("Kitchen"), "{text}");
    assert!(text.contains("c h e f"), "{text}");
    // What needs you comes first.
    let approval = text.find("0a9b8c").unwrap();
    let working = text.find("a1b2c3").unwrap();
    assert!(approval < working, "{text}");
    assert!(text.contains("needs you"));
    assert!(text.contains("4 sessions"));
    // A factory says how its tickets stand, and one with a review waiting needs you.
    assert!(text.contains("3 working · 1 review"), "{text}");
    assert!(text.contains("5 backlog"), "{text}");
    assert!(text.contains("review waiting"), "{text}");
    assert!(text.find("f00d42").unwrap() < working, "{text}");

    // Too narrow for the panel: the chat keeps the width.
    let narrow = screen_lines(&mut app, 80, 30).join("\n");
    assert!(!narrow.contains("Kitchen"), "{narrow}");

    // Its turns use the chef's tools.
    let ctx = app.begin_turn("what's everyone doing?".into());
    assert!(ctx.chef.is_some());
    assert_eq!(
        app.backend_turn(String::new()).config.role,
        crate::agent::Role::Chef
    );
}

#[tokio::test]
async fn a_chef_the_hub_refuses_stops_and_says_where_to_go() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client.clone(),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_chef();
    app.on_chef_taken("this key already has a tamale chef running".into());
    assert!(app.should_quit);
    assert!(app.exit_error.as_deref().unwrap().contains("tamale chef"));

    // Only a chef is told it's taken; anything else just hears of it.
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.on_chef_taken("odd".into());
    assert!(!app.should_quit && app.exit_error.is_none());
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("odd")));
}

#[cfg(unix)]
#[tokio::test]
async fn the_chef_elsewhere_opens_here_and_leaving_it_leaves_tamale() {
    use crate::remote::HubSession;
    let chef = HubSession {
        sid: "a".repeat(32),
        host: "far-box".into(),
        cwd: "~".into(),
        e2e: true,
        online: true,
        chef: true,
        ..Default::default()
    };
    let mut settings = test_settings("test-model");
    settings.hub.key = Some(tamale_hub_protocol::encode_key(&[1; 32]));
    // Nothing listens there, which only means retrying.
    settings.hub.url = "ws://127.0.0.1:1".into();

    // /chef in a session: it opens over this one, and Esc comes back.
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) =
        App::new_with_channel(client, settings.clone(), Workspace::current().unwrap());
    app.chef_starting = true;
    app.on_app_event(AppEvent::ChefElsewhere(Some(chef.clone())));
    assert!(app.remote_view.is_some() && !app.chef_starting);
    assert!(screen(&mut app).contains("far-box"));
    app.on_event(key(KeyCode::Esc));
    assert!(app.remote_view.is_none() && !app.should_quit);

    // `tamale chef`: there's nothing behind it to go back to.
    let (mut app, _rx) = App::new_with_channel(
        Backend::Unset,
        settings.clone(),
        Workspace::current().unwrap(),
    );
    app.open_remote_chef(chef.clone());
    assert!(app.is_remote_only() && app.remote_view.is_some());
    app.on_event(key(KeyCode::Esc));
    assert!(app.should_quit && app.exit_error.is_none());

    // Without e2e it can't open here, and says why on the way out.
    settings.hub.key = None;
    let (mut app, _rx) =
        App::new_with_channel(Backend::Unset, settings, Workspace::current().unwrap());
    app.open_remote_chef(HubSession { e2e: false, ..chef });
    assert!(app.should_quit);
    assert!(app.exit_error.as_deref().unwrap().contains("browser"));
}

#[cfg(unix)]
#[tokio::test]
async fn the_chef_tab_is_a_switch_that_says_on_or_off() {
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_detachable();
    let footer = |app: &mut App| screen_lines(app, 120, 30)[28].clone();
    let first = footer(&mut app);
    assert!(
        first.contains("Chef ") && !first.contains("Chef o"),
        "before the first look: {first:?}"
    );

    app.on_app_event(AppEvent::ChefRunning(false));
    assert!(footer(&mut app).contains("Chef off"));
    // Off, x on the tab does nothing but go back to the prompt.
    app.tab_focus = Some(super::FooterTab::Chef);
    app.on_event(key(KeyCode::Char('x')));
    assert!(!app.chef_stopping && app.tab_focus.is_none());

    app.on_app_event(AppEvent::ChefRunning(true));
    assert!(footer(&mut app).contains("Chef on"));
    app.tab_focus = Some(super::FooterTab::Chef);
    app.on_event(key(KeyCode::Char('x')));
    assert!(app.chef_stopping);
    assert!(footer(&mut app).contains("Chef stopping"));

    app.on_app_event(AppEvent::ChefStopped(Ok(Some(
        "Stopped the tamale chef on this machine.".into(),
    ))));
    assert!(!app.chef_stopping);
    assert!(footer(&mut app).contains("Chef off"));
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(m)) if m.contains("/chef starts it again"))
    );
}

#[tokio::test]
async fn chef_off_in_the_chef_ends_it() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_chef();
    app.command("/chef off");
    assert!(app.should_quit);
}

#[test]
fn providers_with_keys_are_backends_with_their_own_models() {
    use backend::{Compat, ProviderSettings};
    use backends::Choice;
    let mut settings = test_settings("claude-opus-5-5");
    settings.backend.providers.clear();
    let local = ProviderSettings {
        label: "Local vLLM".into(),
        base_url: "http://127.0.0.1:9/v1".into(),
        api_key_env: String::new(),
        model: "qwen3-coder".into(),
        max_tokens: None,
    };
    let mut keyed = local.clone();
    keyed.api_key_env = "TAMALE_TEST_KEY_THAT_ISNT_SET".into();
    settings
        .backend
        .providers
        .insert("local".into(), local.clone());
    settings.backend.providers.insert("other".into(), keyed);
    let client = anthropic::Client::new("test-key").unwrap();
    let (mut app, _rx) = App::new_with_channel(
        Backend::Api(client),
        settings,
        Workspace::current().unwrap(),
    );

    // Only providers that can be used are offered.
    assert_eq!(
        &app.backend_choices()[..2],
        [Choice::Api, Choice::Provider(0)]
    );
    app.command("/backend nope");
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("local, other")));

    let compat = Compat::connect("local", &local).unwrap();
    app.on_app_event(AppEvent::Backend(Ok(Backend::Compat(compat))));
    assert_eq!(app.settings.backend.kind, backend::Kind::Compat);
    assert_eq!(app.settings.backend.provider, "local");
    assert_eq!(app.settings.model.name, "qwen3-coder");
    assert_eq!(app.backend_label(), "Local vLLM");
    assert!(app.is_current(Choice::Provider(0)));
    app.command("/backend local");
    assert!(matches!(app.entries.last(), Some(Entry::Info(e)) if e.starts_with("Already using")));
}

#[test]
fn ctrl_h_is_backspace_in_the_prompt_too() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("claude-sonnet-4-6"),
        Workspace::current().unwrap(),
    );
    type_text(&mut app, "hello");
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Char('h'),
        KeyModifiers::CONTROL,
    )));
    assert_eq!(app.input, "hell");
    // Ctrl+Backspace still takes the word.
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Backspace,
        KeyModifiers::CONTROL,
    )));
    assert_eq!(app.input, "");
}

/// A provider whose `/v1/models` lists `models`, on localhost.
async fn models_server(models: serde_json::Value) -> String {
    changing_models_server(std::sync::Arc::new(std::sync::Mutex::new(models))).await
}

/// A provider whose `/v1/models` lists whatever `models` holds when it's asked.
async fn changing_models_server(
    models: std::sync::Arc<std::sync::Mutex<serde_json::Value>>,
) -> String {
    let router = axum::Router::new().route(
        "/v1/models",
        axum::routing::get(move || {
            let models = models.lock().unwrap().clone();
            async move {
                let list = serde_json::json!({ "object": "list", "data": models });
                (
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    list.to_string(),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("http://{addr}/v1/")
}

fn compat_backend(base_url: &str) -> Backend {
    let provider = backend::ProviderSettings {
        label: "Local".into(),
        base_url: base_url.into(),
        api_key_env: String::new(),
        model: "served-model".into(),
        max_tokens: None,
    };
    Backend::Compat(backend::Compat::connect("local", &provider).unwrap())
}

#[tokio::test]
async fn the_web_model_picker_gets_the_list_the_terminal_shows() {
    let model = |id: &str, name: &str| serde_json::json!({ "id": id, "object": "model", "created": 0, "owned_by": "x", "name": name });
    let base_url = models_server(serde_json::json!([
        model("z-ai/glm-4.6", "Z.ai: GLM 4.6"),
        model("moonshotai/kimi-k2", "MoonshotAI: Kimi K2"),
    ]))
    .await;
    let (mut app, mut rx) = App::new_with_channel(
        compat_backend(&base_url),
        test_settings("moonshotai/kimi-k2"),
        Workspace::current().unwrap(),
    );
    let reply = app.web_models(7).await;
    assert_eq!(
        reply,
        serde_json::json!({
            "t": "models", "seq": 7, "current": "moonshotai/kimi-k2", "error": null,
            "models": [
                { "id": "moonshotai/kimi-k2", "name": "MoonshotAI: Kimi K2" },
                { "id": "z-ai/glm-4.6", "name": "Z.ai: GLM 4.6" },
            ],
        })
    );
    // The list is kept, for the terminal's picker and the page's next look.
    let models = loop {
        match rx.recv().await {
            Some(AppEvent::Models(result)) => break result,
            Some(_) => continue,
            None => panic!("the list wasn't kept"),
        }
    };
    app.on_app_event(AppEvent::Models(models));
    assert_eq!(app.models.as_ref().map(Vec::len), Some(2));
    let again = app.web_models(8).await;
    assert_eq!(
        (&again["models"], &again["seq"]),
        (&reply["models"], &8.into())
    );
}

/// Takes the model list a fetch sent the app, as its event loop would.
async fn keep_models(app: &mut App, rx: &mut mpsc::UnboundedReceiver<AppEvent>) {
    loop {
        match rx.recv().await {
            Some(AppEvent::Models(result)) => break app.on_app_event(AppEvent::Models(result)),
            Some(_) => continue,
            None => panic!("no list came"),
        }
    }
}

/// Makes the kept model list old enough to be asked for again.
fn age_models(app: &mut App) {
    app.models_at = std::time::Instant::now().checked_sub(super::MODELS_KEPT);
    assert!(app.models_at.is_some() && app.models_are_old());
}

#[tokio::test]
async fn a_model_picker_asks_again_for_a_list_thats_old() {
    let model = |id: &str| serde_json::json!({ "id": id, "object": "model", "created": 0, "owned_by": "x", "name": id });
    let served = std::sync::Arc::new(std::sync::Mutex::new(serde_json::json!([
        model("b-one"),
        model("c-two"),
        model("d-three"),
    ])));
    let base_url = changing_models_server(served.clone()).await;
    let (mut app, mut rx) = App::new_with_channel(
        compat_backend(&base_url),
        test_settings("b-one"),
        Workspace::current().unwrap(),
    );
    let ids = |reply: &serde_json::Value| -> Vec<String> {
        let models = reply["models"].as_array().unwrap();
        models
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_string())
            .collect()
    };
    let reply = app.web_models(1).await;
    assert_eq!(ids(&reply), ["b-one", "c-two", "d-three"]);
    keep_models(&mut app, &mut rx).await;

    // The provider lists one more. A list that was just fetched is the one shown…
    *served.lock().unwrap() = serde_json::json!([
        model("a-new"),
        model("b-one"),
        model("c-two"),
        model("d-three"),
    ]);
    assert_eq!(ids(&app.web_models(2).await).len(), 3);
    // …and one that's old is asked for again: in the page,
    assert!(app.web_models_kept(3).is_none());
    age_models(&mut app);
    // (which has the one from before to show until the answer)
    assert_eq!(ids(&app.web_models_kept(3).unwrap()).len(), 3);
    let reply = app.web_models(3).await;
    assert_eq!(ids(&reply), ["a-new", "b-one", "c-two", "d-three"]);
    assert_eq!(reply["error"], serde_json::Value::Null);
    keep_models(&mut app, &mut rx).await;
    assert_eq!(app.models.as_ref().map(Vec::len), Some(4));
    assert!(!app.models_are_old());

    // and in the terminal, where the list from before is up meanwhile, and the row that's
    // picked stays on its model when the new list moves it.
    *served.lock().unwrap() = serde_json::json!([model("b-one"), model("c-two")]);
    age_models(&mut app);
    app.open_picker();
    assert_eq!(app.filtered_models().len(), 4);
    assert_eq!(app.picker.as_ref().unwrap().selected, 1);
    app.on_event(Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
    assert_eq!(app.filtered_models()[2].id, "c-two");
    assert_eq!(app.picker.as_ref().unwrap().selected, 2);
    keep_models(&mut app, &mut rx).await;
    let listed: Vec<&str> = app
        .filtered_models()
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(listed, ["b-one", "c-two"]);
    assert_eq!(app.picker.as_ref().unwrap().selected, 1);

    // Opened again straight away, it asks for nothing.
    app.picker = None;
    app.open_picker();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_list_that_cant_be_asked_for_again_stays_as_it_was() {
    // Nothing listens on the discard port.
    let (mut app, mut rx) = App::new_with_channel(
        compat_backend("http://127.0.0.1:9/v1/"),
        test_settings("kept-model"),
        Workspace::current().unwrap(),
    );
    app.models = Some(vec![ModelInfo {
        id: "kept-model".into(),
        name: "Kept".into(),
    }]);
    age_models(&mut app);
    let said = app.entries.len();
    let reply = app.web_models(1).await;
    assert_eq!(
        reply["models"],
        serde_json::json!([{ "id": "kept-model", "name": "Kept" }])
    );
    assert_eq!(reply["error"], serde_json::Value::Null);
    keep_models(&mut app, &mut rx).await;
    assert_eq!(app.models.as_ref().map(Vec::len), Some(1));
    // Nothing is said of it, and the provider is left alone for a while.
    assert_eq!(app.entries.len(), said);
    assert!(!app.models_are_old());
}

#[tokio::test]
async fn without_a_list_the_web_model_picker_gets_the_built_in_one_and_why() {
    // Nothing listens on the discard port.
    let (app, _rx) = App::new_with_channel(
        compat_backend("http://127.0.0.1:9/v1/"),
        test_settings(""),
        Workspace::current().unwrap(),
    );
    let reply = app.web_models(1).await;
    assert_eq!(
        reply["models"],
        serde_json::json!([{ "id": "served-model", "name": "served-model" }])
    );
    assert_eq!(reply["current"], "served-model");
    assert!(
        reply["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{reply}"
    );
}

#[tokio::test]
async fn vim_mode_edits_the_prompt_and_sends_from_normal_mode() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    assert!(app.vim.is_none(), "off by default");
    app.command("/vim");
    assert!(app.vim.is_some() && app.settings.ui.vim);

    for c in "hello world".chars() {
        app.on_event(key(KeyCode::Char(c)));
    }
    assert_eq!(app.input, "hello world");
    // Esc goes to Normal mode rather than doing anything else; typing no longer types.
    app.on_event(key(KeyCode::Esc));
    for c in "bdw".chars() {
        app.on_event(key(KeyCode::Char(c)));
    }
    assert_eq!(app.input, "hello ");
    assert_eq!(app.cursor, 5, "on the last character, not past it");
    app.on_event(key(KeyCode::Char('u')));
    assert_eq!(app.input, "hello world");

    // A visual selection is drawn highlighted, and the mode is shown.
    app.on_event(key(KeyCode::Char('0')));
    app.on_event(key(KeyCode::Char('v')));
    app.on_event(key(KeyCode::Char('e')));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    assert!(text.contains("VISUAL"), "{text}");
    let reversed = buffer
        .content
        .iter()
        .filter(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED))
        .map(|cell| cell.symbol())
        .collect::<String>();
    assert_eq!(reversed, "hello");
    app.on_event(key(KeyCode::Esc));

    // `j` on the last line doesn't go on to the footer's tabs.
    app.on_event(key(KeyCode::Char('j')));
    assert!(app.tab_focus.is_none());

    // Enter sends from Normal mode, and the next prompt starts in Insert mode.
    app.input = "/verbose on".into();
    app.on_event(key(KeyCode::Enter));
    assert!(app.input.is_empty());
    assert!(app.settings.ui.verbose);
    assert_eq!(app.vim.as_ref().unwrap().mode, vim::Mode::Insert);

    app.command("/vim off");
    assert!(app.vim.is_none());
    app.on_event(key(KeyCode::Esc));
    app.on_event(key(KeyCode::Char('x')));
    assert_eq!(app.input, "x");
}

#[test]
fn ctrl_t_makes_the_prompt_box_taller() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    assert_eq!(app.input_height(1, 40), 3);
    assert_eq!(
        app.input_height(30, 40),
        12,
        "grows to 10 lines, then scrolls"
    );
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Char('t'),
        KeyModifiers::CONTROL,
    )));
    assert!(app.prompt_expanded);
    assert!(app.input.is_empty(), "Ctrl+T doesn't type");
    assert_eq!(app.input_height(1, 40), 22, "half the screen");
    assert_eq!(app.input_height(30, 40), 32, "growing with the prompt");
    assert_eq!(app.input_height(50, 40), 34, "but leaving the chat room");
    assert_eq!(
        app.input_height(1, 6),
        3,
        "a tiny terminal still gets a line"
    );
    app.on_event(Event::Key(KeyEvent::new(
        KeyCode::Char('t'),
        KeyModifiers::CONTROL,
    )));
    assert!(!app.prompt_expanded);

    // Vim mode gets a somewhat bigger box.
    app.command("/vim on");
    assert_eq!(app.input_height(1, 40), 6);
    assert_eq!(app.input_height(30, 40), 17);
    assert_eq!(
        app.input_height(1, 10),
        4,
        "but not more than a small terminal has room for"
    );

    // `/prompt` sizes the box for the current mode.
    app.command("/prompt 8");
    assert_eq!(app.input_height(1, 40), 10);
    assert_eq!(app.input_height(30, 40), 17, "still growing to 15 lines");
    app.command("/prompt +");
    assert_eq!(app.settings.ui.vim_prompt_lines, 10);
    app.command("/prompt 20");
    assert_eq!(
        app.input_height(1, 40),
        22,
        "a least height over 15 lifts the most too"
    );
    app.command("/prompt reset");
    assert_eq!(app.settings.ui.vim_prompt_lines, 4);
    app.command("/prompt nope");
    assert!(matches!(app.entries.last(), Some(Entry::Error(_))));
    app.command("/vim off");
    assert_eq!(
        app.input_height(1, 40),
        3,
        "the plain prompt keeps its own size"
    );
    app.command("/prompt 3");
    assert_eq!(app.input_height(1, 40), 5);
    assert_eq!(app.settings.ui.vim_prompt_lines, 4);
}

#[test]
fn vim_mode_numbers_the_prompt_lines() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.command("/vim on");
    for c in "fix the bug".chars() {
        app.on_event(key(KeyCode::Char(c)));
    }
    app.on_event(key(KeyCode::Enter));
    for c in "- in view.rs".chars() {
        app.on_event(key(KeyCode::Char(c)));
    }
    assert_eq!(
        app.input, "fix the bug\n- in view.rs",
        "Enter starts a new line"
    );
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 16)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let rows: Vec<String> = (0..16)
        .map(|y| (0..60).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    let screen = rows.join("\n");
    assert!(screen.contains("│ 1 fix the bug"), "{screen}");
    assert!(screen.contains("│ 2 - in view.rs"), "{screen}");
    assert!(screen.contains("INSERT"), "{screen}");
    assert!(screen.contains("Esc, Enter to send"), "{screen}");
}

#[tokio::test]
async fn mcp_picker_turns_servers_on_and_off_and_saves_them() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let mut settings = test_settings("test-model");
    settings.backend.mcp.claude = vec!["gmail".into()];
    let (mut app, _rx) = App::new_with_channel(client, settings, Workspace::current().unwrap());
    app.command("/mcp");
    assert!(app.mcp_picker.is_none());
    assert!(matches!(app.entries.last(), Some(Entry::Info(t))
        if t.contains("Only the claude-code backend") && t.contains("lists gmail")));

    let dir = std::env::temp_dir().join(format!("tamale-mcp-cmd-{}", session::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".claude.json"), r#"{"mcpServers": {"slack": {}}}"#).unwrap();
    let cc = backend::ClaudeCode::signed_out("/nonexistent/claude".into(), Some(dir.clone()))
        .with_mcp(&["gmail".into()]);
    let mut settings = test_settings("test-model");
    settings.backend.mcp.claude = vec!["gmail".into()];
    let (mut app, mut rx) = App::new_with_channel(
        Backend::ClaudeCode(cc),
        settings,
        Workspace::current().unwrap(),
    );
    let config = dir.join("tamale/config.toml");
    app.config_file = Some(config.clone());
    app.command("/mcp");
    assert!(app.mcp_picker.is_some() && app.mcp_checking());
    let names: Vec<String> = app.mcp_rows().into_iter().map(|r| r.name).collect();
    assert_eq!(
        names,
        ["slack", "gmail"],
        "the login's, then listed ones it lacks"
    );

    let event = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    app.on_app_event(event);
    assert!(!app.mcp_checking());
    assert!(
        app.mcp
            .problem
            .as_deref()
            .unwrap()
            .contains("claude mcp list")
    );

    // Space on slack turns it on: saved, and the next turn's Claude Code loads it.
    let press =
        |app: &mut App, code| app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    let shown = screen_lines(&mut app, 100, 30).join("\n");
    for text in [
        "MCP servers · Claude Code",
        "○ slack",
        "user",
        "status unknown",
        "◉ gmail",
        "not added to this login",
        "space toggle for tamale",
    ] {
        assert!(shown.contains(text), "{text}:\n{shown}");
    }
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(app.settings.backend.mcp.claude, ["gmail", "slack"]);
    let shown = screen_lines(&mut app, 100, 30).join("\n");
    assert!(
        shown.contains("◉ slack") && shown.contains("slack is on"),
        "{shown}"
    );
    let Backend::ClaudeCode(cc) = &app.backend else {
        unreachable!()
    };
    assert_eq!(cc.mcp_servers, ["gmail", "slack"]);
    let saved = std::fs::read_to_string(&config).unwrap();
    assert!(saved.contains(r#"claude = ["gmail", "slack"]"#), "{saved}");
    assert!(matches!(&app.mcp.note, Some(Ok(note)) if note.contains("slack is on")));

    // Down to gmail, which the login lacks: turning it off drops it from the list.
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.settings.backend.mcp.claude, ["slack"]);
    assert_eq!(app.mcp_rows().len(), 1);
    press(&mut app, KeyCode::Esc);
    assert!(app.mcp_picker.is_none());

    // The web UI's toggle does the same, and replies with the rows.
    let (reply, later) = app.web_mcp(7, Some("slack".into()));
    assert!(later.is_none(), "a toggle doesn't check again");
    assert_eq!(reply["seq"], 7);
    assert_eq!(reply["servers"][0]["name"], "slack");
    assert_eq!(reply["servers"][0]["used"], false);
    assert!(reply["note"].as_str().unwrap().contains("slack is off"));
    assert!(app.settings.backend.mcp.claude.is_empty());
    let (reply, later) = app.web_mcp(8, Some("nope".into()));
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("no MCP server called nope")
    );
    assert!(later.is_none());
    // Opening checks the servers and replies again once that's done.
    let (reply, later) = app.web_mcp(9, None);
    assert_eq!(reply["checking"], true);
    let done = later.expect("a check").await;
    assert_eq!(
        (done["seq"].as_u64(), done["checking"].as_bool()),
        (Some(9), Some(false))
    );
    assert!(
        done["problem"]
            .as_str()
            .unwrap()
            .contains("claude mcp list")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_dev_follows_its_ticket_from_a_worker_to_the_verdict() {
    use crate::dev::Note;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_dev();
    assert_eq!(
        app.backend_turn(String::new()).config.role,
        crate::agent::Role::Dev
    );
    assert!(app.web_view().status.dev);
    assert!(app.dev_view().is_some_and(|dev| dev.phase == "idle"));
    assert!(screen_lines(&mut app, 100, 20).join("\n").contains("dev"));
    // What a list of sessions says of it: what it's called there, where it stands, and
    // whether that's waiting for the user.
    let listed = |app: &App| {
        let status = app.web_view().status;
        (status.listed_as, status.note, status.needs)
    };
    assert_eq!(listed(&app), (String::new(), "Free".into(), false));

    // A factory's ticket, while something else is going on: it's next, and the dev is on it.
    app.task = Some(tokio::spawn(std::future::pending()));
    app.take_ticket(
        "T-7".into(),
        "Rate limits".into(),
        "# Ticket T-7: Rate limits".into(),
        false,
        None,
    );
    let dev = app.dev_view().unwrap();
    assert_eq!(
        (dev.ticket.as_str(), dev.phase.as_str(), dev.round),
        ("T-7", "working", 0)
    );
    assert_eq!(app.queued_messages(), ["# Ticket T-7: Rate limits"]);
    assert_eq!(
        listed(&app),
        ("Rate limits".into(), "T-7 · working".into(), false)
    );
    assert!(app.writes_for_web(), "a factory shows its review in a page");
    // It takes one at a time.
    app.take_ticket(
        "T-8".into(),
        "Dark mode".into(),
        "# Ticket T-8".into(),
        false,
        None,
    );
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("still on T-7")));
    assert_eq!(app.dev_view().unwrap().ticket, "T-7");
    app.queued.lock().unwrap().clear();

    // Its worker starts: round one, from where the ticket's work begins.
    let worktree = std::env::temp_dir();
    app.on_agent(
        app.turn,
        AgentEvent::WorkerStarted {
            branch: "tamale/rate-limits".into(),
            worktree: worktree.clone(),
            base: "abc123".into(),
        },
    );
    let dev = app.dev_view().unwrap();
    assert_eq!((dev.round, dev.base.as_str()), (1, "abc123"));
    // The code view reads the change while the ticket is open.
    assert!(
        app.web_view().reviews
            == [crate::web::ReviewRoot {
                ticket: String::new(),
                root: worktree.clone(),
                base: "abc123".into()
            }]
    );

    // Up for review: the reply that ends the turn is the review.
    app.on_agent(
        app.turn,
        AgentEvent::Dev(Note::Review {
            headline: "Ready, with tests".into(),
        }),
    );
    app.on_agent(
        app.turn,
        AgentEvent::TextDelta("## Review\n\nA bucket.".into()),
    );
    let dev = app.dev_view().unwrap();
    assert_eq!((dev.phase.as_str(), dev.review.as_str()), ("review", ""));
    app.on_agent(app.turn, AgentEvent::Done);
    let dev = app.dev_view().unwrap();
    assert_eq!(dev.review, "## Review\n\nA bucket.");
    assert_eq!(
        listed(&app),
        ("Rate limits".into(), "Your verdict · T-7".into(), true)
    );
    let screen = screen_lines(&mut app, 120, 30).join("\n");
    assert!(
        screen.contains("T-7") && screen.contains("up for review"),
        "{screen}"
    );
    assert!(screen.contains("/go ships it"), "{screen}");

    // A no go: back to work, with what should change (queued here, as a turn is running).
    app.task = Some(tokio::spawn(std::future::pending()));
    app.verdict(false, "Use a token bucket");
    assert_eq!(app.dev_view().unwrap().phase, "working");
    assert!(app.queued_messages()[0].contains("Use a token bucket"));
    app.queued.lock().unwrap().clear();
    // The fresh worker is round two, and the change is still since the ticket began.
    app.on_agent(
        app.turn,
        AgentEvent::WorkerStarted {
            branch: "tamale/rate-limits-2".into(),
            worktree: worktree.clone(),
            base: "def456".into(),
        },
    );
    let dev = app.dev_view().unwrap();
    assert_eq!(
        (dev.round, dev.base.as_str(), dev.branch.as_str()),
        (2, "abc123", "tamale/rate-limits-2")
    );
    assert_eq!(dev.review, "", "the first round's review isn't this one's");

    // A go: it ships, and says how that went.
    app.on_agent(
        app.turn,
        AgentEvent::Dev(Note::Review {
            headline: "Round 2".into(),
        }),
    );
    app.verdict(true, "");
    assert_eq!(app.dev_view().unwrap().phase, "shipping");
    assert_eq!(listed(&app).1, "T-7 · shipping");
    assert_eq!(app.queued_messages(), [crate::dev::GO_PROMPT]);
    app.queued.lock().unwrap().clear();
    app.on_agent(
        app.turn,
        AgentEvent::Dev(Note::Finished {
            shipped: true,
            notes: "Merged into main".into(),
        }),
    );
    let dev = app.dev_view().unwrap();
    assert_eq!(
        (dev.phase.as_str(), dev.headline.as_str()),
        ("shipped", "Merged into main")
    );
    assert!(app.web_view().reviews.is_empty(), "the ticket is closed");
    assert!(!app.writes_for_web());
    // With nothing up for review there's nothing to give a verdict on.
    app.verdict(true, "");
    assert!(
        matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("Nothing is up for review"))
    );
    assert_eq!(app.dev_view().unwrap().phase, "shipped");
    // Done with it, a list calls it by its folder again, free for the next.
    assert_eq!(
        listed(&app),
        (String::new(), "Free · shipped T-7".into(), false)
    );
    // Saved with the session, a ticket comes back where it was.
    let saved = app.saved_dev().unwrap();
    app.set_dev();
    app.restore_dev(Some(saved));
    assert_eq!(app.dev_view().unwrap().ticket, "T-7");
}

/// A ticket handed over as shipping without review: the dev writes its review, and ships
/// when that turn ends, with no verdict asked of anyone.
#[tokio::test]
async fn a_ticket_that_skips_review_ships_when_its_review_is_written() {
    use crate::dev::Note;
    let _env = SESSIONS_ENV.lock().await;
    let dir = std::env::temp_dir().join(format!("tamale-dev-skip-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", &dir) };
    // The turns started here go nowhere: nothing listens there.
    let (mut app, _rx) = App::new_with_channel(
        compat_backend("http://127.0.0.1:9/v1"),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_dev();
    let listed = |app: &App| {
        let status = app.web_view().status;
        (status.note, status.needs)
    };
    let put_up = |app: &mut App, review: &str| {
        app.on_agent(
            app.turn,
            AgentEvent::Dev(Note::Review {
                headline: "Ready, with tests".into(),
            }),
        );
        app.on_agent(app.turn, AgentEvent::TextDelta(review.into()));
    };
    app.task = Some(tokio::spawn(std::future::pending()));
    app.take_ticket(
        "T-9".into(),
        "Bump the year".into(),
        "# Ticket T-9".into(),
        true,
        None,
    );
    app.queued.lock().unwrap().clear();
    assert!(app.dev_view().unwrap().skip_review);

    // Put up, it isn't waiting for anyone: it's still at work, writing its review.
    put_up(&mut app, "## Review\n\nThe year, bumped.");
    let dev = app.dev_view().unwrap();
    assert_eq!((dev.phase.as_str(), dev.review.as_str()), ("working", ""));
    assert_eq!(listed(&app), ("T-9 · working".into(), false));
    // A verdict has nothing to land on: none is asked for.
    app.verdict(true, "");
    assert!(
        matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("Nothing is up for review"))
    );
    app.entries.pop();

    // Interrupted before its turn was over (taken back, say), nothing ships.
    app.interrupt();
    let dev = app.dev_view().unwrap();
    assert_eq!((dev.phase.as_str(), dev.review.as_str()), ("working", ""));
    assert!(app.queued_messages().is_empty());
    // Nor when the turn broke off.
    app.task = Some(tokio::spawn(std::future::pending()));
    put_up(&mut app, "## Review\n\nThe year");
    app.on_agent(
        app.turn,
        AgentEvent::Error("The connection dropped.".into()),
    );
    app.dev_turn_ended(false);
    assert_eq!(app.dev_view().unwrap().phase, "working");
    assert!(app.queued_messages().is_empty());

    // The turn that wrote the review ends: the review is kept, and it's told to ship.
    put_up(&mut app, "## Review\n\nThe year, bumped. All criteria met.");
    app.dev_turn_ended(true);
    let dev = app.dev_view().unwrap();
    assert_eq!(dev.phase, "shipping");
    assert!(dev.review.ends_with("All criteria met."), "{}", dev.review);
    assert_eq!(app.queued_messages(), [crate::dev::SHIP_UNREVIEWED_PROMPT]);
    assert_eq!(listed(&app), ("T-9 · shipping".into(), false));
    app.queued.lock().unwrap().clear();
    // Saved with the session, it comes back as what it is.
    let saved = app.saved_dev().unwrap();
    assert!(saved.skip_review);
    // Putting it up again while it ships doesn't have it told to ship twice.
    put_up(&mut app, "Shipping now.");
    app.dev_turn_ended(true);
    assert_eq!(app.dev_view().unwrap().phase, "shipping");
    assert!(app.queued_messages().is_empty());

    // It ends as any ticket does, and the review is still there to read.
    app.on_agent(
        app.turn,
        AgentEvent::Dev(Note::Finished {
            shipped: true,
            notes: "Merged into main".into(),
        }),
    );
    let dev = app.dev_view().unwrap();
    assert_eq!(dev.phase, "shipped");
    assert!(!dev.review.is_empty());
    assert_eq!(listed(&app), ("Free · shipped T-9".into(), false));

    // An ordinary ticket still waits for the verdict.
    app.task = None;
    app.take_ticket(
        "T-10".into(),
        "Rate limits".into(),
        "# Ticket T-10".into(),
        false,
        None,
    );
    app.queued.lock().unwrap().clear();
    put_up(&mut app, "## Review\n\nA bucket.");
    app.dev_turn_ended(true);
    let dev = app.dev_view().unwrap();
    assert_eq!(dev.phase, "review");
    assert!(!dev.skip_review);
    assert!(app.queued_messages().is_empty());
    assert_eq!(listed(&app), ("Your verdict · T-10".into(), true));
    if let Some(task) = app.task.take() {
        task.abort();
    }
    let _ = std::fs::remove_dir_all(&dir);
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
}

#[tokio::test]
async fn a_dev_whose_ticket_is_taken_back_is_free_for_another() {
    let _env = SESSIONS_ENV.lock().await;
    let dir = std::env::temp_dir().join(format!("tamale-dev-back-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", &dir) };
    let (mut app, _rx) = App::new_with_channel(
        compat_backend("http://127.0.0.1:9/v1"),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_dev();
    let running = || Some(tokio::spawn(std::future::pending()));
    app.task = running();
    app.take_ticket(
        "T-1".into(),
        "Say hi".into(),
        "# Ticket T-1".into(),
        false,
        None,
    );
    app.queued.lock().unwrap().clear();
    app.entries.push(Entry::User("# Ticket T-1".into()));
    app.history = vec![Message::user("# Ticket T-1")];
    // Another ticket's being taken back is nothing to it.
    app.ticket_taken_back("T-9");
    assert_eq!(app.dev_view().unwrap().phase, "working");
    // Its own: the factory stops its turn, and it's on nothing, with the ticket's
    // conversation still there.
    app.interrupt();
    app.ticket_taken_back("T-1");
    let dev = app.dev_view().unwrap();
    assert_eq!((dev.ticket.as_str(), dev.phase.as_str()), ("T-1", "idle"));
    assert!(
        matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("took T-1 “Say hi” back"))
    );
    let first = app.session_id.clone();
    assert_eq!(app.history.len(), 1);
    // The same ticket sent again is picked up where it was left.
    app.task = running();
    app.take_ticket(
        "T-1".into(),
        "Say hi".into(),
        "# Ticket T-1 again".into(),
        false,
        None,
    );
    assert_eq!(app.session_id, first);
    assert_eq!(app.queued_messages(), ["# Ticket T-1 again"]);
    assert_eq!(app.dev_view().unwrap().phase, "working");
    // Taken back once more, another ticket starts from a clear conversation, which says
    // how the last one ended.
    app.queued.lock().unwrap().clear();
    app.interrupt();
    app.ticket_taken_back("T-1");
    app.take_ticket(
        "T-2".into(),
        "Say bye".into(),
        "# Ticket T-2".into(),
        false,
        None,
    );
    assert_ne!(app.session_id, first);
    assert!(
        matches!(app.entries.first(), Some(Entry::Info(t)) if t.contains("T-1 “Say hi” was taken back") && t.contains("/resume"))
    );
    let dev = app.dev_view().unwrap();
    assert_eq!(
        (dev.ticket.as_str(), dev.phase.as_str()),
        ("T-2", "working")
    );
    app.interrupt();
    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_dev_picks_a_failed_ticket_up_with_its_rounds_and_where_the_work_began() {
    use crate::dev::Note;
    let _env = SESSIONS_ENV.lock().await;
    let dir = std::env::temp_dir().join(format!("tamale-dev-again-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", &dir) };
    let (mut app, _rx) = App::new_with_channel(
        compat_backend("http://127.0.0.1:9/v1"),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_dev();
    app.task = Some(tokio::spawn(std::future::pending()));
    let worktree = app.workspace.cwd.join(".tamale/worktrees/rate-limits");
    let left = |worktree: &std::path::Path| crate::web::wire::Left {
        round: 2,
        branch: "tamale/rate-limits".into(),
        worktree: worktree.display().to_string(),
        base: "abc123".into(),
        ..Default::default()
    };
    let take = |app: &mut App, left| {
        app.take_ticket(
            "T-7".into(),
            "Rate limits".into(),
            "# T-7".into(),
            false,
            Some(left),
        );
        app.queued.lock().unwrap().clear();
    };
    let worker = |app: &mut App, branch: &str, base: &str| {
        app.on_agent(
            app.turn,
            AgentEvent::WorkerStarted {
                branch: branch.into(),
                worktree: worktree.clone(),
                base: base.into(),
            },
        );
    };
    let at = |app: &App| {
        let dev = app.dev_view().unwrap();
        (dev.ticket, dev.phase, dev.round, dev.branch, dev.base)
    };
    let is = |phase: &str, round: u32, branch: &str, base: &str| {
        let of = |s: &str| s.to_string();
        (of("T-7"), of(phase), round, of(branch), of(base))
    };
    take(&mut app, left(&worktree));
    assert_eq!(at(&app), is("working", 2, "tamale/rate-limits", "abc123"));
    worker(&mut app, "tamale/rate-limits-2", "def456");
    assert_eq!(at(&app), is("working", 3, "tamale/rate-limits-2", "abc123"));

    // It fails again, and is told in here to have another go: that's still the ticket.
    app.on_agent(
        app.turn,
        AgentEvent::Dev(Note::Finished {
            shipped: false,
            notes: "A conflict".into(),
        }),
    );
    assert_eq!(app.dev_view().unwrap().phase, "failed");
    app.entries.push(Entry::User("Try that again".into()));
    worker(&mut app, "tamale/rate-limits-3", "fed789");
    assert_eq!(at(&app), is("working", 4, "tamale/rate-limits-3", "abc123"));

    // Left in another repository, the work isn't here to go on from: it begins where this
    // dev's worker does.
    app.set_dev();
    let elsewhere = std::path::Path::new("/nowhere/.tamale/worktrees/rate-limits");
    take(&mut app, left(elsewhere));
    assert_eq!(at(&app), is("working", 2, "", ""));
    worker(&mut app, "tamale/rate-limits", "def456");
    assert_eq!(at(&app), is("working", 3, "tamale/rate-limits", "def456"));
    app.interrupt();
    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_dev_clears_its_conversation_once_its_ticket_has_shipped() {
    use crate::dev::Note;
    let _env = SESSIONS_ENV.lock().await;
    let dir = std::env::temp_dir().join(format!("tamale-dev-clear-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", &dir) };
    // The turns a ticket starts here go nowhere: nothing listens there.
    let (mut app, _rx) = App::new_with_channel(
        compat_backend("http://127.0.0.1:9/v1"),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_dev();
    // A turn that never ends by itself stands in for the model's.
    let running = || Some(tokio::spawn(std::future::pending()));
    // What a turn on `ticket` leaves behind: the ticket as asked, and something said.
    let talk = |app: &mut App, ticket: &str| {
        app.queued.lock().unwrap().clear();
        app.entries.push(Entry::User(format!("# Ticket {ticket}")));
        app.entries.push(Entry::Assistant("On it.".into()));
        app.history = vec![Message::user(format!("# Ticket {ticket}"))];
    };
    let finish = |app: &mut App, shipped: bool, notes: &str| {
        let notes = notes.to_string();
        app.on_agent(app.turn, AgentEvent::Dev(Note::Finished { shipped, notes }));
    };

    app.task = running();
    app.take_ticket(
        "T-1".into(),
        "Say hi".into(),
        "# Ticket T-1".into(),
        false,
        None,
    );
    talk(&mut app, "T-1");
    let first = app.session_id.clone();
    finish(&mut app, true, "Merged into main.");
    // While it's still saying how that went, the conversation is all there, and the next
    // ticket waits rather than joining it.
    app.take_ticket(
        "T-2".into(),
        "Say bye".into(),
        "# Ticket T-2".into(),
        false,
        None,
    );
    assert_eq!(app.dev_view().unwrap().ticket, "T-1");
    assert!(app.queued_messages().is_empty() && app.history.len() == 1);

    // Its turn ends: the conversation is cleared, saved as the session it was, and what's
    // left says how the ticket ended. Then the ticket that waited starts, in a new one.
    app.on_agent(app.turn, AgentEvent::Done);
    assert_ne!(app.session_id, first);
    assert!(
        matches!(app.entries.first(), Some(Entry::Info(t)) if t.contains("T-1 “Say hi” shipped: Merged into main. ") && t.contains("/resume"))
    );
    assert!(matches!(app.entries.get(1), Some(Entry::User(t)) if t == "# Ticket T-2"));
    let dev = app.dev_view().unwrap();
    assert_eq!(
        (dev.ticket.as_str(), dev.phase.as_str()),
        ("T-2", "working")
    );
    assert!(app.is_running());
    app.finish_saves().await;
    let saved = session::load(&first).unwrap();
    assert_eq!(saved.history.len(), 1);
    assert_eq!(saved.dev.unwrap().phase, "shipped");

    // One that failed keeps its conversation, which says what went wrong, and is picked
    // up in it when it's sent again.
    app.interrupt();
    talk(&mut app, "T-2");
    let second = app.session_id.clone();
    app.task = running();
    finish(&mut app, false, "The tests don't pass");
    app.on_agent(app.turn, AgentEvent::Done);
    assert_eq!(app.session_id, second);
    assert_eq!(app.dev_view().unwrap().phase, "failed");
    app.task = running();
    app.take_ticket(
        "T-2".into(),
        "Say bye".into(),
        "# Ticket T-2 again".into(),
        false,
        None,
    );
    assert_eq!(app.session_id, second);
    assert_eq!(app.queued_messages(), ["# Ticket T-2 again"]);
    // Another ticket instead starts from a clear one, which keeps where the last one ended
    // until the dev is on this one.
    finish(&mut app, false, "Still failing");
    app.on_agent(app.turn, AgentEvent::Done);
    app.interrupt();
    talk(&mut app, "T-2");
    assert_eq!(app.session_id, second);
    app.take_ticket(
        "T-3".into(),
        "Wave".into(),
        "# Ticket T-3".into(),
        false,
        None,
    );
    assert_ne!(app.session_id, second);
    assert!(
        matches!(app.entries.first(), Some(Entry::Info(t)) if t.contains("T-2 “Say bye” failed: Still failing. "))
    );
    assert_eq!(app.dev_view().unwrap().ticket, "T-3");

    // A dev that was started again on a shipped ticket's conversation (`tamale dev -c`)
    // clears it for the next ticket too.
    app.interrupt();
    talk(&mut app, "T-3");
    app.task = running();
    finish(&mut app, true, "Out");
    let shipped = app.saved_dev().unwrap();
    app.task = None;
    app.set_dev();
    app.restore_dev(Some(shipped));
    let third = app.session_id.clone();
    app.take_ticket(
        "T-4".into(),
        "Nod".into(),
        "# Ticket T-4".into(),
        false,
        None,
    );
    assert_ne!(app.session_id, third);
    assert_eq!(app.dev_view().unwrap().ticket, "T-4");

    // Typing /clear forgets the ticket with the conversation, as before.
    app.interrupt();
    app.command("/clear");
    assert_eq!(app.dev_view().unwrap().phase, "idle");
    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn work_typed_into_a_dev_is_a_ticket_of_its_own() {
    use crate::dev::Note;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.set_dev();
    app.entries
        .push(Entry::User("Add a --json flag to ls\nwith tests".into()));
    app.task = Some(tokio::spawn(std::future::pending()));
    app.on_agent(
        app.turn,
        AgentEvent::WorkerStarted {
            branch: "tamale/json-flag".into(),
            worktree: std::env::temp_dir(),
            base: "abc123".into(),
        },
    );
    let dev = app.dev_view().unwrap();
    assert_eq!(
        (
            dev.ticket.as_str(),
            dev.title.as_str(),
            dev.phase.as_str(),
            dev.round
        ),
        ("", "Add a --json flag to ls", "working", 1)
    );
    assert!(!app.writes_for_web(), "no factory is showing it in a page");
    app.on_agent(
        app.turn,
        AgentEvent::Dev(Note::Finished {
            shipped: false,
            notes: "The flag clashes with --long".into(),
        }),
    );
    assert_eq!(app.dev_view().unwrap().phase, "failed");
    // A session that isn't a dev hears of a worker and keeps no ticket.
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut plain, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    plain.task = Some(tokio::spawn(std::future::pending()));
    plain.on_agent(
        plain.turn,
        AgentEvent::WorkerStarted {
            branch: "tamale/x".into(),
            worktree: std::env::temp_dir(),
            base: "abc".into(),
        },
    );
    assert!(plain.dev_view().is_none() && plain.web_view().dev.is_none());
    plain.take_ticket("T-1".into(), "x".into(), "# Ticket T-1".into(), false, None);
    assert!(matches!(plain.entries.last(), Some(Entry::Error(e)) if e.contains("isn't a dev")));
}

#[tokio::test]
async fn a_factory_shows_its_board_beside_a_welcome() {
    let _sessions = own_sessions().await;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let dir = std::env::temp_dir().join(format!("tamale-app-factory-{}", session::new_id()));
    let worktree = std::env::temp_dir();
    let shop = crate::factory::Shop::stand_in(&dir, &worktree, &"a".repeat(40), |_| {});
    app.set_factory_shop(shop);
    let text = screen_lines(&mut app, 130, 46).join("\n");
    for shown in [
        "f a c t o r y",
        "Board",
        "REVIEW",
        "T-1 Rate limits on search",
        "IN PROGRESS",
        "T-7 Cache avatars at the edge",
        "BACKLOG",
        "DONE",
        "DEVS",
        "dev-1 api",
        // What's lined up for a dev, on its line and on the ticket's.
        "next: T-3",
        "dev-1 · queued #1",
        "13 tickets",
        "1 in review",
    ] {
        assert!(text.contains(shown), "no {shown:?} in:\n{text}");
    }
    // Too narrow for the panel: the chat keeps the width.
    let narrow = screen_lines(&mut app, 100, 30).join("\n");
    assert!(!narrow.contains("REVIEW"), "{narrow}");

    // Its turns use the factory's tools, and its page has the board and what can be read
    // of each change in review.
    let ctx = app.begin_turn("what needs me?".into());
    assert!(ctx.factory.is_some() && !ctx.workers);
    assert_eq!(
        app.backend_turn(String::new()).config.role,
        crate::agent::Role::Factory
    );
    let view = app.web_view();
    assert!(view.status.factory);
    assert_eq!(view.factory.as_ref().unwrap().tickets.len(), 13);
    assert_eq!(view.reviews.len(), 1);
    assert_eq!(view.reviews[0].ticket, "T-1");
    drop(view);
    // What the page's board asks is answered, and done.
    let reply = app
        .factory_op(
            7,
            serde_json::json!({ "op": "move", "ticket": "T-4", "status": "ready" }),
        )
        .await;
    assert_eq!(
        (&reply["seq"], &reply["ok"]),
        (&serde_json::json!(7), &serde_json::json!(true))
    );
    // So is what it asks of the calendars, which comes beside the message.
    let calendars = app
        .factory_op(9, serde_json::json!({ "op": "calendars" }))
        .await;
    assert_eq!(calendars["message"], "3 calendars.");
    assert_eq!(calendars["calendars"][0]["name"], "Work");
    let refused = app
        .factory_op(
            8,
            serde_json::json!({ "op": "move", "ticket": "T-1", "status": "done" }),
        )
        .await;
    assert_eq!(refused["ok"], false);
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("moves as the dev works")
    );
    let view = app.web_view();
    let ticket = |id: &str| {
        view.factory
            .as_ref()
            .unwrap()
            .tickets
            .iter()
            .find(|t| t.id == id)
            .unwrap()
            .status
            .clone()
    };
    assert_eq!(
        (ticket("T-4"), ticket("T-1")),
        ("ready".into(), "review".into())
    );
    drop(view);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn user_messages_get_a_full_width_background_band() {
    use ratatui::{buffer::Buffer, layout::Rect, style::Color, widgets::Widget};

    let user = Entry::User(format!("first {}\n\nlast", "word ".repeat(12)));
    let mut lines = Vec::new();
    render_entry(&user, false, 30, &mut lines);
    assert_eq!(lines.len(), 3);
    for line in &lines {
        assert_eq!(line.style.bg, Some(USER_BG));
    }
    assert_eq!(lines[0].spans[0].content, "› ");
    assert_eq!(lines[1].spans[0].content, "  ");

    // Wrapped continuation rows and the empty line get the band across the whole width,
    // without any padding characters; the surrounding entries don't.
    let entries = [
        Entry::Assistant("before".into()),
        user,
        Entry::Assistant("after".into()),
    ];
    let mut lines = Vec::new();
    render_quiet(&entries, 30, &mut lines);
    let area = Rect::new(0, 0, 30, 12);
    let mut buf = Buffer::empty(area);
    for scroll in [0u16, 3] {
        buf.reset();
        ratatui::widgets::Paragraph::new(lines.clone())
            .wrap(ratatui::widgets::Wrap { trim: false })
            .scroll((scroll, 0))
            .render(area, &mut buf);
        fill_user_bands(&lines, scroll, area, &mut buf);
        let rows: Vec<(String, bool)> = (0..area.height)
            .map(|y| {
                let text: String = (0..area.width).map(|x| buf[(x, y)].symbol()).collect();
                let banded = (0..area.width).all(|x| buf[(x, y)].bg == USER_BG);
                let untouched = (0..area.width).all(|x| buf[(x, y)].bg == Color::Reset);
                assert!(banded || untouched, "partial band on row {y}: {text:?}");
                (text, banded)
            })
            .collect();
        let banded: Vec<&str> = rows
            .iter()
            .filter(|(_, b)| *b)
            .map(|(t, _)| t.trim_end())
            .collect();
        let expected = [
            "› first word word word word",
            "word word word word word word",
            "word word",
            "",
            "  last",
        ];
        let skip = (scroll as usize).saturating_sub(2);
        assert_eq!(banded, expected[skip..], "scroll {scroll}");
        assert!(rows.iter().any(|(t, b)| !b && t.contains("after")));
    }
}

/// A Claude Code login whose sign-in runs out at `expires` (Unix seconds). Its CLI isn't
/// anywhere, so the turns it starts here come to nothing.
fn login_until(expires: Option<u64>) -> Backend {
    // The date of a day count, as `claude auth status` writes it.
    let stamp = |at: u64| {
        let (days, rest) = ((at / 86_400) as i64 + 719_468, at % 86_400);
        let (era, of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
        let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted = (5 * of_year + 2) / 153;
        let day = of_year - (153 * shifted + 2) / 5 + 1;
        let month = if shifted < 10 {
            shifted + 3
        } else {
            shifted - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
            rest / 3600,
            rest % 3600 / 60,
            rest % 60
        )
    };
    let mut cc = backend::ClaudeCode::signed_out("/nowhere/claude".into(), None);
    cc.account = serde_json::from_value(serde_json::json!({
        "loggedIn": true, "authMethod": "claude.ai", "subscriptionType": "max",
        "email": "me@home.dev", "orgId": "org", "loginExpiresAt": expires.map(stamp),
    }))
    .unwrap();
    Backend::ClaudeCode(cc)
}

#[tokio::test]
async fn a_sign_in_that_ran_out_is_made_again_and_what_it_stopped_is_asked_again() {
    use sign_in::Check;
    let _env = SESSIONS_ENV.lock().await;
    let dir = std::env::temp_dir().join(format!("tamale-sign-in-test-{}", session::new_id()));
    unsafe { std::env::set_var("TAMALE_SESSIONS_DIR", &dir) };
    let now = session::now();
    let (mut app, _rx) = App::new_with_channel(
        login_until(Some(now - 60)),
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let asked = |app: &App, text: &str| {
        let shown = app
            .entries
            .iter()
            .filter(|e| matches!(e, Entry::User(t) if t == text));
        (shown.count(), app.history.len())
    };
    let refuse = |app: &mut App| {
        let said = "Not logged in · Please run /login".to_string();
        app.on_agent(app.turn, AgentEvent::SignedOut(said));
        app.on_agent(app.turn, AgentEvent::Done);
    };

    // The turn is refused: it's said plainly, not in the CLI's words, and what was asked
    // waits. Where there's a terminal the sign-in starts by itself.
    app.send_user_prompt("ship it".into());
    app.thread = Some("refused-session".into());
    refuse(&mut app);
    assert!(!app.is_running());
    assert!(matches!(app.entries.last(), Some(Entry::Error(t))
        if t == "Claude Code's sign-in has expired. Sign in again (/login), and this carries on from here."));
    assert_eq!(
        app.thread, None,
        "the refused run's conversation isn't kept"
    );
    let view = app.sign_in_view().unwrap();
    assert_eq!(view.text, "Claude Code's sign-in has expired.");
    assert!(view.waiting && view.here && !view.running && view.error.is_none());
    let request = app.take_login_request().unwrap();
    assert!(request.auto);

    // It didn't go through: that's kept for the page, and what was asked still waits.
    app.on_login(
        request,
        Err(anyhow::anyhow!("Claude Code sign-in didn't complete")),
    );
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("/login tries again")));
    assert_eq!(
        app.sign_in_view().unwrap().error.as_deref(),
        Some("Claude Code sign-in didn't complete")
    );

    // `/login` does, and the turn is asked again: once in the conversation, not twice.
    app.command("/login");
    let mut request = app.take_login_request().unwrap();
    assert!(!request.auto);
    request.login = login_until(Some(now + 30 * 86_400));
    app.on_login(request, Ok(()));
    assert!(app.is_running() && app.sign_in_view().is_none());
    assert!(matches!(app.entries.last(), Some(Entry::Info(t)) if t.contains("Asking again")));
    assert_eq!(asked(&app, "ship it"), (1, 1));

    // A turn that got somewhere before it was refused carries on from there instead.
    app.on_agent(
        app.turn,
        AgentEvent::History(vec![
            Message::user("ship it"),
            Message::assistant("Halfway."),
        ]),
    );
    refuse(&mut app);
    assert!(matches!(app.entries.last(), Some(Entry::Error(t))
        if t.starts_with("Claude Code isn't signed in any more.")));
    let request = app.take_login_request().unwrap();
    app.on_login(request, Ok(()));
    assert!(app.is_running());
    assert!(
        matches!(app.entries.last(), Some(Entry::User(t)) if t.contains("Carry on from where you stopped"))
    );
    assert_eq!(asked(&app, "ship it"), (1, 3));

    // Nothing is asked again in a conversation that isn't what it was, or once something
    // else has been asked since.
    refuse(&mut app);
    app.command("/clear");
    let request = app.take_login_request().unwrap();
    app.on_login(request, Ok(()));
    assert!(!app.is_running() && app.history.is_empty());
    app.send_user_prompt("one".into());
    refuse(&mut app);
    app.take_login_request();
    app.send_user_prompt("two".into());
    assert!(app.sign_in_view().is_none());
    app.on_agent(app.turn, AgentEvent::Done);

    // The user says it was made elsewhere: asked again if so, and told if not.
    app.send_user_prompt("three".into());
    refuse(&mut app);
    app.take_login_request();
    let mut out = login_until(None);
    if let Backend::ClaudeCode(cc) = &mut out {
        cc.account.logged_in = false;
    }
    app.on_sign_in_checked(Check::Asked, Ok(Box::new(out.clone())));
    assert!(
        matches!(app.entries.last(), Some(Entry::Error(t)) if t == "Claude Code still isn't signed in.")
    );
    assert_eq!(
        app.sign_in_view().unwrap().text,
        "Claude Code needs you to sign in again."
    );
    app.on_sign_in_checked(
        Check::Asked,
        Ok(Box::new(login_until(Some(now + 86_400 * 30)))),
    );
    assert!(app.is_running());
    app.on_agent(app.turn, AgentEvent::Done);

    // A dev has nobody watching: it looks now and then, and goes on by itself once the
    // sign-in has changed. One that reads as fine, and was refused all the same, isn't
    // asked over and over.
    app.set_dev();
    app.send_user_prompt("# Ticket T-1".into());
    refuse(&mut app);
    app.take_login_request();
    let same = app.backend.clone();
    app.on_sign_in_checked(Check::Watch, Ok(Box::new(same)));
    assert!(!app.is_running() && app.waits_for_sign_in());
    app.on_sign_in_checked(Check::Watch, Ok(Box::new(out)));
    assert!(!app.is_running());
    app.on_sign_in_checked(
        Check::Watch,
        Ok(Box::new(login_until(Some(now + 86_400 * 31)))),
    );
    assert!(app.is_running() && !app.waits_for_sign_in());
    app.on_agent(app.turn, AgentEvent::Done);

    app.finish_saves().await;
    unsafe { std::env::remove_var("TAMALE_SESSIONS_DIR") };
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_sign_in_about_to_run_out_is_said_once() {
    let now = session::now();
    let app_with = |expires: Option<u64>| {
        let (app, _rx) = App::new_with_channel(
            login_until(expires),
            test_settings("test-model"),
            Workspace::current().unwrap(),
        );
        app
    };
    let warned = |app: &App| {
        let warnings = app
            .entries
            .iter()
            .filter(|e| matches!(e, Entry::Info(t) if t.contains("runs out")));
        warnings.count()
    };
    // Weeks away, or a sign-in that doesn't run out: nothing to say.
    for expires in [Some(now + 20 * 86_400), None] {
        let mut app = app_with(expires);
        app.warn_of_expiry();
        assert_eq!(warned(&app), 0);
        assert!(app.sign_in_view().is_none());
    }
    let mut app = app_with(Some(now + 2 * 86_400 + 600));
    app.warn_of_expiry();
    app.warn_of_expiry();
    assert_eq!(warned(&app), 1);
    assert!(matches!(app.entries.last(), Some(Entry::Info(t))
        if t == "Claude Code's sign-in runs out in 2 days. /login makes it again; until then nothing changes."));
    // Until it has, the page has nothing to offer.
    assert!(app.sign_in_view().is_none());
    // Made again elsewhere meanwhile: the next look finds that out, and says nothing.
    let mut app = app_with(Some(now + 3600));
    app.on_sign_in_checked(
        sign_in::Check::Expiry,
        Ok(Box::new(login_until(Some(now + 30 * 86_400)))),
    );
    assert_eq!(warned(&app), 0);
}

#[tokio::test]
async fn a_typed_answer_is_drawn_where_its_cursor_is_however_the_question_wraps() {
    use crate::tools::ask;
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    // A question and an option's description that each take more than a row.
    let questions = ask::parse(&serde_json::json!({
        "questions": [{
            "question": "Which database should the new service use for its primary store, given that it has to run on a small VPS with little memory?",
            "header": "DB",
            "options": [
                { "label": "Postgres", "description": "The safe choice, and what the rest of the stack already uses, though it needs a server of its own to run beside the app" },
                { "label": "SQLite" }
            ]
        }]
    }))
    .unwrap();
    let (reply, _answer) = tokio::sync::oneshot::channel();
    let mut prompt = question::Prompt::new("Ask about the setup".into(), questions, reply);
    prompt.shown -= std::time::Duration::from_secs(1);
    app.question = Some(prompt);
    app.on_event(key(KeyCode::Char('3')));
    // Where the cursor is, and the row it's on up to there.
    let drawn = |app: &mut App, width: u16| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let at = terminal.get_cursor_position().unwrap();
        let buffer = terminal.backend().buffer();
        let row =
            |y: u16, to: u16| -> String { (0..to).map(|x| buffer[(x, y)].symbol()).collect() };
        let all: Vec<String> = (0..24).map(|y| row(y, width)).collect();
        (row(at.y, at.x), all)
    };
    for width in [80, 60, 44] {
        app.question.as_mut().unwrap().answers[0].other = Some(String::new());
        let (before, all) = drawn(&mut app, width);
        assert!(
            before.ends_with("3. Other: "),
            "{width}: {before:?}\n{all:#?}"
        );
        for c in "My own answer".chars() {
            app.on_event(key(KeyCode::Char(c)));
        }
        let (before, all) = drawn(&mut app, width);
        assert!(
            before.ends_with("Other: My own answer"),
            "{width}: {before:?}\n{all:#?}"
        );
        // A description's later rows stay under its first, not at the popup's edge.
        assert!(
            all.iter()
                .all(|row| !row.contains("│it needs") && !row.contains("│already")),
            "{all:#?}"
        );
        // An answer longer than a row goes on under itself, and the cursor goes with it.
        for c in " that goes on for a long while, long enough to run past the edge".chars() {
            app.on_event(key(KeyCode::Char(c)));
        }
        let (before, all) = drawn(&mut app, width);
        assert!(before.ends_with("edge"), "{width}: {before:?}\n{all:#?}");
        assert!(!before.contains("Other:"), "{width}: {before:?}");
        assert!(
            all.iter()
                .any(|row| row.contains("Other: My own answer that")),
            "{all:#?}"
        );
    }
}

#[tokio::test]
async fn an_artifact_the_tool_shows_is_kept_as_a_reply_keeps_one() {
    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let (mut app, _rx) = App::new_with_channel(
        client,
        test_settings("test-model"),
        Workspace::current().unwrap(),
    );
    app.task = Some(tokio::spawn(std::future::pending()));
    let document = "title = \"Sync flow\"\nroot = Card([CardHeader(\"How sync works\")])";
    app.on_agent(app.turn, AgentEvent::TextDelta("Here it comes.".into()));
    app.on_agent(
        app.turn,
        AgentEvent::ToolCall {
            name: crate::web::ARTIFACT_TOOL.into(),
            summary: "Sync flow".into(),
            description: "Show the sync flow".into(),
        },
    );
    app.on_agent(app.turn, AgentEvent::Artifact(document.into()));
    app.on_agent(
        app.turn,
        AgentEvent::ToolResult {
            output: "Shown.".into(),
            is_error: false,
        },
    );
    // What the model says next is its own entry: the artifact's block stays whole, and a
    // request that's retried drops only its own words.
    app.on_agent(app.turn, AgentEvent::TextDelta("It has ".into()));
    app.on_agent(app.turn, AgentEvent::TextDelta("three steps.".into()));
    let texts = |app: &App| -> Vec<String> {
        app.entries
            .iter()
            .filter_map(|e| match e {
                Entry::Assistant(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let block = format!("```openui\n{document}\n```");
    assert_eq!(
        texts(&app),
        ["Here it comes.", block.as_str(), "It has three steps."]
    );
    // Its call finished, though the artifact came after it in the list.
    assert!(app.entries.iter().any(|e| matches!(
        e,
        Entry::Tool { name, output: Some((out, false)), .. }
            if name == crate::web::ARTIFACT_TOOL && out == "Shown."
    )));
    app.on_agent(
        app.turn,
        AgentEvent::Retry {
            attempt: 1,
            delay: std::time::Duration::ZERO,
            error: "try again".into(),
        },
    );
    assert_eq!(texts(&app), ["Here it comes.", block.as_str()]);

    // The terminal draws it, as it does a reply's.
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(screen.contains("╭─ How sync works ─"), "{screen}");
    // And a page is sent it as an artifact to draw.
    let view = app.web_view();
    let sent = view
        .entries
        .iter()
        .filter(|e| matches!(e, Entry::Assistant(text) if crate::web::is_artifact("openui") && text == &block))
        .count();
    assert_eq!(sent, 1);
    app.on_agent(app.turn, AgentEvent::Done);
}

#[tokio::test]
async fn typing_a_command_shows_the_rest_of_it_and_what_matches() {
    let mut app = goal_app();
    let typed = |app: &mut App, text: &str| {
        app.input.clear();
        app.cursor = 0;
        for c in text.chars() {
            app.on_event(Event::Key(KeyEvent::from(KeyCode::Char(c))));
        }
    };
    let press = |app: &mut App, code| app.on_event(Event::Key(KeyEvent::from(code)));
    let names =
        |app: &App| -> Vec<String> { app.slash_choices().into_iter().map(|c| c.name).collect() };

    // The rest of the first match in grey, and the others in the list.
    typed(&mut app, "/mo");
    assert_eq!(names(&app), ["/model", "/mouse"]);
    assert_eq!(app.slash_ghost().as_deref(), Some("del <id>"));
    let drawn = screen(&mut app);
    assert!(drawn.contains("› /model <id>") && drawn.contains("/mouse [on|off]"));
    assert!(drawn.contains("Pick a model from a list"));

    // ↓ picks another, and Tab fills it in with room for what it takes.
    press(&mut app, KeyCode::Down);
    assert_eq!(app.slash_ghost().as_deref(), Some("use [on|off]"));
    press(&mut app, KeyCode::Tab);
    assert_eq!((app.input.as_str(), app.cursor), ("/mouse ", 7));
    assert_eq!(app.slash_ghost().as_deref(), Some("[on|off]"));

    // Then what the command takes.
    typed(&mut app, "/effort h");
    assert_eq!(app.slash_ghost().as_deref(), Some("igh"));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.input, "/effort high");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.settings.model.effort, Some(agent::Effort::High));

    // Enter runs the command that's lit; one that needs more waits for it.
    typed(&mut app, "/hel");
    press(&mut app, KeyCode::Enter);
    assert!(app.help_scroll.is_some() && app.input.is_empty());
    app.help_scroll = None;
    typed(&mut app, "/rm");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.input, "/rm-dir ");
    // What's typed after a command goes as it is: a goal isn't taken for `pause`.
    typed(&mut app, "/goal p");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.goal.as_ref().unwrap().condition, "p");
    app.task.take().unwrap().abort();
    app.goal = None;

    // Esc hides it until the next edit, and a recalled command doesn't open it.
    typed(&mut app, "/mo");
    press(&mut app, KeyCode::Esc);
    assert!(names(&app).is_empty() && app.slash_ghost().is_none());
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(names(&app), ["/model"]);
    typed(&mut app, "");
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::End);
    assert!(app.input.starts_with('/') && names(&app).is_empty());

    // Not for a path or a verdict that isn't this session's to give, nor mid-word.
    typed(&mut app, "/tmp/x");
    assert!(names(&app).is_empty());
    typed(&mut app, "/go");
    assert_eq!(names(&app), ["/goal"]);
    press(&mut app, KeyCode::Left);
    assert!(names(&app).is_empty());

    // Vim's Insert mode completes with Tab too, rather than indenting.
    app.vim = Some(vim::Vim::default());
    typed(&mut app, "/und");
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.input, "/undo");
}

/// Runs what the app has asked for in the background until it's all come back.
async fn settle(app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<AppEvent>) {
    loop {
        // What isn't counted as loading (the branches, the footer's count) is quick.
        let wait = if app.diff_loading() { 10_000 } else { 100 };
        let wait = std::time::Duration::from_millis(wait);
        match tokio::time::timeout(wait, rx.recv()).await {
            Ok(Some(event)) => app.on_app_event(event),
            _ => return,
        }
    }
}

#[tokio::test]
async fn the_diff_viewer_picks_commits_and_branches() {
    let work = std::env::temp_dir().join(format!("tamale-diff-picks-{}", session::new_id()));
    std::fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(["-c", "user.name=Ann", "-c", "user.email=t@t"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let commit = |file: &str, subject: &str| {
        std::fs::write(work.join(file), "text\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", subject]);
    };
    git(&["init", "-q", "-b", "main"]);
    commit("one.rs", "Start");
    commit("two.rs", "Second thing");
    // More than are read at a time.
    for i in 0..110 {
        git(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            &format!("Filler {i}"),
        ]);
    }
    git(&["checkout", "-qb", "feature"]);
    commit("feature.rs", "Add the feature");
    let tip = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    commit("later.rs", "Later on main");
    std::fs::write(work.join("dirty.rs"), "text\n").unwrap();

    let client = Backend::Api(anthropic::Client::new("test-key").unwrap());
    let workspace = Workspace {
        cwd: work.clone(),
        additional_dirs: Vec::new(),
    };
    let (mut app, mut rx) = App::new_with_channel(client, test_settings("test-model"), workspace);
    let show = |app: &mut App| screen_lines(app, 120, 24).join("\n");
    app.command("/diff");
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    assert!(
        text.contains("1 Working tree  2 Commits  3 Branches"),
        "{text}"
    );
    assert!(text.contains("dirty.rs untracked"), "{text}");

    // Commits opens its list, with the newest shown behind it.
    app.on_event(key(KeyCode::Char('2')));
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    println!("{text}");
    assert!(text.contains("Commits on main"), "{text}");
    assert!(text.contains("Filler 109"), "{text}");
    assert!(text.contains("Ann · just now"), "{text}");
    app.on_event(key(KeyCode::Esc));
    assert!(app.diff_open, "Esc only shuts the list");
    let text = show(&mut app);
    println!("{text}");
    assert!(text.contains("later.rs added"), "{text}");
    assert!(!text.contains("dirty.rs"), "{text}");

    // The footer still counts what isn't committed.
    app.diff_open = false;
    let footer = show(&mut app);
    assert!(footer.contains("± Diff 1 +1 −0"), "{footer}");
    app.diff_open = true;

    // J steps to the commit before; the end of the list reads the ones before those.
    app.on_event(key(KeyCode::Char('J')));
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    assert!(
        text.contains("Filler 109") && text.contains("No changes"),
        "{text}"
    );
    app.on_event(key(KeyCode::Char('c')));
    app.on_event(key(KeyCode::End));
    settle(&mut app, &mut rx).await;
    type_text(&mut app, "ann second");
    app.on_event(key(KeyCode::Enter));
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    assert!(text.contains("two.rs added"), "{text}");
    // A quote says which commit it's from.
    app.on_event(key(KeyCode::Tab));
    app.on_event(key(KeyCode::Char('v')));
    app.on_event(key(KeyCode::Char('j')));
    app.on_event(key(KeyCode::Enter));
    let sha = git(&["rev-parse", "main~111"]);
    let from = format!("In `two.rs` (line 1) in commit `{}`:", &sha[..7]);
    assert!(app.input.starts_with(&from), "{}", app.input);
    app.input.clear();
    app.cursor = 0;

    // Another branch's commits.
    app.show_diff();
    app.on_event(key(KeyCode::Char('b')));
    type_text(&mut app, "feat");
    app.on_event(key(KeyCode::Enter));
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    assert!(text.contains("feature.rs added"), "{text}");
    assert!(
        text.contains(&format!("{} Add the feature", &tip[..7])),
        "{text}"
    );

    let narrow = screen_lines(&mut app, 80, 24).join("\n");
    assert!(
        narrow.contains("Add the f") && !narrow.contains("J older"),
        "{narrow}"
    );

    // Branches: what the feature has since it parted from main, and the other way round.
    app.on_event(key(KeyCode::Char('3')));
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    println!("{text}");
    assert!(text.contains("main...feature · 1 file +1 −0"), "{text}");
    app.on_event(key(KeyCode::Char('s')));
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    assert!(text.contains("feature...main · 1 file +1 −0"), "{text}");
    assert!(text.contains("later.rs added"), "{text}");
    // Any revision can be typed; one that isn't there says so and leaves the bar to pick again.
    app.on_event(key(KeyCode::Char('c')));
    app.on_event(Event::Paste("nowhere".into()));
    println!("{}", show(&mut app));
    app.on_event(key(KeyCode::Enter));
    settle(&mut app, &mut rx).await;
    let text = show(&mut app);
    assert!(text.contains("nowhere isn't a branch or commit"), "{text}");
    assert!(app.diff_open);

    // The mouse presses what the keys do.
    let click = |app: &mut App, what: &str| {
        let lines = screen_lines(app, 120, 24);
        let row = lines.iter().position(|l| l.contains(what)).unwrap();
        let column = lines[row].split(what).next().unwrap().chars().count();
        app.on_event(Event::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: column as u16,
            row: row as u16,
            modifiers: KeyModifiers::NONE,
        }));
    };
    click(&mut app, "nowhere ▾");
    click(&mut app, "  feature ");
    settle(&mut app, &mut rx).await;
    assert!(show(&mut app).contains("feature...feature · 0 files"));
    click(&mut app, "Working tree");
    settle(&mut app, &mut rx).await;
    assert!(show(&mut app).contains("dirty.rs untracked"));

    // The command goes straight there, by a short hash too.
    app.command(&format!("/diff commit {}", &tip[..8]));
    settle(&mut app, &mut rx).await;
    assert!(show(&mut app).contains("feature.rs added"));
    app.command("/diff branches main feature");
    settle(&mut app, &mut rx).await;
    assert!(show(&mut app).contains("main...feature · 1 file"));
    app.command("/diff --staged");
    settle(&mut app, &mut rx).await;
    assert!(show(&mut app).contains("git diff --staged · 0 files"));

    // Arguments git won't take are reported in the chat, and the tab still works.
    app.command("/diff no-such-ref");
    settle(&mut app, &mut rx).await;
    assert!(!app.diff_open);
    assert!(matches!(app.entries.last(), Some(Entry::Error(e)) if e.contains("no-such-ref")));
    app.show_diff();
    settle(&mut app, &mut rx).await;
    assert!(show(&mut app).contains("dirty.rs untracked"));
    let _ = std::fs::remove_dir_all(&work);
}
