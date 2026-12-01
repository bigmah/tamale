//! `/mcp`: the Claude Code login's MCP servers, whether each connects, and turning each on
//! or off for tamale's runs (saved to `backend.mcp.claude` in your settings file).

use crossterm::event::{KeyCode, KeyEvent};
use futures::FutureExt;
use futures::future::BoxFuture;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Wrap};
use serde_json::{Value, json};

use super::view::tilde;
use super::{App, AppEvent, SPINNER};
use crate::backend::Backend;
use crate::backend::claude_code::McpServer;
use crate::session::Entry;

pub(super) struct Picker {
    selected: usize,
}

/// What `/mcp` knows across openings: the last connection check and its outcome.
#[derive(Default)]
pub(super) struct Mcp {
    /// `claude mcp list`'s statuses, once checked.
    pub(super) health: Option<Vec<(String, String)>>,
    /// Why the last check gave no statuses.
    pub(super) problem: Option<String>,
    pub(super) checking: bool,
    /// What the last toggle did, or why it couldn't.
    pub(super) note: Option<Result<String, String>>,
}

impl App {
    pub(super) fn mcp_command(&mut self) {
        if !matches!(self.backend, Backend::ClaudeCode(_)) {
            self.entries.push(Entry::Info(self.mcp_unavailable()));
            return;
        }
        self.mcp_picker = Some(Picker { selected: 0 });
        self.mcp.note = None;
        self.check_mcp();
    }

    /// Why there's no picker: only Claude Code runs MCP servers for tamale.
    fn mcp_unavailable(&self) -> String {
        let listed = &self.settings.backend.mcp.claude;
        let note = match listed.is_empty() {
            true => String::new(),
            false => format!(" (backend.mcp.claude lists {})", listed.join(", ")),
        };
        format!(
            "Only the claude-code backend uses MCP servers, and this is {}{note}. /backend switches.",
            self.backend.label()
        )
    }

    /// Starts `claude mcp list`, which connects to every server; the rows show what's known
    /// meanwhile.
    fn check_mcp(&mut self) {
        let Backend::ClaudeCode(cc) = &self.backend else {
            return;
        };
        if self.mcp.checking {
            return;
        }
        self.mcp.checking = true;
        let (cc, cwd, tx) = (cc.clone(), self.workspace.cwd.clone(), self.tx.clone());
        tokio::spawn(async move {
            let _ = tx.send(AppEvent::McpHealth(cc.mcp_health(&cwd).await));
        });
    }

    pub(super) fn on_mcp_health(&mut self, result: Result<Vec<(String, String)>, String>) {
        self.mcp.checking = false;
        match result {
            Ok(health) => {
                self.mcp.health = Some(health);
                self.mcp.problem = None;
            }
            Err(problem) => self.mcp.problem = Some(problem),
        }
    }

    pub(super) fn mcp_rows(&self) -> Vec<McpServer> {
        match &self.backend {
            Backend::ClaudeCode(cc) => cc.mcp_rows(&self.workspace.cwd, self.mcp.health.as_deref()),
            _ => Vec::new(),
        }
    }

    pub(super) fn mcp_checking(&self) -> bool {
        self.mcp.checking
    }

    /// Turns `name` on or off for tamale's runs, saving the list to your settings file so it
    /// lasts, and using it from the next turn on.
    pub(super) fn toggle_mcp(&mut self, name: &str) -> Result<String, String> {
        if !matches!(self.backend, Backend::ClaudeCode(_)) {
            return Err(self.mcp_unavailable());
        }
        let row = self.mcp_rows().into_iter().find(|row| row.name == name);
        match row {
            None => return Err(format!("This login has no MCP server called {name}.")),
            Some(row) if !row.toggleable() => {
                return Err(format!(
                    "{name} is loaded only by Claude Code itself (a claude.ai connector or the \
repository's .mcp.json), so tamale can't use it."
                ));
            }
            Some(_) => {}
        }
        let mut list = self.settings.backend.mcp.claude.clone();
        let on = !list.iter().any(|s| s == name);
        if on {
            list.push(name.to_string());
        } else {
            list.retain(|s| s != name);
        }
        let path = self
            .config_file
            .clone()
            .ok_or("HOME isn't set, so there's no settings file to save to.")?;
        crate::config::save_mcp_claude(&path, &list)
            .map_err(|e| format!("Couldn't save: {e:#}"))?;
        self.use_mcp_servers(list);
        Ok(format!(
            "{name} is {} for tamale's runs (saved to {}).",
            if on { "on" } else { "off" },
            tilde(&path)
        ))
    }

    /// Gives every Claude Code login the new list, so the next turn on any of them uses it.
    fn use_mcp_servers(&mut self, list: Vec<String>) {
        for login in std::iter::once(&mut self.backend).chain(self.logins.iter_mut()) {
            if let Backend::ClaudeCode(cc) = login {
                cc.mcp_servers = list.clone();
            }
        }
        self.settings.backend.mcp.claude = list;
    }

    pub(super) fn on_mcp_picker_key(&mut self, key: KeyEvent, ctrl: bool) {
        let rows = self.mcp_rows();
        let Some(picker) = &mut self.mcp_picker else {
            return;
        };
        let last = rows.len().saturating_sub(1);
        let selected = picker.selected.min(last);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mcp_picker = None,
            KeyCode::Char('c') if ctrl => self.mcp_picker = None,
            KeyCode::Up | KeyCode::Char('k') => picker.selected = selected.saturating_sub(1),
            KeyCode::Char('p') if ctrl => picker.selected = selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => picker.selected = (selected + 1).min(last),
            KeyCode::Char('n') if ctrl => picker.selected = (selected + 1).min(last),
            KeyCode::Home | KeyCode::Char('g') => picker.selected = 0,
            KeyCode::End | KeyCode::Char('G') => picker.selected = last,
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(row) = rows.get(selected) {
                    self.mcp.note = Some(self.toggle_mcp(&row.name));
                }
            }
            _ => {}
        }
    }

    pub(super) fn scroll_mcp_picker(&mut self, up: bool) {
        let last = self.mcp_rows().len().saturating_sub(1);
        if let Some(picker) = &mut self.mcp_picker {
            picker.selected = if up {
                picker.selected.saturating_sub(1)
            } else {
                (picker.selected + 1).min(last)
            };
        }
    }

    pub(super) fn draw_mcp_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = &self.mcp_picker else {
            return;
        };
        let rows = self.mcp_rows();
        let name_width = rows
            .iter()
            .map(|r| r.name.chars().count())
            .max()
            .unwrap_or(0);
        let items: Vec<ListItem> = rows
            .iter()
            .map(|row| ListItem::new(self.mcp_line(row, name_width)))
            .collect();
        let footer = self.mcp_footer();
        let width = (items.iter().map(ListItem::width).max().unwrap_or(0) + 6)
            .max(
                footer
                    .iter()
                    .map(|l| l.width() + 4)
                    .max()
                    .unwrap_or(0)
                    .min(90),
            )
            .max(60) as u16;
        // Lines wrap at the popup's inside, which is narrower on a narrow screen.
        let inside = width.min(area.width).saturating_sub(2).max(1) as usize;
        let footer_height: u16 = footer
            .iter()
            .map(|line| line.width().max(1).div_ceil(inside) as u16)
            .sum();
        let list_height = rows.len().max(1) as u16;
        let popup = area.centered(
            Constraint::Max(width),
            Constraint::Length(list_height + footer_height + 2),
        );
        let login = match &self.backend {
            Backend::ClaudeCode(cc) => cc.label_with_account(),
            other => other.label(),
        };
        let title = match self.mcp.checking {
            true => format!(
                " MCP servers · {login} {} checking… ",
                SPINNER[self.tick % SPINNER.len()]
            ),
            false => format!(" MCP servers · {login} "),
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Cyan))
            .title(title.bold())
            .title_bottom(
                Line::from(" ↑/↓ move · space toggle for tamale · esc close ").right_aligned(),
            );
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        let [list_area, footer_area] = Layout::vertical([
            Constraint::Length(list_height),
            Constraint::Length(footer_height),
        ])
        .areas(inner);
        if rows.is_empty() {
            let empty = "  No MCP servers. Add one with `claude mcp add`, then turn it on here.";
            frame.render_widget(Paragraph::new(empty.fg(Color::DarkGray)), list_area);
        } else {
            let list = List::new(items)
                .highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black))
                .highlight_symbol("› ");
            let selected = picker.selected.min(rows.len() - 1);
            let mut state = ListState::default().with_selected(Some(selected));
            frame.render_stateful_widget(list, list_area, &mut state);
        }
        frame.render_widget(
            Paragraph::new(footer).wrap(Wrap { trim: false }),
            footer_area,
        );
    }

    /// `◉ slack  local  ✔ Connected`: on or off for tamale, where the login has it, and
    /// whether it connects.
    fn mcp_line(&self, row: &McpServer, name_width: usize) -> Line<'static> {
        let (mark, mark_color) = match (row.toggleable(), row.used) {
            (true, true) => ("◉ ", Color::Green),
            (true, false) => ("○ ", Color::DarkGray),
            (false, _) => ("  ", Color::DarkGray),
        };
        let name = format!("{:<name_width$}  ", row.name);
        let mut spans = vec![
            Span::from(mark).fg(mark_color),
            if row.toggleable() {
                Span::from(name).bold()
            } else {
                Span::from(name).fg(Color::DarkGray)
            },
            Span::from(format!("{:<6} ", row.scope.unwrap_or(""))).fg(Color::DarkGray),
        ];
        let (status, color) = match (&row.status, row.scope) {
            (_, None) if row.used => ("not added to this login".to_string(), Color::Red),
            (Some(status), _) => (status.clone(), status_color(status)),
            (None, _) if self.mcp.checking => ("checking…".to_string(), Color::DarkGray),
            (None, _) => ("status unknown".to_string(), Color::DarkGray),
        };
        spans.push(Span::from(status).fg(color));
        if !row.toggleable() {
            spans.push(Span::from(" · Claude Code only").fg(Color::DarkGray));
        }
        Line::from(spans)
    }

    /// The last toggle's outcome, and why statuses are missing, under the list.
    fn mcp_footer(&self) -> Vec<Line<'static>> {
        let mut lines = vec![Line::from("")];
        match &self.mcp.note {
            Some(Ok(note)) => lines.push(Line::from(format!(" {note}")).fg(Color::Green)),
            Some(Err(note)) => lines.push(Line::from(format!(" {note}")).fg(Color::Red)),
            None => lines.push(
                Line::from(" ◉ tamale's runs load it · tamale asks before each call")
                    .fg(Color::DarkGray),
            ),
        }
        if let Some(problem) = &self.mcp.problem {
            lines.push(Line::from(format!(" {problem}")).fg(Color::Yellow));
        }
        lines
    }

    /// `/mcp` for the web UI: the rows now and, when `open`ing or nothing has been checked,
    /// a second reply once `claude mcp list` has. `toggle` turns a server on or off first.
    pub fn web_mcp(
        &mut self,
        seq: u64,
        toggle: Option<String>,
    ) -> (Value, Option<BoxFuture<'static, Value>>) {
        let note = toggle.map(|name| self.toggle_mcp(&name));
        let Backend::ClaudeCode(cc) = &self.backend else {
            let reply = json!({ "t": "mcp", "seq": seq, "available": false,
                "note": self.mcp_unavailable() });
            return (reply, None);
        };
        let login = cc.label_with_account();
        let (ok, error) = match note {
            Some(Ok(note)) => (Some(note), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        let check = ok.is_none() && error.is_none();
        let reply = move |servers: &[McpServer], checking: bool, problem: Option<&String>| {
            json!({
                "t": "mcp", "seq": seq, "available": true, "login": login,
                "servers": servers, "checking": checking, "problem": problem,
                "note": ok, "error": error,
            })
        };
        let now = reply.clone()(&self.mcp_rows(), check, self.mcp.problem.as_ref());
        if !check {
            return (now, None);
        }
        let (cc, cwd, tx) = (cc.clone(), self.workspace.cwd.clone(), self.tx.clone());
        let later = async move {
            let health = cc.mcp_health(&cwd).await;
            let (rows, problem) = match &health {
                Ok(health) => (cc.mcp_rows(&cwd, Some(health)), None),
                Err(problem) => (cc.mcp_rows(&cwd, None), Some(problem.clone())),
            };
            let _ = tx.send(AppEvent::McpHealth(health));
            reply(&rows, false, problem.as_ref())
        };
        (now, Some(later.boxed()))
    }
}

fn status_color(status: &str) -> Color {
    if status.starts_with('✔') || status.starts_with('✓') {
        Color::Green
    } else if status.starts_with('✘') || status.starts_with('✗') {
        Color::Red
    } else {
        Color::Yellow
    }
}
