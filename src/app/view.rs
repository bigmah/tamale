use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Margin, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
    ScrollbarOrientation, ScrollbarState, Wrap,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::activity;
use super::backends::Choice;
use super::help::help_lines;
use super::markdown;
use super::{
    App, EFFORT_CHOICES, FooterTab, QUIET_SUMMARY_CHARS, QUIET_TOOL_CALLS, SPINNER,
    TOOL_PREVIEW_LINES, effort_label,
};
use crate::backend;
use crate::permissions;
use crate::session;
use crate::session::Entry;

impl App {
    pub fn draw(&mut self, frame: &mut Frame) {
        #[cfg(unix)]
        if self.remote_view.is_some() {
            self.draw_remote_view(frame);
            if self.artifact_open() && !self.remote_asks() {
                self.draw_artifact(frame);
            }
            return;
        }
        let area = frame.area();
        let input_width = area.width.saturating_sub(2 + self.input_gutter()).max(1) as usize;
        let (rows, cursor) = wrap_input(&self.input, self.cursor, input_width);
        let input_height = self.input_height(rows.len(), area.height);
        let queued = self.queued_messages();
        let queued_height = queued.len().min(MAX_QUEUED_LINES) as u16;
        let goal_height = self.goal.is_some() as u16;
        let dev_height = self.dev_line_height();

        let [
            chat_area,
            dev_area,
            goal_area,
            queued_area,
            input_area,
            status_area,
        ] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(dev_height),
            Constraint::Length(goal_height),
            Constraint::Length(queued_height),
            Constraint::Length(input_height),
            Constraint::Length(2),
        ])
        .areas(area);

        // A chef keeps its kitchen beside the chat, and welcomes you above it. A factory
        // does the same with its board.
        let (chat_area, kitchen_area) = self.chef_panel_split(chat_area, area.width);
        let (chat_area, board_area) = self.factory_panel_split(chat_area, area.width);
        let banner = self
            .chef_banner_height(chat_area)
            .max(self.factory_banner_height(chat_area))
            .max(self.prs_banner_height(chat_area));
        let [banner_area, transcript_area] =
            Layout::vertical([Constraint::Length(banner), Constraint::Min(1)]).areas(chat_area);
        if banner > 0 && self.is_factory() {
            self.draw_factory_banner(frame, banner_area);
        } else if banner > 0 && self.is_prs() {
            self.draw_prs_banner(frame, banner_area);
        } else if banner > 0 {
            self.draw_chef_banner(frame, banner_area);
        }
        self.draw_chat(frame, transcript_area);
        if let Some(kitchen_area) = kitchen_area {
            self.draw_kitchen(frame, kitchen_area);
        }
        if let Some(board_area) = board_area {
            match self.is_prs() {
                true => self.draw_inbox(frame, board_area),
                false => self.draw_board(frame, board_area),
            }
        }
        self.draw_dev_line(frame, dev_area);
        self.draw_goal(frame, goal_area);
        draw_queued(frame, queued_area, &queued);
        self.draw_input(frame, input_area, rows, cursor);
        self.draw_status(frame, status_area);
        if self.approval.is_none() && self.question.is_none() {
            self.draw_slash_menu(frame, input_area);
        }
        if self.help_scroll.is_some() {
            self.draw_help(frame, chat_area);
        }
        if self.picker.is_some() {
            self.draw_picker(frame, chat_area);
        }
        if self.effort_picker.is_some() {
            self.draw_effort_picker(frame, chat_area);
        }
        if self.backend_picker.is_some() {
            self.draw_backend_picker(frame, chat_area);
        }
        if self.mcp_picker.is_some() {
            self.draw_mcp_picker(frame, chat_area);
        }
        #[cfg(unix)]
        if self.sessions_picker.is_some() {
            self.draw_sessions_picker(frame, chat_area);
        }
        if self.resume_picker.is_some() {
            self.draw_resume_picker(frame, chat_area);
        }
        if self.rewind_picker.is_some() {
            self.draw_rewind_picker(frame, chat_area);
        }
        if self.dir_browser.is_some() {
            self.draw_dir_browser(frame, chat_area);
        }
        if self.diff_open {
            self.draw_diff(frame);
        }
        if self.artifact_open() {
            self.draw_artifact(frame);
        }
        if self.approval.is_some() {
            self.draw_approval(frame, chat_area);
        }
        if self.question.is_some() {
            self.draw_question(frame, chat_area);
        }
    }

    fn draw_resume_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = &self.resume_picker else {
            return;
        };
        let popup = area.centered(Constraint::Percentage(80), Constraint::Max(20));
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Cyan))
            .title(" Resume session ".bold())
            .title_bottom(
                Line::from(" type to filter · ↑/↓ move · enter resume · esc cancel ")
                    .right_aligned(),
            );
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);

        let [filter_area, list_area] =
            Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inner);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::from(" Filter: ").fg(Color::DarkGray),
                Span::from(picker.filter.as_str()),
            ])),
            filter_area,
        );
        frame.set_cursor_position(Position::new(
            filter_area.x + 9 + picker.filter.width() as u16,
            filter_area.y,
        ));

        let sessions = picker.filtered();
        if sessions.is_empty() {
            frame.render_widget(
                Paragraph::new(" No matching sessions".fg(Color::DarkGray)),
                list_area,
            );
            return;
        }
        let ages: Vec<String> = sessions.iter().map(|m| session::ago(m.updated)).collect();
        let age_width = ages.iter().map(|a| a.width()).max().unwrap_or(0);
        let items: Vec<ListItem> = sessions
            .iter()
            .zip(&ages)
            .map(|(m, age)| {
                let s = if m.prompts == 1 { "" } else { "s" };
                ListItem::new(Line::from(vec![
                    Span::from(format!("{age:>age_width$}  ")).fg(Color::DarkGray),
                    Span::from(if m.title.is_empty() {
                        "(untitled)".to_string()
                    } else {
                        m.title.clone()
                    }),
                    Span::from(format!("  {} prompt{s} · {}", m.prompts, m.model))
                        .fg(Color::DarkGray),
                ]))
            })
            .collect();
        let list = List::new(items)
            .highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black))
            .highlight_symbol("› ");
        let mut state = ListState::default().with_selected(Some(picker.selected));
        frame.render_stateful_widget(list, list_area, &mut state);
    }

    fn draw_backend_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = &self.backend_picker else {
            return;
        };
        let choices = self.backend_choices();
        let items: Vec<ListItem> = choices
            .iter()
            .enumerate()
            .map(|(i, choice)| {
                let (name, detail, signed_out) = match *choice {
                    Choice::Api if backend::api_key_set() => (
                        "api",
                        "Anthropic API · ANTHROPIC_API_KEY".to_string(),
                        false,
                    ),
                    Choice::Api => (
                        "api",
                        "Anthropic API · ANTHROPIC_API_KEY not set".to_string(),
                        true,
                    ),
                    Choice::Provider(n) => {
                        let name = self.provider_name(n).unwrap_or_default();
                        let provider = &self.settings.backend.providers[name];
                        let label = if provider.label.is_empty() {
                            name
                        } else {
                            &provider.label
                        };
                        let key = match provider.api_key_env.as_str() {
                            "" => "no key".to_string(),
                            var if provider.key_set() => var.to_string(),
                            var => format!("{var} not set"),
                        };
                        (name, format!("{label} · {key}"), !provider.key_set())
                    }
                    Choice::Login(n) => {
                        let login = &self.logins[n];
                        let mut detail = login.label_with_account();
                        if !login.signed_in()
                            && let Some(dir) = login.login_dir()
                        {
                            detail.push_str(&format!(" · {}", tilde(dir)));
                        }
                        (login.kind().as_str(), detail, !login.signed_in())
                    }
                    Choice::AddLogin(kind) => (
                        "+",
                        format!("Sign in to another {} account…", kind.cli_name()),
                        false,
                    ),
                    Choice::Update(kind) if self.is_updating(kind) => (
                        "↑",
                        format!(
                            "Updating {}… {}",
                            kind.cli_name(),
                            SPINNER[self.tick % SPINNER.len()]
                        ),
                        false,
                    ),
                    Choice::Update(kind) => (
                        "↑",
                        format!("Update {} to its latest release", kind.cli_name()),
                        false,
                    ),
                };
                let current = self.is_current(*choice);
                ListItem::new(Line::from(vec![
                    Span::from(if current { "● " } else { "  " }).fg(Color::Green),
                    Span::from(format!("{} ", i + 1)).fg(Color::DarkGray),
                    Span::from(format!("{name:<11}  ")).bold(),
                    Span::from(detail).fg(if signed_out {
                        Color::Red
                    } else {
                        Color::DarkGray
                    }),
                ]))
            })
            .collect();
        let width = (items.iter().map(ListItem::width).max().unwrap_or(0) + 6).max(60) as u16;
        let height = items.len() as u16 + 2;
        let popup = area.centered(Constraint::Max(width), Constraint::Length(height));
        let title = if picker.loading {
            format!(
                " Select backend {} checking logins… ",
                SPINNER[self.tick % SPINNER.len()]
            )
        } else {
            " Select backend ".to_string()
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Cyan))
            .title(title.bold())
            .title_bottom(
                Line::from(" ↑/↓ move · enter select · d remove · esc cancel ").right_aligned(),
            );
        frame.render_widget(Clear, popup);
        let list = List::new(items)
            .block(block)
            .highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black))
            .highlight_symbol("› ");
        let selected = picker.selected.min(choices.len() - 1);
        let mut state = ListState::default().with_selected(Some(selected));
        frame.render_stateful_widget(list, popup, &mut state);
    }

    fn draw_effort_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(selected) = self.effort_picker else {
            return;
        };
        let label_width = EFFORT_CHOICES
            .iter()
            .map(|(e, _)| effort_label(*e).len())
            .max()
            .unwrap_or(0);
        // What the backend makes of the setting with this model, where it isn't all of it.
        let efforts = self.backend.efforts(&self.settings.model.name);
        let items: Vec<ListItem> = EFFORT_CHOICES
            .iter()
            .enumerate()
            .map(|(i, (effort, desc))| {
                let current = *effort == self.settings.model.effort;
                let taken = efforts.takes(*effort);
                let label = Span::from(format!("{:<label_width$}  ", effort_label(*effort)));
                ListItem::new(Line::from(vec![
                    Span::from(if current { "● " } else { "  " }).fg(Color::Green),
                    Span::from(format!("{} ", i + 1)).fg(Color::DarkGray),
                    if taken {
                        label.bold()
                    } else {
                        label.fg(Color::DarkGray)
                    },
                    Span::from(*desc).fg(Color::DarkGray),
                    Span::from(match (current, taken) {
                        (_, false) => "  (not taken here)",
                        (true, true) => "  (current)",
                        (false, true) => "",
                    })
                    .fg(if taken { Color::Green } else { Color::Yellow }),
                ]))
            })
            .collect();
        let most = area.width.saturating_sub(2).max(1);
        let width =
            ((items.iter().map(ListItem::width).max().unwrap_or(0) + 6).max(48) as u16).min(most);
        let note = Paragraph::new(Line::from(Span::from(efforts.note).fg(Color::Yellow)))
            .wrap(Wrap { trim: true });
        let note_height = if efforts.note.is_empty() {
            0
        } else {
            note.line_count(width.saturating_sub(4)) as u16 + 1
        };
        let height = EFFORT_CHOICES.len() as u16 + 2 + note_height;
        let popup = area.centered(Constraint::Max(width), Constraint::Length(height));
        let model = self.backend.model_label(&self.settings.model.name);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Cyan))
            .title(" Select effort ".bold())
            .title(Line::from(format!(" {model} ").fg(Color::DarkGray)).right_aligned())
            .title_bottom(
                Line::from(" ↑/↓ move · 1–6 pick · enter select · esc cancel ").right_aligned(),
            );
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        let [list_area, _, note_area] = Layout::vertical([
            Constraint::Length(EFFORT_CHOICES.len() as u16),
            Constraint::Length(note_height.min(1)),
            Constraint::Min(0),
        ])
        .areas(inner);
        let list = List::new(items)
            .highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black))
            .highlight_symbol("› ");
        let mut state = ListState::default().with_selected(Some(selected));
        frame.render_stateful_widget(list, list_area, &mut state);
        frame.render_widget(note, note_area.inner(Margin::new(1, 0)));
    }

    fn draw_picker(&self, frame: &mut Frame, area: Rect) {
        let Some(picker) = &self.picker else {
            return;
        };
        let popup = area.centered(Constraint::Max(70), Constraint::Max(20));
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Cyan))
            .title(" Select model ".bold())
            .title_bottom(
                Line::from(" type to filter · ↑/↓ model · ←/→ effort · enter select · esc cancel ")
                    .right_aligned(),
            );
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);

        let [filter_area, effort_area, _, list_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(inner);
        // The effort that goes with the model: the one picked here lit, the one in use
        // marked while another is picked.
        let mut effort = vec![Span::from(" Effort: ").fg(Color::DarkGray)];
        for (i, (level, _)) in EFFORT_CHOICES.iter().enumerate() {
            let label = effort_label(*level);
            effort.push(if i == picker.effort {
                Span::from(format!(" {label} "))
                    .bg(Color::Cyan)
                    .fg(Color::Black)
                    .bold()
            } else if *level == self.settings.model.effort {
                Span::from(format!(" {label} ")).fg(Color::Green)
            } else {
                Span::from(format!(" {label} ")).fg(Color::DarkGray)
            });
        }
        frame.render_widget(Paragraph::new(Line::from(effort)), effort_area);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::from(" Filter: ").fg(Color::DarkGray),
                Span::from(picker.filter.as_str()),
            ])),
            filter_area,
        );
        frame.set_cursor_position(Position::new(
            filter_area.x + 9 + picker.filter.width() as u16,
            filter_area.y,
        ));

        if self.models.is_none() {
            frame.render_widget(
                Paragraph::new(
                    format!(" {} Loading models…", SPINNER[self.tick % SPINNER.len()])
                        .fg(Color::Yellow),
                ),
                list_area,
            );
            return;
        }
        let models = self.filtered_models();
        if models.is_empty() {
            frame.render_widget(
                Paragraph::new(" No matching models".fg(Color::DarkGray)),
                list_area,
            );
            return;
        }
        let id_width = models.iter().map(|m| m.id.len()).max().unwrap_or(0);
        let items: Vec<ListItem> = models
            .iter()
            .map(|m| {
                let current = m.id == self.settings.model.name;
                ListItem::new(Line::from(vec![
                    Span::from(if current { "● " } else { "  " }).fg(Color::Green),
                    Span::from(format!("{:<id_width$}  ", m.id)),
                    Span::from(m.name.as_str()).fg(Color::DarkGray),
                ]))
            })
            .collect();
        let list = List::new(items)
            .highlight_style(Style::new().bg(Color::Cyan).fg(Color::Black))
            .highlight_symbol("› ");
        let mut state = ListState::default().with_selected(Some(picker.selected));
        frame.render_stateful_widget(list, list_area, &mut state);
    }

    fn draw_help(&mut self, frame: &mut Frame, area: Rect) {
        let popup = area.centered(Constraint::Percentage(80), Constraint::Percentage(90));
        let lines = help_lines();
        let inner_height = popup.height.saturating_sub(2) as usize;
        let max_scroll = lines.len().saturating_sub(inner_height);
        let scroll = self.help_scroll.unwrap_or(0).min(max_scroll);
        self.help_scroll = Some(scroll);
        self.help_page = inner_height.saturating_sub(1);

        let position = if max_scroll == 0 {
            "all".to_string()
        } else {
            format!("{}%", scroll * 100 / max_scroll)
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(Color::Cyan))
            .title(" Help ".bold())
            .title_bottom(
                Line::from(format!(" ↑/↓ scroll · esc close · {position} ")).right_aligned(),
            );

        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(lines)
                .block(block)
                .scroll((scroll as u16, 0)),
            popup,
        );
        if max_scroll > 0 {
            let mut state = ScrollbarState::new(max_scroll).position(scroll);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(None)
                    .end_symbol(None),
                popup.inner(Margin::new(0, 1)),
                &mut state,
            );
        }
    }

    fn draw_chat(&mut self, frame: &mut Frame, area: Rect) {
        if area.is_empty() {
            return;
        }
        self.transcript
            .sync(&self.entries, area.width, self.settings.ui.verbose);
        let running = self.is_running();
        let since = if running {
            *self.busy_since.get_or_insert_with(std::time::Instant::now)
        } else {
            self.busy_since = None;
            std::time::Instant::now()
        };
        let total_elapsed = since.elapsed();
        let step_elapsed = self
            .step_since
            .map_or(total_elapsed, |step| step.max(since).elapsed());
        let spinner = activity::lines(
            &self.activity_step(),
            step_elapsed,
            total_elapsed,
            !self.waiting_for_user(),
        );
        let spinner_rows = if running {
            Paragraph::new(spinner.clone())
                .wrap(Wrap { trim: false })
                .line_count(area.width)
        } else {
            0
        };
        let total = self.transcript.rows() + spinner_rows;
        let max_scroll = total.saturating_sub(area.height as usize);
        self.scroll_back = self.scroll_back.min(max_scroll);
        let offset = max_scroll - self.scroll_back;
        let (mut lines, local_offset) = self
            .transcript
            .visible(offset.min(self.transcript.rows()), area.height as usize);
        if running {
            lines.extend(spinner);
        }
        let local_offset = if offset > self.transcript.rows() {
            (offset - self.transcript.rows()) as u16
        } else {
            local_offset
        };
        frame.render_widget(
            Paragraph::new(lines.clone())
                .wrap(Wrap { trim: false })
                .scroll((local_offset, 0)),
            area,
        );
        fill_user_bands(&lines, local_offset, area, frame.buffer_mut());
        if self.scroll_back > 0 {
            let mut state = ScrollbarState::new(max_scroll).position(offset);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(None)
                    .end_symbol(None),
                area,
                &mut state,
            );
            let hint = format!(" ↓ {} more lines ", self.scroll_back);
            let width = (hint.width() as u16).min(area.width);
            let hint_area = Rect::new(
                area.right().saturating_sub(width + 1),
                area.bottom().saturating_sub(1),
                width,
                1,
            );
            frame.render_widget(Clear, hint_area);
            frame.render_widget(
                Paragraph::new(hint).style(Style::new().fg(Color::Black).bg(Color::Yellow)),
                hint_area,
            );
        }
    }

    /// The prompt box's height (borders included) for `rows` wrapped lines of input on a
    /// `screen` rows tall terminal: at least `prompt_min_lines`, growing with the prompt
    /// (to 10 lines, 15 in vim mode, or further if the least is more), or half the screen
    /// when expanded.
    pub(super) fn input_height(&self, rows: usize, screen: u16) -> u16 {
        let rows = rows.min(u16::MAX as usize) as u16;
        let least = self.prompt_min_lines();
        let grows_to = if self.vim.is_some() { 15 } else { 10 }.max(least);
        let lines = if self.prompt_expanded {
            rows.max(screen / 2).max(least)
        } else {
            rows.clamp(least, grows_to)
        };
        // Leave the chat and the footer some room.
        let most = screen.saturating_sub(8).max(1);
        lines.min(most).max(1) + 2
    }

    /// The prompt box's least height in lines, for the current mode.
    pub(super) fn prompt_min_lines(&self) -> u16 {
        let ui = &self.settings.ui;
        if self.vim.is_some() {
            ui.vim_prompt_lines
        } else {
            ui.prompt_lines
        }
        .max(1)
    }

    /// The prompt's wrapped `rows` from `skip` on, with vim's Visual selection shown.
    pub(super) fn input_lines(
        &self,
        rows: Vec<(usize, String)>,
        skip: usize,
        accent: Color,
    ) -> Vec<Line<'static>> {
        let selection = self
            .vim
            .as_ref()
            .and_then(|vim| vim.selection(&self.input, self.cursor));
        let numbers = self.vim.is_some().then(|| self.input_gutter() as usize - 1);
        let cursor_line = self.input[..self.cursor.min(self.input.len())]
            .matches('\n')
            .count();
        let mut line = 0;
        rows.into_iter()
            .enumerate()
            .map(|(i, (start, row))| {
                // Which line of the prompt the row is on, and whether it starts it.
                let starts_line = i == 0 || self.input[..start].ends_with('\n');
                if starts_line && i > 0 {
                    line += 1;
                }
                (i, start, row, line, starts_line)
            })
            .skip(skip)
            .map(|(i, start, row, line, starts_line)| {
                let prefix = match numbers {
                    // Line numbers, like an editor's, with the cursor's line brighter.
                    Some(width) if starts_line => {
                        let number = Span::from(format!("{:>width$} ", line + 1));
                        if line == cursor_line {
                            number.fg(accent)
                        } else {
                            number.fg(Color::DarkGray)
                        }
                    }
                    Some(width) => Span::from(" ".repeat(width + 1)),
                    None => Span::from(if i == 0 { "› " } else { "  " }).fg(accent),
                };
                let mut spans = vec![prefix];
                let Some((a, b)) = selection else {
                    spans.push(Span::from(row));
                    return Line::from(spans);
                };
                let end = start + row.len();
                let (x, y) = (a.clamp(start, end) - start, b.clamp(start, end) - start);
                spans.push(Span::from(row[..x].to_string()));
                if row.is_empty() && a <= start && start < b.max(a + 1) {
                    // An empty line in the selection still shows as selected.
                    spans.push(Span::from(" ").reversed());
                } else {
                    spans.push(Span::from(row[x..y].to_string()).reversed());
                }
                spans.push(Span::from(row[y..].to_string()));
                Line::from(spans)
            })
            .collect()
    }

    /// The vim mode, shown at the bottom of the prompt box while vim mode is on.
    pub(super) fn vim_title(&self) -> Option<Line<'static>> {
        let vim = self.vim.as_ref()?;
        let color = match vim.mode {
            super::vim::Mode::Insert => Color::DarkGray,
            super::vim::Mode::Normal => Color::Green,
            _ => Color::Magenta,
        };
        let mut title = vec![Span::from(format!(" {} ", vim.label())).fg(color).bold()];
        if vim.inserting() && !self.input.is_empty() && !self.input.starts_with('/') {
            title.push(Span::from("· Esc, Enter to send ").fg(Color::DarkGray));
        }
        Some(Line::from(title).right_aligned())
    }

    fn draw_input(
        &self,
        frame: &mut Frame,
        area: Rect,
        rows: Vec<(usize, String)>,
        cursor: (usize, usize),
    ) {
        let accent = if self.is_chef() {
            super::chef::CHEF
        } else if self.is_factory() {
            super::factory::FACTORY
        } else if self.is_prs() {
            super::prs::PRS
        } else if self.is_dev() {
            super::dev::DEV
        } else {
            Color::Cyan
        };
        let visible = area.height.saturating_sub(2) as usize;
        let skip = (cursor.0 + 1).saturating_sub(visible);
        let mut lines = self.input_lines(rows, skip, accent);
        if let (Some(ghost), Some(line)) = (self.slash_ghost(), lines.last_mut()) {
            let used = (2 + self.input_gutter()) as usize + cursor.1;
            let room = (area.width as usize).saturating_sub(used);
            if room > 1 {
                line.push_span(Span::from(truncate_chars(&ghost, room - 1)).fg(Color::DarkGray));
            }
        }
        let border = if self.is_running() || self.tab_focus.is_some() {
            Color::DarkGray
        } else {
            accent
        };
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(border));
        if let Some(title) = self
            .chef_input_title()
            .or_else(|| self.factory_input_title())
            .or_else(|| self.prs_input_title())
            .or_else(|| self.dev_input_title())
        {
            block = block.title(title);
        }
        if let Some(title) = self.vim_title() {
            block = block.title_bottom(title);
        }
        frame.render_widget(Paragraph::new(lines).block(block), area);
        // With the tabs focused there is no cursor in the prompt.
        if self.tab_focus.is_some() {
            return;
        }
        frame.set_cursor_position(Position::new(
            area.x + 1 + self.input_gutter() + cursor.1 as u16,
            area.y + 1 + (cursor.0 - skip) as u16,
        ));
    }

    /// The columns before the prompt's text: `› `, or line numbers in vim mode.
    pub(super) fn input_gutter(&self) -> u16 {
        if self.vim.is_none() {
            return 2;
        }
        let lines = self.input.matches('\n').count() + 1;
        lines.to_string().len().max(2) as u16 + 1
    }

    fn draw_status(&mut self, frame: &mut Frame, area: Rect) {
        let [tabs_row, stats_row] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
        self.draw_tabs(frame, tabs_row);
        let hint = if self.approval.is_some() {
            "approve the tool call · esc to interrupt"
        } else if self.question.is_some() {
            "answer the agent's questions · esc to interrupt"
        } else if self.rewind_picker.is_some() {
            "↑/↓ move · enter rewind · esc cancel"
        } else if let Some(browser) = &self.dir_browser {
            if browser.filtering() {
                "type to filter · enter done · esc clear"
            } else {
                "/ filter · enter add · q quit"
            }
        } else if self.picker.is_some() {
            "type to filter · ↑/↓ model · ←/→ effort · enter select · esc cancel"
        } else if self.resume_picker.is_some() {
            "type to filter · ↑/↓ move · enter select · esc cancel"
        } else if self.effort_picker.is_some() {
            "↑/↓ move · 1–6 pick · enter select · esc cancel"
        } else if self.backend_picker.is_some() {
            "↑/↓ move · enter select · d remove · esc cancel"
        } else if self.mcp_picker.is_some() {
            "↑/↓ move · space toggle for tamale · esc close"
        } else if self.help_scroll.is_some() {
            "↑/↓ j/k scroll · pgup/pgdn page · esc close"
        } else if !self.slash_choices().is_empty() {
            "tab complete · ↑/↓ choose · enter run · esc close"
        } else if let Some(tab) = self.tab_focus {
            match tab {
                FooterTab::Backend => "enter choose backend · ←/→ choose · ↑ back",
                FooterTab::Model => "enter choose model · ←/→ choose · ↑ back",
                FooterTab::Sessions => "enter open · ←/→ · ↓ backend/model · ↑ back",
                FooterTab::Remote if self.hub_viewers.is_some() => {
                    "enter show QR code · ←/→ choose · ↑ back"
                }
                FooterTab::Remote if !self.hub_key_set() => {
                    "no hub key: set TAMALE_HUB_KEY, or /remote <key> · ←/→ choose · ↑ back"
                }
                FooterTab::Remote => "enter connect · ←/→ choose · ↑ back",
                FooterTab::Web => "enter open in browser · ←/→ choose · ↑ back",
                FooterTab::Diff => "enter open · ←/→ choose · ↑ back",
                FooterTab::Chef if self.is_chef() => {
                    "you're in the chef · x stop it · ←/→ choose · ↑ back"
                }
                FooterTab::Chef if self.chef_on() == Some(true) => {
                    "enter open the chef · x stop it · ←/→ choose · ↑ back"
                }
                FooterTab::Chef => {
                    "enter start the chef, who knows every session · ←/→ choose · ↑ back"
                }
            }
        } else if self.is_running() && self.detachable {
            "esc to interrupt · ctrl+c to detach"
        } else if self.is_running() {
            "esc to interrupt"
        } else {
            "shift+tab mode · ↓ tabs · /help"
        };
        let mode = self.permissions.lock().unwrap().mode;
        let mode_color = match mode {
            permissions::Mode::ReadOnly => Color::Cyan,
            permissions::Mode::Ask => Color::Green,
            permissions::Mode::AcceptEdits => Color::Yellow,
            permissions::Mode::Auto => Color::Red,
        };
        let window = self.settings.model.context_window();
        let pct = self.context_tokens * 100 / window.max(1);
        let ctx_color = match pct {
            0..60 => Color::DarkGray,
            60..80 => Color::Yellow,
            _ => Color::Red,
        };

        // The backend and model come first, as things to pick: ↓ from the tabs or a click.
        let focus = self.tab_focus;
        let chip = |tab, prefix: &str, label: String, color: Color| -> Vec<Span<'static>> {
            if focus == Some(tab) {
                let style = Style::new().fg(Color::Black).bg(Color::Cyan);
                vec![
                    Span::styled(format!(" {prefix} "), style),
                    Span::styled(format!("{label} ▾ "), style.bold()),
                ]
            } else {
                vec![
                    Span::from(format!(" {prefix} ")).fg(Color::DarkGray),
                    Span::from(label).fg(color).bold(),
                    Span::from(" ▾ ").fg(Color::DarkGray),
                ]
            }
        };
        let backend_color = if self.backend.signed_in() {
            Color::Blue
        } else {
            Color::Red
        };
        let chips = [
            (
                FooterTab::Backend,
                chip(
                    FooterTab::Backend,
                    "backend",
                    self.backend_label(),
                    backend_color,
                ),
            ),
            (
                FooterTab::Model,
                chip(
                    FooterTab::Model,
                    "model",
                    self.backend.model_label(&self.settings.model.name),
                    Color::Magenta,
                ),
            ),
        ];
        let mut x = stats_row.x;
        let mut picks = Vec::new();
        let mut picked = Vec::new();
        for (tab, spans) in chips {
            let width: u16 = spans.iter().map(|s| s.content.width() as u16).sum();
            picked.push((tab, Rect::new(x, stats_row.y, width, 1)));
            x += width;
            picks.extend(spans);
        }

        // Then what the session is using, and settings only when they're not the default.
        let mut stats = vec![
            // The effort goes with the model, so it's beside it.
            Span::from(match self.settings.model.effort {
                Some(e) => format!("effort {} ", e.as_str()),
                None => String::new(),
            })
            .fg(Color::Magenta),
            Span::from(format!(
                "│ ctx {}/{} {pct}% ",
                fmt_tokens(self.context_tokens),
                fmt_tokens(window)
            ))
            .fg(ctx_color),
            Span::from(format!(
                "· ${:.2}{} ",
                self.cost,
                if self.cost_partial { "+" } else { "" }
            ))
            .fg(Color::Green),
            Span::from(if self.settings.ui.verbose {
                "· verbose "
            } else {
                ""
            })
            .fg(Color::Magenta),
            Span::from(if mode == permissions::Mode::Auto {
                String::new()
            } else {
                format!("· {} ", mode.as_str())
            })
            .fg(mode_color)
            .bold(),
        ];
        // The hint says what the keys do right now, so whole stats give way to it, the
        // ones that matter least first: verbose, effort, cost, ctx, mode.
        let hint_width = (hint.width() as u16 + 1).min(stats_row.width);
        let [stats_area, hint_area] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(hint_width)])
                .areas(stats_row);
        for (tab, tab_area) in picked {
            self.tab_areas
                .push((tab, tab_area.intersection(stats_area)));
        }
        let picks_width: usize = picks.iter().map(|s| s.content.width()).sum();
        for drop in [3, 0, 2, 1, 4] {
            let width: usize = stats.iter().map(|s| s.content.width()).sum();
            if picks_width + width < stats_area.width as usize {
                break;
            }
            stats[drop] = Span::from("");
        }
        picks.push(Span::from(" "));
        picks.extend(stats);
        frame.render_widget(Line::from(picks), stats_area);
        frame.render_widget(
            Line::from(Span::from(format!("{hint} ")).fg(Color::DarkGray)).right_aligned(),
            hint_area,
        );
    }

    /// The tabs at the left, brightest first, then where this session runs at the right.
    fn draw_tabs(&mut self, frame: &mut Frame, area: Rect) {
        let focus = self.tab_focus;
        let style = |tab, color| {
            if focus == Some(tab) {
                Style::new().fg(Color::Black).bg(Color::Cyan).bold()
            } else {
                Style::new().fg(color)
            }
        };
        let primary = Color::White;
        let secondary = Color::DarkGray;
        let remote_color = if self.remote_on() {
            Color::Green
        } else if self.hub_viewers.is_none() && !self.hub_key_set() {
            Color::Yellow
        } else {
            primary
        };

        let mut spans = Vec::new();
        let mut areas = Vec::new();
        let mut add = |spans: &mut Vec<Span<'static>>, tab, label: String, style: Style| {
            let x = area.x + spans.iter().map(|s| s.content.width() as u16).sum::<u16>();
            let tab_area = Rect::new(x, area.y, label.width() as u16, 1);
            areas.push((tab, tab_area.intersection(area)));
            spans.push(Span::styled(label, style));
        };
        add(
            &mut spans,
            FooterTab::Sessions,
            " ≡ Sessions ".into(),
            style(FooterTab::Sessions, primary).bold(),
        );
        add(
            &mut spans,
            FooterTab::Remote,
            format!(" ⇄ Remote {} ", self.remote_label()),
            style(FooterTab::Remote, remote_color).bold(),
        );
        spans.push(Span::from(SEPARATOR).fg(Color::DarkGray));
        add(
            &mut spans,
            FooterTab::Web,
            " ◉ Web ".into(),
            style(FooterTab::Web, secondary),
        );
        if let Some(stats) = self.diff_stats() {
            add(
                &mut spans,
                FooterTab::Diff,
                " ± Diff ".into(),
                style(FooterTab::Diff, secondary),
            );
            spans.extend(stats);
        }
        if self.shows_chef_tab() {
            spans.push(Span::from(SEPARATOR).fg(Color::DarkGray));
            let (label, color) = match self.chef_label() {
                "" => (" 🫔 Chef ".to_string(), secondary),
                state @ "on" => (format!(" 🫔 Chef {state} "), super::chef::CHEF),
                state => (format!(" 🫔 Chef {state} "), secondary),
            };
            add(
                &mut spans,
                FooterTab::Chef,
                label,
                style(FooterTab::Chef, color).bold(),
            );
        }
        self.tab_areas = areas;
        let tabs_width: usize = spans.iter().map(|s| s.content.width()).sum();
        frame.render_widget(Line::from(spans), area);

        // The cwd fills what the tabs leave, losing its start when long; the backend is
        // on the row below, with the model.
        let dirs = match self.workspace.additional_dirs.len() {
            0 => String::new(),
            n => format!(" +{n} dirs"),
        };
        let room = (area.width as usize).saturating_sub(tabs_width + 2);
        if room <= dirs.width() + MIN_CWD {
            return;
        }
        let cwd = truncate_start(
            &self.workspace.cwd.display().to_string(),
            room - dirs.width() - 1,
        );
        let place = vec![
            Span::from(cwd).fg(Color::Cyan),
            Span::from(dirs).fg(Color::DarkGray),
            Span::from(" "),
        ];
        frame.render_widget(Line::from(place).right_aligned(), area);
    }

    /// The hub connection as the Remote tab words it.
    fn remote_label(&self) -> String {
        match self.hub_viewers {
            None if !self.hub_key_set() => "no key".into(),
            None => "off".into(),
            Some(_) if !self.hub_live => "connecting".into(),
            Some(0) => "on".into(),
            Some(n) => format!("on · {n} viewing"),
        }
    }
}

const SEPARATOR: &str = "│";
/// Below this a cwd says too little to be worth showing.
const MIN_CWD: usize = 10;

/// Compact token count, e.g. 950, 12.3k, 1.2M.
pub(super) fn fmt_tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1e3),
        10_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// Compact chat rendering: each tool call is one line showing what the step is for (its
/// description) without output, and long runs of consecutive steps are collapsed to the
/// most recent few.
pub(super) fn render_quiet<'a>(entries: &'a [Entry], width: u16, lines: &mut Vec<Line<'a>>) {
    let mut i = 0;
    while i < entries.len() {
        if !matches!(entries[i], Entry::Tool { .. }) {
            render_entry(&entries[i], false, width, lines);
            lines.push(Line::default());
            i += 1;
            continue;
        }
        let end = entries[i..]
            .iter()
            .position(|e| !matches!(e, Entry::Tool { .. }))
            .map_or(entries.len(), |n| i + n);
        let hidden = (end - i).saturating_sub(QUIET_TOOL_CALLS);
        if hidden > 0 {
            let s = if hidden == 1 { "" } else { "s" };
            lines.push(Line::from(
                format!("  … {hidden} earlier step{s} (/verbose to show)").fg(Color::DarkGray),
            ));
        }
        for entry in &entries[i + hidden..end] {
            render_entry(entry, false, width, lines);
        }
        lines.push(Line::default());
        i = end;
    }
}

/// A path with the home directory shown as `~`.
pub(super) fn tilde(path: &std::path::Path) -> String {
    match std::env::var_os("HOME")
        .and_then(|home| path.strip_prefix(home).ok().map(|p| p.to_path_buf()))
    {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Keeps the end of `s` within `max` columns, e.g. "…/dev/tamale".
fn truncate_start(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_string();
    }
    let mut width = 1;
    let mut start = s.len();
    for (i, c) in s.char_indices().rev() {
        width += c.width().unwrap_or(0);
        if width > max {
            break;
        }
        start = i;
    }
    format!("…{}", &s[start..])
}

pub(super) fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// The background band behind the user's own messages in the transcript. Lines carrying it
/// as their line style get the band across the full width (see [`fill_user_bands`]).
pub(super) const USER_BG: Color = Color::Rgb(36, 40, 52);

/// Extends the [`USER_BG`] band of user-message lines across every row they occupy in
/// `area`, including wrapped continuation rows. `lines` and `scroll` are what was rendered
/// into `area` as a wrapping [`Paragraph`]. Only the background changes, so no padding
/// characters end up in the transcript.
pub(super) fn fill_user_bands(lines: &[Line<'_>], scroll: u16, area: Rect, buf: &mut Buffer) {
    let mut row = -(scroll as isize);
    for line in lines {
        if row >= area.height as isize {
            break;
        }
        let height = Paragraph::new(line.clone())
            .wrap(Wrap { trim: false })
            .line_count(area.width) as isize;
        if line.style.bg == Some(USER_BG) {
            let top = row.max(0);
            let bottom = (row + height).min(area.height as isize);
            if bottom > top {
                let band = Rect::new(
                    area.x,
                    area.y + top as u16,
                    area.width,
                    (bottom - top) as u16,
                );
                buf.set_style(band, Style::new().bg(USER_BG));
            }
        }
        row += height;
    }
}

pub(super) fn render_entry<'a>(
    entry: &'a Entry,
    verbose: bool,
    width: u16,
    lines: &mut Vec<Line<'a>>,
) {
    match entry {
        Entry::User(text) => {
            for (i, l) in text.lines().enumerate() {
                let prefix = if i == 0 { "› " } else { "  " };
                lines.push(
                    Line::from(vec![
                        Span::from(prefix).fg(Color::Cyan).bold(),
                        Span::from(l).bold(),
                    ])
                    .bg(USER_BG),
                );
            }
        }
        Entry::Assistant(text) | Entry::Note(text) => {
            markdown::render(text, width, false, lines);
        }
        Entry::Tool {
            name,
            summary,
            description,
            output,
        } => {
            let dot_color = match output {
                None => Color::Yellow,
                Some((_, true)) => Color::Red,
                Some((_, false)) => Color::Green,
            };
            let summary = summary.lines().next().unwrap_or("");
            let mut spans = vec![
                Span::from("⏺ ").fg(dot_color),
                Span::from(description.as_str()),
            ];
            if verbose {
                lines.push(Line::from(spans));
                lines.push(Line::from(vec![
                    Span::from("  ").fg(Color::DarkGray),
                    Span::from(name.as_str()).fg(Color::Gray).bold(),
                    Span::from(format!("({summary})")).fg(Color::DarkGray),
                ]));
            } else {
                let detail = truncate_chars(summary, QUIET_SUMMARY_CHARS);
                spans.push(Span::from(format!("  {name} {detail}")).fg(Color::DarkGray));
                lines.push(Line::from(spans));
            }
            if !verbose {
                return;
            }
            if let Some((out, is_error)) = output {
                let style = if *is_error {
                    Style::new().fg(Color::Red)
                } else {
                    Style::new().fg(Color::DarkGray)
                };
                let all: Vec<&str> = out.trim_end().lines().collect();
                for (i, l) in all.iter().take(TOOL_PREVIEW_LINES).enumerate() {
                    let prefix = if i == 0 { "  ⎿ " } else { "    " };
                    lines.push(Line::from(vec![
                        Span::from(prefix).fg(Color::DarkGray),
                        Span::styled(*l, style),
                    ]));
                }
                if all.len() > TOOL_PREVIEW_LINES {
                    lines.push(Line::from(
                        format!("    … +{} lines", all.len() - TOOL_PREVIEW_LINES)
                            .fg(Color::DarkGray),
                    ));
                }
            }
        }
        Entry::Info(text) => {
            for l in text.lines() {
                lines.push(Line::from(l.fg(Color::DarkGray).italic()));
            }
        }
        Entry::Error(text) => {
            for l in text.lines() {
                lines.push(Line::from(l.fg(Color::Red)));
            }
        }
    }
}

impl App {
    /// The `/goal` being worked toward, above the input.
    fn draw_goal(&self, frame: &mut Frame, area: Rect) {
        let Some(goal) = &self.goal else {
            return;
        };
        let label = format!(" ◎ {} ", goal.label());
        let color = if goal.paused {
            Color::DarkGray
        } else {
            Color::Magenta
        };
        let width = (area.width as usize).saturating_sub(label.width()).max(10);
        let first = goal.condition.lines().next().unwrap_or("");
        let line = Line::from(vec![
            Span::from(label).fg(color),
            Span::from(truncate_chars(first, width)).fg(Color::DarkGray),
        ]);
        frame.render_widget(Paragraph::new(line), area);
    }
}

/// Messages typed during a turn are listed above the input until the model gets them.
const MAX_QUEUED_LINES: usize = 3;

fn draw_queued(frame: &mut Frame, area: Rect, queued: &[String]) {
    if queued.is_empty() {
        return;
    }
    let width = (area.width as usize).saturating_sub(12).max(10);
    let mut lines: Vec<Line> = queued
        .iter()
        .take(MAX_QUEUED_LINES)
        .map(|text| {
            let first = text.lines().next().unwrap_or("");
            Line::from(vec![
                Span::from(" ⧗ queued ").fg(Color::Yellow),
                Span::from(truncate_chars(first, width)).fg(Color::DarkGray),
            ])
        })
        .collect();
    if queued.len() > MAX_QUEUED_LINES
        && let Some(last) = lines.last_mut()
    {
        *last = Line::from(
            format!(" ⧗ … and {} more", queued.len() - MAX_QUEUED_LINES + 1).fg(Color::Yellow),
        );
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// Wraps input text to `width` columns, returning visual rows (each with the byte offset
/// it starts at) and the (row, col) of the byte offset `cursor`.
pub(super) fn wrap_input(
    input: &str,
    cursor: usize,
    width: usize,
) -> (Vec<(usize, String)>, (usize, usize)) {
    let mut rows = vec![(0, String::new())];
    let mut col = 0;
    let mut pos = None;
    for (i, ch) in input.char_indices() {
        if ch == '\n' {
            if i == cursor {
                pos = Some((rows.len() - 1, col));
            }
            rows.push((i + 1, String::new()));
            col = 0;
            continue;
        }
        let w = ch.width().unwrap_or(0);
        if col + w > width {
            rows.push((i, String::new()));
            col = 0;
        }
        if i == cursor {
            pos = Some((rows.len() - 1, col));
        }
        rows.last_mut().unwrap().1.push(ch);
        col += w;
    }
    let pos = pos.unwrap_or_else(|| {
        if col >= width {
            rows.push((input.len(), String::new()));
            (rows.len() - 1, 0)
        } else {
            (rows.len() - 1, col)
        }
    });
    (rows, pos)
}
