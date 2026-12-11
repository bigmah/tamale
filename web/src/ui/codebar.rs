//! The bar over the code: what pullspace is shown. The working tree, one of a branch's
//! commits, or one branch against another (see `crate::review`).

use dioxus::prelude::*;

use crate::app::{App, ago};
use crate::icons::{I, icon};
use crate::review::{Branch, Mode, Picked};

/// A branch picker's options: this repository's, then what it has of its remotes', with
/// `chosen` among them even when it's neither (a branch deleted since).
fn options(branches: &[Branch], chosen: &str) -> Element {
    let known = branches.iter().any(|branch| branch.name == chosen);
    let local = branches.iter().filter(|branch| !branch.remote);
    let remote: Vec<&Branch> = branches.iter().filter(|branch| branch.remote).collect();
    rsx! {
        if !known && !chosen.is_empty() {
            option { value: "{chosen}", selected: true, "{chosen}" }
        }
        for branch in local {
            option { value: "{branch.name}", selected: branch.name == chosen, "{branch.name}" }
        }
        if !remote.is_empty() {
            optgroup { label: "Remotes",
                for branch in remote {
                    option { value: "{branch.name}", selected: branch.name == chosen, "{branch.name}" }
                }
            }
        }
    }
}

#[component]
pub fn CodeBar() -> Element {
    let app = use_context::<App>();
    let picked: Picked = app.review.read().picked.clone();
    // A dev with a ticket has its change where a session has its working tree.
    let own = if app.dev.read().is_some() {
        "Change"
    } else {
        "Working tree"
    };
    let branches = picked
        .refs
        .as_ref()
        .map(|refs| refs.branches.clone())
        .unwrap_or_default();
    let current = picked
        .refs
        .as_ref()
        .map(|refs| refs.current.clone())
        .unwrap_or_default();
    let branch = if picked.branch.is_empty() {
        current
    } else {
        picked.branch.clone()
    };
    let at = picked.at();
    let shown = at.and_then(|at| picked.commits.get(at)).cloned();
    let seg = |mode: Mode| {
        if picked.mode == mode {
            "codebar-seg on"
        } else {
            "codebar-seg"
        }
    };
    rsx! {
        div { class: "codebar", id: "codebar", "data-mode": "{picked.mode:?}",
            div { class: "codebar-segs", role: "tablist", "aria-label": "What to review",
                button {
                    class: seg(Mode::Worktree),
                    id: "code-worktree",
                    role: "tab",
                    "aria-selected": picked.mode == Mode::Worktree,
                    onclick: move |_| app.code_mode(Mode::Worktree),
                    "{own}"
                }
                button {
                    class: seg(Mode::Commits),
                    id: "code-commits",
                    role: "tab",
                    "aria-selected": picked.mode == Mode::Commits,
                    title: "Read one commit at a time",
                    onclick: move |_| app.code_mode(Mode::Commits),
                    "Commits"
                }
                button {
                    class: seg(Mode::Branches),
                    id: "code-branches",
                    role: "tab",
                    "aria-selected": picked.mode == Mode::Branches,
                    title: "Read what one branch has that another hasn't",
                    onclick: move |_| app.code_mode(Mode::Branches),
                    "Branches"
                }
            }
            if picked.mode == Mode::Commits && picked.refs.is_some() {
                select {
                    class: "codebar-select",
                    id: "code-branch",
                    "aria-label": "Branch",
                    title: "The branch whose commits are listed",
                    onchange: move |e| app.code_branch(&e.value()),
                    {options(&branches, &branch)}
                }
                button {
                    class: if picked.listing { "codebar-commit on" } else { "codebar-commit" },
                    id: "code-commit",
                    "aria-expanded": picked.listing,
                    title: "Pick a commit",
                    onclick: move |_| {
                        let open = app.review.peek().picked.listing;
                        app.code_listing(!open);
                    },
                    if let Some(commit) = &shown {
                        span { class: "codebar-sha", {commit.sha.chars().take(7).collect::<String>()} }
                        span { class: "codebar-subject", "{commit.subject}" }
                    } else if picked.loading {
                        span { class: "codebar-subject dim", "Reading the commits…" }
                    } else {
                        span { class: "codebar-subject dim", "Pick a commit" }
                    }
                    span { class: "codebar-caret", {icon(I::Chev)} }
                }
                button {
                    class: "iconbtn sm",
                    id: "code-newer",
                    title: "The commit after this one",
                    "aria-label": "Newer commit",
                    disabled: at.is_none_or(|at| at == 0),
                    onclick: move |_| app.code_step(-1),
                    {icon(I::Up)}
                }
                button {
                    class: "iconbtn sm",
                    id: "code-older",
                    title: "The commit before this one",
                    "aria-label": "Older commit",
                    disabled: at.is_none_or(|at| at + 1 >= picked.commits.len() && !picked.more),
                    onclick: move |_| app.code_step(1),
                    {icon(I::Jump)}
                }
            }
            if picked.mode == Mode::Branches && picked.refs.is_some() {
                select {
                    class: "codebar-select",
                    id: "code-base",
                    "aria-label": "Base branch",
                    title: "The branch it would be merged into",
                    onchange: move |e| app.code_side(true, &e.value()),
                    {options(&branches, &picked.base)}
                }
                button {
                    class: "iconbtn sm",
                    id: "code-swap",
                    title: "Swap the two",
                    "aria-label": "Swap the two branches",
                    onclick: move |_| app.code_swap(),
                    {icon(I::Back)}
                }
                select {
                    class: "codebar-select",
                    id: "code-head",
                    "aria-label": "Branch to read",
                    title: "The branch whose changes are read",
                    onchange: move |e| app.code_side(false, &e.value()),
                    {options(&branches, &picked.head)}
                }
            }
            if !picked.problem.is_empty() {
                span { class: "codebar-note", id: "code-note", role: "status", "{picked.problem}" }
            } else if picked.loading && picked.refs.is_none() {
                span { class: "codebar-note dim", "Reading the branches…" }
            }
        }
        if picked.mode == Mode::Commits && picked.listing && picked.refs.is_some() {
            // Under the list, over the code: a press outside it shuts it.
            div { class: "codebar-shade", onclick: move |_| app.code_listing(false) }
            div {
                class: "codebar-list",
                id: "code-list",
                role: "listbox",
                "aria-label": "Commits",
                onkeydown: move |e| {
                    if e.key() == Key::Escape {
                        e.stop_propagation();
                        app.code_listing(false);
                    }
                },
                for commit in picked.commits.iter().cloned() {
                    button {
                        key: "{commit.sha}",
                        class: if Some(&commit) == shown.as_ref() { "codebar-row on" } else { "codebar-row" },
                        role: "option",
                        "aria-selected": Some(&commit) == shown.as_ref(),
                        "data-sha": "{commit.sha}",
                        onclick: {
                            let sha = commit.sha.clone();
                            move |_| app.code_commit(&sha)
                        },
                        span { class: "codebar-row-subject", "{commit.subject}" }
                        span { class: "codebar-row-meta",
                            span { class: "codebar-sha", {commit.sha.chars().take(7).collect::<String>()} }
                            if commit.parents.len() > 1 {
                                span { class: "codebar-merge", "merge" }
                            }
                            span { "{commit.author}" }
                            span { {ago(commit.time as f64)} }
                        }
                    }
                }
                if picked.more {
                    button {
                        class: "codebar-more",
                        id: "code-more",
                        disabled: picked.loading,
                        onclick: move |_| app.code_older(),
                        if picked.loading { "Reading…" } else { "Older commits" }
                    }
                } else if picked.commits.is_empty() && picked.loading {
                    div { class: "codebar-empty", "Reading the commits…" }
                }
            }
        }
    }
}
