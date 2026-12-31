//! Completing a `/command` in the prompt: the rest of it in grey after the cursor, and the
//! commands that match in a list over the prompt.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState};
use unicode_width::UnicodeWidthStr;

use super::App;
use super::help::COMMANDS;
use super::view::truncate_chars;

/// The most rows of the list shown at once; the rest scroll.
const MENU_ROWS: usize = 8;

/// Whether the list is up, and the row picked in it.
#[derive(Default)]
pub(super) struct SlashMenu {
    open: bool,
    /// The row ↑/↓ went to, if they were used since the last edit.
    picked: Option<usize>,
}

impl SlashMenu {
    /// The prompt was edited: what matches is offered afresh.
    pub(super) fn edited(&mut self) {
        *self = Self {
            open: true,
            picked: None,
        };
    }

    pub(super) fn close(&mut self) {
        *self = Self::default();
    }
}

/// A command, from the lines `/help` has for it.
struct Command {
    name: &'static str,
    /// What it takes, as `/help` writes it.
    args: &'static str,
    desc: &'static str,
    /// Whether it does something with nothing after it.
    alone: bool,
}

/// One row of the list.
#[derive(Debug)]
pub(super) struct Choice {
    /// The command, or what it can take.
    pub(super) name: String,
    args: &'static str,
    desc: &'static str,
    /// The whole prompt once it's chosen.
    fill: String,
    /// Whether that can be sent as it is.
    run: bool,
}

/// `/help`'s commands, one of each: it has a line for each way to use some of them, and
/// two on one line.
fn commands() -> Vec<Command> {
    let mut commands: Vec<Command> = Vec::new();
    for (usage, desc) in COMMANDS {
        for usage in usage.split(", ") {
            let (name, args) = usage.split_once(' ').unwrap_or((usage, ""));
            let alone = !args.starts_with('<');
            match commands.iter_mut().find(|c| c.name == name) {
                Some(command) => {
                    command.alone |= alone;
                    if command.args.is_empty() {
                        command.args = args;
                    }
                }
                None => commands.push(Command {
                    name,
                    args,
                    desc,
                    alone,
                }),
            }
        }
    }
    commands
}

/// What a command takes, where it's one of a few things: each with what it does.
fn values(name: &str) -> &'static [(&'static str, &'static str)] {
    match name {
        "/effort" => &tamale_core::wire::EFFORTS,
        "/thinking" | "/verbose" | "/mouse" | "/vim" => &[("on", ""), ("off", "")],
        "/permissions" => &[
            ("read-only", "Nothing that changes anything runs"),
            ("ask", "Asks before edits and commands"),
            ("accept-edits", "Edits run; commands are asked about"),
            ("auto", "Nothing is asked about"),
        ],
        "/goal" => &[
            ("pause", "Stop working toward it for now"),
            ("resume", "Pick it up again"),
            ("clear", "Drop it"),
        ],
        "/prompt" => &[
            ("+", "Two lines taller"),
            ("-", "Two lines shorter"),
            ("reset", "Back to the default"),
        ],
        "/add-dir" => &[("list", "List what's in scope")],
        "/diff" => &[
            ("commits", "One commit at a time, picked from a branch's"),
            ("branches", "What one branch has that another hasn't"),
            ("--staged", "Only what's staged"),
        ],
        "/copy" => &[("all", "The whole conversation")],
        "/backend" => &[
            ("api", "The Anthropic API"),
            ("claude-code", "A Claude Code sign-in"),
            ("codex", "A Codex sign-in"),
            ("antigravity", "An Antigravity sign-in"),
        ],
        "/chef" => &[
            ("on", "Go to the chef"),
            ("off", "Stop it, wherever it runs"),
        ],
        "/browser" => &[("off", "Stop serving the browser tab")],
        "/web" => &[
            ("local", "Only on this machine"),
            ("off", "Stop serving the web UI"),
        ],
        "/remote" => &[("off", "Disconnect from the hub")],
        _ => &[],
    }
}

impl App {
    /// What completes the prompt, best first: commands while it's one word, then what the
    /// command can take. Nothing while the list is closed or the cursor isn't at the end.
    pub(super) fn slash_choices(&self) -> Vec<Choice> {
        if !self.slash.open
            || !self.input.starts_with('/')
            || self.input.contains('\n')
            || self.cursor != self.input.len()
            || self.tab_focus.is_some()
            || self.vim.as_ref().is_some_and(|vim| !vim.inserting())
        {
            return Vec::new();
        }
        match self.input.split_once(' ') {
            None => self.matching_commands(&self.input),
            Some((name, typed)) => self.matching_values(name, typed.trim_start()),
        }
    }

    fn matching_commands(&self, typed: &str) -> Vec<Choice> {
        let mut found = commands();
        // A verdict is a dev's to give.
        found.retain(|c| self.is_dev() || !matches!(c.name, "/go" | "/nogo"));
        if found.iter().any(|c| c.name.starts_with(typed)) {
            found.retain(|c| c.name.starts_with(typed));
        } else {
            found.retain(|c| c.name.contains(&typed[1..]));
        }
        // The one typed whole comes first, so Enter runs it: `/go`, not `/goal`.
        found.sort_by_key(|c| c.name != typed);
        found
            .into_iter()
            .map(|c| Choice {
                name: c.name.to_string(),
                args: c.args,
                desc: c.desc,
                fill: c.name.to_string(),
                run: c.alone,
            })
            .collect()
    }

    fn matching_values(&self, name: &str, typed: &str) -> Vec<Choice> {
        let typed = typed.to_lowercase();
        let choice = |value: &str, desc| Choice {
            name: value.to_string(),
            args: "",
            desc,
            fill: format!("{name} {value}"),
            run: true,
        };
        if name == "/rm-dir" {
            // A directory is known by any part of its path.
            return self
                .workspace
                .additional_dirs
                .iter()
                .map(|dir| dir.display().to_string())
                .filter(|dir| dir.to_lowercase().contains(&typed))
                .map(|dir| choice(&dir, "Take it out of the scope"))
                .collect();
        }
        values(name)
            .iter()
            .filter(|(value, _)| value.starts_with(&typed))
            .map(|(value, desc)| choice(value, desc))
            .collect()
    }

    /// The row that's lit. The first command is until another is picked; what a command
    /// takes has to be picked, as `/goal` and others take anything you type.
    fn slash_row(&self, choices: &[Choice]) -> Option<usize> {
        let first = (!self.input.contains(' ')).then_some(0);
        let last = choices.len().checked_sub(1)?;
        self.slash.picked.or(first).map(|row| row.min(last))
    }

    /// The grey text after the cursor: the rest of what Tab would fill in, and what the
    /// command takes.
    pub(super) fn slash_ghost(&self) -> Option<String> {
        let choices = self.slash_choices();
        let row = self.slash_row(&choices);
        if row.is_none() && self.input.ends_with(' ') {
            // Nothing typed for the command yet: what it takes.
            let name = self.input.trim_end();
            let usage = commands().into_iter().find(|c| c.name == name)?;
            let open = self.slash.open && self.cursor == self.input.len();
            return (open && self.tab_focus.is_none() && !usage.args.is_empty())
                .then(|| usage.args.to_string());
        }
        let choice = choices.get(row.unwrap_or(0))?;
        let mut ghost = match choice.fill.get(..self.input.len()) {
            Some(start) if start.eq_ignore_ascii_case(&self.input) => {
                choice.fill[self.input.len()..].to_string()
            }
            // Found by another part of its name.
            _ => format!(" → {}", choice.name),
        };
        if !choice.args.is_empty() {
            ghost.push(' ');
            ghost.push_str(choice.args);
        }
        (!ghost.is_empty()).then_some(ghost)
    }

    /// Gives the key to the list, if it's up: whether that was all there was to do.
    pub(super) fn on_slash_key(&mut self, key: KeyEvent) -> bool {
        if !key.modifiers.is_empty() {
            return false;
        }
        let choices = self.slash_choices();
        if choices.is_empty() {
            return false;
        }
        let row = self.slash_row(&choices);
        let last = choices.len() - 1;
        match key.code {
            KeyCode::Down => {
                self.slash.picked = Some(row.map_or(0, |r| if r == last { 0 } else { r + 1 }));
            }
            KeyCode::Up => {
                self.slash.picked = Some(match row {
                    None | Some(0) => last,
                    Some(r) => r - 1,
                });
            }
            // With nothing typed or picked, the grey text isn't a value: pick the first.
            KeyCode::Tab if row.is_none() && self.input.ends_with(' ') => {
                self.slash.picked = Some(0);
            }
            KeyCode::Tab | KeyCode::Right | KeyCode::End => {
                let choice = &choices[row.unwrap_or(0)];
                self.input = choice.fill.clone();
                if !choice.args.is_empty() {
                    self.input.push(' ');
                }
                self.cursor = self.input.len();
                self.slash.edited();
            }
            KeyCode::Enter => {
                let Some(row) = row else {
                    return false;
                };
                let choice = &choices[row];
                // A command typed whole runs as it is, whatever more it could take.
                let send = choice.run || choice.fill == self.input;
                self.input = choice.fill.clone();
                if !send {
                    self.input.push(' ');
                }
                self.cursor = self.input.len();
                self.slash.edited();
                return !send;
            }
            // In vim mode Esc is Normal mode's, which closes the list too.
            KeyCode::Esc if self.vim.is_none() => self.slash.close(),
            _ => return false,
        }
        true
    }

    /// Draws the list over what's above the prompt, which is at `input`.
    pub(super) fn draw_slash_menu(&self, frame: &mut Frame, input: Rect) {
        let choices = self.slash_choices();
        let height = (choices.len().min(MENU_ROWS) as u16 + 2).min(input.y);
        if choices.is_empty() || height < 3 {
            return;
        }
        let area = Rect {
            y: input.y - height,
            height,
            ..input
        };
        let label = |c: &Choice| match c.args {
            "" => c.name.clone(),
            args => format!("{} {args}", c.name),
        };
        let width = choices.iter().map(|c| label(c).width()).max().unwrap_or(0);
        // The borders, the mark of the row that's lit, and the gap between the columns.
        let room = (area.width as usize).saturating_sub(width + 6);
        let items = choices.iter().map(|c| {
            let pad = width - label(c).width();
            let args = match c.args {
                "" => String::new(),
                args => format!(" {args}"),
            };
            ListItem::new(Line::from(vec![
                Span::from(c.name.clone()),
                Span::from(format!("{args}{}  ", " ".repeat(pad))).fg(Color::DarkGray),
                Span::from(truncate_chars(c.desc, room.saturating_sub(1))).fg(Color::DarkGray),
            ]))
        });
        let list = List::new(items)
            .block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(Color::DarkGray)),
            )
            .highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black))
            .highlight_symbol("› ")
            .highlight_spacing(ratatui::widgets::HighlightSpacing::Always);
        let mut state = ListState::default().with_selected(self.slash_row(&choices));
        frame.render_widget(Clear, area);
        frame.render_stateful_widget(list, area, &mut state);
    }
}
