//! Choosing where inference comes from: `/backend`, its picker, OpenAI-compatible
//! providers, and Claude Code, Codex and Antigravity logins (`/login`, adding and removing
//! accounts).

use crossterm::event::{KeyCode, KeyEvent};

use super::{App, AppEvent};
use crate::backend::{self, Backend, Kind, logins};
use crate::session::Entry;

pub(super) struct Picker {
    pub selected: usize,
    /// Still checking which CLI logins exist.
    pub loading: bool,
}

/// A row of the backend picker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Choice {
    Api,
    /// An index into `[backend.providers]`.
    Provider(usize),
    /// An index into `App::logins`.
    Login(usize),
    /// Sign in to another account of a CLI.
    AddLogin(Kind),
    /// Update a CLI to its latest release (its new models come with it).
    Update(Kind),
}

/// Kinds of CLI login the picker lists, in order.
const LOGIN_KINDS: [Kind; 3] = [Kind::ClaudeCode, Kind::Codex, Kind::Antigravity];
/// Kinds of CLI login the picker can add (Antigravity has only one).
const ADDABLE_KINDS: [Kind; 2] = [Kind::ClaudeCode, Kind::Codex];

/// A row's identity: [`Choice::Login`] indexes shift when the list is refreshed.
#[derive(Clone, PartialEq, Eq, Debug)]
enum ChoiceKey {
    Api,
    Provider(String),
    Login(Kind, Option<std::path::PathBuf>),
    AddLogin(Kind),
    Update(Kind),
}

/// Something asked before there was a backend to ask it of: it goes out once one is
/// chosen (and signed in), so a ticket a factory sent a dev that had none isn't lost.
pub(super) struct Held {
    /// What was typed or sent, or what the conversation shows of `prompt`.
    pub shown: String,
    /// What goes to the model, when that isn't `shown` handled as if typed again.
    pub prompt: Option<String>,
}

/// A CLI sign-in for the event loop to run (it needs the terminal).
pub struct LoginRequest {
    pub login: Backend,
    /// A new account from the picker; its directory is removed if sign-in fails.
    pub(super) adding: bool,
    /// Nobody asked for it: a turn was refused for want of it (see `sign_in.rs`). It runs
    /// only where there's a terminal to run it in.
    pub(super) auto: bool,
}

impl App {
    /// Footer label; with several logins of the same CLI, the account tells them apart.
    pub(super) fn backend_label(&self) -> String {
        let kind = self.backend.kind();
        let logins = self.logins.iter().filter(|l| l.kind() == kind).count();
        if kind.is_login() && logins > 1 {
            self.backend.label_with_account()
        } else {
            self.backend.label()
        }
    }

    /// The API, the providers with a key, each CLI's logins, then a row to add an
    /// account of each CLI and one to update each CLI that's installed.
    pub(super) fn backend_choices(&self) -> Vec<Choice> {
        let mut choices = vec![Choice::Api];
        choices.extend(
            self.settings
                .backend
                .providers
                .iter()
                .enumerate()
                .filter(|(_, (name, provider))| provider.key_set() || self.is_provider(name))
                .map(|(i, _)| Choice::Provider(i)),
        );
        for kind in LOGIN_KINDS {
            choices.extend(
                (0..self.logins.len())
                    .filter(|&i| self.logins[i].kind() == kind)
                    .map(Choice::Login),
            );
        }
        choices.extend(ADDABLE_KINDS.map(Choice::AddLogin));
        choices.extend(
            logins::UPDATABLE
                .into_iter()
                .filter(|&kind| self.logins.iter().any(|l| l.kind() == kind))
                .map(Choice::Update),
        );
        choices
    }

    pub(super) fn is_current(&self, choice: Choice) -> bool {
        match choice {
            Choice::Api => matches!(self.backend, Backend::Api(_)),
            Choice::Provider(i) => self.provider_name(i).is_some_and(|n| self.is_provider(n)),
            Choice::Login(i) => self
                .logins
                .get(i)
                .is_some_and(|l| l.same_login(&self.backend)),
            Choice::AddLogin(_) | Choice::Update(_) => false,
        }
    }

    /// Whether the current backend is the provider called `name`.
    fn is_provider(&self, name: &str) -> bool {
        matches!(&self.backend, Backend::Compat(c) if c.name == name)
    }

    pub(super) fn provider_name(&self, i: usize) -> Option<&str> {
        self.settings
            .backend
            .providers
            .keys()
            .nth(i)
            .map(String::as_str)
    }

    /// The row to start on: the current backend, or with none yet, the first signed-in
    /// login (or the API when there's a key to use it with).
    fn current_choice(&self) -> usize {
        let choices = self.backend_choices();
        let first_login = || {
            choices
                .iter()
                .position(|c| matches!(*c, Choice::Login(i) if self.logins[i].signed_in()))
        };
        choices
            .iter()
            .position(|&c| self.is_current(c))
            .or_else(|| {
                let unset = matches!(self.backend, Backend::Unset);
                (unset && self.settings.backend.missing_key().is_some())
                    .then(first_login)
                    .flatten()
            })
            .unwrap_or(0)
    }

    /// At startup without a backend: says why and opens the picker, unless another
    /// picker (`--resume`) is already open; the first prompt opens it then.
    pub fn ask_for_backend(&mut self) {
        let key = self
            .settings
            .backend
            .missing_key()
            .unwrap_or_else(|| "ANTHROPIC_API_KEY".into());
        self.entries.push(Entry::Info(format!(
            "{key} isn't set. Choose a backend to get started (/backend)."
        )));
        if self.resume_picker.is_none() {
            self.open_backend_picker();
        }
    }

    /// With no backend yet, opens the picker instead of starting a turn, and keeps what was
    /// asked (`shown`, or `prompt` shown as `shown`) to send once a backend is chosen. In
    /// the terminal it's in the input too. Returns whether it did.
    pub(super) fn refuse_without_backend(&mut self, shown: &str, prompt: Option<&str>) -> bool {
        if !matches!(self.backend, Backend::Unset) {
            return false;
        }
        self.entries.push(Entry::Info(
            "Choose a backend first: what you asked goes out once you have.".into(),
        ));
        if self.input.is_empty() && prompt.is_none() {
            self.input = shown.to_string();
            self.cursor = self.input.len();
        }
        // Asked again before a backend was chosen: it's still only sent once.
        let again = self
            .held
            .iter()
            .any(|h| h.shown == shown && h.prompt.as_deref() == prompt);
        if !again {
            self.held.push(Held {
                shown: shown.to_string(),
                prompt: prompt.map(str::to_string),
            });
        }
        self.open_backend_picker();
        true
    }

    /// Whether something waits for a backend to be chosen.
    pub(super) fn holds_for_backend(&self) -> bool {
        !self.held.is_empty()
    }

    /// There's a backend now: what was asked before it goes out, if it can be asked yet.
    pub(super) fn send_held(&mut self) {
        // One turn at a time, in order: the rest go once its turn is over.
        while !self.held.is_empty()
            && !matches!(self.backend, Backend::Unset)
            && self.backend.signed_in()
            && !self.is_running()
        {
            let next = self.held.remove(0);
            // It's in the input too, if it was typed here: it's sent now, not left to send
            // again.
            if self.input.trim() == next.shown.trim() {
                self.input.clear();
                self.cursor = 0;
            }
            match next.prompt {
                Some(prompt) => self.send_prompt_as(next.shown, prompt),
                None => self.submit_text(next.shown),
            }
        }
    }

    /// `/login`: signs in to the current CLI login again (or switches its account).
    pub(super) fn login(&mut self) {
        match &self.backend {
            Backend::Unset => self.open_backend_picker(),
            Backend::Api(_) => self.entries.push(Entry::Info(
                "This session uses the Anthropic API with ANTHROPIC_API_KEY. To use a Claude \
Code, Codex or Antigravity sign-in instead, pick one with /backend."
                    .into(),
            )),
            Backend::Compat(compat) => self.entries.push(Entry::Info(format!(
                "{}. To use a Claude Code, Codex or Antigravity sign-in instead, pick one with \
/backend.",
                compat.no_login()
            ))),
            _ if self.is_running() => self.entries.push(Entry::Error(
                "Can't sign in while the agent is running (Esc to interrupt first).".into(),
            )),
            login => {
                self.login_request = Some(LoginRequest {
                    login: login.clone(),
                    adding: false,
                    auto: false,
                })
            }
        }
    }

    /// `/backend <kind>` switches directly (`claude-code`, `codex` and `antigravity` are the
    /// default logins,
    /// a provider's name its API); without an argument it opens the picker. The
    /// conversation carries over.
    pub(super) fn switch_backend(&mut self, arg: Option<&str>) {
        let Some(arg) = arg else {
            self.open_backend_picker();
            return;
        };
        let mut settings = self.settings.backend.clone();
        if let Err(e) = settings.select(arg) {
            self.entries.push(Entry::Error(e.to_string()));
            return;
        }
        if self.refuse_while_running() {
            return;
        }
        let kind = settings.kind;
        let current = match &self.backend {
            Backend::Unset => false,
            Backend::Compat(c) => kind == Kind::Compat && c.name == settings.provider,
            backend => backend.kind() == kind && backend.login_dir().is_none(),
        };
        if current {
            self.entries.push(Entry::Info(format!(
                "Already using {}.",
                self.backend_label()
            )));
            return;
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = Backend::connect(&settings)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppEvent::Backend(result));
        });
    }

    fn refuse_while_running(&mut self) -> bool {
        if self.is_running() {
            self.entries.push(Entry::Error(
                "Can't switch backends while the agent is running (Esc to interrupt first).".into(),
            ));
        }
        self.is_running()
    }

    /// Makes `backend` current. A CLI session from before doesn't hold the turns made
    /// since, so the next turn starts a new one.
    fn set_backend(&mut self, backend: Backend) {
        if backend.kind().is_login() {
            self.remember_login(backend.clone());
        }
        if let Some(model) = backend.model_after(&self.backend, &self.settings.model.name) {
            self.entries
                .push(Entry::Info(format!("Switched model to {model}.")));
            self.settings.model.name = model;
        }
        self.settings.backend.kind = backend.kind();
        if let Backend::Compat(compat) = &backend {
            self.settings.backend.provider = compat.name.clone();
        }
        self.backend = backend;
        self.thread = None;
        self.models = None;
        self.models_at = None;
        self.tell_factory_backend();
    }

    pub(super) fn remember_login(&mut self, login: Backend) {
        match self.logins.iter_mut().find(|l| l.same_login(&login)) {
            Some(known) => *known = login,
            None => self.logins.push(login),
        }
    }

    pub(super) fn on_backend(&mut self, result: Result<Backend, String>) {
        match result {
            Ok(backend) => self.use_backend(backend),
            Err(e) => self
                .entries
                .push(Entry::Error(format!("Couldn't switch backends: {e}"))),
        }
    }

    fn use_backend(&mut self, backend: Backend) {
        self.set_backend(backend);
        let note = if self.is_running() {
            " (takes effect on your next message)"
        } else {
            ""
        };
        self.entries.push(Entry::Info(format!(
            "Switched to {}{note}. The conversation continues.",
            self.backend_label()
        )));
        if self.backend.signed_in() {
            self.send_held();
        } else {
            self.entries.push(Entry::Info(format!(
                "{} isn't signed in; starting sign-in…",
                self.backend.kind().cli_name()
            )));
            self.login_request = Some(LoginRequest {
                login: self.backend.clone(),
                adding: false,
                auto: false,
            });
        }
    }

    pub fn take_login_request(&mut self) -> Option<LoginRequest> {
        self.login_request.take()
    }

    pub fn on_login(&mut self, request: LoginRequest, result: anyhow::Result<()>) {
        let LoginRequest { login, adding, .. } = request;
        if let Err(e) = result {
            let error = format!("{e:#}");
            self.entries.push(Entry::Error(error.clone()));
            self.sign_in_failed(&error);
            if adding {
                tokio::spawn(async move {
                    let _ = logins::remove(&login).await;
                });
            } else {
                // Keep what the refresh learned (e.g. still signed in to the old account).
                self.remember_login(login.clone());
                if login.same_login(&self.backend) {
                    self.backend = login;
                    self.tell_factory_backend();
                }
            }
            return;
        }
        if adding
            && let Some(existing) = self.logins.iter().find(|l| l.same_account(&login)).cloned()
        {
            tokio::spawn(async move {
                let _ = logins::remove(&login).await;
            });
            self.entries.push(Entry::Info(format!(
                "That account is already signed in ({}).",
                existing.label_with_account()
            )));
            if !existing.same_login(&self.backend) {
                self.use_backend(existing);
            }
            return;
        }
        let who = login
            .email()
            .map(|email| format!(" as {email}"))
            .unwrap_or_default();
        self.entries.push(Entry::Info(format!(
            "Signed in to {}{who} ({}).",
            login.kind().cli_name(),
            login.label()
        )));
        if adding || login.same_login(&self.backend) {
            self.set_backend(login);
            // What a sign-in that ran out had stopped goes on, and what waited for a backend.
            self.signed_in_again();
            self.send_held();
        } else {
            self.remember_login(login);
        }
        self.warn_of_expiry();
    }

    // -------------------------------------------------------- picker

    pub(super) fn open_backend_picker(&mut self) {
        self.backend_picker = Some(Picker {
            selected: self.current_choice(),
            loading: true,
        });
        let settings = self.settings.backend.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let (logins, errors) = logins::list(&settings).await;
            let _ = tx.send(AppEvent::Logins(logins, errors));
        });
    }

    pub(super) fn on_logins(&mut self, list: Vec<Backend>, errors: Vec<String>) {
        let selected = self.backend_picker.as_ref().and_then(|p| {
            self.backend_choices()
                .get(p.selected)
                .map(|&c| self.choice_key(c))
        });
        for error in errors {
            self.entries
                .push(Entry::Error(format!("Couldn't list logins of {error}")));
        }
        // A CLI that couldn't be listed keeps the logins known from before.
        let listed: Vec<Kind> = list.iter().map(Backend::kind).collect();
        self.logins.retain(|l| !listed.contains(&l.kind()));
        self.logins.extend(list);
        // The current login stays listed even if it was signed out meanwhile.
        if self.backend.kind().is_login() {
            match self.logins.iter().find(|l| l.same_login(&self.backend)) {
                Some(fresh) => {
                    self.backend = fresh.clone();
                    self.tell_factory_backend();
                }
                None => self.logins.push(self.backend.clone()),
            }
        }
        let current = self.current_choice();
        // Keep a moved selection on the same row; otherwise the current one.
        let moved = match selected {
            Some(ChoiceKey::Api) | None => None,
            Some(key) => self
                .backend_choices()
                .into_iter()
                .position(|c| self.choice_key(c) == key),
        };
        if let Some(picker) = &mut self.backend_picker {
            picker.loading = false;
            picker.selected = moved.unwrap_or(current);
        }
    }

    /// What a row stands for, stable across refreshes of the login list.
    fn choice_key(&self, choice: Choice) -> ChoiceKey {
        match choice {
            Choice::Api => ChoiceKey::Api,
            Choice::Provider(i) => {
                ChoiceKey::Provider(self.provider_name(i).unwrap_or_default().to_string())
            }
            Choice::Login(i) => ChoiceKey::Login(
                self.logins[i].kind(),
                self.logins[i].login_dir().map(Into::into),
            ),
            Choice::AddLogin(kind) => ChoiceKey::AddLogin(kind),
            Choice::Update(kind) => ChoiceKey::Update(kind),
        }
    }

    pub(super) fn on_backend_picker_key(&mut self, key: KeyEvent, ctrl: bool) {
        let choices = self.backend_choices();
        let Some(picker) = &mut self.backend_picker else {
            return;
        };
        let last = choices.len() - 1;
        let selected = picker.selected.min(last);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.backend_picker = None,
            KeyCode::Char('c') if ctrl => self.backend_picker = None,
            KeyCode::Up | KeyCode::Char('k') => picker.selected = selected.saturating_sub(1),
            KeyCode::Char('p') if ctrl => picker.selected = selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => picker.selected = (selected + 1).min(last),
            KeyCode::Char('n') if ctrl => picker.selected = (selected + 1).min(last),
            KeyCode::Home | KeyCode::Char('g') => picker.selected = 0,
            KeyCode::End | KeyCode::Char('G') => picker.selected = last,
            KeyCode::Char(c @ '1'..='9') if (c as usize - '1' as usize) <= last => {
                self.pick(choices[c as usize - '1' as usize]);
            }
            KeyCode::Enter => self.pick(choices[selected]),
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('d') => {
                if let Choice::Login(i) = choices[selected] {
                    self.remove_login(i);
                }
            }
            _ => {}
        }
    }

    /// A row of the picker was picked. It closes, except for an update, whose row shows
    /// how it's going.
    fn pick(&mut self, choice: Choice) {
        if !matches!(choice, Choice::Update(_)) {
            self.backend_picker = None;
        }
        self.choose(choice);
    }

    pub(super) fn scroll_backend_picker(&mut self, up: bool) {
        let last = self.backend_choices().len() - 1;
        if let Some(picker) = &mut self.backend_picker {
            picker.selected = if up {
                picker.selected.saturating_sub(1)
            } else {
                (picker.selected + 1).min(last)
            };
        }
    }

    fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Api => self.switch_backend(Some(backend::Kind::Api.as_str())),
            Choice::Provider(i) => {
                if let Some(name) = self.provider_name(i).map(str::to_string) {
                    self.switch_backend(Some(&name));
                }
            }
            Choice::Login(i) => {
                if self.refuse_while_running() {
                    return;
                }
                if self.is_current(choice) {
                    self.entries.push(Entry::Info(format!(
                        "Already using {}.",
                        self.backend_label()
                    )));
                    return;
                }
                let login = self.logins[i].clone();
                self.use_backend(login);
            }
            Choice::AddLogin(kind) => {
                if self.refuse_while_running() {
                    return;
                }
                match logins::new_login(kind, &self.settings.backend) {
                    Ok(login) => {
                        self.login_request = Some(LoginRequest {
                            login,
                            adding: true,
                            auto: false,
                        });
                    }
                    Err(e) => self
                        .entries
                        .push(Entry::Error(format!("Couldn't add an account: {e:#}"))),
                }
            }
            Choice::Update(kind) => self.update_cli(kind),
        }
    }

    /// Whether `kind`'s CLI is being updated.
    pub(super) fn is_updating(&self, kind: Kind) -> bool {
        self.updating.contains(&kind)
    }

    /// Updates `kind`'s CLI to its latest release, in the background.
    fn update_cli(&mut self, kind: Kind) {
        let name = kind.cli_name();
        if self.is_updating(kind) {
            self.entries
                .push(Entry::Info(format!("{name} is already being updated.")));
            return;
        }
        // A turn of this CLI could lose the files it runs from midway.
        if self.is_running() && self.backend.kind() == kind {
            self.entries.push(Entry::Error(format!(
                "Can't update {name} while it's running a turn (Esc to interrupt first)."
            )));
            return;
        }
        self.updating.push(kind);
        self.entries.push(Entry::Info(format!(
            "Updating {name} to its latest release…"
        )));
        let settings = self.settings.backend.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = logins::update(kind, &settings)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppEvent::CliUpdated(kind, result));
        });
    }

    pub(super) fn on_cli_updated(&mut self, kind: Kind, result: Result<(String, String), String>) {
        self.updating.retain(|&k| k != kind);
        let name = kind.cli_name();
        match result {
            Ok((before, after)) if before == after => self
                .entries
                .push(Entry::Info(format!("{name} is up to date ({after})."))),
            Ok((before, after)) => {
                // Its service may offer models the old release wasn't told of: the next
                // /model asks again.
                if self.backend.kind() == kind {
                    self.models_at = None;
                }
                self.entries.push(Entry::Info(format!(
                    "Updated {name}: {before} → {after}. Its new models are in /model."
                )));
            }
            Err(e) => self
                .entries
                .push(Entry::Error(format!("Couldn't update {name}: {e}"))),
        }
    }

    fn remove_login(&mut self, i: usize) {
        let login = self.logins[i].clone();
        if !logins::is_added(&login) {
            let logout = match login.kind() {
                Kind::Codex => "codex logout",
                Kind::Antigravity => "agy` and then `/logout",
                _ => "claude auth logout",
            };
            self.entries.push(Entry::Error(format!(
                "Only accounts added here can be removed here. To sign this one out, run \
`{logout}`."
            )));
            return;
        }
        if login.same_login(&self.backend) {
            self.entries.push(Entry::Error(
                "That's the current backend; switch to another one before removing it.".into(),
            ));
            return;
        }
        self.logins.remove(i);
        let last = self.backend_choices().len() - 1;
        if let Some(picker) = &mut self.backend_picker {
            picker.selected = picker.selected.min(last);
        }
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let label = login.label_with_account();
            let result = logins::remove(&login)
                .await
                .map(|()| label)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(AppEvent::LoginRemoved(result));
        });
    }

    pub(super) fn on_login_removed(&mut self, result: Result<String, String>) {
        self.entries.push(match result {
            Ok(label) => Entry::Info(format!("Removed {label}.")),
            Err(e) => Entry::Error(format!("Couldn't remove the account: {e}")),
        });
    }
}

// ------------------------------------------------------------ the page's picker

/// What a login is called in the page's picker, and what it sends back to be chosen.
fn login_id(login: &Backend) -> String {
    let dir = login
        .login_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    format!("login:{}:{dir}", login.kind().as_str())
}

/// The page's backend picker: each CLI's logins (Claude Code's first), the API, the
/// providers with a key, and a row to sign in to another Claude Code account. Claude Code
/// has a row even when it isn't installed, saying so. Those `waiting` to be asked aren't
/// known to be missing yet.
pub(super) fn web_rows(
    current: &Backend,
    logins: &[Backend],
    waiting: &[Kind],
    updating: &[Kind],
    settings: &backend::BackendSettings,
) -> Vec<tamale_core::wire::BackendRow> {
    use tamale_core::wire::BackendRow;
    let mut rows = Vec::new();
    for kind in LOGIN_KINDS {
        let of_kind: Vec<&Backend> = logins.iter().filter(|l| l.kind() == kind).collect();
        if of_kind.is_empty() {
            if kind == Kind::ClaudeCode && !waiting.contains(&kind) {
                rows.push(BackendRow {
                    id: format!("login:{}:", kind.as_str()),
                    label: kind.cli_name().into(),
                    detail: "The claude CLI isn't installed on this machine".into(),
                    ..BackendRow::default()
                });
            }
            continue;
        }
        let several = of_kind.len() > 1;
        for login in of_kind {
            let signed_in = login.signed_in();
            // Only Claude Code's sign-in can be made from a page; the others take a terminal.
            let here = kind == Kind::ClaudeCode && cfg!(unix);
            let detail = if signed_in {
                String::new()
            } else if here {
                "Not signed in: choosing it signs in".into()
            } else {
                "Not signed in: that takes a terminal (tamale attach, then /login)".into()
            };
            rows.push(BackendRow {
                id: login_id(login),
                label: if several || signed_in {
                    login.label_with_account()
                } else {
                    login.label()
                },
                detail,
                current: login.same_login(current),
                ready: signed_in,
                enabled: signed_in || here,
            });
        }
    }
    let key = backend::api_key_set();
    rows.push(BackendRow {
        id: Kind::Api.as_str().into(),
        label: Kind::Api.cli_name().into(),
        detail: if key {
            String::new()
        } else {
            "Needs ANTHROPIC_API_KEY where this session runs".into()
        },
        current: matches!(current, Backend::Api(_)),
        ready: key,
        enabled: key,
    });
    for (name, provider) in &settings.providers {
        let is_current = matches!(current, Backend::Compat(c) if &c.name == name);
        if !provider.key_set() && !is_current {
            continue;
        }
        rows.push(BackendRow {
            id: format!("provider:{name}"),
            label: name.clone(),
            current: is_current,
            ready: true,
            enabled: true,
            ..BackendRow::default()
        });
    }
    if cfg!(unix) && logins.iter().any(|l| l.kind() == Kind::ClaudeCode) {
        rows.push(BackendRow {
            id: format!("add:{}", Kind::ClaudeCode.as_str()),
            label: "Sign in to another Claude Code account…".into(),
            enabled: true,
            ..BackendRow::default()
        });
    }
    for kind in logins::UPDATABLE {
        if !logins.iter().any(|l| l.kind() == kind) {
            continue;
        }
        let busy = updating.contains(&kind);
        rows.push(BackendRow {
            id: format!("update:{}", kind.as_str()),
            label: format!("Update {}", kind.cli_name()),
            detail: if busy {
                "Updating…".into()
            } else {
                "To its latest release, with its newest models".into()
            },
            enabled: !busy,
            ..BackendRow::default()
        });
    }
    rows
}

impl App {
    /// The page's backend picker wants the list: the logins are looked up afresh, and the
    /// app keeps what was found, so the row the page picks is one it knows. `reply` is given
    /// the list as far as it's known, at once and again as each CLI answers (`checking` until
    /// the last has): one that takes seconds to doesn't hold up those that don't.
    pub fn web_backends(
        &self,
        seq: u64,
        reply: impl Fn(serde_json::Value) + Send + 'static,
    ) -> futures::future::BoxFuture<'static, ()> {
        use futures::{FutureExt, StreamExt};
        let settings = self.settings.backend.clone();
        let current = self.backend.clone();
        let tx = self.tx.clone();
        let mut logins = self.logins.clone();
        let mut waiting: Vec<Kind> = logins::LISTED.to_vec();
        let mut errors: Vec<String> = Vec::new();
        let updating = self.updating.clone();
        let said = move |logins: &[Backend], waiting: &[Kind], errors: &[String]| {
            let rows = web_rows(&current, logins, waiting, &updating, &settings);
            serde_json::json!({
                "t": "backends", "seq": seq, "rows": rows, "errors": errors,
                "checking": !waiting.is_empty(),
            })
        };
        reply(said(&logins, &waiting, &errors));
        let settings = self.settings.backend.clone();
        async move {
            let mut asked: futures::stream::FuturesUnordered<_> = logins::LISTED
                .into_iter()
                .map(|kind| {
                    let settings = &settings;
                    async move { (kind, logins::list_of(kind, settings).await) }
                })
                .collect();
            while let Some((kind, (found, error))) = asked.next().await {
                waiting.retain(|waits| *waits != kind);
                // One that couldn't be asked keeps the logins known from before.
                if error.is_none() {
                    logins.retain(|login| login.kind() != kind);
                    logins.extend(found.iter().cloned());
                }
                errors.extend(error);
                if !found.is_empty() {
                    let _ = tx.send(AppEvent::Logins(found, Vec::new()));
                }
                reply(said(&logins, &waiting, &errors));
            }
        }
        .boxed()
    }

    /// The page chose row `id` of its backend picker (see [`web_rows`]).
    pub fn web_choose_backend(&mut self, id: &str) {
        let (what, rest) = id.split_once(':').unwrap_or((id, ""));
        let choice = match what {
            "api" => Some(Choice::Api),
            "provider" => {
                self.switch_backend(Some(rest));
                return;
            }
            "add" => Kind::parse(rest).map(Choice::AddLogin),
            "update" => Kind::parse(rest).map(Choice::Update),
            "login" => {
                let (kind, dir) = rest.split_once(':').unwrap_or((rest, ""));
                let kind = Kind::parse(kind);
                self.logins
                    .iter()
                    .position(|l| {
                        let at = l.login_dir().map(|d| d.display().to_string());
                        Some(l.kind()) == kind && at.unwrap_or_default() == dir
                    })
                    .map(Choice::Login)
            }
            _ => None,
        };
        match choice {
            Some(choice) => self.choose(choice),
            None => self.entries.push(Entry::Error(
                "That backend isn't listed any more: open the list again.".into(),
            )),
        }
    }

    /// What the page says while there's no backend, above the prompt.
    pub(super) fn backend_needed_view(&self) -> Option<tamale_core::wire::BackendNeeded> {
        if !matches!(self.backend, Backend::Unset) {
            return None;
        }
        let key = self
            .settings
            .backend
            .missing_key()
            .unwrap_or_else(|| "ANTHROPIC_API_KEY".into());
        Some(tamale_core::wire::BackendNeeded {
            text: format!("{key} isn't set where this session runs. Choose a backend to use."),
            waiting: self.holds_for_backend(),
        })
    }
}
