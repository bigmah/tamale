use crossterm::event::{DisableMouseCapture, EnableMouseCapture, KeyCode, KeyEvent};
use crossterm::execute;

use super::{
    App, AppEvent, BrowserRequest, EFFORT_CHOICES, FALLBACK_MODELS, ModelInfo, ModelPicker,
    WebRequest, effort_label,
};
use crate::session::Entry;
use crate::{agent, permissions, session};

/// What follows a command as one path, so spaces work with or without enclosing quotes.
fn unquoted(arg: &str) -> &str {
    arg.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| arg.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(arg)
}

impl App {
    /// With no argument, browse for a directory (`/add-dir list` shows the current scope).
    /// A running turn keeps its snapshot.
    pub(super) fn add_dir(&mut self, arg: &str) {
        match arg {
            "" => self.open_dir_browser(),
            "list" => self.show_scope(),
            _ => self.add_dir_path(std::path::Path::new(unquoted(arg))),
        }
    }

    /// `/rm-dir <path>`: takes a directory `/add-dir` added back out of the scope. With no
    /// path it lists them, to pick one from. A running turn keeps its snapshot.
    pub(super) fn rm_dir(&mut self, arg: &str) {
        if matches!(arg, "" | "list") {
            return self.show_scope();
        }
        match self
            .workspace
            .remove_dir(std::path::Path::new(unquoted(arg)))
        {
            Ok(dir) => {
                let note = if self.is_running() {
                    " (takes effect on your next message)"
                } else {
                    ""
                };
                self.entries.push(Entry::Info(format!(
                    "Removed directory from scope: {}{note}.",
                    dir.display()
                )));
                self.save_session();
            }
            Err(error) => self.entries.push(Entry::Error(format!(
                "Couldn't remove directory: {error:#}. /rm-dir lists the ones added."
            ))),
        }
    }

    /// Lists the working directory and the directories added to the scope.
    pub(super) fn show_scope(&mut self) {
        let mut scope = format!("Working directory: {}", self.workspace.cwd.display());
        if self.workspace.additional_dirs.is_empty() {
            scope.push_str("\nNo additional directories. Add one with /add-dir [path].");
        } else {
            scope.push_str("\nAdditional directories (/rm-dir <path> removes one):");
            for dir in &self.workspace.additional_dirs {
                scope.push_str(&format!("\n  {}", dir.display()));
            }
        }
        self.entries.push(Entry::Info(scope));
    }

    pub(super) fn add_dir_path(&mut self, path: &std::path::Path) {
        match self.workspace.add_dir(path) {
            Ok(true) => {
                let dir = self.workspace.additional_dirs.last().unwrap();
                let note = if self.is_running() {
                    " (takes effect on your next message)"
                } else {
                    ""
                };
                self.entries.push(Entry::Info(format!(
                    "Added directory to scope: {}{note}.",
                    dir.display()
                )));
                self.save_session();
            }
            Ok(false) => self.entries.push(Entry::Info(format!(
                "Directory is already in scope: {}",
                path.display()
            ))),
            Err(error) => self
                .entries
                .push(Entry::Error(format!("Couldn't add directory: {error:#}"))),
        }
    }

    /// Lists the artifacts this session's `/web` replies saved, newest first.
    pub(super) fn list_artifacts(&mut self) {
        let Some(dir) = crate::web::artifact_dir(&self.session_id) else {
            self.entries.push(Entry::Error(
                "Can't determine the sessions directory (HOME not set).".into(),
            ));
            return;
        };
        let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                e.path()
                    .extension()
                    .is_some_and(|x| x == crate::web::ARTIFACT_EXTENSION)
            })
            .map(|e| {
                let modified = e.metadata().and_then(|m| m.modified());
                (modified.unwrap_or(std::time::UNIX_EPOCH), e.path())
            })
            .collect();
        if files.is_empty() {
            self.entries.push(Entry::Info(
                "No artifacts saved for this session yet. Replies in /web save theirs here.".into(),
            ));
            return;
        }
        files.sort_by(|a, b| b.0.cmp(&a.0));
        let mut text = format!("Artifacts saved in {}:", dir.display());
        for (_, path) in &files {
            text.push_str(&format!("\n  {}", path.display()));
        }
        self.entries.push(Entry::Info(text));
    }

    /// Whether the backend should be asked for its models again: there's no list yet, or
    /// the one kept is old enough that the backend may list something else by now.
    pub(super) fn models_are_old(&self) -> bool {
        self.models.is_none()
            || self
                .models_at
                .is_none_or(|at| at.elapsed() >= super::MODELS_KEPT)
    }

    pub(super) fn open_picker(&mut self) {
        let mut picker = ModelPicker {
            effort: self.effort_row(),
            ..ModelPicker::default()
        };
        if let Some(models) = &self.models {
            picker.selected = models
                .iter()
                .position(|m| m.id == self.settings.model.name)
                .unwrap_or(0);
        }
        // A list that's kept is shown at once, and replaced when the backend has answered.
        if self.models_are_old() {
            let backend = self.backend.clone();
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let result = backend.list_models().await.map(|list| {
                    list.into_iter()
                        .map(|(id, name)| ModelInfo { id, name })
                        .collect()
                });
                let _ = tx.send(AppEvent::Models(result));
            });
        }
        self.picker = Some(picker);
    }

    pub(super) fn on_models(&mut self, result: Result<Vec<ModelInfo>, String>) {
        self.models_at = Some(std::time::Instant::now());
        let models = match result {
            Ok(models) if !models.is_empty() => models,
            // Asked again and not answered: the list from before is still the best there is.
            Err(_) if self.models.is_some() => return,
            other => {
                if let Err(e) = other {
                    self.entries.push(Entry::Error(format!(
                        "Couldn't fetch model list ({e}); showing built-in list."
                    )));
                }
                fallback_models(&self.backend)
            }
        };
        // A list that takes the place of one on screen leaves the row that's picked where
        // it is, by its model; the first list opens on the model in use.
        let picked = match (&self.picker, &self.models) {
            (Some(picker), Some(_)) => self
                .filtered_models()
                .get(picker.selected)
                .map(|m| m.id.clone()),
            _ => None,
        };
        self.models = Some(models);
        let row = picked.and_then(|id| self.filtered_models().iter().position(|m| m.id == id));
        let count = self.filtered_models().len();
        if let Some(picker) = &mut self.picker {
            picker.selected = match row {
                Some(row) => row,
                None if picker.filter.is_empty() => self
                    .models
                    .iter()
                    .flatten()
                    .position(|m| m.id == self.settings.model.name)
                    .unwrap_or(0),
                None => picker.selected.min(count.saturating_sub(1)),
            };
        }
    }

    /// Models matching the picker's filter.
    pub(super) fn filtered_models(&self) -> Vec<&ModelInfo> {
        let filter = self
            .picker
            .as_ref()
            .map(|p| p.filter.to_lowercase())
            .unwrap_or_default();
        self.models
            .iter()
            .flatten()
            .filter(|m| {
                m.id.to_lowercase().contains(&filter) || m.name.to_lowercase().contains(&filter)
            })
            .collect()
    }

    pub(super) fn on_picker_key(&mut self, key: KeyEvent, ctrl: bool) {
        let count = self.filtered_models().len();
        let Some(picker) = &mut self.picker else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Char('c') if ctrl => self.picker = None,
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => picker.selected = (picker.selected + 1).min(count.saturating_sub(1)),
            KeyCode::Char('p') if ctrl => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Char('n') if ctrl => {
                picker.selected = (picker.selected + 1).min(count.saturating_sub(1))
            }
            KeyCode::Home => picker.selected = 0,
            KeyCode::End => picker.selected = count.saturating_sub(1),
            // The filter has no cursor to move, so ←/→ are the effort's; Tab goes round.
            KeyCode::Left => picker.effort = picker.effort.saturating_sub(1),
            KeyCode::Right => picker.effort = (picker.effort + 1).min(EFFORT_CHOICES.len() - 1),
            KeyCode::Tab => picker.effort = (picker.effort + 1) % EFFORT_CHOICES.len(),
            KeyCode::BackTab => {
                picker.effort = (picker.effort + EFFORT_CHOICES.len() - 1) % EFFORT_CHOICES.len()
            }
            KeyCode::Backspace => {
                picker.filter.pop();
                picker.selected = 0;
            }
            KeyCode::Char(c) if !ctrl => {
                picker.filter.push(c);
                picker.selected = 0;
            }
            KeyCode::Enter => {
                let (selected, effort) = (picker.selected, picker.effort);
                if let Some(id) = self.filtered_models().get(selected).map(|m| m.id.clone()) {
                    self.picker = None;
                    self.set_model(id);
                    self.apply_effort(EFFORT_CHOICES[effort].0);
                }
            }
            _ => {}
        }
    }

    pub(super) fn set_model(&mut self, id: String) {
        if id == self.settings.model.name {
            return;
        }
        let note = if self.is_running() {
            " (takes effect on your next message)"
        } else {
            ""
        };
        self.entries
            .push(Entry::Info(format!("Switched model to {id}{note}.")));
        self.settings.model.name = id;
    }

    // -------------------------------------------------------- effort picker

    /// The row of [`EFFORT_CHOICES`] that's the effort in use.
    pub(super) fn effort_row(&self) -> usize {
        EFFORT_CHOICES
            .iter()
            .position(|(e, _)| *e == self.settings.model.effort)
            .unwrap_or(0)
    }

    pub(super) fn open_effort_picker(&mut self) {
        self.effort_picker = Some(self.effort_row());
    }

    pub(super) fn on_effort_picker_key(&mut self, key: KeyEvent, ctrl: bool) {
        let Some(selected) = self.effort_picker else {
            return;
        };
        let last = EFFORT_CHOICES.len() - 1;
        self.effort_picker = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => None,
            KeyCode::Char('c') if ctrl => None,
            KeyCode::Up | KeyCode::Char('k') => Some(selected.saturating_sub(1)),
            KeyCode::Char('p') if ctrl => Some(selected.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => Some((selected + 1).min(last)),
            KeyCode::Char('n') if ctrl => Some((selected + 1).min(last)),
            KeyCode::Home | KeyCode::Char('g') => Some(0),
            KeyCode::End | KeyCode::Char('G') => Some(last),
            KeyCode::Char(c @ '1'..='9') => {
                let i = c as usize - '1' as usize;
                if i <= last {
                    self.effort_picker = None;
                    self.apply_effort(EFFORT_CHOICES[i].0);
                    return;
                }
                Some(selected)
            }
            KeyCode::Enter => {
                self.effort_picker = None;
                self.apply_effort(EFFORT_CHOICES[selected].0);
                return;
            }
            _ => Some(selected),
        };
    }

    pub(super) fn apply_effort(&mut self, effort: Option<agent::Effort>) {
        if effort == self.settings.model.effort {
            return;
        }
        let note = if self.is_running() {
            " (takes effect on your next message)"
        } else {
            ""
        };
        self.settings.model.effort = effort;
        self.entries.push(Entry::Info(format!(
            "Effort set to {}{note}.",
            effort_label(effort)
        )));
    }

    pub(super) fn set_effort(&mut self, arg: Option<&str>) {
        let Some(arg) = arg else {
            self.open_effort_picker();
            return;
        };
        let effort = match agent::Effort::parse_setting(arg) {
            Ok(effort) => effort,
            Err(error) => {
                self.entries.push(Entry::Error(error.to_string()));
                return;
            }
        };
        self.apply_effort(effort);
    }

    pub(super) fn set_thinking(&mut self, arg: Option<&str>) {
        let thinking = match arg {
            None => match self.settings.model.thinking {
                agent::Thinking::Adaptive => agent::Thinking::Off,
                agent::Thinking::Off => agent::Thinking::Adaptive,
            },
            Some(arg) => match agent::Thinking::parse(arg) {
                Some(thinking) => thinking,
                None => {
                    self.entries.push(Entry::Error(format!(
                        "Unknown thinking mode: {arg} (use adaptive, on, off)"
                    )));
                    return;
                }
            },
        };
        self.settings.model.thinking = thinking;
        let note = if self.is_running() {
            " (takes effect on your next message)"
        } else {
            ""
        };
        self.entries.push(Entry::Info(format!(
            "Thinking set to {}{note}.",
            thinking.as_str()
        )));
        if thinking == agent::Thinking::Off
            && agent::models::always_thinks(&self.settings.model.name)
        {
            self.entries.push(Entry::Info(format!(
                "{} always thinks: on the Anthropic API this setting doesn't apply to it. \
                 Lower /effort to have it think less.",
                self.settings.model.name
            )));
        }
    }

    pub(super) fn set_verbose(&mut self, arg: Option<&str>) {
        let verbose = match arg.map(str::to_ascii_lowercase).as_deref() {
            None => !self.settings.ui.verbose,
            Some("on" | "true" | "yes" | "1") => true,
            Some("off" | "false" | "no" | "0") => false,
            Some(_) => {
                self.entries.push(Entry::Error(format!(
                    "Unknown verbose mode: {} (use on, off)",
                    arg.unwrap_or_default()
                )));
                return;
            }
        };
        self.settings.ui.verbose = verbose;
        self.entries.push(Entry::Info(format!(
            "Verbose output {}.",
            if verbose { "on" } else { "off" }
        )));
    }

    pub(super) fn set_vim(&mut self, arg: Option<&str>) {
        let on = match arg.map(str::to_ascii_lowercase).as_deref() {
            None => self.vim.is_none(),
            Some("on" | "true" | "yes" | "1") => true,
            Some("off" | "false" | "no" | "0") => false,
            Some(_) => {
                self.entries.push(Entry::Error(format!(
                    "Unknown vim mode: {} (use on, off)",
                    arg.unwrap_or_default()
                )));
                return;
            }
        };
        self.settings.ui.vim = on;
        if !on {
            self.vim = None;
        } else if let Some(vim) = &mut self.vim {
            vim.reset();
        } else {
            self.vim = Some(super::vim::Vim::default());
        }
        self.entries.push(Entry::Info(if on {
            "Vim mode on: Esc for Normal mode, i/a/o to type again (set vim = true under [ui] to keep it).".into()
        } else {
            "Vim mode off.".into()
        }));
    }

    /// `/prompt [lines|+|-|reset]`: how tall the prompt box is, in the current mode.
    pub(super) fn set_prompt_lines(&mut self, arg: Option<&str>) {
        let vim = self.vim.is_some();
        let default = if vim {
            crate::config::Settings::default().ui.vim_prompt_lines
        } else {
            crate::config::Settings::default().ui.prompt_lines
        };
        let current = self.prompt_min_lines();
        let lines = match arg.map(str::to_ascii_lowercase).as_deref() {
            None => current,
            Some("+") => current.saturating_add(2),
            Some("-") => current.saturating_sub(2),
            Some("reset" | "default" | "auto") => default,
            Some(n) => match n.parse::<u16>() {
                Ok(n) => n,
                Err(_) => {
                    self.entries.push(Entry::Error(format!(
                        "Unknown prompt size: {n} (use a number of lines, +, - or reset)"
                    )));
                    return;
                }
            },
        }
        .clamp(1, 100);
        if vim {
            self.settings.ui.vim_prompt_lines = lines;
        } else {
            self.settings.ui.prompt_lines = lines;
        }
        let mode = if vim { " in vim mode" } else { "" };
        let key = if vim {
            "vim_prompt_lines"
        } else {
            "prompt_lines"
        };
        self.entries.push(Entry::Info(format!(
            "The prompt box is at least {lines} line{s} tall{mode}: /prompt <lines>, + or - to change it, /prompt reset for {default}; Ctrl+T for half the screen. Set {key} = {lines} under [ui] to keep it.",
            s = if lines == 1 { "" } else { "s" },
        )));
    }

    pub(super) fn set_mouse(&mut self, arg: Option<&str>) {
        let mouse = match arg.map(str::to_ascii_lowercase).as_deref() {
            None => !self.settings.ui.mouse,
            Some("on" | "true" | "yes" | "1") => true,
            Some("off" | "false" | "no" | "0") => false,
            Some(_) => {
                self.entries.push(Entry::Error(format!(
                    "Unknown mouse mode: {} (use on, off)",
                    arg.unwrap_or_default()
                )));
                return;
            }
        };
        let result = if mouse {
            execute!(std::io::stdout(), EnableMouseCapture)
        } else {
            execute!(std::io::stdout(), DisableMouseCapture)
        };
        if let Err(e) = result {
            self.entries
                .push(Entry::Error(format!("Couldn't change mouse mode: {e}")));
            return;
        }
        self.settings.ui.mouse = mouse;
        self.entries.push(Entry::Info(if mouse {
            "Mouse scrolling on (hold Shift/Option to select text).".into()
        } else {
            "Mouse scrolling off (native text selection restored).".into()
        }));
    }

    /// Without an argument, shows the mode and rules.
    pub(super) fn set_permission_mode(&mut self, arg: Option<&str>) {
        let Some(arg) = arg else {
            let summary = self.permissions.lock().unwrap().describe();
            self.entries.push(Entry::Info(summary));
            return;
        };
        match permissions::Mode::parse(arg) {
            Some(mode) => self.apply_permission_mode(mode),
            None => self.entries.push(Entry::Error(format!(
                "Unknown permission mode: {arg} (use read-only, ask, accept-edits, auto)"
            ))),
        }
    }

    pub(super) fn apply_permission_mode(&mut self, mode: permissions::Mode) {
        self.permissions.lock().unwrap().mode = mode;
        self.entries.push(Entry::Info(format!(
            "Permission mode: {} ({}).",
            mode.as_str(),
            mode.describe()
        )));
    }

    pub fn take_browser_request(&mut self) -> Option<BrowserRequest> {
        self.browser_request.take()
    }

    /// Reports the outcome of a `/browser` request.
    pub fn on_browser(&mut self, result: Result<String, String>) {
        self.entries.push(match result {
            Ok(message) => Entry::Info(message),
            Err(message) => Entry::Error(message),
        });
    }

    /// Starts the conversation afresh, as `/clear` does and a dev does once its ticket has
    /// shipped. What was said stays saved as the session it was; what's said next is
    /// another.
    pub(super) fn clear_conversation(&mut self) {
        self.save_session();
        self.forget_sent();
        self.history.clear();
        self.thread = None;
        self.checkpoints.clear();
        self.goal = None;
        self.context_tokens = 0;
        self.entries.clear();
        self.transcript.invalidate_from(0);
        self.session_id = session::new_id();
        self.session_created = session::now();
    }

    pub(super) fn command(&mut self, cmd: &str) {
        match cmd.split_whitespace().next().unwrap_or("") {
            "/quit" | "/exit" => self.should_quit = true,
            "/detach" if self.detachable => self.detach_requested = true,
            "/detach" => self.entries.push(Entry::Error(
                "This session runs in this terminal (--foreground), so it can't detach.".into(),
            )),
            "/clear" if self.is_running() => self.entries.push(Entry::Error(
                "Can't clear while the agent is running (Esc to interrupt first).".into(),
            )),
            "/clear" => {
                self.clear_conversation();
                self.forget_ticket();
                self.permissions.lock().unwrap().clear_session();
                self.entries
                    .push(Entry::Info("Conversation cleared.".into()));
            }
            #[cfg(unix)]
            "/sessions" => self.open_sessions_picker(),
            "/chef" => match cmd.split_whitespace().nth(1) {
                None | Some("on") => self.chef_command(),
                Some("off" | "stop") => self.stop_chef(),
                Some(_) => self
                    .entries
                    .push(Entry::Error("Usage: /chef [on|off]".into())),
            },
            "/factory" => self.factory_command(),
            "/prs" => self.prs_command(),
            "/dev" => self.dev_command(cmd["/dev".len()..].trim()),
            "/go" => self.verdict_command(true, ""),
            "/nogo" => self.verdict_command(false, cmd["/nogo".len()..].trim()),
            "/resume" | "/continue" => self.resume_command(cmd.split_whitespace().nth(1)),
            "/add-dir" => self.add_dir(cmd["/add-dir".len()..].trim()),
            "/rm-dir" | "/remove-dir" => {
                let name = cmd.split_whitespace().next().unwrap_or_default();
                self.rm_dir(cmd[name.len()..].trim())
            }
            "/goal" => self.goal_command(cmd["/goal".len()..].trim()),
            "/help" => self.help_scroll = Some(0),
            "/thinking" => self.set_thinking(cmd.split_whitespace().nth(1)),
            "/verbose" => self.set_verbose(cmd.split_whitespace().nth(1)),
            "/mouse" => self.set_mouse(cmd.split_whitespace().nth(1)),
            "/vim" => self.set_vim(cmd.split_whitespace().nth(1)),
            "/prompt" => self.set_prompt_lines(cmd.split_whitespace().nth(1)),
            "/copy" => match cmd.split_whitespace().nth(1) {
                None => self.copy_clipboard(false),
                Some("all") => self.copy_clipboard(true),
                Some(_) => self.entries.push(Entry::Error("Usage: /copy [all]".into())),
            },
            "/paste" => self.paste_clipboard(),
            "/compact" => {
                let rest = cmd["/compact".len()..].trim();
                self.compact((!rest.is_empty()).then(|| rest.to_string()));
            }
            "/model" | "/models" => match cmd.split_whitespace().nth(1) {
                Some(id) => self.set_model(id.to_string()),
                None => self.open_picker(),
            },
            "/effort" => self.set_effort(cmd.split_whitespace().nth(1)),
            "/undo" => self.undo(),
            "/login" => self.login(),
            "/backend" => self.switch_backend(cmd.split_whitespace().nth(1)),
            "/rewind" => self.open_rewind_picker(),
            "/diff" => self.open_diff(cmd["/diff".len()..].trim()),
            "/permissions" => self.set_permission_mode(cmd.split_whitespace().nth(1)),
            "/mcp" => self.mcp_command(),
            "/browser" => match cmd.split_whitespace().nth(1) {
                None | Some("on") => self.browser_request = Some(BrowserRequest::Open),
                Some("off") => self.browser_request = Some(BrowserRequest::Close),
                Some(_) => self
                    .entries
                    .push(Entry::Error("Usage: /browser [on|off]".into())),
            },
            "/artifacts" => match cmd.split_whitespace().nth(1) {
                None => self.open_artifact(),
                Some("files") => self.list_artifacts(),
                Some(_) => self
                    .entries
                    .push(Entry::Error("Usage: /artifacts [files]".into())),
            },
            "/web" => match cmd.split_whitespace().nth(1) {
                None | Some("on" | "lan") => self.open_web(),
                Some("local") => self.web_request = Some(WebRequest::Open { lan: false }),
                Some("off") => self.web_request = Some(WebRequest::Close),
                Some("remote") => self
                    .entries
                    .push(Entry::Error("Remote access is /remote now.".into())),
                Some(_) => self
                    .entries
                    .push(Entry::Error("Usage: /web [local|off]".into())),
            },
            "/remote" => match cmd.split_whitespace().nth(1) {
                None | Some("on") => self.open_remote(),
                Some("off") => self.web_request = Some(WebRequest::Remote { on: false }),
                Some(key) if key.starts_with("thk_") => self.set_hub_key(key),
                Some(_) => self
                    .entries
                    .push(Entry::Error("Usage: /remote [off|<key>]".into())),
            },
            other => self.entries.push(Entry::Error(format!(
                "Unknown command: {other} (type /help to see all commands)"
            ))),
        }
    }
}

/// The models to offer when the backend can't list its own.
pub(super) fn fallback_models(backend: &crate::backend::Backend) -> Vec<ModelInfo> {
    match backend {
        // A provider's built-in list is the model it's configured with.
        crate::backend::Backend::Compat(compat) => vec![ModelInfo {
            id: compat.default_model.clone(),
            name: compat.default_model.clone(),
        }],
        _ => FALLBACK_MODELS
            .iter()
            .map(|(id, name)| ModelInfo {
                id: id.to_string(),
                name: name.to_string(),
            })
            .collect(),
    }
}
