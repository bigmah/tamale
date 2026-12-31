//! The bar over the diff that picks what's compared, as the one over the web UI's code does:
//! the working tree, one of a branch's commits, or one branch with another.

use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::{App, AppEvent, Viewer, WHEEL_LINES, fit};
use crate::diff::history::{self, Commit, Log, Refs};
use crate::diff::{Target, short};
use crate::session::ago;

/// Commits read at a time.
const PAGE: usize = 100;
/// The widest the list of commits or branches gets.
const LIST_WIDTH: u16 = 110;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum Mode {
    #[default]
    Worktree,
    Commits,
    Branches,
}

/// What a list is open to pick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pick {
    Commit,
    /// The branch whose commits are listed.
    Branch,
    Base,
    Head,
}

struct List {
    pick: Pick,
    filter: String,
    selected: usize,
    scroll: usize,
}

/// A row of the open list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    /// By index into the commits read so far.
    Commit(usize),
    /// By index into the branches.
    Branch(usize),
    /// What was typed, as a revision: a tag, a hash, `HEAD~3`.
    Typed,
    /// Reads the commits before the ones listed.
    Older,
}

/// What a click on part of the bar does.
#[derive(Clone, Copy)]
enum Press {
    Mode(Mode),
    Open(Pick),
    Swap,
}

#[derive(Default)]
pub(super) struct History {
    pub(super) mode: Mode,
    refs: Option<Refs>,
    /// The branch whose commits are listed; empty for the one checked out, so it follows a
    /// checkout.
    branch: String,
    commits: Vec<Commit>,
    /// Whether the branch has commits before the ones read.
    more: bool,
    /// Increments per read of the commits, so only the newest result is applied.
    asked: u64,
    pub(super) loading: bool,
    /// Show the branch's newest commit once the commits are read.
    newest: bool,
    /// Show the first of the older commits once they're read.
    stepping: bool,
    /// The two branches compared; empty until the branches are read.
    base: String,
    head: String,
    /// Why there's nothing to pick from.
    problem: Option<String>,
    list: Option<List>,
    /// Areas from the last draw, for the mouse.
    presses: Vec<(Rect, Press)>,
    body: Rect,
    rows_area: Rect,
}

impl History {
    pub(super) fn listing(&self) -> bool {
        self.list.is_some()
    }

    pub(super) fn close(&mut self) {
        self.list = None;
    }

    /// Leaves whichever mode it was in, dropping what was still to be shown there.
    pub(super) fn enter(&mut self, mode: Mode) {
        self.mode = mode;
        self.list = None;
        self.problem = None;
        self.newest = false;
        self.stepping = false;
    }

    fn branch_name(&self) -> &str {
        match (&self.refs, self.branch.as_str()) {
            (Some(refs), "") if !refs.current.is_empty() => &refs.current,
            (_, "") => "HEAD",
            (_, branch) => branch,
        }
    }

    /// Where the commit shown is among those read.
    fn at(&self, target: &Target) -> Option<usize> {
        match target {
            // One that was typed may be a short hash.
            Target::Commit(rev) if rev.len() >= 7 => {
                self.commits.iter().position(|c| c.sha.starts_with(rev))
            }
            _ => None,
        }
    }

    fn choices(&self) -> Vec<Choice> {
        let Some(list) = &self.list else {
            return Vec::new();
        };
        let filter = list.filter.to_lowercase();
        let words: Vec<&str> = filter.split_whitespace().collect();
        let mut rows: Vec<Choice> = if list.pick == Pick::Commit {
            let matches = |commit: &Commit| {
                let text = format!("{} {}", commit.subject, commit.author).to_lowercase();
                words
                    .iter()
                    .all(|word| text.contains(word) || commit.sha.starts_with(word))
            };
            (0..self.commits.len())
                .filter(|&i| matches(&self.commits[i]))
                .map(Choice::Commit)
                .collect()
        } else {
            let branches = self.refs.as_ref().map_or(&[][..], |refs| &refs.branches);
            let mut rows: Vec<usize> = (0..branches.len())
                .filter(|&i| {
                    let name = branches[i].name.to_lowercase();
                    words.iter().all(|word| name.contains(word))
                })
                .collect();
            // This repository's own first; each half stays in the order they last moved.
            rows.sort_by_key(|&i| branches[i].remote);
            rows.into_iter().map(Choice::Branch).collect()
        };
        if rows.is_empty() && !words.is_empty() {
            rows.push(Choice::Typed);
        }
        if list.pick == Pick::Commit && self.more {
            rows.push(Choice::Older);
        }
        rows
    }

    fn open(&mut self, pick: Pick, target: &Target) {
        self.list = Some(List {
            pick,
            filter: String::new(),
            selected: 0,
            scroll: 0,
        });
        let commit = self.at(target);
        let name = match pick {
            Pick::Commit => "",
            Pick::Branch => self.branch_name(),
            Pick::Base => &self.base,
            Pick::Head => &self.head,
        };
        let selected = self.choices().iter().position(|choice| match *choice {
            Choice::Commit(i) => commit == Some(i),
            Choice::Branch(i) => self
                .refs
                .as_ref()
                .is_some_and(|refs| refs.branches[i].name == name),
            Choice::Typed | Choice::Older => false,
        });
        if let Some(list) = &mut self.list {
            list.selected = selected.unwrap_or(0);
        }
    }

    /// The commit the open list is on.
    fn selected_commit(&self) -> Option<String> {
        match self.choices().get(self.list.as_ref()?.selected)? {
            Choice::Commit(i) => Some(self.commits[*i].sha.clone()),
            _ => None,
        }
    }

    /// Takes in commits read after the first `skip`, leaving an open list on the same one.
    /// Returns the one to show now, if it was waited for.
    fn on_log(&mut self, skip: usize, log: Log) -> Option<String> {
        let selected = self.selected_commit();
        self.commits.truncate(skip);
        self.commits.extend(log.commits);
        self.more = log.more;
        self.problem = self
            .commits
            .is_empty()
            .then(|| "Nothing is committed here yet".into());
        if let Some(sha) = selected
            && let Some(row) = self
                .choices()
                .iter()
                .position(|c| matches!(c, Choice::Commit(i) if self.commits[*i].sha == sha))
            && let Some(list) = &mut self.list
        {
            list.selected = row;
        }
        let newest = std::mem::take(&mut self.newest);
        let stepping = std::mem::take(&mut self.stepping);
        let show = if newest {
            self.commits.first()
        } else if stepping && skip > 0 {
            self.commits.get(skip)
        } else {
            None
        };
        show.map(|commit| commit.sha.clone())
    }

    pub(super) fn draw_bar(&mut self, frame: &mut Frame, area: Rect, body: Rect, target: &Target) {
        self.body = body;
        let mut bar = Bar {
            area,
            spans: Vec::new(),
            used: 0,
            presses: Vec::new(),
        };
        for (key, name, mode) in [
            ("1", "Working tree", Mode::Worktree),
            ("2", "Commits", Mode::Commits),
            ("3", "Branches", Mode::Branches),
        ] {
            // Arguments given to `/diff` are none of the three.
            let on = self.mode == mode && !matches!(target, Target::Args(_));
            let style = if on {
                Style::new().fg(Color::Cyan).bold().underlined()
            } else {
                Style::new().fg(Color::Gray)
            };
            bar.field(key, name, style, Press::Mode(mode));
        }
        let value = Style::new().fg(Color::White);
        let problem = Style::new().fg(Color::Yellow);
        if self.mode == Mode::Commits {
            bar.text("│", Style::new().fg(Color::DarkGray));
            let branch = format!("{} ▾", fit(self.branch_name(), 24));
            bar.field("b", &branch, value, Press::Open(Pick::Branch));
            if let Some(why) = &self.problem {
                bar.text(why, problem);
            } else {
                let commit = match self.at(target).map(|at| &self.commits[at]) {
                    Some(commit) => format!("{} {}", short(&commit.sha), commit.subject),
                    None => match target {
                        Target::Commit(rev) => short(rev).to_string(),
                        _ if self.loading => "reading the commits…".into(),
                        _ => "pick a commit".into(),
                    },
                };
                // Its key, the arrow and the spaces around them take 6.
                let room = (area.width as usize).saturating_sub(bar.used + 6);
                // What J and K do gives way to the commit's subject.
                let steps = " J older · K newer";
                let (steps, room) = match room.checked_sub(steps.width()) {
                    Some(left) if left >= 40 => (steps, left),
                    _ => ("", room),
                };
                let commit = format!("{} ▾", fit(&commit, room.max(8)));
                bar.field("c", &commit, value, Press::Open(Pick::Commit));
                bar.text(steps, Style::new().fg(Color::DarkGray));
            }
        } else if self.mode == Mode::Branches {
            bar.text("│", Style::new().fg(Color::DarkGray));
            if let Some(why) = &self.problem {
                bar.text(&format!(" {why}"), problem);
            } else if self.base.is_empty() {
                bar.text(" reading the branches…", Style::new().fg(Color::DarkGray));
            } else {
                let name = |name: &str| format!("{} ▾", fit(name, 32));
                bar.field("b", &name(&self.base), value, Press::Open(Pick::Base));
                bar.text("←", Style::new().fg(Color::DarkGray));
                bar.field("c", &name(&self.head), value, Press::Open(Pick::Head));
                let swap = Style::new().fg(Color::Gray);
                bar.field("s", "swap", swap, Press::Swap);
            }
        }
        self.presses = bar.presses;
        frame.render_widget(Line::from(bar.spans), area);
    }

    /// The open list, over the panes.
    pub(super) fn draw_list(&mut self, frame: &mut Frame) {
        let choices = self.choices();
        let branch = self.branch_name().to_string();
        let Some(list) = &mut self.list else {
            return;
        };
        list.selected = list.selected.min(choices.len().saturating_sub(1));
        // The filter, the rows and the border.
        let rows = choices.len().max(1).min(u16::MAX as usize - 3) as u16;
        let area = Rect {
            width: self.body.width.min(LIST_WIDTH),
            height: self.body.height.min(rows + 3),
            ..self.body
        };
        let title = match list.pick {
            Pick::Commit => format!(" Commits on {branch} "),
            Pick::Branch => " Commits of which branch ".into(),
            Pick::Base => " Compare with (base) ".into(),
            Pick::Head => " Branch to read ".into(),
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Cyan))
            .title(title.bold());
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let [filter_area, rows_area] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        self.rows_area = rows_area;
        let filter = if list.filter.is_empty() {
            Span::from("type to filter, or a tag or hash").fg(Color::DarkGray)
        } else {
            Span::from(format!("{}▏", list.filter))
        };
        frame.render_widget(
            Line::from(vec![Span::from("› ").fg(Color::Cyan), filter]),
            filter_area,
        );
        let height = rows_area.height as usize;
        if height > 0 {
            list.scroll = list
                .scroll
                .clamp((list.selected + 1).saturating_sub(height), list.selected)
                .min(choices.len().saturating_sub(height));
        }
        let width = rows_area.width as usize;
        let dim = Style::new().fg(Color::DarkGray);
        // What it is on the left, and when it's from at the right edge.
        let row = |mut left: Vec<Span<'static>>, name: &str, style: Style, right: String| {
            let used: usize = left.iter().map(Span::width).sum();
            let name = fit(name, width.saturating_sub(used + right.width() + 2));
            let pad = width.saturating_sub(used + name.width() + right.width());
            left.extend([
                Span::styled(name, style),
                Span::from(" ".repeat(pad)),
                Span::styled(right, dim),
            ]);
            Line::from(left)
        };
        let mut lines: Vec<Line> = choices
            .iter()
            .enumerate()
            .skip(list.scroll)
            .take(height)
            .map(|(i, choice)| {
                let line = match *choice {
                    Choice::Commit(i) => {
                        let commit = &self.commits[i];
                        let mut left =
                            vec![Span::from(format!("{} ", short(&commit.sha))).fg(Color::Yellow)];
                        if commit.parents.len() > 1 {
                            left.push(Span::from("merge ").fg(Color::Magenta));
                        }
                        let right = format!("{} · {}", fit(&commit.author, 20), ago(commit.time));
                        row(left, &commit.subject, Style::new(), right)
                    }
                    Choice::Branch(i) => {
                        // Only listed from the branches, so they're there.
                        let refs = self.refs.as_ref().unwrap();
                        let branch = &refs.branches[i];
                        let style = match () {
                            _ if branch.name == refs.current => Style::new().fg(Color::Green),
                            _ if branch.remote => Style::new().fg(Color::Gray),
                            _ => Style::new(),
                        };
                        let mark = if branch.name == refs.current {
                            "● "
                        } else {
                            "  "
                        };
                        let left = vec![Span::from(mark).fg(Color::Green)];
                        row(left, &branch.name, style, ago(branch.time))
                    }
                    Choice::Typed => {
                        let left = vec![Span::from("revision ").fg(Color::DarkGray)];
                        row(left, list.filter.trim(), Style::new(), String::new())
                    }
                    Choice::Older if self.loading => Line::styled("Reading…", dim),
                    Choice::Older => Line::styled("Older commits…", dim),
                };
                if i == list.selected {
                    line.style(
                        Style::new()
                            .bg(Color::Rgb(40, 60, 90))
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    line
                }
            })
            .collect();
        if choices.is_empty() {
            let note = match (&self.problem, list.pick) {
                (Some(problem), _) => problem,
                (None, Pick::Commit) if self.loading => "Reading the commits…",
                (None, Pick::Commit) => "No commits",
                (None, _) if self.refs.is_none() => "Reading the branches…",
                (None, _) => "No branches",
            };
            lines.push(Line::styled(note.to_string(), dim.italic()));
        }
        frame.render_widget(Paragraph::new(lines), rows_area);
    }
}

/// The bar as it's laid out, left to right.
struct Bar {
    area: Rect,
    spans: Vec<Span<'static>>,
    used: usize,
    presses: Vec<(Rect, Press)>,
}

impl Bar {
    fn text(&mut self, text: &str, style: Style) {
        self.used += text.width();
        self.spans.push(Span::styled(text.to_string(), style));
    }

    /// Something to press, with the key that does the same.
    fn field(&mut self, key: &str, text: &str, style: Style, press: Press) {
        let start = self.used;
        self.text(&format!(" {key} "), Style::new().fg(Color::DarkGray));
        self.text(text, style);
        self.text(" ", Style::new());
        let area = Rect::new(
            self.area.x.saturating_add(start as u16),
            self.area.y,
            (self.used - start) as u16,
            1,
        );
        self.presses.push((area.intersection(self.area), press));
    }
}

impl Viewer {
    fn open_list(&mut self, pick: Pick) {
        self.visual = None;
        self.history.open(pick, &self.target);
    }
}

impl App {
    /// Shows `target` in the open viewer, if it isn't what's there.
    fn diff_show(&mut self, target: Target) {
        if self.diff.as_mut().is_some_and(|v| v.show(target)) {
            self.reload_diff();
        }
    }

    /// The bar's three: the working tree, a commit, two branches.
    pub(super) fn diff_mode(&mut self, mode: Mode) {
        let Some(viewer) = &mut self.diff else {
            return;
        };
        // Pressed again, "Commits" opens its list.
        if mode == Mode::Commits
            && viewer.history.mode == mode
            && !viewer.history.commits.is_empty()
        {
            viewer.open_list(Pick::Commit);
            return;
        }
        viewer.history.enter(mode);
        match mode {
            Mode::Worktree => self.diff_show(Target::Worktree),
            Mode::Commits => {
                viewer.history.newest = true;
                viewer.open_list(Pick::Commit);
                self.reload_history();
            }
            Mode::Branches => {
                let (base, head) = (viewer.history.base.clone(), viewer.history.head.clone());
                self.reload_history();
                if !base.is_empty() {
                    self.diff_show(Target::Compare { base, head });
                }
            }
        }
    }

    /// `/diff commit <rev>`, and the commit picked from the list.
    pub(super) fn diff_commit(&mut self, rev: &str) {
        let Some(viewer) = &mut self.diff else {
            return;
        };
        let read = viewer.history.mode == Mode::Commits;
        viewer.history.enter(Mode::Commits);
        if !read {
            self.reload_history();
        }
        self.diff_show(Target::Commit(rev.to_string()));
    }

    /// `/diff branches <base> [head]`, and the two picked from the bar.
    pub(super) fn diff_compare(&mut self, base: &str, head: &str) {
        let Some(viewer) = &mut self.diff else {
            return;
        };
        let read = viewer.history.mode == Mode::Branches;
        viewer.history.enter(Mode::Branches);
        viewer.history.base = base.to_string();
        viewer.history.head = head.to_string();
        if !read {
            self.reload_history();
        }
        self.diff_show(Target::Compare {
            base: base.to_string(),
            head: head.to_string(),
        });
    }

    /// Reads the branches, and the commits when those are what's picked from, in the
    /// background. Nothing for the working tree, which picks from neither.
    pub(super) fn reload_history(&mut self) {
        let Some(viewer) = &self.diff else {
            return;
        };
        let mode = viewer.history.mode;
        if mode == Mode::Worktree {
            return;
        }
        let dir = self.workspace.cwd.clone();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = history::refs(&dir).map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppEvent::DiffRefs(result));
        });
        if mode == Mode::Commits {
            self.load_log(false);
        }
    }

    /// Reads the branch's commits: those before the ones read (`older`), or all of them again.
    fn load_log(&mut self, older: bool) {
        let Some(viewer) = &mut self.diff else {
            return;
        };
        let history = &mut viewer.history;
        history.asked += 1;
        history.loading = true;
        let (skip, limit) = if older {
            (history.commits.len(), PAGE)
        } else {
            (0, history.commits.len().max(PAGE))
        };
        let (asked, branch) = (history.asked, history.branch.clone());
        let dir = self.workspace.cwd.clone();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = history::log(&dir, &branch, skip, limit).map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppEvent::DiffLog(asked, skip, result));
        });
    }

    pub(in crate::app) fn on_diff_refs(&mut self, result: Result<Refs, String>) {
        let Some(viewer) = &mut self.diff else {
            return;
        };
        let history = &mut viewer.history;
        match result {
            Ok(refs) => {
                if history.base.is_empty() {
                    (history.base, history.head) = refs.compared();
                }
                history.refs = Some(refs);
                if history.mode != Mode::Branches {
                    return;
                }
                if history.base.is_empty() {
                    history.problem = Some("Nothing is committed here yet".into());
                    return;
                }
                let (base, head) = (history.base.clone(), history.head.clone());
                self.diff_show(Target::Compare { base, head });
            }
            Err(error) if history.mode != Mode::Worktree => history.problem = Some(error),
            Err(_) => {}
        }
    }

    pub(in crate::app) fn on_diff_log(
        &mut self,
        asked: u64,
        skip: usize,
        result: Result<Log, String>,
    ) {
        let Some(viewer) = &mut self.diff else {
            return;
        };
        let history = &mut viewer.history;
        if asked != history.asked {
            return;
        }
        history.loading = false;
        match result {
            Ok(log) => {
                if let Some(sha) = history.on_log(skip, log)
                    && history.mode == Mode::Commits
                {
                    self.diff_show(Target::Commit(sha));
                }
            }
            Err(error) if history.mode == Mode::Commits => history.problem = Some(error),
            Err(_) => {}
        }
    }

    /// The commit before the one shown (`older`) or after it.
    fn diff_step(&mut self, older: bool) {
        let Some(viewer) = &mut self.diff else {
            return;
        };
        let history = &mut viewer.history;
        let next = match (history.at(&viewer.target), older) {
            (Some(at), true) => at + 1,
            (Some(0), false) => return,
            (Some(at), false) => at - 1,
            // One that was typed isn't among them: the newest is where they start.
            (None, _) => 0,
        };
        if let Some(commit) = history.commits.get(next) {
            let sha = commit.sha.clone();
            self.diff_show(Target::Commit(sha));
        } else if history.more && !history.loading {
            history.stepping = true;
            self.load_log(true);
        }
    }

    /// Keys of the bar; false for one that isn't.
    pub(super) fn on_diff_bar_key(&mut self, code: KeyCode) -> bool {
        let Some(viewer) = &mut self.diff else {
            return false;
        };
        match (viewer.history.mode, code) {
            (_, KeyCode::Char('1')) => self.diff_mode(Mode::Worktree),
            (_, KeyCode::Char('2')) => self.diff_mode(Mode::Commits),
            (_, KeyCode::Char('3')) => self.diff_mode(Mode::Branches),
            (Mode::Commits, KeyCode::Char('b')) => viewer.open_list(Pick::Branch),
            (Mode::Commits, KeyCode::Char('c')) => viewer.open_list(Pick::Commit),
            (Mode::Commits, KeyCode::Char('J')) => self.diff_step(true),
            (Mode::Commits, KeyCode::Char('K')) => self.diff_step(false),
            (Mode::Branches, KeyCode::Char('b')) => viewer.open_list(Pick::Base),
            (Mode::Branches, KeyCode::Char('c')) => viewer.open_list(Pick::Head),
            (Mode::Branches, KeyCode::Char('s')) => self.diff_swap(),
            _ => return false,
        }
        true
    }

    fn diff_swap(&mut self) {
        let Some(viewer) = &self.diff else {
            return;
        };
        let (base, head) = (viewer.history.base.clone(), viewer.history.head.clone());
        if !base.is_empty() {
            self.diff_compare(&head, &base);
        }
    }

    pub(super) fn on_diff_list_key(&mut self, key: KeyEvent, ctrl: bool) {
        let Some(history) = self.diff.as_mut().map(|v| &mut v.history) else {
            return;
        };
        let page = (history.rows_area.height as isize - 1).max(1);
        let Some(list) = &mut history.list else {
            return;
        };
        match key.code {
            KeyCode::Esc => history.close(),
            KeyCode::Char('c') if ctrl => history.close(),
            KeyCode::Enter => self.choose_from_diff_list(),
            KeyCode::Up => self.move_diff_list(-1),
            KeyCode::Down => self.move_diff_list(1),
            KeyCode::Char('p') if ctrl => self.move_diff_list(-1),
            KeyCode::Char('n') if ctrl => self.move_diff_list(1),
            KeyCode::PageUp => self.move_diff_list(-page),
            KeyCode::PageDown => self.move_diff_list(page),
            KeyCode::Home => self.move_diff_list(isize::MIN),
            KeyCode::End => self.move_diff_list(isize::MAX),
            KeyCode::Backspace => {
                list.filter.pop();
                list.selected = 0;
            }
            KeyCode::Char('u') if ctrl => {
                list.filter.clear();
                list.selected = 0;
            }
            KeyCode::Char(c) if !ctrl => {
                list.filter.push(c);
                list.selected = 0;
            }
            _ => {}
        }
    }

    /// Text pasted while a list is open goes in its filter; false when none is.
    pub(in crate::app) fn on_diff_paste(&mut self, text: &str) -> bool {
        if !self.diff_open {
            return false;
        }
        let Some(list) = self.diff.as_mut().and_then(|v| v.history.list.as_mut()) else {
            return false;
        };
        list.filter.push_str(text.replace('\n', " ").trim());
        list.selected = 0;
        true
    }

    /// Moves in the open list. Coming to the end of the commits reads the ones before them.
    fn move_diff_list(&mut self, by: isize) {
        let Some(history) = self.diff.as_mut().map(|v| &mut v.history) else {
            return;
        };
        let choices = history.choices();
        let Some(list) = &mut history.list else {
            return;
        };
        list.selected = list
            .selected
            .saturating_add_signed(by)
            .min(choices.len().saturating_sub(1));
        if by > 0 && choices.get(list.selected) == Some(&Choice::Older) && !history.loading {
            self.load_log(true);
        }
    }

    fn choose_from_diff_list(&mut self) {
        let Some(history) = self.diff.as_mut().map(|v| &mut v.history) else {
            return;
        };
        let Some(list) = &history.list else {
            return;
        };
        let pick = list.pick;
        let name = match history.choices().get(list.selected) {
            Some(Choice::Commit(i)) => history.commits[*i].sha.clone(),
            Some(Choice::Branch(i)) => match &history.refs {
                Some(refs) => refs.branches[*i].name.clone(),
                None => return,
            },
            Some(Choice::Typed) => list.filter.trim().to_string(),
            Some(Choice::Older) => {
                if !history.loading {
                    self.load_log(true);
                }
                return;
            }
            None => return,
        };
        match pick {
            Pick::Commit => self.diff_commit(&name),
            Pick::Branch => {
                let current = history.refs.as_ref().is_some_and(|r| r.current == name);
                history.enter(Mode::Commits);
                history.branch = if current { String::new() } else { name };
                history.commits.clear();
                history.more = false;
                history.newest = true;
                self.load_log(false);
            }
            Pick::Base => {
                let head = history.head.clone();
                self.diff_compare(&name, &head);
            }
            Pick::Head => {
                let base = history.base.clone();
                self.diff_compare(&base, &name);
            }
        }
    }

    /// The mouse on the bar or the open list; false when it's for the panes.
    pub(super) fn on_diff_bar_mouse(&mut self, mouse: MouseEvent) -> bool {
        let Some(viewer) = &mut self.diff else {
            return false;
        };
        let at = Position::new(mouse.column, mouse.row);
        let pressed = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        let press = viewer
            .history
            .presses
            .iter()
            .find(|(area, _)| pressed && area.contains(at))
            .map(|(_, press)| *press);
        if let Some(press) = press {
            match press {
                Press::Mode(mode) => self.diff_mode(mode),
                Press::Open(pick) => viewer.open_list(pick),
                Press::Swap => self.diff_swap(),
            }
            return true;
        }
        let rows_area = viewer.history.rows_area;
        let Some(list) = &mut viewer.history.list else {
            return false;
        };
        match mouse.kind {
            MouseEventKind::ScrollUp => self.move_diff_list(-(WHEEL_LINES as isize)),
            MouseEventKind::ScrollDown => self.move_diff_list(WHEEL_LINES as isize),
            _ if pressed && rows_area.contains(at) => {
                let row = list.scroll + (mouse.row - rows_area.y) as usize;
                list.selected = row;
                self.choose_from_diff_list();
            }
            // A press outside the list shuts it.
            _ if pressed => viewer.history.close(),
            _ => {}
        }
        true
    }
}
