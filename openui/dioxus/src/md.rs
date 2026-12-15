//! Markdown that's there to be read as what it makes: a `CodeBlock` whose language is
//! markdown. It's drawn the way GitHub draws it (see `gfm.rs`), and its source, exactly as
//! it's written, is a tap away.

use dioxus::prelude::*;
use openui::text as t;

use super::{CopyButton, gfm};

#[component]
pub fn Drawn(source: String, name: Option<String>) -> Element {
    let mut raw = use_signal(|| false);
    let source = t::unescaped(source.trim_matches('\n')).into_owned();
    let side = |on: bool| if on { "oui-md-side on" } else { "oui-md-side" };
    rsx! {
        figure { class: "oui-code oui-drawn",
            figcaption {
                span { class: "oui-drawn-name", {name.unwrap_or_else(|| "markdown".into())} }
                span { class: "oui-md-sides", role: "group", "aria-label": "How to show it",
                    button { class: side(!raw()), "aria-pressed": "{!raw()}", onclick: move |_| raw.set(false), "Preview" }
                    button { class: side(raw()), "aria-pressed": "{raw()}", onclick: move |_| raw.set(true), "Source" }
                }
            }
            CopyButton { text: source.clone() }
            if raw() {
                pre { class: "oui-md-source", code { "{source}" } }
            } else {
                div { class: "gh bare", div { class: "gh-md", {gfm::view(&gfm::parse(&source, None).nodes)} } }
            }
        }
    }
}
