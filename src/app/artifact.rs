//! Artifacts in the terminal: an OpenUI Lang document (see the `openui` crate) drawn in
//! styled text. The chat shows one where the reply has it, as it opens; the viewer
//! (`/artifacts`, Ctrl+Y) shows one on its own, where its tabs, forms and buttons work and a
//! lesson is taken. The page draws the same documents with `openui/dioxus`.

mod block;
mod charts;
mod diagram;
mod render;

use std::collections::{BTreeMap, HashMap};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use openui::text::safe_url;
use openui::{Act, State, Value, lesson, parts};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use serde_json::json;

use super::{App, SPINNER, WHEEL_LINES};
use crate::session::Entry;
use block::{Block, Does, Field, Hit, InForm};

/// The widest an artifact is drawn: past this its lines are hard to follow.
const WIDEST: usize = 110;
/// The columns left of an artifact in the viewer, where the control in use is marked.
const GUTTER: u16 = 2;

/// A field being typed in.
#[derive(Clone, Debug)]
struct Editing {
    key: String,
    field: Field,
    text: String,
    /// In bytes, on a character's edge.
    cursor: usize,
    /// Whether it takes more than one line.
    lines: bool,
}

impl Editing {
    fn insert(&mut self, text: &str) {
        let text = match self.lines {
            true => text.to_string(),
            false => text.replace('\n', " "),
        };
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    fn before(&self) -> usize {
        let c = self.text[..self.cursor].chars().next_back();
        self.cursor - c.map_or(0, char::len_utf8)
    }

    fn after(&self) -> usize {
        let c = self.text[self.cursor..].chars().next();
        self.cursor + c.map_or(0, char::len_utf8)
    }

    /// The start of the line the cursor is on.
    fn line(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1)
    }

    fn cut(&mut self, from: usize) {
        self.text.drain(from..self.cursor);
        self.cursor = from;
    }
}

/// What the reader did in an artifact: what they set and opened, and where they are.
#[derive(Clone, Default, Debug)]
struct Ui {
    /// The `$variables` they set; the others have their first values.
    set: State,
    /// Which tab, section or step each part with more than one shows.
    places: BTreeMap<String, usize>,
    /// What's written in a lesson's fields and not sent yet.
    drafts: BTreeMap<String, String>,
    /// The control that has the keyboard.
    focus: Option<String>,
    editing: Option<Editing>,
    scroll: usize,
}

/// A message sent from a lesson and what the agent replied.
#[derive(Clone, PartialEq, Debug, Default)]
struct Exchange {
    /// The part it's about, from 1.
    part: usize,
    asked: String,
    /// The reply's markdown; empty until it begins.
    reply: String,
    waiting: bool,
}

/// An artifact by where it is: its entry, and which of that reply's it is.
type Id = (usize, usize);

struct Drawn {
    block: Block,
    width: usize,
    /// What was drawn from: when the conversation has moved on, it's drawn again.
    seen: (usize, usize, bool),
}

/// The viewer. It keeps what was done in each artifact while the session is the same.
#[derive(Default)]
pub(super) struct Viewer {
    open: bool,
    /// The session its artifacts are from.
    session: String,
    at: Option<Id>,
    uis: HashMap<Id, Ui>,
    drawn: Option<Drawn>,
    /// How wide it was last drawn, which keys go by until it's drawn again.
    width: Option<usize>,
    /// Where the artifact was last drawn.
    area: Rect,
    /// What the last key came to, when that isn't seen in the artifact itself.
    notice: Option<String>,
}

/// An artifact as the chat shows it: how it opens, and how to use it when it has something
/// to use. `None` while there's nothing of it to draw.
pub(super) fn inline(source: &str, width: usize) -> Option<Vec<block::Row>> {
    let (mut block, _) = render::document(source, &Ui::default(), &[], false, width.min(WIDEST))?;
    if block.hits.iter().any(render::is_used) {
        let hint = match lesson::is_lesson(source) {
            true => "↳ Ctrl+Y to take this lesson",
            false => "↳ Ctrl+Y to use it",
        };
        block.append(render::para(hint, width, render::DIM));
    }
    Some(block.rows)
}

/// The artifacts in a conversation, oldest first.
fn artifacts(entries: &[Entry]) -> Vec<(Id, String)> {
    let mut out = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        if let Entry::Assistant(text) = entry
            && text.contains(openui::FENCE)
        {
            let (_, found) = crate::web::split_artifacts(text);
            out.extend(
                found
                    .into_iter()
                    .enumerate()
                    .map(|(n, (source, _))| ((i, n), source)),
            );
        }
    }
    out
}

/// What the reader sent from the lesson `title`, each with the replies that followed it. The
/// latest waits while the agent is `running`.
fn lesson_talk(entries: &[Entry], title: &str, running: bool) -> Vec<Exchange> {
    let mut out: Vec<Exchange> = Vec::new();
    // Whether the replies so far belong to the last one.
    let mut open = false;
    for entry in entries {
        match entry {
            Entry::User(text) => {
                let about = lesson::parse(text).filter(|m| m.title == title);
                open = about.is_some();
                out.extend(about.map(|m| Exchange {
                    part: m.part,
                    asked: m.body.to_string(),
                    ..Exchange::default()
                }));
            }
            Entry::Assistant(text) if open => {
                if let Some(e) = out.last_mut() {
                    if !e.reply.is_empty() {
                        e.reply.push_str("\n\n");
                    }
                    e.reply.push_str(text);
                }
            }
            Entry::Error(_) => open = false,
            _ => {}
        }
    }
    if open && let Some(e) = out.last_mut() {
        e.waiting = running;
    }
    out
}

/// Whether `path` is a picture or a recording that's there: what an artifact names is
/// opened only when opening it can't run it.
fn is_media(path: &std::path::Path) -> bool {
    const KINDS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "gif", "mp4", "mov", "webm"];
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    KINDS.contains(&kind.to_ascii_lowercase().as_str()) && path.is_file()
}

impl App {
    /// The conversation on screen: this session's, or the one being driven elsewhere.
    fn shown(&self) -> (&[Entry], bool, &str) {
        #[cfg(unix)]
        if let Some(view) = &self.remote_view {
            return view.conversation();
        }
        (&self.entries, self.is_running(), &self.session_id)
    }

    pub(super) fn artifact_open(&self) -> bool {
        self.artifact.open
    }

    /// Opens the viewer: on the newest artifact when there's one that wasn't there before,
    /// else where it was left.
    pub(super) fn open_artifact(&mut self) {
        let (entries, _, session) = self.shown();
        let (newest, session) = (artifacts(entries).pop(), session.to_string());
        let Some((newest, _)) = newest else {
            let none = "No artifacts in this conversation yet: ask for one, e.g. \
                        \"show that as an artifact\".";
            if session == self.session_id {
                self.entries.push(Entry::Info(none.into()));
            }
            return;
        };
        let viewer = &mut self.artifact;
        if viewer.session != session {
            *viewer = Viewer {
                session,
                ..Viewer::default()
            };
        }
        if !viewer.uis.contains_key(&newest) {
            viewer.at = Some(newest);
        }
        viewer.open = true;
        viewer.drawn = None;
        viewer.notice = None;
    }

    /// Forgets what was done in artifacts that are no longer where they were, as after
    /// `/clear` or `/undo`.
    pub(super) fn forget_artifacts(&mut self, from: usize) {
        self.artifact.uis.retain(|(entry, _), _| *entry < from);
        self.artifact.drawn = None;
    }

    /// What there is to draw from: when it changes, the artifact may have.
    fn artifact_seen(&self) -> (usize, usize, bool) {
        let (entries, running, _) = self.shown();
        let last = match entries.last() {
            Some(Entry::Assistant(text)) => text.len(),
            _ => 0,
        };
        (entries.len(), last, running)
    }

    /// Lays the artifact out at `width` if it isn't already. `false` when there's none.
    fn lay_out_artifact(&mut self, width: usize) -> bool {
        // Another session's on screen now: what was done in this one's isn't about it.
        if self.shown().2 != self.artifact.session {
            return false;
        }
        let seen = self.artifact_seen();
        if let Some(drawn) = &self.artifact.drawn
            && drawn.width == width
            && drawn.seen == seen
        {
            return true;
        }
        let (entries, running, _) = self.shown();
        let all = artifacts(entries);
        let at = self.artifact.at;
        let Some((id, source)) = all
            .iter()
            .find(|(id, _)| Some(*id) == at)
            .or(all.last())
            .cloned()
        else {
            return false;
        };
        let talk = match lesson::is_lesson(&source) {
            true => {
                let title = openui::title(&source).unwrap_or_default();
                // The marker in a message has its title on one line, without brackets.
                let marker = lesson::marker(&title, 1, "");
                let title = lesson::parse(&marker).map_or(title.as_str(), |m| m.title);
                lesson_talk(entries, title, running)
            }
            false => Vec::new(),
        };
        let viewer = &mut self.artifact;
        viewer.at = Some(id);
        let ui = viewer.uis.entry(id).or_default();
        let block = match render::document(&source, ui, &talk, true, width) {
            Some((mut block, problems)) => {
                // While it's still being written, what's missing may be on its way.
                let writing = running && id.0 + 1 == seen.0;
                if !writing && !problems.is_empty() {
                    let mut note =
                        render::para("Some parts couldn't be drawn:", width, render::DIM);
                    for problem in problems {
                        note.append(render::para(&format!("· {problem}"), width, render::DIM));
                    }
                    block.stack(note, 1);
                }
                block
            }
            None if running => render::para("Drawing…", width, render::DIM),
            None => render::para("This artifact has nothing to show.", width, render::DIM),
        };
        viewer.width = Some(width);
        viewer.drawn = Some(Drawn { block, width, seen });
        true
    }

    fn artifact_ui(&mut self) -> Option<&mut Ui> {
        let id = self.artifact.at?;
        self.artifact.uis.get_mut(&id)
    }

    /// Goes to the artifact before or after this one.
    fn step_artifact(&mut self, next: bool) {
        let all = artifacts(self.shown().0);
        let at = all.iter().position(|(id, _)| Some(*id) == self.artifact.at);
        let to = match (at, next) {
            (Some(i), true) => (i + 1).min(all.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
            (None, _) => return,
        };
        self.artifact.at = Some(all[to].0);
    }

    /// Moves the keyboard to the next control, or the one before, and brings it into view.
    fn step_control(&mut self, next: bool) {
        let height = self.artifact.area.height as usize;
        let Some(drawn) = &self.artifact.drawn else {
            return;
        };
        let stops: Vec<Hit> = render::stops(&drawn.block.hits)
            .into_iter()
            .cloned()
            .collect();
        let Some(ui) = self.artifact_ui() else {
            return;
        };
        if stops.is_empty() {
            return;
        }
        let at = stops.iter().position(|h| Some(&h.key) == ui.focus.as_ref());
        let to = match (at, next) {
            (Some(i), true) => (i + 1) % stops.len(),
            (Some(i), false) => (i + stops.len() - 1) % stops.len(),
            // From what's on screen.
            (None, true) => stops.iter().position(|h| h.y >= ui.scroll).unwrap_or(0),
            (None, false) => stops
                .iter()
                .rposition(|h| h.y < ui.scroll + height)
                .unwrap_or(stops.len() - 1),
        };
        let hit = &stops[to];
        ui.focus = Some(hit.key.clone());
        if hit.y < ui.scroll {
            ui.scroll = hit.y.saturating_sub(1);
        } else if hit.y + hit.h > ui.scroll + height {
            ui.scroll = (hit.y + hit.h + 1).saturating_sub(height).min(hit.y);
        }
    }

    /// The control that has the keyboard, if it's still there.
    fn artifact_focus(&self) -> Option<&Hit> {
        let ui = self.artifact.uis.get(&self.artifact.at?)?;
        let key = ui.focus.as_ref()?;
        let hits = &self.artifact.drawn.as_ref()?.block.hits;
        hits.iter().find(|h| h.stop && h.key == *key)
    }

    fn use_control(&mut self, key: &str, does: Does) {
        match does {
            Does::Nothing => {}
            Does::Many(all) => {
                for does in all {
                    self.use_control(key, does);
                }
            }
            Does::Place(place, n) => {
                if let Some(ui) = self.artifact_ui() {
                    ui.places.insert(place, n);
                }
            }
            Does::Write(var, value) => {
                if let Some(ui) = self.artifact_ui() {
                    ui.set.insert(var, value);
                }
            }
            Does::Top => {
                if let Some(ui) = self.artifact_ui() {
                    (ui.scroll, ui.focus) = (0, None);
                }
            }
            Does::Edit { field, text, lines } => {
                if let Some(ui) = self.artifact_ui() {
                    ui.editing = Some(Editing {
                        key: key.to_string(),
                        field,
                        cursor: text.len(),
                        text,
                        lines,
                    });
                }
            }
            Does::Copy(text) => {
                self.write_clipboard(text);
                self.artifact.notice = Some("Copied".into());
            }
            Does::OpenFile(path) => self.open_media(&path),
            Does::Run(acts, form) => self.run_acts(&acts, form.as_ref()),
        }
    }

    fn open_media(&mut self, path: &str) {
        let (_, _, session) = self.shown();
        let notice = if session != self.session_id {
            "It's a file on the machine the session runs on".to_string()
        } else {
            let file = self.workspace.cwd.join(path);
            if is_media(&file) {
                crate::browser::open(&file.to_string_lossy());
                format!("Opening {path}")
            } else {
                format!("There's no picture or recording at {path}")
            }
        };
        self.artifact.notice = Some(notice);
    }

    /// Does what an action says. A message from a form's button carries the form's values,
    /// and isn't sent while a field is wrong.
    fn run_acts(&mut self, acts: &[Act], form: Option<&InForm>) {
        let Some(source) = self.artifact_source() else {
            return;
        };
        let program = openui::parse(&source);
        let Some(ui) = self.artifact_ui() else {
            return;
        };
        let mut state = ui.set.clone();
        openui::init_state(&program, &mut state);
        let sends = acts.iter().any(|a| matches!(a, Act::ToAssistant { .. }));
        if let Some(form) = form.filter(|f| sends && !f.info.valid(&state)) {
            ui.places.insert(form.tried.clone(), 1);
            self.artifact.notice = Some("Some fields need another look".into());
            return;
        }
        for act in acts {
            match act {
                Act::Set(var, v) => {
                    if let Some(ui) = self.artifact_ui() {
                        ui.set.insert(var.clone(), v.clone());
                    }
                }
                Act::Reset(vars) => {
                    if let Some(ui) = self.artifact_ui() {
                        for var in vars {
                            ui.set.remove(var);
                        }
                    }
                }
                Act::OpenUrl(url) => {
                    let web = safe_url(url);
                    if web {
                        crate::browser::open(url);
                    }
                    self.artifact.notice = Some(match web {
                        true => format!("Opening {url}"),
                        false => format!("Not a link that can be opened: {url}"),
                    });
                }
                Act::ToAssistant { message, context } => {
                    let form = form.map(|f| &*f.info);
                    let text = parts::message(message, context, form, &state);
                    if self.send_from_artifact(text) {
                        // The answer is in the chat.
                        self.artifact.open = false;
                    }
                }
            }
        }
    }

    fn artifact_source(&self) -> Option<String> {
        let at = self.artifact.at;
        artifacts(self.shown().0)
            .into_iter()
            .find(|(id, _)| Some(*id) == at)
            .map(|(_, source)| source)
    }

    /// Sends a message to the session on screen as the user's. A `/command` isn't one: what a
    /// button says and what it sends are the model's words, and it can't be left to run
    /// those.
    fn send_from_artifact(&mut self, text: String) -> bool {
        let text = text.trim().to_string();
        if text.is_empty() {
            return false;
        }
        if text.starts_with('/') {
            self.artifact.notice = Some(format!(
                "It would run {text}: type that in the prompt if you want it"
            ));
            return false;
        }
        #[cfg(unix)]
        if let Some(view) = &mut self.remote_view {
            let sent = view.send(json!({ "t": "send", "text": text }));
            if !sent {
                self.artifact.notice = Some("Not connected to the session yet".into());
            }
            return sent;
        }
        self.plain_prompts = false;
        self.page_prompts = false;
        self.submit_text(text);
        true
    }

    // ------------------------------------------------------------ input

    pub(super) fn on_artifact_key(&mut self, mut key: KeyEvent) {
        // Many terminals send ^H for Backspace (see `on_key`).
        if key.code == KeyCode::Char('h') && key.modifiers == KeyModifiers::CONTROL {
            key = KeyEvent::new_with_kind(KeyCode::Backspace, KeyModifiers::NONE, key.kind);
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        self.artifact.notice = None;
        // Keys act on what's laid out, even before the first draw.
        let width = self.artifact.width.unwrap_or(80);
        if !self.lay_out_artifact(width) {
            self.artifact.open = false;
            return;
        }
        if self.artifact_ui().is_some_and(|ui| ui.editing.is_some()) {
            self.on_field_key(key, ctrl);
            self.artifact.drawn = None;
            return;
        }
        let page = (self.artifact.area.height as usize).max(2) - 1;
        let side = |left: bool, hit: &Hit| {
            hit.sides.as_ref().map(|s| match left {
                true => s.0.clone(),
                false => s.1.clone(),
            })
        };
        let scroll = |app: &mut App, by: isize| {
            if let Some(ui) = app.artifact_ui() {
                // Clamped to the real maximum when drawn.
                ui.scroll = ui.scroll.saturating_add_signed(by);
            }
        };
        let page = page as isize;
        match key.code {
            KeyCode::Char('c' | 'y') if ctrl => self.artifact.open = false,
            KeyCode::Char('d') if ctrl => scroll(self, page / 2),
            KeyCode::Char('u') if ctrl => scroll(self, -page / 2),
            KeyCode::Esc | KeyCode::Char('q') => self.artifact.open = false,
            KeyCode::Tab => self.step_control(true),
            KeyCode::BackTab => self.step_control(false),
            KeyCode::Up | KeyCode::Char('k') => scroll(self, -1),
            KeyCode::Down | KeyCode::Char('j') => scroll(self, 1),
            KeyCode::PageUp => scroll(self, -page),
            KeyCode::PageDown | KeyCode::Char(' ') => scroll(self, page),
            KeyCode::Home | KeyCode::Char('g') => scroll(self, isize::MIN),
            KeyCode::End | KeyCode::Char('G') => scroll(self, isize::MAX),
            KeyCode::Char('[') => self.step_artifact(false),
            KeyCode::Char(']') => self.step_artifact(true),
            KeyCode::Char('y') => {
                if let Some(source) = self.artifact_source() {
                    self.write_clipboard(openui::plain_text(&source));
                    self.artifact.notice = Some("Copied its text".into());
                }
            }
            KeyCode::Enter => {
                if let Some(hit) = self.artifact_focus().cloned() {
                    self.use_control(&hit.key, hit.does);
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Char('h' | 'l') => {
                let left = matches!(key.code, KeyCode::Left | KeyCode::Char('h'));
                let found = self
                    .artifact_focus()
                    .and_then(|hit| Some((hit.key.clone(), side(left, hit)?)));
                if let Some((key, does)) = found {
                    self.use_control(&key, does);
                }
            }
            _ => {}
        }
        self.artifact.drawn = None;
    }

    /// A key while a field is typed in.
    fn on_field_key(&mut self, key: KeyEvent, ctrl: bool) {
        let newline = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT);
        let Some(ui) = self.artifact_ui() else {
            return;
        };
        let Some(e) = &mut ui.editing else {
            return;
        };
        match key.code {
            KeyCode::Enter if newline => e.insert("\n"),
            KeyCode::Char('j') if ctrl => e.insert("\n"),
            KeyCode::Enter => {
                let done = ui.editing.take();
                if let Some(Editing {
                    key,
                    field: Field::Draft { marker, question },
                    text,
                    ..
                }) = done
                {
                    let text = text.trim();
                    let body = match &question {
                        _ if text.is_empty() => return,
                        Some(question) => lesson::says::answer(question, text),
                        None => lesson::says::note(text),
                    };
                    if self.send_from_artifact(format!("{marker}\n{body}"))
                        && let Some(ui) = self.artifact_ui()
                    {
                        ui.drafts.remove(&key);
                    }
                }
                return;
            }
            KeyCode::Esc => {
                ui.editing = None;
                return;
            }
            KeyCode::Char('c') if ctrl => {
                ui.editing = None;
                return;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                ui.editing = None;
                self.step_control(key.code == KeyCode::Tab);
                return;
            }
            KeyCode::Char('a') if ctrl => e.cursor = e.line(),
            KeyCode::Char('u') if ctrl => e.cut(e.line()),
            KeyCode::Char('w') if ctrl => {
                let before = e.text[..e.cursor].trim_end();
                let from = before
                    .char_indices()
                    .rev()
                    .find(|(_, c)| c.is_whitespace())
                    .map_or(0, |(i, c)| i + c.len_utf8());
                e.cut(from);
            }
            KeyCode::Char('e') if ctrl => e.cursor = line_end(e),
            KeyCode::Home => e.cursor = e.line(),
            KeyCode::End => e.cursor = line_end(e),
            KeyCode::Left => e.cursor = e.before(),
            KeyCode::Right => e.cursor = e.after(),
            KeyCode::Backspace => e.cut(e.before()),
            KeyCode::Delete => {
                let to = e.after();
                e.text.drain(e.cursor..to);
            }
            KeyCode::Char(c) if !ctrl => e.insert(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        keep_typed(ui);
    }

    /// Text pasted while the viewer is open goes in the field being typed in, if one is.
    pub(super) fn on_artifact_paste(&mut self, text: &str) -> bool {
        if !self.artifact.open {
            return false;
        }
        if let Some(ui) = self.artifact_ui()
            && let Some(e) = &mut ui.editing
        {
            e.insert(text);
            keep_typed(ui);
        }
        self.artifact.drawn = None;
        true
    }

    pub(super) fn on_artifact_mouse(&mut self, mouse: MouseEvent) {
        let area = self.artifact.area;
        if !self.lay_out_artifact(self.artifact.width.unwrap_or(80)) {
            self.artifact.open = false;
            return;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                if let Some(ui) = self.artifact_ui() {
                    ui.scroll = match mouse.kind {
                        MouseEventKind::ScrollUp => ui.scroll.saturating_sub(WHEEL_LINES),
                        _ => ui.scroll.saturating_add(WHEEL_LINES),
                    };
                }
            }
            MouseEventKind::Down(MouseButton::Left)
                if area.contains(Position::new(mouse.column, mouse.row)) =>
            {
                let scroll = self.artifact_ui().map_or(0, |ui| ui.scroll);
                let x = (mouse.column - area.x).saturating_sub(GUTTER) as usize;
                let y = (mouse.row - area.y) as usize + scroll;
                let hit = self.artifact.drawn.as_ref().and_then(|d| {
                    // The innermost one: a control in an item that is one too.
                    d.block
                        .hits
                        .iter()
                        .filter(|h| (h.x..h.x + h.w).contains(&x) && (h.y..h.y + h.h).contains(&y))
                        .min_by_key(|h| h.w * h.h)
                        .cloned()
                });
                self.artifact.notice = None;
                if let Some(ui) = self.artifact_ui() {
                    ui.editing = None;
                    ui.focus = hit.as_ref().map(|h| h.key.clone());
                }
                if let Some(hit) = hit {
                    self.use_control(&hit.key, hit.does);
                }
                self.artifact.drawn = None;
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ drawing

    pub(super) fn draw_artifact(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let [title_area, body, hint_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let width = (body.width.saturating_sub(GUTTER * 2) as usize).clamp(1, WIDEST);
        if !self.lay_out_artifact(width) {
            self.artifact.open = false;
            return;
        }
        frame.render_widget(Clear, area);
        self.artifact.area = body;
        let height = body.height as usize;
        let rows = (self.artifact.drawn.as_ref()).map_or(0, |d| d.block.rows.len());
        let Some(ui) = self.artifact_ui() else {
            return;
        };
        ui.scroll = ui.scroll.min(rows.saturating_sub(height));
        let scroll = ui.scroll;
        let editing = ui.editing.clone();

        let all = artifacts(self.shown().0);
        let at = all.iter().position(|(id, _)| Some(*id) == self.artifact.at);
        let name = at
            .and_then(|i| openui::title(&all[i].1))
            .unwrap_or_else(|| "Artifact".into());
        let mut title = vec![
            Span::from(" ← ").fg(Color::DarkGray),
            Span::styled(" Chat ", Style::new().fg(Color::Gray)),
            Span::styled(
                " Artifact ",
                Style::new().fg(Color::Black).bg(Color::Cyan).bold(),
            ),
            Span::from(format!(" {}", render::plain(&name))),
        ];
        if let Some(i) = at.filter(|_| all.len() > 1) {
            title.push(Span::from(format!("  {} of {}", i + 1, all.len())).fg(Color::DarkGray));
        }
        if self.shown().1 {
            let spinner = SPINNER[self.tick % SPINNER.len()];
            title.push(Span::from(format!("  {spinner}")).fg(Color::Cyan));
        }
        frame.render_widget(Line::from(title), title_area);

        let Some(drawn) = &self.artifact.drawn else {
            return;
        };
        let lines: Vec<Line> = drawn
            .block
            .rows
            .iter()
            .skip(scroll)
            .take(height)
            .map(|row| Line::from(row.clone()))
            .collect();
        let inner = Rect {
            x: body.x + GUTTER.min(body.width),
            width: body.width.saturating_sub(GUTTER),
            ..body
        };
        frame.render_widget(Paragraph::new(lines), inner);

        let focus = self.artifact_focus();
        if let Some(hit) = focus {
            // Filled, or marked beside it when it's more than a label.
            let (x, w, style) = match hit.fill {
                true => (
                    inner.x + hit.x as u16,
                    hit.w as u16,
                    Style::new().bg(Color::Cyan).fg(Color::Black),
                ),
                false => (body.x, 1, Style::new().fg(Color::Cyan)),
            };
            for y in hit.y.max(scroll)..(hit.y + hit.h).min(scroll + height) {
                let row = Rect {
                    x,
                    y: body.y + (y - scroll) as u16,
                    width: w,
                    height: 1,
                }
                .intersection(body);
                if !hit.fill {
                    frame.render_widget(Span::raw("▌"), row);
                }
                frame.buffer_mut().set_style(row, style);
            }
        }

        let hint = if let Some(notice) = &self.artifact.notice {
            Line::from(format!(" {}", render::plain(notice))).fg(Color::Yellow)
        } else {
            let keys = match (&editing, focus) {
                (Some(e), _) => match (&e.field, e.lines) {
                    (Field::Draft { .. }, _) => {
                        " enter send · ctrl+j new line · tab next · esc leave it for later "
                    }
                    (_, true) => " enter done · ctrl+j new line · tab next ",
                    _ => " enter done · tab next ",
                },
                (None, Some(hit)) => match (&hit.does, &hit.sides) {
                    (Does::Edit { .. }, _) => " enter type · tab next · ↑/↓ scroll · esc chat ",
                    (Does::Nothing, Some(_)) => " ←/→ change · tab next · ↑/↓ scroll · esc chat ",
                    (_, Some(_)) => " ←/→ change · enter use · tab next · ↑/↓ scroll · esc chat ",
                    _ => " enter use · tab next · ↑/↓ scroll · esc chat ",
                },
                (None, None) => {
                    " ↑/↓ scroll · tab controls · [/] other artifacts · y copy text · esc chat "
                }
            };
            Line::from(keys).fg(Color::DarkGray)
        };
        frame.render_widget(hint, hint_area);
        if rows > height {
            let share = (scroll * 100) / (rows - height);
            frame.render_widget(
                Line::from(format!("{share}% "))
                    .fg(Color::DarkGray)
                    .right_aligned(),
                title_area,
            );
        }
    }
}

fn line_end(e: &Editing) -> usize {
    e.text[e.cursor..]
        .find('\n')
        .map_or(e.text.len(), |i| e.cursor + i)
}

/// Keeps what's typed as it's typed: what the document shows follows it.
fn keep_typed(ui: &mut Ui) {
    let Some(e) = &ui.editing else {
        return;
    };
    match &e.field {
        Field::Var { name, number } => {
            let value = match e.text.trim().parse::<f64>() {
                Ok(n) if *number && n.is_finite() => Value::Num(n),
                _ => Value::Str(e.text.clone()),
            };
            ui.set.insert(name.clone(), value);
        }
        Field::Draft { .. } => {
            ui.drafts.insert(e.key.clone(), e.text.clone());
        }
    }
}

#[cfg(test)]
mod tests;
