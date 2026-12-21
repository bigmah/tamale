//! The inbox of pull requests, where a session has its code, and one of them open over it:
//! what was said on it and its reviewer on one side, its change on the other. Everything to
//! be written goes on GitHub, which each has a link to.

use dioxus::prelude::*;
use openui_dioxus::{GitHubMarkdown, title_runs};
use serde_json::json;

use super::panels::{Seam, Which};
use super::thread::{Aside, Prose};
use crate::app::{App, ago};
use crate::board::Show;
use crate::host;
use crate::icons::{I, icon};
use crate::prs::{
    ASK, AUDIT_SAID, REVIEW_SAID, SECTIONS, Tab, beside, did, headline, said_of, section,
};
use crate::wire::{News, Prs, Pull, PullPage, Said, Told};

// ---------------------------------------------------------------- the inbox

#[component]
pub fn Inbox() -> Element {
    let mut app = use_context::<App>();
    let loaded = app.prs.read().is_some();
    let prs = app.prs.read().clone().unwrap_or_default();
    let ui = app.inbox.read().clone();
    let count = |place: &str| prs.pulls.iter().filter(|p| p.place == place).count();
    let (needs, new) = (count("needs"), count("new"));
    // What was found before the first look is over isn't all there is.
    let looking = prs.checked == 0 && prs.problem.is_none();
    let empty = loaded && !looking && prs.pulls.is_empty();
    // A repository that was just followed takes a moment to come in.
    let none_of = ui
        .only
        .clone()
        .filter(|repo| !prs.pulls.iter().any(|p| p.repo == *repo));
    let checked = match prs.checked {
        0 => "Looking at GitHub…".to_string(),
        at => format!("Looked at GitHub {}", ago(at as f64)),
    };
    rsx! {
        div { class: "b-hdr",
            span { class: "b-title", "Pull requests" }
            div { class: "b-stats", id: "pr-stats",
                if needs > 0 { span { class: "k-stat st-review", b { "{needs}" } if needs == 1 { " needs you" } else { " need you" } } }
                if new > 0 { span { class: "k-stat st-new", b { "{new}" } " new" } }
            }
            div { class: "spacer" }
            form {
                class: "pr-add",
                onsubmit: move |ev| {
                    ev.prevent_default();
                    app.add_typed();
                },
                input {
                    id: "pr-add",
                    r#type: "text",
                    placeholder: "Follow owner/name, or add a pull request…",
                    "aria-label": "Follow a repository by its name, or add a pull request by its address",
                    autocomplete: "off",
                    autocapitalize: "off",
                    spellcheck: "false",
                    value: "{ui.adding}",
                    oninput: move |ev| app.inbox.write().adding = ev.value(),
                }
                button { class: "btn", r#type: "submit", disabled: ui.busy || ui.adding.trim().is_empty(), if ui.busy { span { class: "tk-spin" } } else { {icon(I::Plus)} } span { "Add" } }
            }
            button {
                class: if prs.checking { "iconbtn sm pr-look on" } else { "iconbtn sm pr-look" },
                id: "pr-look",
                title: "{checked}. Click to look again",
                "aria-label": "Look at GitHub again",
                disabled: prs.checking,
                onclick: move |_| app.prs_op(json!({ "op": "look" })),
                {icon(I::Reload)}
            }
        }
        if let Some(problem) = &prs.problem {
            div { class: "pr-problem", role: "status", id: "pr-problem",
                b { "GitHub couldn't be read. " }
                "{problem}"
                if prs.checked > 0 { " What's here is from {ago(prs.checked as f64)}." }
            }
        }
        if !prs.repos.is_empty() {
            Repos { prs: prs.clone(), only: ui.only.clone() }
        }
        if empty {
            div { class: "b-empty", id: "pr-empty",
                div { class: "pr-empty-mark", {icon(I::Pull)} }
                h2 { "Nothing open has to do with you" }
                p { "Pull requests come in here when someone asks for your review, tags you, or opens one in a repository you follow. Your own are here too." }
                div { class: "hero-chips",
                    button { class: "chip", onclick: move |_| host::focus("pr-add"), "Follow a repository" }
                }
            }
        } else if looking && prs.pulls.is_empty() {
            div { class: "b-empty", span { class: "tk-spin" } p { "Looking at GitHub…" } }
        } else {
            div { class: "pr-list", id: "pr-list",
                if let Some(repo) = none_of {
                    div { class: "pr-wait", id: "pr-none",
                        if prs.checking { span { class: "tk-spin" } "Looking at {repo}…" } else { "Nothing is open in {repo}." }
                    }
                }
                for (place, title, folded) in SECTIONS {
                    Section {
                        key: "{place}",
                        place,
                        title,
                        open: folded == ui.turned.contains(place),
                        pulls: section(&prs, place, ui.only.as_deref()).into_iter().cloned().collect::<Vec<_>>(),
                    }
                }
                p { class: "pr-foot", "tamale only reads from GitHub. Comments, reviews and merges are yours to do there." }
            }
        }
    }
}

/// The repositories followed: each narrows the list to its own, and can be let go.
#[component]
fn Repos(prs: Prs, only: Option<String>) -> Element {
    let mut app = use_context::<App>();
    rsx! {
        div { class: "pr-repos", id: "pr-repos", role: "group", "aria-label": "Repositories you follow",
            for repo in prs.repos.iter().cloned() {
                {
                    let on = only.as_deref() == Some(repo.as_str());
                    let (pick, drop) = (repo.clone(), repo.clone());
                    rsx! {
                        span { class: if on { "pr-repo on" } else { "pr-repo" }, key: "{repo}",
                            button {
                                "aria-pressed": "{on}",
                                title: if on { "Show every repository's again" } else { "Show only this one's" },
                                onclick: move |_| {
                                    app.inbox.write().only = if on { None } else { Some(pick.clone()) };
                                },
                                "{repo}"
                            }
                            button {
                                class: "pr-repo-x",
                                title: "Stop following {repo}",
                                "aria-label": "Stop following {repo}",
                                onclick: move |_| {
                                    if on {
                                        app.inbox.write().only = None;
                                    }
                                    app.prs_op(json!({ "op": "unfollow", "repo": drop }));
                                },
                                {icon(I::Close)}
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Section(place: &'static str, title: &'static str, open: bool, pulls: Vec<Pull>) -> Element {
    let mut app = use_context::<App>();
    let n = pulls.len();
    if n == 0 {
        return rsx! {};
    }
    rsx! {
        section { class: "pr-section pr-{place}", id: "pr-{place}", "aria-label": "{title}",
            header {
                button {
                    class: "pr-fold",
                    "aria-expanded": "{open}",
                    onclick: move |_| {
                        let mut inbox = app.inbox.write();
                        if !inbox.turned.remove(place) {
                            inbox.turned.insert(place.to_string());
                        }
                    },
                    span { class: "pr-chev", {icon(I::Chev)} }
                    span { class: "pr-section-title", "{title}" }
                    span { class: "pr-n", "{n}" }
                }
                if place == "new" {
                    button { class: "pr-clear", id: "pr-clear", title: "Move all of these to Open", onclick: move |_| app.prs_op(json!({ "op": "clear" })), "Mark all as seen" }
                }
            }
            if open {
                for pull in pulls {
                    Row { key: "{pull.id}", pull: pull.clone() }
                }
            }
        }
    }
}

/// One in the list: what it is, why it's where it is, and what can be done with it.
#[component]
fn Row(pull: Pull) -> Element {
    let app = use_context::<App>();
    let top = headline(&said_of(&pull)).map(|(news, more)| (news.clone(), more));
    let calls = pull.place == "needs";
    let (id, key_id) = (pull.id.clone(), pull.id.clone());
    rsx! {
        article {
            class: if calls { "pr-row calls" } else { "pr-row" },
            "data-pull": "{pull.id}",
            role: "button",
            tabindex: "0",
            "aria-label": "{pull.title}, {pull.id}",
            onclick: move |_| app.open_pull(&id),
            onkeydown: move |ev| {
                if ev.key() == Key::Enter {
                    ev.prevent_default();
                    app.open_pull(&key_id);
                }
            },
            span { class: "pr-state {pull.state}", title: "{state_name(&pull.state)}", {icon(I::Pull)} }
            div { class: "pr-main",
                div { class: "pr-line",
                    span { class: "pr-title", Title { title: pull.title.clone() } }
                    for label in pull.labels.iter() { span { class: "pr-label", key: "{label}", "{label}" } }
                }
                div { class: "pr-meta",
                    span { class: "pr-id", "{pull.id}" }
                    span { if pull.mine { "yours" } else { "{pull.author}" } }
                    span { "{ago(pull.updated as f64)}" }
                    span { class: "pr-size", span { class: "add", "+{pull.added}" } " " span { class: "del", "−{pull.removed}" } }
                    Checks { checks: pull.checks.clone() }
                }
                if pull.requested || top.is_some() || !pull.decision.is_empty() || !pull.reviewer.is_empty() {
                    div { class: "pr-why",
                        if let Some((news, more)) = top {
                            NewsPill { news, more }
                        }
                        if pull.requested { span { class: "pr-tag ask", "Your review is asked for" } }
                        Decision { decision: pull.decision.clone() }
                        match pull.reviewer.as_str() {
                            "working" => rsx! { span { class: "pr-tag working", span { class: "tk-spin" } span { class: "pr-step", "{pull.step}" } } },
                            "done" => rsx! { span { class: "pr-tag done", {icon(I::Spark)} "Reviewed here" } },
                            "failed" => rsx! { span { class: "pr-tag", {icon(I::Spark)} "The reviewer stopped" } },
                            _ => rsx! {},
                        }
                    }
                }
            }
            // One that needs the user or is new is there to be sorted: what to do with it is
            // spelled out.
            Marks { pull: pull.clone(), small: !matches!(pull.place.as_str(), "needs" | "new"), link: true }
        }
    }
}

/// Watch, Ignore, and (with `link`) the way to GitHub.
#[component]
fn Marks(pull: Pull, small: bool, link: bool) -> Element {
    let app = use_context::<App>();
    let (watched, ignored) = (pull.mark == "watch", pull.mark == "ignore");
    let (w, i) = (pull.clone(), pull.clone());
    let class = if small { "iconbtn sm" } else { "btn sm" };
    rsx! {
        div { class: if small { "pr-marks" } else { "pr-marks named" }, role: "group", "aria-label": "What to do with it", onclick: move |ev| ev.stop_propagation(), onkeydown: move |ev| ev.stop_propagation(),
            button { class: if watched { "{class} on" } else { "{class}" }, "data-mark": "watch", title: if watched { "You're watching it. Click to stop" } else { "Watch it: keep it at hand" }, "aria-label": "Watch", "aria-pressed": "{watched}", onclick: move |_| app.mark_pull(&w, "watch"),
                {icon(I::Eye)}
                if !small { span { if watched { "Watching" } else { "Watch" } } }
            }
            button { class: if ignored { "{class} on" } else { "{class}" }, "data-mark": "ignore", title: if ignored { "You're ignoring it. Click to bring it back" } else { "Ignore it: nothing on it will call for you" }, "aria-label": "Ignore", "aria-pressed": "{ignored}", onclick: move |_| app.mark_pull(&i, "ignore"),
                {icon(I::EyeOff)}
                if !small { span { if ignored { "Ignored" } else { "Ignore" } } }
            }
            if link {
                CopyLink { url: pull.url.clone(), small: true }
                a { class: "iconbtn sm pr-out", href: "{pull.url}", target: "_blank", rel: "noopener noreferrer", title: "Open on GitHub", "aria-label": "Open on GitHub", {icon(I::Open)} }
            }
        }
    }
}

/// Copies the address it has on GitHub, and says on itself how that went: a toast would be
/// behind the pull request that's open.
#[component]
fn CopyLink(url: String, small: bool) -> Element {
    // Which was copied and whether it was: the arrows put another pull request here.
    let mut last = use_signal(|| None::<(String, bool)>);
    let mut presses = use_signal(|| 0u32);
    let went = last
        .read()
        .as_ref()
        .filter(|(of, _)| *of == url)
        .map(|(_, done)| *done);
    let (look, said) = match went {
        None => (I::Copy, "Copy its GitHub link"),
        Some(true) => (I::Check, "Link copied"),
        Some(false) => (I::Cross, "The browser blocked the clipboard"),
    };
    let class = match (small, went) {
        (true, Some(true)) => "iconbtn sm pr-copy done",
        (true, _) => "iconbtn sm pr-copy",
        (false, Some(true)) => "iconbtn pr-copy done",
        (false, _) => "iconbtn pr-copy",
    };
    rsx! {
        button {
            class,
            title: said,
            "aria-label": said,
            onclick: move |_| {
                let url = url.clone();
                presses += 1;
                let press = presses();
                spawn(async move {
                    let done = host::copy_text(&url).await;
                    last.set(Some((url, done)));
                    host::sleep(1800).await;
                    if presses() == press {
                        last.set(None);
                    }
                });
            },
            {icon(look)}
        }
    }
}

/// What's in backticks in a title is code, as on GitHub, and nothing else is marked up.
#[component]
fn Title(title: String) -> Element {
    rsx! {
        for (code, text) in title_runs(&title) {
            if code { code { "{text}" } } else { "{text}" }
        }
    }
}

#[component]
fn NewsPill(news: News, more: usize) -> Element {
    let alone = news.who.is_empty();
    rsx! {
        span { class: "pr-news k-{news.kind}",
            if news.kind == "tagged" { span { class: "pr-at", "@" } }
            span { class: "pr-news-text",
                if !alone { b { "{news.who}" } " " }
                "{did(&news)}"
                if !news.text.is_empty() { ": " span { class: "pr-quote", "{news.text}" } }
            }
            if more > 0 { span { class: "pr-more", "+{more}" } }
        }
    }
}

#[component]
fn Checks(checks: String) -> Element {
    let said = match checks.as_str() {
        "passing" => "Checks pass",
        "failing" => "Checks fail",
        "pending" => "Checks are running",
        _ => return rsx! {},
    };
    rsx! { span { class: "pr-checks {checks}", span { class: "tk-dot" } "{said}" } }
}

#[component]
fn Decision(decision: String) -> Element {
    match decision.as_str() {
        "approved" => rsx! { span { class: "pr-tag approved", {icon(I::Check)} "Approved" } },
        "changes" => rsx! { span { class: "pr-tag changes", "Changes asked for" } },
        _ => rsx! {},
    }
}

fn state_name(state: &str) -> &'static str {
    match state {
        "draft" => "Draft",
        "merged" => "Merged",
        "closed" => "Closed",
        _ => "Open",
    }
}

// ---------------------------------------------------------------- one, open

#[component]
pub fn PullDialog() -> Element {
    let mut app = use_context::<App>();
    // What's said from in here (an artifact's buttons, its Revise) is for its reviewer.
    use_context_provider(|| Aside::Reviewer);
    use_effect(move || {
        let share = *app.review_share.read();
        if app.inbox.read().open.is_some() {
            host::set_style(
                "rv-body",
                "--rv-w",
                share.map(|s| format!("{:.2}%", s * 100.0)).as_deref(),
            );
        }
    });
    use_effect(move || {
        let inbox = app.inbox.read();
        if inbox.open.is_some() && inbox.show != Show::Change {
            let _ = &inbox.say;
            host::autosize(ASK);
        }
    });
    let ui = app.inbox.read().clone();
    let Some(id) = ui.open.clone() else {
        return rsx! {};
    };
    let prs = app.prs.read().clone().unwrap_or_default();
    let Some(pull) = prs.pulls.iter().find(|p| p.id == id).cloned() else {
        return rsx! {};
    };
    let tight = app.media.read().tight;
    let show = ui.show.shown(true, tight);
    let (before, after) = beside(&prs, &ui.along, &id);
    let working = pull.reviewer == "working";
    let ready = pull.code == "ready";
    let link = ready.then(|| app.review_link());
    let page = ui.page.clone();
    let talk = page
        .as_ref()
        .map_or(0, |p| p.talk.iter().filter(|s| s.kind != "commit").count());
    let reviewed = page
        .as_ref()
        .is_some_and(|p| p.thread.iter().any(|t| t.user && t.md == REVIEW_SAID));
    let audited = page
        .as_ref()
        .is_some_and(|p| p.thread.iter().any(|t| t.user && t.md == AUDIT_SAID));
    let fetch = pull.id.clone();
    rsx! {
        div { class: "pickmask rv-mask", id: "pull",
            div {
                class: "rv-box has-code show-{show.name()}",
                role: "dialog",
                "aria-modal": "true",
                "aria-labelledby": "rv-title",
                header { class: "rv-hdr",
                    span { class: "pr-state {pull.state}", title: "{state_name(&pull.state)}", {icon(I::Pull)} }
                    h2 { id: "rv-title", Title { title: pull.title.clone() } }
                    span { class: "tk-id pr-hdr-id", "{pull.id}" }
                    div { class: "spacer" }
                    div { class: "viewsw rv-sw", id: "rv-sw", role: "group", "aria-label": "What to read",
                        button { class: if show == Show::Review { "on" }, id: "rv-show-review", title: "What was said on it", "aria-pressed": "{show == Show::Review}", onclick: move |_| app.show_of_pull(Show::Review), {icon(I::Chat)} span { "Review" } }
                        if !tight {
                            button { class: if show == Show::Both { "on" }, id: "rv-show-both", title: "What was said and the change, side by side", "aria-label": "What was said and the change, side by side", "aria-pressed": "{show == Show::Both}", onclick: move |_| app.show_of_pull(Show::Both), {icon(I::Split)} }
                        }
                        button { class: if show == Show::Change { "on" }, id: "rv-show-code", title: "The change", "aria-pressed": "{show == Show::Change}", onclick: move |_| app.show_of_pull(Show::Change), {icon(I::Code)} span { "Change" } }
                    }
                    div { class: "tv-nav", role: "group", "aria-label": "The pull requests beside it",
                        button { class: "iconbtn sm", id: "pr-prev", title: "The one before it (←)", "aria-label": "The one before it", disabled: before.is_none(), onclick: move |_| app.step_pull(true), {icon(I::Back)} }
                        button { class: "iconbtn sm", id: "pr-next", title: "The one after it (→)", "aria-label": "The one after it", disabled: after.is_none(), onclick: move |_| app.step_pull(false), {icon(I::Chev)} }
                    }
                    CopyLink { url: pull.url.clone(), small: false }
                    // Whatever there is to write is written there.
                    a { class: "btn primary pr-github", id: "pr-github", href: "{pull.url}", target: "_blank", rel: "noopener noreferrer", title: "Comment, review or merge it on GitHub", {icon(I::Open)} span { "Open on GitHub" } }
                    button { class: "iconbtn", id: "rv-close", title: "Close (esc)", "aria-label": "Close", onclick: move |_| app.close_pull(), {icon(I::Close)} }
                }
                div { class: "rv-body", id: "rv-body",
                    section { class: "rv-review", id: "rv-review", "aria-label": "What was said",
                        div { class: "pr-tabs", role: "tablist",
                            button { role: "tab", id: "pr-tab-talk", "aria-selected": "{ui.tab == Tab::Talk}", class: if ui.tab == Tab::Talk { "on" }, onclick: move |_| app.inbox.write().tab = Tab::Talk, "Conversation" if talk > 0 { span { class: "pr-n", "{talk}" } } }
                            button { role: "tab", id: "pr-tab-reviewer", "aria-selected": "{ui.tab == Tab::Reviewer}", class: if ui.tab == Tab::Reviewer { "on" }, onclick: move |_| app.inbox.write().tab = Tab::Reviewer, "Reviewer" if working { span { class: "tk-spin" } } }
                            div { class: "spacer" }
                            Marks { pull: pull.clone(), small: false, link: false }
                        }
                        div { class: "rv-scroll", id: "rv-scroll", key: "{id}-{ui.tab:?}",
                            match (&page, &ui.problem) {
                                (Some(page), _) if ui.tab == Tab::Reviewer => rsx! { Reviewer { pull: pull.clone(), page: page.clone() } },
                                (Some(page), _) => rsx! { Talk { pull: pull.clone(), page: page.clone(), news: ui.news.clone(), since: ui.since } },
                                (None, Some(why)) => rsx! { div { class: "pr-problem", "{why}" } },
                                (None, None) => rsx! { div { class: "pr-wait", span { class: "tk-spin" } "Reading it…" } },
                            }
                        }
                        div { class: "rv-ask pr-ask",
                            if working {
                                div { class: "pr-working", role: "status",
                                    span { class: "tk-spin" }
                                    span { class: "pr-step", "{pull.step}" }
                                    button { class: "btn sm", id: "pr-stop", onclick: move |_| app.stop_reviewer(), "Stop" }
                                }
                            } else {
                                textarea {
                                    id: ASK,
                                    rows: "1",
                                    placeholder: "Ask about this pull request…",
                                    "aria-label": "Ask this pull request's reviewer",
                                    value: "{ui.say}",
                                    oninput: move |ev| app.inbox.write().say = ev.value(),
                                    onkeydown: move |ev| {
                                        if ev.key() == Key::Enter && !ev.modifiers().shift() {
                                            ev.prevent_default();
                                            app.send_to_reviewer();
                                        }
                                    },
                                }
                                if ui.say.trim().is_empty() {
                                    button { class: if reviewed { "btn" } else { "btn primary" }, id: "pr-review", title: "An agent reads the change and the code around it, and writes up what it does, its risks and what to check", onclick: move |_| app.review_pull(), {icon(I::Spark)} span { if reviewed { "Review again" } else { "Review it" } } }
                                    button { class: "btn", id: "pr-audit", title: "An agent checks whether the change follows the patterns already in the code, and what it does that's out of place", onclick: move |_| app.audit_pull(), {icon(I::Target)} span { if audited { "Audit again" } else { "Pattern audit" } } }
                                } else {
                                    button { class: "btn primary", id: "pr-send", title: "Ask (⏎)", onclick: move |_| app.send_to_reviewer(), {icon(I::Chat)} span { "Ask" } }
                                }
                            }
                        }
                    }
                    Seam { which: Which::Review, hidden: show != Show::Both }
                    section { class: "rv-code", "aria-label": "The change",
                        if let Some(link) = link {
                            div { class: "rv-pane", pullspace::Embedded { link } }
                        } else {
                            div { class: "pr-code-wait",
                                if pull.code == "failed" {
                                    p { "The code couldn't be fetched." }
                                    if let Some(page) = &page { p { class: "pr-dim", "{page.code_problem}" } }
                                    button { class: "btn", id: "pr-fetch", onclick: move |_| app.prs_op(json!({ "op": "code", "id": fetch })), {icon(I::Reload)} span { "Try again" } }
                                } else {
                                    span { class: "tk-spin" }
                                    p { "Fetching the code…" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Its facts, its description and what was said and done on it, with what's new marked.
#[component]
fn Talk(pull: Pull, page: PullPage, news: Vec<News>, since: u64) -> Element {
    let commits = match pull.commits {
        1 => "1 commit".to_string(),
        n => format!("{n} commits"),
    };
    let files = match pull.files {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    };
    rsx! {
        div { class: "pr-facts",
            // Where the bar has no room for it.
            h2 { class: "pr-full-title", Title { title: pull.title.clone() } span { class: "pr-dim", " {pull.id}" } }
            p {
                b { "{pull.author}" }
                match pull.state.as_str() {
                    "merged" => " merged ",
                    "closed" => " had proposed ",
                    _ => " wants to merge ",
                }
                "{commits} into " code { "{pull.base}" } " from " code { "{pull.head}" }
            }
            div { class: "pr-meta",
                span { class: "pr-size", span { class: "add", "+{pull.added}" } " " span { class: "del", "−{pull.removed}" } " in {files}" }
                Checks { checks: pull.checks.clone() }
                span { "Opened {ago(pull.created as f64)}" }
                Decision { decision: pull.decision.clone() }
                if !page.reviewers.is_empty() { span { "Waiting for " b { "{page.reviewers.join(\", \")}" } } }
            }
        }
        if !news.is_empty() {
            div { class: "pr-since", id: "pr-since",
                h3 { if since > 0 { "Since you looked {ago(since as f64)}" } else { "What's new" } }
                for (i, n) in news.iter().enumerate() {
                    div { class: "pr-since-row", key: "{i}",
                        NewsPill { news: n.clone(), more: 0 }
                        span { class: "pr-dim", "{ago(n.at as f64)}" }
                    }
                }
            }
        }
        div { class: "pr-said first",
            div { class: "pr-said-head", Who { name: pull.author.clone() } span { class: "pr-dim", "{ago(pull.created as f64)}" } }
            if page.body.trim().is_empty() {
                p { class: "pr-dim", "No description." }
            } else {
                GitHubMarkdown { md: page.body.clone(), repo: pull.repo.clone() }
            }
        }
        for (i, said) in page.talk.iter().enumerate() {
            SaidView { key: "{i}-{said.at}", said: said.clone(), repo: pull.repo.clone(), since }
        }
        p { class: "pr-foot",
            "To answer, "
            a { href: "{pull.url}", target: "_blank", rel: "noopener noreferrer", "open it on GitHub" }
            ". tamale only reads."
        }
    }
}

/// Whoever wrote something: their name, with its first letter where GitHub has a picture.
/// The page loads nothing from anywhere else.
#[component]
fn Who(name: String) -> Element {
    let letter = name
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let hue = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()))
        % 360;
    rsx! {
        span { class: "pr-who",
            span { class: "pr-face", "aria-hidden": "true", style: "--h: {hue}", "{letter}" }
            b { "{name}" }
        }
    }
}

#[component]
fn SaidView(said: Said, repo: String, since: u64) -> Element {
    let app = use_context::<App>();
    // The first time it's opened, all of it is.
    let is_new = |s: &Said| since > 0 && s.at > since && !s.mine;
    let fresh = is_new(&said) || said.replies.iter().any(is_new);
    let head = |s: &Said, fresh: bool, what: Option<(&'static str, &'static str)>| {
        rsx! {
            div { class: "pr-said-head",
                Who { name: s.who.clone() }
                if let Some((class, what)) = what { span { class: "pr-tag {class}", "{what}" } }
                a { class: "pr-dim", href: "{s.url}", target: "_blank", rel: "noopener noreferrer", title: "Open on GitHub", "{ago(s.at as f64)}" }
                if s.tagged() { span { class: "pr-tag tagged", "@you" } }
                if fresh { span { class: "pr-tag fresh", "New" } }
            }
        }
    };
    match said.kind.as_str() {
        "commit" => rsx! {
            div { class: if fresh { "pr-commit fresh" } else { "pr-commit" },
                span { class: "pr-commit-dot" }
                code { "{said.path}" }
                span { class: "pr-commit-what", "{said.md}" }
                span { class: "pr-dim", "{said.who}, {ago(said.at as f64)}" }
            }
        },
        "thread" => {
            let path = said.path.clone();
            let line = (said.line > 0).then_some(said.line);
            rsx! {
                details { class: if said.replies.iter().any(|r| r.tagged()) { "pr-said pr-thread tagged" } else { "pr-said pr-thread" }, open: !said.resolved || fresh,
                    summary {
                        button {
                            class: "pr-at-line",
                            title: "Show it in the change",
                            onclick: move |ev| {
                                ev.prevent_default();
                                app.open_in_code(&path, line, true);
                            },
                            {icon(I::Code)}
                            span { "{said.path}" if let Some(line) = line { ":{line}" } }
                        }
                        if said.resolved { span { class: "pr-tag", "Resolved" } }
                        if fresh { span { class: "pr-tag fresh", "New" } }
                    }
                    for (i, reply) in said.replies.iter().enumerate() {
                        div { class: "pr-reply", key: "{i}",
                            {head(reply, is_new(reply), None)}
                            GitHubMarkdown { md: reply.md.clone(), repo: repo.clone() }
                        }
                    }
                }
            }
        }
        _ => {
            let what = match said.verdict.as_str() {
                "approved" => Some(("approved", "Approved")),
                "changes" => Some(("changes", "Asked for changes")),
                "dismissed" => Some(("", "Dismissed")),
                "commented" => Some(("", "Reviewed")),
                _ => None,
            };
            rsx! {
                div { class: if said.tagged() { "pr-said tagged" } else { "pr-said" },
                    {head(&said, fresh, what)}
                    if !said.md.trim().is_empty() { GitHubMarkdown { md: said.md.clone(), repo } }
                }
            }
        }
    }
}

/// What its reviewer was asked, and said.
#[component]
fn Reviewer(pull: Pull, page: PullPage) -> Element {
    let app = use_context::<App>();
    let working = pull.reviewer == "working";
    let fresh = pull.id.clone();
    if page.thread.is_empty() && !working {
        let ideas = [
            "What does this change for someone using it?",
            "What could break that the tests wouldn't catch?",
            "Who calls the code this touches?",
        ];
        return rsx! {
            div { class: "pr-intro", id: "pr-intro",
                h3 { "Ask someone who has read it" }
                p { "A reviewer reads the change and the code around it, and writes up what it does, its risks and what to check. Or ask it something. It can only read: nothing it says is sent to GitHub." }
                div { class: "pr-ideas",
                    for idea in ideas {
                        button { class: "chip", onclick: move |_| app.ask_reviewer(idea), "{idea}" }
                    }
                }
            }
        };
    }
    let last = page.thread.len().saturating_sub(1);
    rsx! {
        for (i, told) in page.thread.iter().enumerate() {
            ToldView { key: "{i}-{told.at}", told: told.clone(), repo: pull.repo.clone(), moved: !told.sha.is_empty() && told.sha != page.head_sha, last: i == last }
        }
        // While it works, the bar under this says what it's doing.
        if !working {
            div { class: "pr-thread-end",
                button { class: "pr-clear", id: "pr-fresh", title: "Clear what was asked and said here", onclick: move |_| app.prs_op(json!({ "op": "fresh", "id": fresh })), "Start over" }
            }
        }
        div { id: "pr-end" }
    }
}

#[component]
fn ToldView(told: Told, repo: String, moved: bool, last: bool) -> Element {
    if told.user {
        // It may quote the change.
        return rsx! { div { class: "pr-q", GitHubMarkdown { md: told.md.clone(), repo } } };
    }
    rsx! {
        if told.error {
            div { class: "rv-a error", "{told.md}" }
        } else {
            Prose { class: "msg assistant prose rv-prose", html: told.html.clone() }
            if moved && last {
                p { class: "pr-dim pr-moved", "This is about an earlier commit: the pull request has changed since." }
            }
        }
    }
}
