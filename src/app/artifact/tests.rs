use super::*;
use unicode_width::UnicodeWidthStr;

fn text(rows: &[block::Row]) -> Vec<String> {
    rows.iter()
        .map(|r| {
            let s: String = r.iter().map(|s| s.content.as_ref()).collect();
            s.trim_end().to_string()
        })
        .collect()
}

fn drawn(source: &str, ui: &Ui, live: bool, width: usize) -> Block {
    render::document(source, ui, &[], live, width).unwrap().0
}

/// Draws the documents in `TAMALE_ARTIFACTS` (a directory, looked through), at a few widths:
/// for looking at a renderer's change on real ones.
#[test]
#[ignore = "reads the artifacts in TAMALE_ARTIFACTS"]
fn real_artifacts_fit_their_width() {
    let root = std::env::var("TAMALE_ARTIFACTS").unwrap();
    let show = std::env::var("TAMALE_SHOW").unwrap_or_default();
    let mut slowest = (std::time::Duration::ZERO, String::new());
    for file in ignore::Walk::new(root).flatten() {
        if file.path().extension().is_none_or(|e| e != "openui") {
            continue;
        }
        let name = file.file_name().to_string_lossy().to_string();
        let source = std::fs::read_to_string(file.path()).unwrap();
        // The first time loads the syntaxes it uses, which isn't drawing.
        render::document(&source, &Ui::default(), &[], true, 76);
        for width in [1, 7, 20, 40, 76, 110] {
            for live in [false, true] {
                let start = std::time::Instant::now();
                let Some((block, _)) = render::document(&source, &Ui::default(), &[], live, width)
                else {
                    panic!("{name} has nothing to draw");
                };
                slowest = slowest.max((start.elapsed(), name.clone()));
                for (row, s) in block.rows.iter().zip(text(&block.rows)) {
                    assert!(s.width() <= width, "{name} at {width}: {s:?}");
                    assert!(!row.iter().any(|s| s.content.contains('\n')));
                }
                let shown = std::env::var("TAMALE_WIDTH").map_or(76, |w| w.parse().unwrap());
                if !show.is_empty() && name.contains(&show) && width == shown && live {
                    println!("===== {name}\n{}", text(&block.rows).join("\n"));
                }
            }
        }
    }
    println!("slowest: {slowest:?}");
}

fn strings(source: &str, width: usize) -> Vec<String> {
    text(&drawn(source, &Ui::default(), true, width).rows)
}

#[test]
fn cards_hold_their_parts_and_grids_share_the_width() {
    assert_eq!(
        strings(
            "root = Card([CardHeader(\"Load\", \"today\"), Grid([Metric(12000, \"requests\"), Metric(\"3\", \"errors\", \"+1\", \"bad\")])])",
            42
        ),
        [
            "╭─ Load ─────────────────────────────────╮",
            "│ today                                  │",
            "│                                        │",
            "│ 12,000              3  +1              │",
            "│ requests            errors             │",
            "╰────────────────────────────────────────╯",
        ]
    );
}

#[test]
fn tables_fit_or_become_lists() {
    let table = "root = Table([Col(\"File\", [\"a.rs\", \"b.rs\"], \"code\"), Col(\"Lines\", [5, 12], \"number\")])";
    assert_eq!(
        strings(table, 40),
        ["File  Lines", "───────────", "a.rs      5", "b.rs     12"]
    );
    assert_eq!(
        strings(table, 8),
        ["a.rs", "Lines", "5", "", "b.rs", "Lines", "12"]
    );
}

#[test]
fn a_diagram_branches_and_loops_back() {
    let source = "root = Diagram([DiagramNode(\"a\", \"Ask\"), DiagramNode(\"b\", \"Work\"), DiagramNode(\"c\", \"Stop\")], [DiagramEdge(\"a\", \"b\", \"yes\"), DiagramEdge(\"a\", \"c\", \"no\"), DiagramEdge(\"b\", \"a\", \"again\", \"dashed\"), DiagramEdge(\"c\", \"c\", \"rest\")])";
    let rows = strings(source, 60);
    let all = rows.join("\n");
    for part in ["Ask", "Work", "Stop", "yes", "no", "again", "▼", "▲", "┆"] {
        assert!(all.contains(part), "{part} in\n{all}");
    }
    // An arrow to itself has no way to run: it's told.
    assert_eq!(rows.last().unwrap(), "Stop ↻   rest");
    // With no room to draw it, what leads where is listed.
    assert!(strings(source, 20).contains(&"Ask → Work  yes".to_string()));
}

#[test]
fn charts_draw_and_are_read_out() {
    let bars = "root = HorizontalBarChart([\"api\", \"web\"], [Series(\"ms\", [20, 10])])";
    assert_eq!(strings(bars, 20), ["api ████████████ 20", "web ██████ 10"]);
    // Arrows along a chart read its values.
    let mut ui = Ui::default();
    let block = drawn(bars, &ui, true, 20);
    let sides = block.hits[0].sides.clone().unwrap();
    let Does::Place(key, n) = sides.1 else {
        panic!("{sides:?}")
    };
    ui.places.insert(key, n);
    assert_eq!(text(&drawn(bars, &ui, true, 20).rows)[2], "api  20");
    // What can't be drawn as a column is drawn as a row.
    let below = strings(
        "root = BarChart([\"a\", \"b\"], [Series(\"n\", [-2, 2])])",
        20,
    );
    assert_eq!(below.len(), 2);
}

/// An app with a conversation that has `source` in it, and the viewer open on it.
fn viewing(source: &str) -> App {
    let mut app = crate::app::tests::goal_app();
    app.entries.push(Entry::Assistant(format!(
        "Here.\n\n```openui\n{source}\n```\n"
    )));
    app.open_artifact();
    assert!(app.artifact_open());
    app
}

fn screen(app: &mut App) -> String {
    let backend = ratatui::backend::TestBackend::new(60, 30);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..30)
        .map(|y| {
            let row: String = (0..60).map(|x| buffer[(x, y)].symbol()).collect();
            format!("{}\n", row.trim_end())
        })
        .collect()
}

fn press(app: &mut App, keys: &[KeyCode]) {
    for key in keys {
        app.on_key(KeyEvent::new(*key, KeyModifiers::NONE));
    }
}

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, &[KeyCode::Char(c)]);
    }
}

fn last_sent(app: &App) -> Option<&str> {
    app.entries.iter().rev().find_map(|e| match e {
        Entry::User(text) => Some(text.as_str()),
        _ => None,
    })
}

#[test]
fn the_chat_shows_an_artifact_and_how_to_use_it() {
    let used = text(
        &inline(
            "root = Tabs([TabItem(\"One\", \"first\"), TabItem(\"Two\", \"second\")])",
            40,
        )
        .unwrap(),
    );
    assert_eq!(used[2..], ["first", "↳ Ctrl+Y to use it"]);
    let read = text(&inline("root = TextContent(\"hello\")", 40).unwrap());
    assert_eq!(read, ["hello"]);
    assert!(inline("root = ", 40).is_none());
}

#[test]
fn tabs_and_sections_open_in_the_viewer() {
    let mut app = viewing(
        "root = Stack([Tabs([TabItem(\"One\", \"first\"), TabItem(\"Two\", \"second\")]), Accordion([AccordionItem(\"More\", \"inside\")])])",
    );
    assert!(screen(&mut app).contains("first"));
    press(&mut app, &[KeyCode::Tab, KeyCode::Right]);
    let shown = screen(&mut app);
    assert!(
        shown.contains("second") && !shown.contains("first"),
        "{shown}"
    );
    press(&mut app, &[KeyCode::Tab, KeyCode::Enter]);
    assert!(screen(&mut app).contains("inside"));

    // It's as it was left when it's opened again.
    press(&mut app, &[KeyCode::Esc]);
    assert!(!app.artifact_open());
    app.open_artifact();
    let shown = screen(&mut app);
    assert!(shown.contains("second") && shown.contains("inside"));

    // A click does what Enter does.
    let y = shown.lines().position(|l| l.contains("One")).unwrap() as u16;
    app.on_event(crossterm::event::Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: GUTTER + 1,
        row: y,
        modifiers: KeyModifiers::NONE,
    }));
    assert!(screen(&mut app).contains("first"));
}

#[tokio::test]
async fn a_form_is_filled_in_and_sent() {
    let mut app = viewing(
        "root = Form(\"deploy\", Buttons([Button(\"Go\", @ToAssistant(\"Deploy it\"))]), [FormControl(\"Where\", Input(\"env\", \"\", \"text\", {required: true}))])",
    );
    // Nothing is sent while a field is wrong.
    press(&mut app, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]);
    assert!(app.artifact_open());
    assert!(screen(&mut app).contains("Required"));
    assert_eq!(last_sent(&app), None);

    press(&mut app, &[KeyCode::BackTab, KeyCode::Enter]);
    typed(&mut app, "quay");
    app.on_event(crossterm::event::Event::Paste(" 2".into()));
    assert!(screen(&mut app).contains("quay 2"));
    press(&mut app, &[KeyCode::Enter, KeyCode::Tab, KeyCode::Enter]);
    assert!(!app.artifact_open());
    assert_eq!(
        last_sent(&app),
        Some("Deploy it\n\n{\"form\":\"deploy\",\"values\":{\"env\":\"quay 2\"}}")
    );
    app.task.take().unwrap().abort();
}

#[test]
fn a_button_cant_run_a_command() {
    let mut app = viewing("root = Button(\"See more\", @ToAssistant(\" /permissions auto\"))");
    press(&mut app, &[KeyCode::Tab, KeyCode::Enter]);
    assert!(app.artifact_open());
    assert!(screen(&mut app).contains("It would run /permissions auto"));
    assert_eq!(last_sent(&app), None);
}

#[tokio::test]
async fn a_lesson_is_taken_in_the_viewer() {
    let mut app = viewing(
        "title = \"Caches [v2]\"\nroot = Lesson(\"Know caches\", [LessonPart(\"Start\", \"Simple\", [\"A cache keeps things.\"], [QuickCheck(\"Fast?\", [\"No\", \"Yes\"], 1, \"It's near.\"), Check(\"Why?\")]), LessonPart(\"Next\", \"Harder\", [\"It forgets.\"])])",
    );
    // Past the parts to the second option.
    press(
        &mut app,
        &[KeyCode::Tab, KeyCode::Tab, KeyCode::Tab, KeyCode::Enter],
    );
    assert!(screen(&mut app).contains("Right. It's near."));

    press(&mut app, &[KeyCode::Tab, KeyCode::Enter]);
    typed(&mut app, "q is near");
    press(&mut app, &[KeyCode::Enter]);
    assert!(app.artifact_open());
    let sent = last_sent(&app).unwrap();
    assert!(
        sent.starts_with("[Lesson: Caches [v2) · Part 1: Start]\n"),
        "{sent}"
    );
    assert!(sent.ends_with("q is near"), "{sent}");
    assert!(screen(&mut app).contains("Thinking…"));
    app.task.take().unwrap().abort();

    // The feedback comes under the part it's about.
    app.entries.push(Entry::Assistant("**Exactly** so.".into()));
    press(&mut app, &[KeyCode::End]);
    let shown = screen(&mut app);
    assert!(shown.contains("Exactly so.") && shown.contains("0 of 2 understood"));
    press(&mut app, &[KeyCode::Tab, KeyCode::Tab, KeyCode::Enter]);
    let shown = screen(&mut app);
    assert!(
        shown.contains("It forgets.") && shown.contains("✓ Start"),
        "{shown}"
    );
}

#[test]
fn artifacts_are_gone_through_and_rewound() {
    let mut app = viewing("root = TextContent(\"old one\")");
    app.entries.push(Entry::Assistant(
        "```openui\nroot = TextContent(\"new one\")\n```".into(),
    ));
    press(&mut app, &[KeyCode::Char(']')]);
    assert!(screen(&mut app).contains("new one"));
    press(&mut app, &[KeyCode::Char('[')]);
    assert!(screen(&mut app).contains("old one"));
    app.entries.clear();
    screen(&mut app);
    assert!(!app.artifact_open());
}

#[test]
fn only_pictures_and_recordings_are_opened() {
    let dir = std::env::temp_dir().join(format!("tamale-media-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("trap.png")).unwrap();
    for name in ["a.PNG", "run.command"] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    assert!(is_media(&dir.join("a.PNG")));
    assert!(!is_media(&dir.join("run.command")));
    assert!(!is_media(&dir.join("trap.png")));
    assert!(!is_media(&dir.join("gone.png")));
    std::fs::remove_dir_all(dir).unwrap();
}
