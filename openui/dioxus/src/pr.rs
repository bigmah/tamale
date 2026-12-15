//! A pull request before it's opened (`PullRequest`): its title, its branches and its
//! description, drawn the way GitHub's page draws them (see `gfm.rs` for the description),
//! so the text can be read as it will look and put right first. Above it, what a reader
//! wants pointed out: who opening it would notify, and any line that credits a tool.

use dioxus::prelude::*;
use openui::Node;
use openui::pr;

use super::{gfm, page};

/// GitHub's own icons for a pull request that's open, and one that's a draft.
const OPEN_ICON: &str = "M1.5 3.25a2.25 2.25 0 1 1 3 2.122v5.256a2.251 2.251 0 1 1-1.5 0V5.372A2.25 2.25 0 0 1 1.5 3.25Zm5.677-.177L9.573.677A.25.25 0 0 1 10 .854V2.5h1A2.5 2.5 0 0 1 13.5 5v5.628a2.251 2.251 0 1 1-1.5 0V5a1 1 0 0 0-1-1h-1v1.646a.25.25 0 0 1-.427.177L7.177 3.427a.25.25 0 0 1 0-.354ZM3.75 2.5a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Zm0 9.5a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Zm8.25.75a.75.75 0 1 0 1.5 0 .75.75 0 0 0-1.5 0Z";
const DRAFT_ICON: &str = "M3.25 1A2.25 2.25 0 0 1 4 5.372v5.256a2.251 2.251 0 1 1-1.5 0V5.372A2.251 2.251 0 0 1 3.25 1Zm9.5 14a2.25 2.25 0 1 1 0-4.5 2.25 2.25 0 0 1 0 4.5ZM2.5 3.25a.75.75 0 1 0 1.5 0 .75.75 0 0 0-1.5 0ZM3.25 12a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Zm9.5 0a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5ZM14 7.5a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 0 1 2.5 0Zm0-4.25a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 0 1 2.5 0Z";

/// A title as GitHub shows it: plain, but for names in backticks, which are code.
pub fn title_runs(title: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut rest = title;
    while let Some(open) = rest.find('`') {
        let Some(len) = rest[open + 1..].find('`').filter(|len| *len > 0) else {
            break;
        };
        if open > 0 {
            out.push((false, rest[..open].to_string()));
        }
        out.push((true, rest[open + 1..open + 1 + len].to_string()));
        rest = &rest[open + len + 2..];
    }
    if !rest.is_empty() {
        out.push((false, rest.to_string()));
    }
    out
}

#[component]
pub fn PullRequest(node: Node) -> Element {
    let title = node.str("title").trim().to_string();
    let body = openui::text::unescaped(&node.str("body")).into_owned();
    let trimmed = |name: &str| {
        node.opt(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let (base, head, author) = (trimmed("base"), trimmed("head"), trimmed("author"));
    let author = author.map(|a| a.trim_start_matches('@').to_string());
    let repo = trimmed("repo").filter(|r| pr::is_repo(r));
    let draft = node.arg("draft").truthy();
    let commits = match node.arg("commits").num() {
        n if n >= 1.0 => Some(n as u64),
        _ => None,
    };
    let doc = gfm::parse(&body, repo.as_deref());
    let credits = pr::credits(&format!("{title}\n{body}"));
    let notified: Vec<String> = doc.mentions.iter().map(|m| format!("@{m}")).collect();
    let form = repo.as_deref().and_then(|repo| {
        pr::form_url(
            repo,
            base.as_deref().unwrap_or_default(),
            head.as_deref().unwrap_or_default(),
            &title,
            &body,
        )
    });
    let merge = match commits {
        Some(1) => " wants to merge 1 commit".to_string(),
        Some(n) => format!(" wants to merge {n} commits"),
        None => " wants to merge".to_string(),
    };
    let who = author.clone().unwrap_or_else(|| "You".into());
    rsx! {
        div { class: "oui-pr",
            if !credits.is_empty() {
                div { class: "oui-callout v-danger", role: "note",
                    strong { "This text credits a tool" }
                    for line in credits { div { class: "oui-pr-flag", "{line}" } }
                }
            }
            if !notified.is_empty() {
                div { class: "oui-callout v-warning", role: "note",
                    strong { "Opening this notifies {notified.join(\", \")}" }
                    div { "GitHub tells everyone a description mentions." }
                }
            }
            div { class: "gh",
                if let Some((owner, name)) = repo.as_deref().and_then(|r| r.split_once('/')) {
                    div { class: "gh-repo", "{owner}", span { " / " } b { "{name}" } }
                }
                h1 { class: "gh-title",
                    if title.is_empty() {
                        span { class: "gh-none", "No title" }
                    }
                    for (code, text) in title_runs(&title) {
                        if code { code { "{text}" } } else { "{text}" }
                    }
                }
                div { class: "gh-meta",
                    span { class: if draft { "gh-state draft" } else { "gh-state" },
                        svg { view_box: "0 0 16 16", "aria-hidden": "true",
                            path { d: if draft { DRAFT_ICON } else { OPEN_ICON } }
                        }
                        if draft { "Draft" } else { "Open" }
                    }
                    span { class: "gh-meta-text",
                        b { "{who}" }
                        "{merge}"
                        if let Some(base) = &base { " into " span { class: "gh-branch", "{base}" } }
                        if let Some(head) = &head { " from " span { class: "gh-branch", "{head}" } }
                    }
                }
                div { class: "gh-comment",
                    div { class: "gh-comment-head",
                        span { b { "{who}" } " commented" }
                        span { class: "gh-label", "Preview" }
                    }
                    div { class: "gh-md",
                        if body.trim().is_empty() {
                            p { em { class: "gh-none", "No description provided." } }
                        } else {
                            {gfm::view(&doc.nodes)}
                        }
                    }
                }
            }
            div { class: "oui-pr-foot",
                CopyText { label: "Copy title", text: title.clone() }
                CopyText { label: "Copy description", text: body.clone() }
                if let Some(url) = form {
                    a { class: "oui-btn v-ghost", href: "{url}", target: "_blank", rel: "noopener noreferrer",
                        title: "GitHub's form for this pull request, with the title and description filled in. The head branch has to be pushed.",
                        "Open GitHub's form ↗"
                    }
                }
            }
        }
    }
}

/// A button that copies `text`, for pasting it into GitHub's form by hand.
#[component]
fn CopyText(label: String, text: String) -> Element {
    let mut copied = use_signal(|| false);
    rsx! {
        button {
            class: "oui-btn v-secondary",
            disabled: text.is_empty(),
            onclick: move |_| {
                let text = text.clone();
                spawn(async move {
                    if page::copy_text(&text).await {
                        copied.set(true);
                        page::sleep(1400).await;
                        copied.set(false);
                    }
                });
            },
            if copied() { "Copied" } else { "{label}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_titles_backticks_are_code() {
        let t = |code: bool, s: &str| (code, s.to_string());
        assert_eq!(
            title_runs("Fix `Mirror::diff` for `é` keys"),
            [
                t(false, "Fix "),
                t(true, "Mirror::diff"),
                t(false, " for "),
                t(true, "é"),
                t(false, " keys")
            ]
        );
        assert_eq!(title_runs("A lone ` tick"), [t(false, "A lone ` tick")]);
        assert_eq!(title_runs(""), []);
    }
}
