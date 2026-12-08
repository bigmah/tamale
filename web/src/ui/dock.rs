//! Below the chat: the agent's approvals and questions, the voice card, and the prompt.

use dioxus::prelude::*;
use serde_json::json;

use crate::app::{ARTIFACT_PROMPT, App, LESSON_PROMPT, PROMPT, VIDEO_PROMPT, spawn_session};
use crate::host;
use crate::icons::{I, icon, send_icons};

/// Commands, in the order the menu offers them; `local` ones run in the page.
pub struct Command {
    pub name: &'static str,
    pub args: &'static str,
    pub desc: &'static str,
    pub local: bool,
}

/// What a command takes, where it's one of a few things: each with what it does. An empty
/// value is the command alone. The menu offers them once the command is typed.
fn values(name: &str) -> &'static [(&'static str, &'static str)] {
    match name {
        "/effort" => &[
            ("low", "Least thinking: the quickest replies"),
            ("medium", ""),
            ("high", ""),
            ("xhigh", ""),
            ("max", "Most thinking"),
            ("default", "The model's own"),
        ],
        "/thinking" => &[("", "Toggle adaptive thinking"), ("on", ""), ("off", "")],
        "/permissions" => &[
            ("", "Show the rules"),
            ("read-only", "Nothing that changes anything runs"),
            ("ask", "Asks before edits and commands"),
            ("accept-edits", "Edits run; commands are asked about"),
            ("auto", "Nothing is asked about"),
        ],
        "/goal" => &[
            ("", "Show the goal"),
            ("pause", "Stop working toward it for now"),
            ("resume", "Pick it up again"),
            ("clear", "Drop it"),
        ],
        "/add-dir" => &[
            ("", "Browse for a directory"),
            ("list", "List what's in scope"),
        ],
        "/chef" => &[("", "Go to the chef"), ("off", "Stop it, wherever it runs")],
        "/copy" => &[("", "The latest reply"), ("all", "The whole conversation")],
        _ => &[],
    }
}

/// One row of the menu over the prompt: a command, or something for the command typed.
#[derive(Clone, PartialEq, Debug)]
pub struct Choice {
    pub name: String,
    pub args: &'static str,
    pub desc: String,
    /// Whether it runs in the page.
    pub local: bool,
    /// What choosing it puts in the prompt.
    pub fill: String,
    /// Whether that's whole, and so sent: a command that takes nothing, or what it takes.
    pub run: bool,
}

/// What the menu needs of the session to say what a command can take.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Session {
    /// The directories added to the scope, which `/rm-dir` takes back out.
    pub dirs: Vec<String>,
    /// Whether it's a dev, which has a verdict to give.
    pub dev: bool,
}

impl Session {
    pub fn of(app: App) -> Session {
        Session {
            dirs: app
                .status
                .peek()
                .as_ref()
                .map(|s| s.dirs.clone())
                .unwrap_or_default(),
            dev: app.dev.peek().is_some(),
        }
    }
}

pub const COMMANDS: &[Command] = &[
    Command {
        name: "/review",
        args: "",
        desc: "Show the code and its uncommitted changes; /review <path> opens a file there",
        local: true,
    },
    Command {
        name: "/help",
        args: "",
        desc: "Commands and shortcuts",
        local: true,
    },
    Command {
        name: "/model",
        args: "[id]",
        desc: "Pick a model from the list, or switch to one: /model <id>",
        local: false,
    },
    Command {
        name: "/effort",
        args: "<level>",
        desc: "low, medium, high, xhigh, max or default",
        local: false,
    },
    Command {
        name: "/thinking",
        args: "[on|off]",
        desc: "Toggle adaptive thinking",
        local: false,
    },
    Command {
        name: "/permissions",
        args: "[mode]",
        desc: "Show the rules, or set read-only, ask, accept-edits, auto",
        local: false,
    },
    Command {
        name: "/mcp",
        args: "",
        desc: "Turn the login's MCP servers on or off for tamale",
        local: true,
    },
    Command {
        name: "/compact",
        args: "[focus]",
        desc: "Summarize the conversation to free up context",
        local: false,
    },
    Command {
        name: "/goal",
        args: "[<condition>|pause|resume|clear]",
        desc: "Keep working until the condition holds",
        local: false,
    },
    Command {
        name: "/undo",
        args: "",
        desc: "Restore files the last turn changed and drop it",
        local: false,
    },
    Command {
        name: "/add-dir",
        args: "[path]",
        desc: "Add a directory to the agent's scope; alone, browse for one",
        local: false,
    },
    Command {
        name: "/rm-dir",
        args: "<path>",
        desc: "Take a directory /add-dir added back out of the scope",
        local: false,
    },
    Command {
        name: "/backend",
        args: "",
        desc: "Choose what tamale runs on: an API key, or a Claude Code, Codex or Antigravity sign-in",
        local: true,
    },
    Command {
        name: "/factory",
        args: "",
        desc: "Go to this machine's factory, starting it if it isn't running: a board of tickets, and devs that work them",
        local: false,
    },
    Command {
        name: "/dev",
        args: "[dir]",
        desc: "Start a dev here, or in dir, and go to it: a session that takes a ticket and sees it through",
        local: false,
    },
    Command {
        name: "/go",
        args: "",
        desc: "In a dev with work up for review: ship it by the ticket's ship plan",
        local: false,
    },
    Command {
        name: "/nogo",
        args: "<feedback>",
        desc: "In a dev with work up for review: send it back with what should change",
        local: false,
    },
    Command {
        name: "/chef",
        args: "[off]",
        desc: "Go to the tamale chef, which looks after every session on your hub key",
        local: false,
    },
    Command {
        name: "/resume",
        args: "<n|id>",
        desc: "Continue a saved session",
        local: false,
    },
    Command {
        name: "/copy",
        args: "[all]",
        desc: "Copy the latest reply to the clipboard",
        local: false,
    },
    Command {
        name: "/artifacts",
        args: "",
        desc: "Browse artifacts from this and earlier sessions",
        local: true,
    },
    Command {
        name: "/learn",
        args: "[what]",
        desc: "Learn something from the ground up, part by part, with questions that check you get it; alone, what you were just discussing",
        local: true,
    },
    Command {
        name: "/video",
        args: "[what]",
        desc: "Animate something with Manim and play it here; alone, what you were just discussing",
        local: true,
    },
    Command {
        name: "/voice",
        args: "",
        desc: "Talk to tamale by voice through Gemini (needs a Gemini API key)",
        local: true,
    },
    Command {
        name: "/clear",
        args: "",
        desc: "Clear the conversation and start fresh",
        local: false,
    },
    Command {
        name: "/web off",
        args: "",
        desc: "Stop serving this page",
        local: false,
    },
    Command {
        name: "/quit",
        args: "",
        desc: "Close this session (it stays saved); in the chef, stop it",
        local: true,
    },
];

/// The menu for what is typed: the commands matching it while it's one word, then, once a
/// command is typed whole, what that command can take.
pub fn slash_choices(value: &str, session: &Session) -> Vec<Choice> {
    if !value.starts_with('/') || value.contains('\n') {
        return Vec::new();
    }
    let Some((name, typed)) = value.split_once(' ') else {
        // A verdict is a dev's to give.
        let offered = |c: &&Command| session.dev || !matches!(c.name, "/go" | "/nogo");
        let command = |c: &Command| Choice {
            name: c.name.to_string(),
            args: c.args,
            desc: c.desc.to_string(),
            local: c.local,
            fill: if c.args.is_empty() {
                c.name.to_string()
            } else {
                format!("{} ", c.name)
            },
            run: c.args.is_empty(),
        };
        let all = || COMMANDS.iter().filter(offered);
        let mut items: Vec<Choice> = all()
            .filter(|c| c.name.starts_with(value))
            .map(command)
            .collect();
        if items.is_empty() {
            items = all()
                .filter(|c| c.name.contains(&value[1..]))
                .map(command)
                .collect();
        }
        // The one typed whole comes first, so Enter runs it: `/go`, not `/goal`.
        if let Some(at) = items.iter().position(|c| c.name == value) {
            items[..=at].rotate_right(1);
        }
        return items;
    };
    // `/web off` is a command of two words.
    let Some(command) = COMMANDS.iter().find(|c| c.name == name) else {
        return Vec::new();
    };
    let typed = typed.trim_start();
    let choice = |shown: &str, value: &str, desc: &str| Choice {
        name: shown.to_string(),
        args: "",
        desc: desc.to_string(),
        local: command.local,
        fill: if value.is_empty() {
            name.to_string()
        } else {
            format!("{name} {value}")
        },
        run: true,
    };
    let mut items: Vec<Choice> = values(name)
        .iter()
        // The command alone is offered only while nothing more is typed.
        .filter(|(value, _)| !value.is_empty() || typed.is_empty())
        .map(|(value, desc)| choice(if value.is_empty() { name } else { value }, value, desc))
        .collect();
    if name == "/rm-dir" {
        items.extend(
            session
                .dirs
                .iter()
                .map(|dir| choice(dir, dir, "Take it out of the scope")),
        );
    }
    if typed.is_empty() {
        return items;
    }
    let lower = typed.to_lowercase();
    let matching = |by: &dyn Fn(&str) -> bool| -> Vec<Choice> {
        items
            .iter()
            .filter(|c| c.fill != name && by(&c.name.to_lowercase()))
            .cloned()
            .collect()
    };
    let starts = matching(&|shown| shown.starts_with(&lower));
    if !starts.is_empty() || name != "/rm-dir" {
        return starts;
    }
    // A directory is known by any part of its path.
    matching(&|shown| shown.contains(&lower))
}

/// Takes a row of the menu: what it writes goes in the prompt, and is sent if it's whole.
fn complete_slash(app: App, choice: &Choice) {
    app.set_input(choice.fill.clone());
    if choice.run {
        app.submit();
    }
}

/// Opens the reason box for a denial.
pub fn deny(app: App) {
    let mut open = app.denying;
    open.set(true);
    spawn_session(async move {
        host::next_frame().await;
        host::focus("ap-reason");
    });
}

#[component]
pub fn Dock() -> Element {
    let app = use_context::<App>();
    let jump = *app.jump.read();
    let toast = app.toast.read().clone();
    let queued = app
        .status
        .read()
        .as_ref()
        .map(|s| s.queued.clone())
        .unwrap_or_default();
    let voice_open = *app.voice.open.read();
    let status = app.status.read().clone();
    let hint = match &status {
        Some(s) => match &s.goal {
            Some(goal) => format!(
                "◎ {}: {goal}",
                s.goal_state.clone().unwrap_or_else(|| "goal".into())
            ),
            None => format!("via {}", s.backend),
        },
        None => String::new(),
    };
    rsx! {
        div { class: "dock",
            button { class: "jump", id: "jump", hidden: !jump, onclick: move |_| app.scroll_to_bottom(true), {icon(I::Jump)} "Latest" }
            div { class: "toast", id: "toast", hidden: toast.is_none(), dangerous_inner_html: crate::html::inline(toast.as_deref().unwrap_or("")) }
            div { class: "queued", id: "queued",
                for q in queued {
                    div { class: "queued-item", "{q}" }
                }
            }
            if voice_open { super::voice::VoiceCard {} }
            ApprovalCard {}
            QuestionCard {}
            BackendCard {}
            SignInCard {}
            super::factory::VerdictCard {}
            Composer {}
            div { class: "hints",
                if status.as_ref().is_some_and(|s| s.goal.is_none()) {
                    button { id: "hint-left", class: "hint-backend", title: "Choose the backend (/backend)", onclick: move |_| app.open_backends(), "{hint}" }
                } else {
                    span { id: "hint-left", "{hint}" }
                }
                span { class: "keys-only", kbd { "⏎" } " send " kbd { "⇧⏎" } " newline " kbd { "/" } " commands" }
            }
        }
    }
}

#[component]
fn ApprovalCard() -> Element {
    let app = use_context::<App>();
    let mut denying = app.denying;
    let mut reason = use_signal(String::new);
    let approval = app.approval.read().clone();
    // A new request starts without a reason.
    let shown = approval
        .as_ref()
        .map(|a| (a.name.clone(), a.summary.clone()));
    let mut last = use_signal(|| None::<(String, String)>);
    if *last.peek() != shown {
        last.set(shown);
        denying.set(false);
        reason.set(String::new());
    }
    let Some(a) = approval else {
        return rsx! { div { class: "approval", id: "approval", hidden: true } };
    };
    let always = a.always.join(", ");
    rsx! {
        div { class: "approval", id: "approval",
            div { class: "ap-title", "Allow " code { "{a.name}" } "?" }
            div { class: "ap-desc", "{a.description}" }
            div { class: if a.name == "bash" { "ap-call bash" } else { "ap-call" }, "{a.summary}" }
            div { class: "ap-actions",
                button { class: "btn primary", onclick: move |_| app.approve("yes", None), span { "Allow" } kbd { "Y" } }
                if !a.always.is_empty() {
                    button { class: "btn", title: "{always}", onclick: move |_| app.approve("always", None), span { "Always allow {always}" } kbd { "A" } }
                }
                button { class: "btn danger", onclick: move |_| deny(app), span { "Deny…" } kbd { "N" } }
            }
            div { class: "ap-reason", hidden: !denying(),
                input {
                    id: "ap-reason",
                    placeholder: "Tell the model what to do instead (optional)",
                    value: "{reason}",
                    oninput: move |ev| reason.set(ev.value()),
                    onkeydown: move |ev| {
                        if ev.key() == Key::Enter {
                            app.approve("no", Some(reason.peek().clone()));
                        } else if ev.key() == Key::Escape {
                            denying.set(false);
                            ev.stop_propagation();
                            ev.prevent_default();
                        }
                    },
                }
                button { class: "btn danger", onclick: move |_| app.approve("no", Some(reason.peek().clone())), "Deny" }
            }
        }
    }
}

/// There's no backend yet (no `ANTHROPIC_API_KEY` where the session runs, and none
/// configured): the backends there are, to pick one with a click. What was asked meanwhile
/// (a factory's ticket, say) goes out once one is picked and signed in.
#[component]
fn BackendCard() -> Element {
    let app = use_context::<App>();
    let needed = app
        .status
        .read()
        .as_ref()
        .and_then(|s| s.backend_needed.clone());
    let showing = needed.is_some();
    use_effect(use_reactive!(|showing| {
        if showing && !app.backends.peek().requested {
            app.load_backends();
        }
    }));
    let Some(n) = needed else {
        return rsx! { div { class: "approval backend-card", id: "backend-card", hidden: true } };
    };
    let backends = app.backends.read().clone();
    rsx! {
        div { class: "approval backend-card", id: "backend-card",
            div { class: "ap-title", "Choose a backend" }
            div { class: "ap-desc",
                "{n.text} "
                if n.waiting { "What was asked is kept, and goes out once you've chosen." }
            }
            super::panels::BackendList { backends }
        }
    }
}

/// The backend's sign-in ran out, or isn't there: says so, and takes the user through
/// making it again. tamale runs the CLI's sign-in where the session is, which opens a
/// browser there; for someone elsewhere there's its link, and a box for the code that page
/// gives them. What was asked goes out by itself once it's made.
#[component]
fn SignInCard() -> Element {
    let app = use_context::<App>();
    let mut code = use_signal(String::new);
    let sign_in = app.status.read().as_ref().and_then(|s| s.sign_in.clone());
    let Some(s) = sign_in else {
        return rsx! { div { class: "approval signin", id: "signin", hidden: true } };
    };
    let ask = move |op: &'static str| {
        app.send(json!({ "t": "sign_in", "op": op }), false);
    };
    let mut finish = move || {
        let pasted = code.peek().trim().to_string();
        if !pasted.is_empty() {
            app.send(
                json!({ "t": "sign_in", "op": "code", "code": pasted }),
                false,
            );
            code.set(String::new());
        }
    };
    let url = s.url.clone();
    rsx! {
        div { class: "approval signin", id: "signin",
            div { class: "ap-title", "{s.text}" }
            if s.running {
                div { class: "ap-desc", "A browser has opened on the machine this session runs on. Finish signing in there, and this carries on." }
                if let Some(url) = url {
                    div { class: "si-note",
                        "Not at that machine? "
                        button { class: "si-link", onclick: move |_| { host::open_tab(&url); }, "Open the sign-in page here" }
                        ", then paste the code it gives you:"
                    }
                    div { class: "ap-reason",
                        input {
                            id: "si-code",
                            placeholder: "Code from the sign-in page",
                            autocomplete: "off",
                            spellcheck: false,
                            value: "{code}",
                            oninput: move |ev| code.set(ev.value()),
                            onkeydown: move |ev| {
                                if ev.key() == Key::Enter {
                                    ev.prevent_default();
                                    finish();
                                }
                            },
                        }
                        button { class: "btn primary", disabled: code().trim().is_empty(), onclick: move |_| finish(), "Finish" }
                    }
                }
                div { class: "ap-actions",
                    button { class: "btn", onclick: move |_| ask("cancel"), "Cancel" }
                }
            } else {
                div { class: "ap-desc",
                    if s.waiting { "What you asked is kept, and goes out once you've signed in." } else { "Nothing can be asked of it until you've signed in." }
                }
                if let Some(error) = &s.error {
                    div { class: "si-note error", "{error}" }
                }
                if !s.here {
                    div { class: "si-note", "Signing in to {s.name} takes a terminal: attach to this session in one (" code { "tamale attach" } ") and run " code { "/login" } "." }
                }
                div { class: "ap-actions",
                    if s.here {
                        button { class: "btn primary", id: "si-start", onclick: move |_| ask("start"), "Sign in" }
                    }
                    button { class: "btn", id: "si-check", title: "Signed in already, in a terminal or another session? This looks again.", onclick: move |_| ask("check"), "I've signed in" }
                }
            }
        }
    }
}

#[component]
fn QuestionCard() -> Element {
    let mut app = use_context::<App>();
    let Some(set) = app.question.read().clone() else {
        return rsx! { div { class: "question", id: "question", hidden: true } };
    };
    let at = (*app.asking.read()).min(set.questions.len().saturating_sub(1));
    let answers = app.answers.read().clone();
    let Some(q) = set.questions.get(at).cloned() else {
        return rsx! { div { class: "question", id: "question", hidden: true } };
    };
    let many = set.questions.len() > 1;
    let last = at + 1 == set.questions.len();
    let draft = answers.get(at).cloned().unwrap_or_default();
    let title = if set.description.is_empty() {
        "tamale has a question".to_string()
    } else {
        set.description.clone()
    };
    let multi = q.multi_select;
    rsx! {
        div { class: "question", id: "question",
            div { class: "q-head",
                span { class: "q-title", "{title}" }
                if many { span { class: "q-count", "{at + 1} of {set.questions.len()}" } }
            }
            if many {
                div { class: "q-tabs",
                    for (j, qq) in set.questions.iter().enumerate() {
                        button {
                            class: format!("q-tab{}{}", if j == at { " current" } else { "" }, if answers.get(j).is_some_and(|a| a.answered()) { " done" } else { "" }),
                            onclick: move |_| app.go_question(j as isize),
                            span { class: "q-mark" }
                            span { if qq.header.is_empty() { "Q{j + 1}" } else { "{qq.header}" } }
                        }
                    }
                }
            }
            div { class: "q-question", "{q.question}" }
            if multi { div { class: "q-hint", "Pick any that apply." } }
            div { class: "q-opts",
                for (row, o) in q.options.iter().enumerate() {
                    {
                        let on = draft.chosen.contains(&o.label);
                        rsx! {
                            button {
                                class: format!("q-opt{}{}", if multi { " multi" } else { "" }, if on { " on" } else { "" }),
                                role: if multi { "checkbox" } else { "radio" },
                                "aria-checked": "{on}",
                                onclick: move |_| app.choose_option(row),
                                span { class: "q-box" }
                                span { class: "q-text",
                                    span { class: "q-label", "{o.label}" }
                                    if !o.description.is_empty() { span { class: "q-desc", "{o.description}" } }
                                }
                                if row < 9 { kbd { "{row + 1}" } }
                            }
                        }
                    }
                }
            }
            input {
                class: "q-other",
                placeholder: if q.options.is_empty() { "Your answer" } else { "Or type your own answer" },
                value: "{draft.other}",
                oninput: move |ev| {
                    let mut answers = app.answers.write();
                    if let Some(a) = answers.get_mut(at) {
                        a.other = ev.value();
                        if !multi && !a.other.trim().is_empty() {
                            a.chosen.clear();
                        }
                    }
                },
                onkeydown: move |ev| {
                    if ev.key() == Key::Enter {
                        ev.prevent_default();
                        app.next_question();
                    } else if ev.key() == Key::Escape {
                        ev.prevent_default();
                        ev.stop_propagation();
                        host::blur_active();
                    }
                },
            }
            div { class: "ap-actions q-actions",
                if at > 0 { button { class: "btn", onclick: move |_| app.go_question(at as isize - 1), span { "Back" } } }
                button {
                    class: "btn primary q-next",
                    disabled: !draft.answered(),
                    onclick: move |_| app.next_question(),
                    span { if last { if many { "Send answers" } else { "Send" } } else { "Next" } }
                    kbd { "⏎" }
                }
            }
        }
    }
}

#[component]
fn Composer() -> Element {
    let mut app = use_context::<App>();
    let value = app.input.read().clone();
    let running = app.status.read().as_ref().is_some_and(|s| s.running);
    let touch = app.media.read().touch;
    let chef = *app.chef.read();
    let factory = *app.is_factory.read();
    let asking = app.question.read().is_some();
    let empty = value.trim().is_empty();
    let items = if *app.slash_hidden.read() {
        Vec::new()
    } else {
        let _ = (app.status.read(), app.dev.read());
        slash_choices(&value, &Session::of(app))
    };
    let slash_at = (*app.slash_at.read()).min(items.len().saturating_sub(1));
    let send_class = if !empty {
        "send ready"
    } else if running {
        "send stop"
    } else {
        "send"
    };
    let send_title = if empty && running {
        "Interrupt (esc)"
    } else if running {
        "Queue for the next step (⏎)"
    } else {
        "Send (⏎)"
    };
    let who = if chef {
        "Ask the chef about your sessions…"
    } else if factory {
        "Ask the factory…"
    } else {
        "Ask tamale anything…"
    };
    let placeholder = if asking {
        "Or reply in your own words…".to_string()
    } else if touch {
        who.to_string()
    } else {
        format!("{who}   / for commands")
    };
    let n_items = items.len();
    rsx! {
        div { class: if empty { "composer empty" } else { "composer" }, id: "composer",
            div { class: "slash", id: "slash", hidden: items.is_empty(),
                for (i, c) in items.iter().enumerate() {
                    button {
                        class: if i == slash_at { "slash-row on" } else { "slash-row" },
                        id: "slash-{i}",
                        onmousedown: {
                            let choice = c.clone();
                            move |ev| {
                                ev.prevent_default();
                                complete_slash(app, &choice);
                            }
                        },
                        onmousemove: move |_| if *app.slash_at.peek() != i { app.slash_at.set(i) },
                        span { class: "slash-name", "{c.name}" }
                        if !c.args.is_empty() { span { class: "slash-args", "{c.args}" } }
                        span { class: "slash-desc", "{c.desc}" }
                        if c.local && c.name.starts_with('/') { span { class: "slash-tag", "page" } }
                    }
                }
            }
            textarea {
                id: PROMPT,
                rows: "1",
                spellcheck: "true",
                placeholder: "{placeholder}",
                enterkeyhint: "enter",
                autofocus: true,
                value: "{value}",
                oninput: move |ev| {
                    app.input.set(ev.value());
                    app.slash_at.set(0);
                    app.slash_hidden.set(false);
                    host::autosize(PROMPT);
                },
                onfocus: move |_| app.slash_hidden.set(false),
                onblur: move |_| {
                    spawn_session(async move {
                        host::sleep(100).await;
                        app.slash_hidden.set(true);
                    });
                },
                onkeydown: move |ev| on_prompt_key(app, ev, n_items),
            }
            button {
                class: "make-artifact make-lesson",
                id: "make-lesson",
                hidden: !empty,
                title: "Learn this from the ground up, with questions along the way  /learn",
                "aria-label": "Make a lesson",
                onclick: move |_| if app.send(json!({ "t": "send", "text": LESSON_PROMPT }), false) { app.scroll_to_bottom(true) },
                {icon(I::Learn)}
            }
            button {
                class: "make-artifact make-video",
                id: "make-video",
                hidden: !empty,
                title: "Make an animated video of this (Manim)  /video",
                "aria-label": "Make an animated video",
                onclick: move |_| if app.send(json!({ "t": "send", "text": VIDEO_PROMPT }), false) { app.scroll_to_bottom(true) },
                {icon(I::Film)}
            }
            button {
                class: "make-artifact",
                id: "make-artifact",
                hidden: !empty,
                title: "Generate an artifact",
                "aria-label": "Generate an artifact",
                onclick: move |_| if app.send(json!({ "t": "send", "text": ARTIFACT_PROMPT }), false) { app.scroll_to_bottom(true) },
                {icon(I::Sparkles)}
            }
            button {
                class: "{send_class}",
                id: "send",
                title: "{send_title}",
                onclick: move |_| {
                    if app.input.peek().trim().is_empty() && app.running() {
                        app.send(json!({ "t": "interrupt" }), false);
                    } else {
                        app.submit();
                    }
                },
                {send_icons()}
            }
        }
    }
}

fn on_prompt_key(mut app: App, ev: KeyboardEvent, n_items: usize) {
    if ev.is_composing() {
        return;
    }
    let key = ev.key();
    let mods = ev.modifiers();
    let shift = mods.shift();
    // With nothing typed, the keys answer the agent's questions.
    let as_key = host::Key {
        key: key.to_string(),
        meta: mods.meta(),
        ctrl: mods.ctrl(),
        alt: mods.alt(),
        shift,
        in_field: true,
        in_prompt: true,
        prompt_empty: app.input.peek().is_empty(),
        ..Default::default()
    };
    if super::question_key(app, &as_key) {
        ev.prevent_default();
        return;
    }
    if n_items > 0 && !*app.slash_hidden.peek() {
        match key {
            Key::ArrowDown | Key::ArrowUp => {
                ev.prevent_default();
                let by = if key == Key::ArrowDown {
                    1
                } else {
                    n_items - 1
                };
                let at = (*app.slash_at.peek() + by) % n_items;
                app.slash_at.set(at);
                host::scroll_into_view(&format!("slash-{at}"), false);
                return;
            }
            Key::Tab | Key::Enter if !(key == Key::Enter && shift) => {
                ev.prevent_default();
                let items = slash_choices(&app.input.peek(), &Session::of(app));
                let at = (*app.slash_at.peek()).min(items.len().saturating_sub(1));
                // Enter on what's typed in full sends it as it is; otherwise the choice is
                // completed, and sent if it's whole.
                let typed = app.input.peek().trim().to_string();
                if key == Key::Enter && items.get(at).is_some_and(|c| c.name == typed) {
                    app.submit();
                } else if let Some(c) = items.get(at) {
                    // Tab only writes it, to go on typing from.
                    if key == Key::Tab {
                        app.set_input(c.fill.clone());
                    } else {
                        complete_slash(app, c);
                    }
                }
                return;
            }
            Key::Escape => {
                ev.prevent_default();
                app.slash_hidden.set(true);
                return;
            }
            _ => {}
        }
    }
    // On a touch keyboard Return is the only way to start a new line; the button sends.
    if key == Key::Enter && !shift && !mods.alt() && !app.media.peek().touch {
        ev.prevent_default();
        app.submit();
        return;
    }
    // Earlier prompts, from the first line up or the last line down.
    if key == Key::ArrowUp || key == Key::ArrowDown {
        let value = app.input.peek().clone();
        let (start, end) = host::selection(PROMPT);
        let units: Vec<u16> = value.encode_utf16().collect();
        let before = String::from_utf16_lossy(&units[..start.min(units.len())]);
        let after = String::from_utf16_lossy(&units[end.min(units.len())..]);
        if key == Key::ArrowUp && !before.contains('\n') {
            if app.recall(true) {
                ev.prevent_default();
            }
        } else if key == Key::ArrowDown && !after.contains('\n') && app.recall(false) {
            ev.prevent_default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(value: &str, session: &Session) -> Vec<String> {
        slash_choices(value, session)
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    #[test]
    fn the_menu_offers_commands_then_what_the_one_typed_can_take() {
        let session = Session {
            dirs: vec!["/work/shared".into(), "/work/other lib".into()],
            dev: false,
        };
        // One word: the commands it starts, or else the ones it's part of.
        assert_eq!(names("/rm", &session), ["/rm-dir"]);
        assert_eq!(names("/dir", &session), ["/add-dir", "/rm-dir"]);
        assert!(names("/", &session).contains(&"/factory".to_string()));
        assert!(names("hello", &session).is_empty());
        assert!(names("/effort\nmore", &session).is_empty());
        // One that takes something is written with a space, to go on from; one that
        // doesn't is sent.
        let rm = &slash_choices("/rm", &session)[0];
        assert_eq!((rm.fill.as_str(), rm.run), ("/rm-dir ", false));
        let factory = &slash_choices("/factory", &session)[0];
        assert_eq!((factory.fill.as_str(), factory.run), ("/factory", true));

        // Typed whole: what it can take, each sent as it's chosen.
        assert_eq!(
            names("/effort ", &session),
            ["low", "medium", "high", "xhigh", "max", "default"]
        );
        let high = &slash_choices("/effort h", &session)[0];
        assert_eq!((high.fill.as_str(), high.run), ("/effort high", true));
        // The command alone is the first choice where it means something, until more is
        // typed.
        assert_eq!(
            names("/permissions ", &session),
            ["/permissions", "read-only", "ask", "accept-edits", "auto"]
        );
        assert_eq!(
            names("/permissions a", &session),
            ["ask", "accept-edits", "auto"]
        );
        let browse = &slash_choices("/add-dir ", &session)[0];
        assert_eq!((browse.fill.as_str(), browse.run), ("/add-dir", true));
        // What's typed that isn't one of them is the user's own: no menu in its way.
        assert!(names("/goal the tests pass", &session).is_empty());
        assert!(names("/add-dir ~/dev/api", &session).is_empty());
        assert!(names("/model ", &session).is_empty());
        assert!(names("/nothing ", &session).is_empty());

        // The directories that can be taken out are the ones that were added, found by
        // any part of their path.
        assert_eq!(names("/rm-dir ", &session), session.dirs);
        assert_eq!(names("/rm-dir other", &session), ["/work/other lib"]);
        let other = &slash_choices("/rm-dir lib", &session)[0];
        assert_eq!(other.fill, "/rm-dir /work/other lib");
        assert!(names("/rm-dir ", &Session::default()).is_empty());
    }

    #[test]
    fn a_verdict_is_only_offered_in_a_dev() {
        let dev = Session {
            dev: true,
            ..Session::default()
        };
        assert_eq!(names("/go", &dev), ["/go", "/goal"]);
        assert_eq!(names("/nogo", &dev), ["/nogo"]);
        assert_eq!(names("/go", &Session::default()), ["/goal"]);
        assert!(names("/nogo", &Session::default()).is_empty());
    }

    #[test]
    fn every_command_that_takes_one_of_a_few_things_is_a_command() {
        for name in [
            "/effort",
            "/thinking",
            "/permissions",
            "/goal",
            "/add-dir",
            "/chef",
            "/copy",
        ] {
            assert!(!values(name).is_empty(), "{name}");
            assert!(COMMANDS.iter().any(|c| c.name == name), "{name}");
        }
    }
}
