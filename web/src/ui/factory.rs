//! A factory's board (see tamale's `src/factory.rs`): tickets in columns, the devs under
//! them, and the dialogs over them, where a ticket is written, the devs are taken on, and
//! a dev's review is read and given its go or its no go. And, in a dev's own page, the card
//! that asks for that verdict.

use dioxus::prelude::*;
use serde_json::json;

use super::panels::{Seam, Which};
use super::thread::{ForDev, Prose};
use crate::app::{App, ago, spawn_session};
use crate::board::{
    COLUMNS, Draft, SAY, Show, Step, by_machine, column, dev_ticket, devs_dir, life, neighbors,
    standing, start_of, up_next, visible_dirs, watch,
};
use crate::host;
use crate::icons::{I, icon};
use crate::wire::{Factory, FactoryDev, Ticket};

/// What each status is called on a card.
fn status_label(status: &str) -> &'static str {
    match status {
        "backlog" => "backlog",
        "ready" => "ready",
        "working" => "working",
        "review" => "your verdict",
        "shipping" => "shipping",
        "done" => "done",
        "failed" => "failed",
        _ => "",
    }
}

/// What a dev is up to, in a few words.
fn dev_doing(dev: &FactoryDev) -> String {
    match (dev.state.as_str(), dev.ticket.as_str(), dev.phase.as_str()) {
        ("offline", _, _) => "can't be reached".into(),
        ("approval", "", _) => "needs you".into(),
        ("approval", ticket, _) => format!("needs you · {ticket}"),
        ("signin", "", _) => "needs sign-in".into(),
        ("signin", ticket, "shipped" | "failed" | "idle") => {
            format!("needs sign-in · last {ticket}")
        }
        ("signin", ticket, _) => format!("needs sign-in · {ticket}"),
        (_, "", "" | "idle" | "shipped" | "failed") => "free".into(),
        (_, "", phase) => format!("its own work · {phase}"),
        (_, ticket, "shipped" | "failed" | "idle") => format!("free · last {ticket}"),
        (_, ticket, phase) => format!("{ticket} · {phase}"),
    }
}

fn place(dev: &FactoryDev) -> String {
    [dev.host.as_str(), dev.cwd.as_str()]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(":")
}

// ---------------------------------------------------------------- the board

/// The board: the tickets in their columns, and the devs.
#[component]
pub fn Board() -> Element {
    let app = use_context::<App>();
    let loaded = app.factory.read().is_some();
    let factory = app.factory.read().clone().unwrap_or_default();
    let count = |status: &str| {
        factory
            .tickets
            .iter()
            .filter(|t| t.status == status)
            .count()
    };
    let stats: Vec<(&str, usize, &str)> = [
        ("review", count("review"), "to review"),
        ("failed", count("failed"), "failed"),
        (
            "working",
            count("working") + count("shipping"),
            "in the works",
        ),
    ]
    .into_iter()
    .filter(|(_, n, _)| *n > 0)
    .collect();
    let empty = loaded && factory.tickets.is_empty();
    rsx! {
        div { class: "b-hdr",
            span { class: "b-mark", "🏭" }
            span { class: "b-title", "Board" }
            if !factory.host.is_empty() {
                span { class: "b-host", id: "b-host", title: "This factory's machine: its board, and the devs it starts, are for the work done here", {icon(I::Machine)} "{factory.host}" }
            }
            div { class: "b-stats", id: "b-stats",
                for (st, n, label) in stats {
                    span { class: "k-stat st-{st}", b { "{n}" } " {label}" }
                }
            }
            div { class: "spacer" }
            TrashButton { count: factory.trash.len() }
            button {
                class: "btn primary",
                id: "b-new",
                title: "Write a ticket",
                onclick: move |_| app.edit_ticket(None),
                {icon(I::Plus)}
                span { "Ticket" }
            }
        }
        if empty {
            div { class: "b-empty", id: "b-empty",
                div { class: "b-empty-mark", "🏭" }
                h2 { "Nothing on the board yet" }
                p { "Write a ticket, or tell the factory what you want built and it writes them. Then give each to a dev: it has a worker make the change, and puts it up here for your go or no go." }
                div { class: "hero-chips",
                    button { class: "chip", onclick: move |_| app.edit_ticket(None), "Write a ticket" }
                    button { class: "chip", onclick: move |_| app.open_devs(None), "Set up a dev" }
                }
            }
        } else {
            div { class: "b-cols", id: "b-cols",
                for (name, title, statuses) in COLUMNS {
                    Column {
                        key: "{name}",
                        name,
                        title,
                        tickets: column(&factory, statuses).into_iter().cloned().collect::<Vec<_>>(),
                    }
                }
            }
        }
        DevStrip { factory: factory.clone() }
    }
}

/// One column. Cards are dropped on the ones a ticket can be moved to by hand.
#[component]
fn Column(name: &'static str, title: &'static str, tickets: Vec<Ticket>) -> Element {
    let mut app = use_context::<App>();
    let changed = app.tickets_changed.read().clone();
    // Where a card dropped here goes. A ticket only gets to review through a dev.
    let target = match name {
        "backlog" => Some("backlog"),
        "progress" => Some("ready"),
        "done" => Some("done"),
        _ => None,
    };
    let dragging = app.board.read().dragging.is_some();
    let mut over = use_signal(|| false);
    let n = tickets.len();
    let class = format!(
        "b-col b-{name}{}{}",
        if dragging && target.is_some() {
            " droppable"
        } else {
            ""
        },
        if over() && target.is_some() {
            " over"
        } else {
            ""
        },
    );
    rsx! {
        section {
            class,
            id: "col-{name}",
            "aria-label": "{title}",
            ondragover: move |ev| {
                if target.is_some() {
                    ev.prevent_default();
                    if !*over.peek() {
                        over.set(true);
                    }
                }
            },
            ondragleave: move |_| over.set(false),
            ondrop: move |ev| {
                ev.prevent_default();
                over.set(false);
                let dragged = app.board.write().dragging.take();
                if let (Some(id), Some(status)) = (dragged, target) {
                    // Dropped where it was is no move.
                    let there = app.ticket(&id).is_some_and(|t| t.status == status
                        || (status == "ready" && name == "progress" && t.status != "backlog" && t.status != "done"));
                    if !there {
                        app.board_op(json!({ "op": "move", "ticket": id, "status": status }), false);
                    }
                }
            },
            header { class: "b-col-hdr",
                span { class: "b-col-name", "{title}" }
                span { class: "b-col-n", "{n}" }
                if name == "backlog" {
                    button {
                        class: "iconbtn sm",
                        title: "Write a ticket",
                        "aria-label": "Write a ticket",
                        onclick: move |_| app.edit_ticket(None),
                        {icon(I::Plus)}
                    }
                }
            }
            div { class: "b-cards",
                if tickets.is_empty() {
                    div { class: "b-none",
                        match name {
                            "backlog" => "Tickets wait here until they're picked up.",
                            "progress" => "Picked up, and being worked.",
                            "review" => "A dev's work lands here for your go or no go.",
                            _ => "Shipped.",
                        }
                    }
                }
                for ticket in tickets {
                    Card { key: "{ticket.id}", changed: changed.contains(&ticket.id), ticket }
                }
            }
        }
    }
}

/// What a card's dev picker says for a new dev, which no dev's id can be.
const NEW_DEV: &str = "+new";

/// What says, wherever a ticket is shown, that it ships without the user's review.
const SKIPS_HINT: &str = "Ships as soon as its dev is done, without waiting for your go. The dev still writes its review, to read afterwards.";

/// The mark of a ticket that ships without review: on its card, and in its view.
#[component]
fn SkipBadge(shipped: bool) -> Element {
    rsx! {
        span { class: "tk-skip", title: "{SKIPS_HINT}",
            {icon(I::Skip)}
            if shipped { "shipped unreviewed" } else { "no review" }
        }
    }
}

/// One ticket's card, with what can be done with it where it is.
#[component]
fn Card(ticket: Ticket, changed: bool) -> Element {
    let mut app = use_context::<App>();
    // How many times a new dev was picked: the picker is made again each time.
    let mut picks = use_signal(|| 0u32);
    let factory = app.factory.read().clone().unwrap_or_default();
    let dev = factory.devs.iter().find(|d| d.id == ticket.dev).cloned();
    let id = ticket.id.clone();
    let status = ticket.status.clone();
    // A dev moves the ones it has.
    let by_hand = matches!(status.as_str(), "backlog" | "ready" | "done" | "failed");
    let seen = watch(&ticket, dev.as_ref());
    let note = if matches!(status.as_str(), "backlog" | "ready") {
        String::new()
    } else {
        ticket.note.clone()
    };
    let starting = app.board_busy(&format!("start {id}"));
    let start = start_of(&ticket);
    let op = {
        let id = id.clone();
        move |op: &'static str| {
            let id = id.clone();
            move |ev: Event<MouseData>| {
                ev.stop_propagation();
                app.board_op(json!({ "op": op, "ticket": id }), op != "start");
            }
        }
    };
    let mv = {
        let id = id.clone();
        move |to: &'static str| {
            let id = id.clone();
            move |ev: Event<MouseData>| {
                ev.stop_propagation();
                app.board_op(json!({ "op": "move", "ticket": id, "status": to }), false);
            }
        }
    };
    let (open_id, key_id, drag_id, assign_id, review_id) =
        (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    rsx! {
        div {
            class: format!("tk st-{status}{}", if changed { " changed" } else { "" }),
            "data-id": "{id}",
            tabindex: "0",
            draggable: if by_hand { "true" } else { "false" },
            onclick: move |_| app.open_ticket(&open_id),
            onkeydown: move |ev: Event<KeyboardData>| if ev.key() == Key::Enter { app.open_ticket(&key_id) },
            ondragstart: move |_| app.board.write().dragging = Some(drag_id.clone()),
            ondragend: move |_| app.board.write().dragging = None,
            div { class: "tk-top",
                span { class: "tk-id", "{ticket.id}" }
                if !ticket.effort.is_empty() { span { class: "tk-chip", title: "Effort", "{ticket.effort}" } }
                if !ticket.project.is_empty() { span { class: "tk-chip tk-project", "{ticket.project}" } }
                if ticket.skip_review { SkipBadge { shipped: status == "done" } }
                span { class: "spacer" }
                if ticket.round > 1 { span { class: "tk-round", "round {ticket.round}" } }
                if !matches!(status.as_str(), "backlog" | "ready" | "done") {
                    span { class: "tk-state", "{status_label(&status)}" }
                }
            }
            div { class: "tk-title", "{ticket.title}" }
            if !note.is_empty() { div { class: "tk-note", "{note}" } }
            if !seen.step.is_empty() { div { class: "tk-step", span { class: "tk-spin" } span { "{seen.step}" } } }
            for warning in seen.warnings() {
                div { class: "tk-warn", "{warning}" }
            }
            div { class: "tk-foot",
                match status.as_str() {
                    "ready" => rsx! {
                        // Made again after "Start a new dev…", to show who has it once more.
                        for n in [picks()] {
                            {
                                let assign_id = assign_id.clone();
                                rsx! {
                                    select {
                                        key: "{n}",
                                        class: "tk-assign",
                                        title: "The dev that gets it",
                                        "aria-label": "Assign to a dev",
                                        onclick: move |ev| ev.stop_propagation(),
                                        onchange: move |ev| {
                                            if ev.value() == NEW_DEV {
                                                picks += 1;
                                                app.open_devs(Some(&assign_id));
                                            } else {
                                                app.board_op(json!({ "op": "assign", "ticket": assign_id.clone(), "dev": ev.value() }), false);
                                            }
                                        },
                                        option { value: "", selected: ticket.dev.is_empty(), "{start.nobody}" }
                                        for d in factory.devs.iter() {
                                            option { value: "{d.id}", selected: d.id == ticket.dev, "{d.name} ({d.id})" }
                                        }
                                        option { value: NEW_DEV, "Start a new dev…" }
                                    }
                                }
                            }
                        }
                        span { class: "spacer" }
                        button {
                            class: "btn primary sm",
                            disabled: start.blocked || starting,
                            title: "{start.hint}",
                            onclick: op("start"),
                            {icon(I::Play)}
                            span { if starting { "Starting…" } else { "Start" } }
                        }
                    },
                    "backlog" => rsx! {
                        span { class: "tk-when", "{ago(ticket.created as f64)}" }
                        span { class: "spacer" }
                        button { class: "btn sm", title: "Pick it up: move it to In progress", onclick: mv("ready"), span { "Pick up" } {icon(I::Chev)} }
                    },
                    "review" => rsx! {
                        if let Some(d) = &dev { span { class: "tk-dev st-{d.state}", span { class: "tk-dot" } "{d.name}" } }
                        span { class: "spacer" }
                        button { class: "btn primary sm", onclick: move |ev| { ev.stop_propagation(); app.open_ticket(&review_id) }, span { "Review" } {icon(I::Chev)} }
                    },
                    "failed" => rsx! {
                        if let Some(d) = &dev { span { class: "tk-dev st-{d.state}", span { class: "tk-dot" } "{d.name}" } }
                        span { class: "spacer" }
                        button { class: "btn sm", onclick: mv("backlog"), span { "To backlog" } }
                        button { class: "btn primary sm", disabled: start.blocked || starting, title: "{start.hint}", onclick: op("start"), {icon(I::Reload)} span { if starting { "Starting…" } else { "Start again" } } }
                    },
                    "working" | "shipping" => rsx! {
                        if let Some(d) = &dev { span { class: "tk-dev st-{d.state}", span { class: "tk-dot" } "{d.name}" } }
                        span { class: "spacer" }
                        button { class: "btn sm danger", title: "Stop its dev and make the ticket ready again", onclick: op("take_back"), span { "Take back" } }
                    },
                    _ => rsx! {
                        if let Some(d) = &dev { span { class: "tk-dev", span { class: "tk-dot" } "{d.name}" } }
                        span { class: "spacer" }
                        span { class: "tk-when", "{ago(ticket.updated as f64)}" }
                    },
                }
            }
        }
    }
}

/// The way to the trash, in the board's header: what's in it, and somewhere to drop a card
/// to put it there.
#[component]
fn TrashButton(count: usize) -> Element {
    let mut app = use_context::<App>();
    let dragging = app.board.read().dragging.is_some();
    let mut over = use_signal(|| false);
    let class = format!(
        "iconbtn b-trash{}{}{}",
        if count > 0 { " full" } else { "" },
        if dragging { " droppable" } else { "" },
        if dragging && over() { " over" } else { "" },
    );
    let title = match count {
        0 => "The trash is empty. Drop a card here to put it there.".to_string(),
        n => format!(
            "The trash: {n} ticket{} to put back or delete for good",
            if n == 1 { "" } else { "s" }
        ),
    };
    rsx! {
        button {
            class,
            id: "b-trash",
            title: "{title}",
            "aria-label": "{title}",
            onclick: move |_| app.open_trash(),
            ondragover: move |ev| {
                ev.prevent_default();
                if !*over.peek() {
                    over.set(true);
                }
            },
            ondragleave: move |_| over.set(false),
            ondrop: move |ev| {
                ev.prevent_default();
                over.set(false);
                let dragged = app.board.write().dragging.take();
                if let Some(id) = dragged {
                    app.trash_ticket(&id);
                }
            },
            {icon(I::Trash)}
            if count > 0 { span { class: "b-trash-n", "{count}" } }
        }
    }
}

/// What's in the trash: each ticket to put back on the board or delete for good.
#[component]
pub fn TrashDialog() -> Element {
    let mut app = use_context::<App>();
    // Asked once more before it's all gone.
    let mut emptying = use_signal(|| false);
    if !app.board.read().trash {
        return rsx! {};
    }
    let trash = app
        .factory
        .read()
        .as_ref()
        .map(|f| f.trash.clone())
        .unwrap_or_default();
    let now = host::now_ms() / 1000.0;
    let days = |trashed: u64| {
        let left = 30.0 - (now - trashed as f64) / 86400.0;
        match left.ceil() as i64 {
            ..=1 => "goes for good within a day".to_string(),
            n => format!("goes for good in {n} days"),
        }
    };
    rsx! {
        div {
            class: "pickmask",
            id: "trash",
            onmousedown: move |_| app.close_trash(),
            div {
                class: "pickbox dvbox trashbox",
                role: "dialog",
                "aria-modal": "true",
                "aria-labelledby": "tr-heading",
                onmousedown: move |ev| ev.stop_propagation(),
                div { class: "tk-form-hdr",
                    h2 { id: "tr-heading", "Trash" }
                    div { class: "spacer" }
                    button { class: "iconbtn sm", title: "Close (esc)", "aria-label": "Close", onclick: move |_| app.close_trash(), {icon(I::Close)} }
                }
                div { class: "dv-body",
                    if trash.is_empty() {
                        div { class: "dv-none", id: "tr-empty", "Nothing in the trash. A ticket moved here stays 30 days, to put back on the board." }
                    } else {
                        p { class: "dv-lede", "Tickets taken off the board. Restore puts one back where it was; each is deleted for good 30 days after it came here." }
                    }
                    for ticket in trash.iter() {
                        {
                            let (restore, purge) = (ticket.id.clone(), ticket.id.clone());
                            rsx! {
                                div { class: "dv-row tr-row", key: "{ticket.id}", "data-id": "{ticket.id}",
                                    div { class: "dv-who",
                                        span { class: "dv-name", span { class: "tk-id", "{ticket.id}" } " {ticket.title}" }
                                        span { class: "dv-doing",
                                            "was {status_label(&ticket.status)}"
                                            if !ticket.project.is_empty() { " · {ticket.project}" }
                                            " · trashed {ago(ticket.trashed as f64)} · {days(ticket.trashed)}"
                                        }
                                    }
                                    button { class: "btn primary sm", title: "Put it back on the board", onclick: move |_| app.board_op(json!({ "op": "restore", "ticket": restore.clone() }), true), {icon(I::Reload)} span { "Restore" } }
                                    button { class: "btn sm danger", title: "Delete it for good: it can't be put back", onclick: move |_| app.board_op(json!({ "op": "purge", "ticket": purge.clone() }), true), "Delete" }
                                }
                            }
                        }
                    }
                }
                if !trash.is_empty() {
                    div { class: "tk-form-foot",
                        if emptying() {
                            span { class: "rv-sure", "Delete all {trash.len()} for good?" }
                            div { class: "spacer" }
                            button { class: "btn", onclick: move |_| emptying.set(false), "Not yet" }
                            button { class: "btn danger", id: "tr-empty-sure", onclick: move |_| { emptying.set(false); app.board_op(json!({ "op": "empty_trash" }), true); }, "Delete them" }
                        } else {
                            div { class: "spacer" }
                            button { class: "btn danger", id: "tr-empty-all", onclick: move |_| emptying.set(true), {icon(I::Trash)} span { "Empty trash" } }
                        }
                    }
                }
            }
        }
    }
}

/// The devs, under the columns: a card for each, with where it stands, what it's on and
/// what it takes next. Folded, they're a line of names, as much as fits.
#[component]
fn DevStrip(factory: Factory) -> Element {
    let app = use_context::<App>();
    let waiting = factory.available.len();
    let folded = app.board.read().devs_folded;
    let needing = factory
        .devs
        .iter()
        .filter(|dev| standing(dev).needs.is_some())
        .count();
    let working = factory
        .devs
        .iter()
        .filter(|dev| matches!(standing(dev).words, "working" | "shipping"))
        .count();
    let n = factory.devs.len();
    rsx! {
        section {
            class: if folded { "b-devs folded" } else { "b-devs" },
            id: "b-devs",
            "aria-label": "Devs",
            div { class: "b-devs-hdr",
                button {
                    class: "b-devs-fold",
                    id: "b-devs-fold",
                    title: if folded { "Show each dev: what it's on, and what it takes next" } else { "Fold the devs down to a line" },
                    "aria-expanded": "{!folded}",
                    "aria-controls": "b-devs-list",
                    onclick: move |_| app.fold_devs(!folded),
                    {icon(I::Chev)}
                    span { class: "b-devs-label", "Devs" }
                    if n > 0 { span { class: "b-col-n", "{n}" } }
                }
                if !folded {
                    if needing > 0 { span { class: "k-stat st-review", b { "{needing}" } " need you" } }
                    if working > 0 { span { class: "k-stat st-working", b { "{working}" } " working" } }
                }
                // Folded: each dev in a few words, as much of them as the line holds.
                if folded {
                    div { class: "b-devs-line",
                        for dev in factory.devs.iter() {
                            DevPill { key: "{dev.id}", dev: dev.clone(), elsewhere: !dev.here && !dev.host.is_empty() && dev.host != factory.host }
                        }
                    }
                }
                if factory.devs.is_empty() {
                    span { class: "b-devs-none", "None yet: a dev is what works a ticket." }
                }
                span { class: "spacer" }
                button {
                    class: if waiting > 0 { "b-dev add alert" } else { "b-dev add" },
                    id: "b-add-dev",
                    title: "The devs: take one on, start one, or remove one",
                    onclick: move |_| app.open_devs(None),
                    {icon(I::Plus)}
                    span { if waiting > 0 { "{waiting} could join" } else { "Dev" } }
                }
            }
            if !folded && !factory.devs.is_empty() {
                div { class: "b-devs-list", id: "b-devs-list",
                    for dev in factory.devs.iter() {
                        DevCard {
                            key: "{dev.id}",
                            dev: dev.clone(),
                            on: dev_ticket(&factory, dev).cloned(),
                            next: up_next(&factory, &dev.id).into_iter().cloned().collect::<Vec<_>>(),
                            elsewhere: !dev.here && !dev.host.is_empty() && dev.host != factory.host,
                        }
                    }
                }
            }
        }
    }
}

/// A dev in the folded line: its name, and what it's up to in a few words.
#[component]
fn DevPill(dev: FactoryDev, elsewhere: bool) -> Element {
    let app = use_context::<App>();
    let stands = standing(&dev);
    rsx! {
        button {
            class: if stands.needs.is_some() { "b-dev st-{stands.dot} needs" } else { "b-dev st-{stands.dot}" },
            title: "{place(&dev)}\n{dev.problem.clone().unwrap_or_default()}",
            onclick: move |_| app.open_devs(None),
            span { class: "tk-dot" }
            span { class: "b-dev-name", "{dev.name}" }
            // One on another machine says which: the board is this machine's.
            if elsewhere {
                span { class: "b-dev-host", title: "It runs on {dev.host}", {icon(I::Machine)} "{dev.host}" }
            }
            span { class: "b-dev-doing", "{dev_doing(&dev)}" }
        }
    }
}

/// One dev's card: who it is and where it works, where it stands, the ticket it's on (which
/// opens from here) with what it's doing now, and the tickets it takes next. `on` is the
/// board's ticket it has; `next`, the ready ones that are its.
#[component]
fn DevCard(dev: FactoryDev, on: Option<Ticket>, next: Vec<Ticket>, elsewhere: bool) -> Element {
    let app = use_context::<App>();
    let stands = standing(&dev);
    let class = format!(
        "dc st-{}{}",
        stands.dot,
        if stands.needs.is_some() { " needs" } else { "" }
    );
    // What it did last, once it's free of it.
    let last = (on.is_none() && !dev.ticket.is_empty()).then(|| match dev.phase.as_str() {
        "shipped" => format!("Shipped {}", dev.ticket),
        "failed" => format!("{} failed", dev.ticket),
        _ => format!("Last on {}", dev.ticket),
    });
    let own_work = on.is_none()
        && dev.ticket.is_empty()
        && matches!(dev.phase.as_str(), "working" | "review" | "shipping");
    let again = dev.id.clone();
    let starting = app.board_busy(&format!("start_dev {}", dev.id));
    rsx! {
        article { class, "data-dev": "{dev.id}", "aria-label": "{dev.name}",
            header { class: "dc-top",
                span { class: "tk-dot" }
                span { class: "dc-name", "{dev.name}" }
                span { class: "dc-state", "{stands.words}" }
                span { class: "spacer" }
                if dev.restart {
                    button {
                        class: "btn primary sm",
                        disabled: starting,
                        title: "Start its session again in {dev.cwd}",
                        onclick: move |_| app.board_op(json!({ "op": "start_dev", "dev": again.clone() }), true),
                        {icon(I::Play)}
                        span { if starting { "Starting…" } else { "Start" } }
                    }
                }
                button {
                    class: "iconbtn sm dc-manage",
                    title: "Manage the devs: take one on, start one, or remove this one",
                    "aria-label": "Manage the devs",
                    onclick: move |_| app.open_devs(None),
                    {icon(I::More)}
                }
            }
            div { class: "dc-facts",
                if elsewhere {
                    span { class: "b-dev-host", title: "It runs on {dev.host}", {icon(I::Machine)} "{dev.host}" }
                }
                if !dev.cwd.is_empty() {
                    span { class: "dc-place", title: "{place(&dev)}", {icon(I::Folder)} "{dev.cwd}" }
                }
                if !dev.model.is_empty() { span { class: "dc-model", title: "Its model", "{dev.model}" } }
            }
            if let Some(why) = stands.needs {
                div { class: "dc-needs", "{why}" }
            } else if let Some(problem) = dev.problem.as_ref().filter(|_| dev.state == "offline") {
                div { class: "dc-problem", "{problem}" }
            }
            match &on {
                Some(ticket) => {
                    let id = ticket.id.clone();
                    rsx! {
                        button {
                            class: "dc-on st-{ticket.status}",
                            title: "Open {ticket.id}",
                            onclick: move |_| app.open_ticket(&id),
                            span { class: "dc-on-top",
                                span { class: "tk-id", "{ticket.id}" }
                                span { class: "dc-phase", "{status_label(&ticket.status)}" }
                                if ticket.round > 1 { span { class: "tk-round", "round {ticket.round}" } }
                                if ticket.skip_review { SkipBadge { shipped: false } }
                            }
                            span { class: "dc-on-title", "{ticket.title}" }
                            if !dev.step.is_empty() {
                                span { class: "tk-step", span { class: "tk-spin" } span { "{dev.step}" } }
                            }
                        }
                    }
                }
                None => rsx! {
                    div { class: "dc-free",
                        if own_work {
                            "On work of its own ({dev.phase})"
                            if !dev.step.is_empty() { span { class: "tk-step", span { class: "tk-spin" } span { "{dev.step}" } } }
                        } else if let Some(last) = &last {
                            "{last}"
                        } else if dev.state == "offline" {
                            "Nothing in hand"
                        } else {
                            "Nothing in hand: give it a ticket and Start"
                        }
                    }
                },
            }
            if !next.is_empty() {
                div { class: "dc-next",
                    span { class: "dc-next-label", "Up next" }
                    for ticket in next.iter() {
                        {
                            let id = ticket.id.clone();
                            rsx! {
                                button {
                                    key: "{ticket.id}",
                                    class: "dc-chip",
                                    title: "{ticket.id} · {ticket.title}",
                                    onclick: move |_| app.open_ticket(&id),
                                    span { class: "tk-id", "{ticket.id}" }
                                    span { class: "dc-chip-title", "{ticket.title}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- a ticket, open

/// A ticket, open to read: what it asks for, where it is in its life, who has it and the
/// latest on it, with what can be done with it where it is. One with a review takes the
/// whole page: the dev's review with its artifact, what was said to the dev about it, the
/// change itself where it can be read (in place of the review or beside it, as a session's
/// code is with its chat), and, while it's up for one, the verdict. One without is a sheet
/// over the board.
#[component]
pub fn TicketDialog() -> Element {
    let mut app = use_context::<App>();
    // What's said from in here (an artifact's buttons, its Revise) is for the ticket's dev.
    use_context_provider(|| ForDev);
    let open = app.board.read().open.clone();
    let mut feedback = use_signal(String::new);
    let mut refusing = use_signal(|| false);
    let mut going = use_signal(|| false);
    // Another ticket starts with nothing typed.
    let mut last = use_signal(|| None::<String>);
    if *last.peek() != open {
        last.set(open.clone());
        feedback.set(String::new());
        refusing.set(false);
        going.set(false);
    }
    // The review's share of the width, where the seam was left; and the box under it as
    // tall as what's written there.
    use_effect(move || {
        let share = *app.review_share.read();
        if app.board.read().open.is_some() {
            host::set_style(
                "rv-body",
                "--rv-w",
                share.map(|s| format!("{:.2}%", s * 100.0)).as_deref(),
            );
        }
    });
    use_effect(move || {
        let board = app.board.read();
        if board.open.is_some() && board.show != Show::Change {
            let _ = &board.say;
            host::autosize(SAY);
        }
    });
    let Some(id) = open else {
        return rsx! {};
    };
    let factory = app.factory.read().clone().unwrap_or_default();
    let Some(ticket) = factory.tickets.iter().find(|t| t.id == id).cloned() else {
        return rsx! {};
    };
    let dev = factory.devs.iter().find(|d| d.id == ticket.dev).cloned();
    let review = ticket.review.clone();
    let in_review = ticket.status == "review";
    let code = review.as_ref().is_some_and(|r| r.code);
    let tight = app.media.read().tight;
    let show = app.board.read().show.shown(code, tight);
    let say = app.board.read().say.clone();
    // Its dev still has it in mind: after it ships, the dev starts from an empty page.
    let with_dev = matches!(ticket.status.as_str(), "working" | "review" | "shipping");
    // Made the first time a change can be read.
    let link = code.then(|| app.review_link());
    let status = ticket.status.clone();
    // Without a review there's the ticket to read and nothing beside it: a sheet.
    let sheet = review.is_none();
    let (before, after) = neighbors(&factory, &id);
    let elsewhere = dev.as_ref().filter(|d| !d.here).map(|d| {
        if d.host.is_empty() {
            "another machine".to_string()
        } else {
            d.host.clone()
        }
    });
    let dev_name = dev
        .as_ref()
        .map_or_else(|| "the dev".to_string(), |d| d.name.clone());
    let send_back = move || {
        let text = feedback.peek().trim().to_string();
        if text.is_empty() {
            host::focus("rv-feedback");
        } else {
            app.ticket_verdict(false, &text);
        }
    };
    let mut send_back_click = send_back;
    let mut send_back_key = send_back;
    rsx! {
        div {
            class: if sheet { "pickmask rv-mask tv-mask" } else { "pickmask rv-mask" },
            id: "ticket",
            onmousedown: move |_| app.close_ticket(),
            div {
                class: format!("rv-box show-{}{}{}", show.name(), if code { " has-code" } else { "" }, if sheet { " tv-sheet" } else { "" }),
                role: "dialog",
                "aria-modal": "true",
                "aria-labelledby": "rv-title",
                onmousedown: move |ev| ev.stop_propagation(),
                header { class: "rv-hdr",
                    span { class: "tk-id", "{ticket.id}" }
                    if !sheet { h2 { id: "rv-title", "{ticket.title}" } }
                    span { class: "rv-status st-{status}", "{status_label(&status)}" }
                    if ticket.round > 1 { span { class: "tk-round", "round {ticket.round}" } }
                    if ticket.skip_review { SkipBadge { shipped: status == "done" } }
                    div { class: "spacer" }
                    // What's on screen: the review, the change or both, as a session has
                    // its chat, its code or both.
                    if code {
                        div { class: "viewsw rv-sw", id: "rv-sw", role: "group", "aria-label": "What to read",
                            button { class: if show == Show::Review { "on" }, id: "rv-show-review", title: "The review", "aria-pressed": "{show == Show::Review}", onclick: move |_| app.show_of_ticket(Show::Review), {icon(I::Spark)} span { "Review" } }
                            if !tight {
                                button { class: if show == Show::Both { "on" }, id: "rv-show-both", title: "The review and the change, side by side", "aria-label": "The review and the change, side by side", "aria-pressed": "{show == Show::Both}", onclick: move |_| app.show_of_ticket(Show::Both), {icon(I::Split)} }
                            }
                            button { class: if show == Show::Change { "on" }, id: "rv-show-code", title: "The change", "aria-pressed": "{show == Show::Change}", onclick: move |_| app.show_of_ticket(Show::Change), {icon(I::Code)} span { "Change" } }
                        }
                    }
                    // The tickets beside it in its column, without going back to the board.
                    div { class: "tv-nav", role: "group", "aria-label": "The tickets beside it",
                        button { class: "iconbtn sm", id: "tv-prev", title: "The ticket before it in its column (←)", "aria-label": "The ticket before it", disabled: before.is_none(), onclick: move |_| app.step_ticket(true), {icon(I::Back)} }
                        button { class: "iconbtn sm", id: "tv-next", title: "The ticket after it in its column (→)", "aria-label": "The ticket after it", disabled: after.is_none(), onclick: move |_| app.step_ticket(false), {icon(I::Chev)} }
                    }
                    button { class: "iconbtn", id: "rv-close", title: "Close (esc)", "aria-label": "Close", onclick: move |_| app.close_ticket(), {icon(I::Close)} }
                }
                div { class: "rv-body", id: "rv-body",
                    section { class: "rv-review", id: "rv-review", "aria-label": if sheet { "The ticket" } else { "Review" },
                        div { class: "rv-scroll", id: "rv-scroll",
                            if sheet { h1 { class: "tv-title", id: "rv-title", "{ticket.title}" } }
                            Life { ticket: ticket.clone() }
                            if sheet {
                                Facts { ticket: ticket.clone(), dev: dev.clone() }
                                Latest { ticket: ticket.clone(), dev: dev.clone() }
                                TicketText { ticket: ticket.clone() }
                            } else {
                                // Beside a review the ticket folds away, to leave the
                                // review the room: a line of it, and the rest a click in.
                                Latest { ticket: ticket.clone(), dev: dev.clone() }
                                details { class: "rv-ticket", id: "rv-ticket",
                                    summary {
                                        span { class: "rv-ticket-label", "The ticket" }
                                        if !ticket.project.is_empty() { span { class: "tv-chip", "{ticket.project}" } }
                                        if !ticket.effort.is_empty() { span { class: "tv-chip", "{ticket.effort}" } }
                                        if let Some(d) = &dev {
                                            span { class: "tv-dev st-{standing(d).dot}", span { class: "tk-dot" } b { "{d.name}" } }
                                        }
                                        if ticket.skip_review { SkipBadge { shipped: status == "done" } }
                                    }
                                    div { class: "rv-ticket-body",
                                        Facts { ticket: ticket.clone(), dev: dev.clone() }
                                        TicketText { ticket: ticket.clone() }
                                    }
                                }
                            }
                            // Read, it's given to someone: who, right above Start.
                            if status == "ready" {
                                DevChooser { ticket: ticket.clone(), devs: factory.devs.clone() }
                            }
                            match &review {
                                Some(r) => rsx! {
                                    div { class: "rv-head",
                                        span { class: "rv-head-label", if in_review { "Up for review" } else if ticket.skip_review { "The dev's review, shipped without waiting for your go" } else { "The dev's review" } }
                                        if !r.branch.is_empty() { code { class: "rv-branch", "{r.branch}" } }
                                    }
                                    Prose { class: "msg assistant prose rv-prose", html: r.html.clone() }
                                    if !r.feedback.is_empty() {
                                        div { class: "rv-sent",
                                            h3 { "Sent back so far" }
                                            for (i, f) in r.feedback.iter().enumerate() {
                                                div { class: "rv-fb", key: "{i}", span { class: "rv-fb-n", "{i + 1}" } span { "{f}" } }
                                            }
                                        }
                                    }
                                    if !r.asked.is_empty() {
                                        div { class: "rv-asked",
                                            h3 { "Said to the dev" }
                                            for (i, a) in r.asked.iter().enumerate() {
                                                div { class: "rv-qa", key: "{i}",
                                                    div { class: "rv-q", "{a.question}" }
                                                    match (&a.answer, a.error) {
                                                        (None, _) => rsx! { div { class: "rv-a waiting", span { class: "tk-spin" } "The dev is on it…" } },
                                                        (Some(text), true) => rsx! { div { class: "rv-a error", "{text}" } },
                                                        (Some(_), false) => rsx! { div { class: "rv-a prose", dangerous_inner_html: a.html.clone() } },
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if let Some(host) = &elsewhere {
                                        div { class: "rv-elsewhere", "The change is on {host}, where its dev runs: open the dev's session to read the code." }
                                    }
                                },
                                None => rsx! {
                                    if with_dev || matches!(status.as_str(), "failed" | "done") {
                                        div { class: "rv-none",
                                            match (status.as_str(), ticket.skip_review) {
                                                ("working", true) => "Its dev is on it. It ships as soon as it's done, without waiting for your go; the dev's review shows here to read afterwards.",
                                                ("working", false) => "Its dev is on it. The review shows here when it's put up.",
                                                ("failed", _) => "It failed before a review was put up.",
                                                _ => "No review was put up for this one.",
                                            }
                                        }
                                    }
                                },
                            }
                        }
                        // What's said here goes into the dev's own conversation: it wrote
                        // the review, and has the whole change in mind.
                        if review.is_some() && with_dev {
                            div { class: "rv-ask",
                                textarea {
                                    id: SAY,
                                    rows: "1",
                                    placeholder: "Say something to {dev_name} about this…",
                                    "aria-label": "Say something to the dev about this",
                                    value: "{say}",
                                    oninput: move |ev| app.board.write().say = ev.value(),
                                    onkeydown: move |ev| {
                                        if ev.key() == Key::Enter && !ev.modifiers().shift() {
                                            ev.prevent_default();
                                            app.send_to_dev();
                                        }
                                    },
                                }
                                button { class: "btn", id: "rv-ask", title: "Send it to {dev_name}'s conversation (⏎)", disabled: say.trim().is_empty(), onclick: move |_| app.send_to_dev(), {icon(I::Chat)} span { "Send" } }
                            }
                        }
                        if in_review {
                            div { class: "rv-verdict", id: "rv-verdict",
                                if going() {
                                    span { class: "rv-sure", "Ship it by the ticket's ship plan?" }
                                    span { class: "spacer" }
                                    button { class: "btn", onclick: move |_| going.set(false), "Not yet" }
                                    button { class: "btn go", id: "rv-go-sure", onclick: move |_| app.ticket_verdict(true, ""), {icon(I::Check)} span { "Yes, ship it" } }
                                } else if refusing() {
                                    textarea {
                                        id: "rv-feedback",
                                        rows: "3",
                                        placeholder: "What should change? A fresh worker gets this.",
                                        value: "{feedback}",
                                        oninput: move |ev| feedback.set(ev.value()),
                                        onkeydown: move |ev| {
                                            let mods = ev.modifiers();
                                            if ev.key() == Key::Enter && (mods.meta() || mods.ctrl()) {
                                                ev.prevent_default();
                                                send_back_key();
                                            } else if ev.key() == Key::Escape {
                                                ev.prevent_default();
                                                ev.stop_propagation();
                                                refusing.set(false);
                                            }
                                        },
                                    }
                                    div { class: "rv-verdict-row",
                                        span { class: "spacer" }
                                        button { class: "btn", onclick: move |_| refusing.set(false), "Cancel" }
                                        button { class: "btn nogo", id: "rv-nogo-send", disabled: feedback().trim().is_empty(), onclick: move |_| send_back_click(), span { "Send it back" } }
                                    }
                                } else {
                                    span { class: "rv-sure", "Your call." }
                                    span { class: "spacer" }
                                    button {
                                        class: "btn nogo",
                                        id: "rv-nogo",
                                        onclick: move |_| {
                                            refusing.set(true);
                                            spawn_session(async move {
                                                host::next_frame().await;
                                                host::focus("rv-feedback");
                                            });
                                        },
                                        {icon(I::Cross)}
                                        span { "No go…" }
                                    }
                                    button { class: "btn go", id: "rv-go", onclick: move |_| going.set(true), {icon(I::Check)} span { "Go" } }
                                }
                            }
                        }
                        if !in_review {
                            TicketActions { ticket: ticket.clone() }
                        }
                    }
                    if code {
                        Seam { which: Which::Review, hidden: show != Show::Both }
                    }
                    if let Some(link) = link {
                        section { class: "rv-code", "aria-label": "The change",
                            div { class: "rv-pane", pullspace::Embedded { link } }
                        }
                    }
                }
            }
        }
    }
}

/// Where a ticket is in its life: backlog to done, a step at a time, with the one it's at
/// lit, the review crossed off for one that ships without it, and where it failed if it did.
#[component]
fn Life(ticket: Ticket) -> Element {
    rsx! {
        ol { class: "tv-life", id: "tv-top", "aria-label": "Where it is",
            for (status, label, step) in life(&ticket) {
                li {
                    key: "{status}",
                    class: format!(
                        "tv-step {} at-{status}",
                        match step {
                            Step::Past => "past",
                            Step::Now => "now",
                            Step::Ahead => "ahead",
                            Step::Skipped => "skipped",
                            Step::Failed => "failed",
                        }
                    ),
                    "aria-current": if matches!(step, Step::Now | Step::Failed) { "step" },
                    title: match step {
                        Step::Skipped => SKIPS_HINT.to_string(),
                        Step::Failed => format!("It failed here: {}", label.to_lowercase()),
                        _ => String::new(),
                    },
                    span { class: "tv-step-mark",
                        match step {
                            Step::Past => icon(I::Check),
                            Step::Failed => icon(I::Cross),
                            Step::Skipped => icon(I::Skip),
                            _ => rsx! {},
                        }
                    }
                    span { class: "tv-step-label",
                        match step {
                            Step::Skipped => "No review",
                            Step::Failed => "Failed",
                            _ => label,
                        }
                    }
                }
            }
        }
    }
}

/// How big a ticket is, in a word as well as its letter.
fn effort_words(effort: &str) -> String {
    match effort.trim() {
        "S" | "s" => "S · small".into(),
        "M" | "m" => "M · medium".into(),
        "L" | "l" => "L · large".into(),
        other => other.to_string(),
    }
}

/// The facts of a ticket, a row each: its project, repositories and size, who has it and
/// where that dev runs, whether it waits for a review, and when it was written and last
/// moved.
#[component]
fn Facts(ticket: Ticket, dev: Option<FactoryDev>) -> Element {
    let repos: Vec<String> = ticket
        .repos
        .iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    let shipped = ticket.status == "done";
    rsx! {
        dl { class: "tv-facts", id: "tv-facts",
            if !ticket.project.is_empty() {
                div { class: "tv-fact", dt { "Project" } dd { span { class: "tv-chip", "{ticket.project}" } } }
            }
            if !repos.is_empty() {
                div { class: "tv-fact",
                    dt { if repos.len() == 1 { "Repository" } else { "Repositories" } }
                    dd { for repo in repos.iter() { code { class: "tv-repo", key: "{repo}", {icon(I::Folder)} "{repo}" } } }
                }
            }
            if !ticket.effort.is_empty() {
                div { class: "tv-fact", dt { "Effort" } dd { span { class: "tv-chip", "{effort_words(&ticket.effort)}" } } }
            }
            div { class: "tv-fact",
                dt { "Dev" }
                dd {
                    match &dev {
                        Some(d) => {
                            let stands = standing(d);
                            rsx! {
                                span { class: "tv-dev st-{stands.dot}", span { class: "tk-dot" } b { "{d.name}" } span { class: "tv-dev-state", "{stands.words}" } }
                                if !place(d).is_empty() { code { class: "tv-place", title: "Where it runs", "{place(d)}" } }
                                if !d.model.is_empty() { span { class: "tv-dim", "{d.model}" } }
                            }
                        }
                        None if ticket.dev.is_empty() => rsx! { span { class: "tv-dim", "No one yet" } },
                        None => rsx! { span { class: "tv-dim", "{ticket.dev}, which isn't on the board any more" } },
                    }
                }
            }
            div { class: "tv-fact",
                dt { "Review" }
                dd {
                    if ticket.skip_review {
                        SkipBadge { shipped }
                        span { class: "tv-dim", if shipped { "It shipped without waiting for your go." } else { "Ships as soon as its dev is done." } }
                    } else {
                        span { class: "tv-dim", if shipped { "Shipped on your go." } else { "Waits for your go before it ships." } }
                    }
                }
            }
            div { class: "tv-fact",
                dt { "Written" }
                dd {
                    span { title: "{host::date(ticket.created as f64)}", "{ago(ticket.created as f64)}" }
                    if ticket.updated > ticket.created {
                        span { class: "tv-dim", title: "{host::date(ticket.updated as f64)}", "· last moved {ago(ticket.updated as f64)}" }
                    }
                }
            }
        }
    }
}

/// The latest word on a ticket: its note, what its dev is doing this moment, and what's
/// in the way.
#[component]
fn Latest(ticket: Ticket, dev: Option<FactoryDev>) -> Element {
    let seen = watch(&ticket, dev.as_ref());
    let warnings = seen.warnings();
    if ticket.note.trim().is_empty() && seen.step.is_empty() && warnings.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "tv-latest st-{ticket.status}", id: "tv-latest",
            span { class: "tv-label", "Latest" }
            if !ticket.note.trim().is_empty() { div { class: "tv-note", "{ticket.note}" } }
            if !seen.step.is_empty() { div { class: "tk-step", span { class: "tk-spin" } span { "{seen.step}" } } }
            for warning in warnings {
                div { class: "tk-warn", "{warning}" }
            }
        }
    }
}

/// Who gets a ticket that's ready: one of the board's devs, each with where it stands and
/// what it's on, whichever Start finds for it, or a new one.
#[component]
fn DevChooser(ticket: Ticket, devs: Vec<FactoryDev>) -> Element {
    let app = use_context::<App>();
    let start = start_of(&ticket);
    let id = ticket.id.clone();
    let assign = move |dev: String| {
        let id = id.clone();
        move |_| {
            app.board_op(
                json!({ "op": "assign", "ticket": id.clone(), "dev": dev.clone() }),
                false,
            )
        }
    };
    let new_id = ticket.id.clone();
    let nobody = ticket.dev.is_empty();
    rsx! {
        div { class: "tv-pick", id: "tv-pick", role: "radiogroup", "aria-label": "Who gets it",
            span { class: "tv-label", "Who gets it" }
            div { class: "tv-opts",
            button {
                class: if nobody { "tv-opt on" } else { "tv-opt" },
                id: "tv-pick-auto",
                role: "radio",
                "aria-checked": "{nobody}",
                onclick: assign(String::new()),
                span { class: "tv-radio" }
                span { class: "tv-opt-who",
                    b { "Find one for me" }
                    span { class: "tv-dim",
                        match crate::board::first_repo(&ticket) {
                            Some(repo) => format!("Start gives it to the dev in {repo}, and starts one there if there's none."),
                            None => "It names no repository, so Start has nowhere to look: pick a dev, or say which repository it's for.".to_string(),
                        }
                    }
                }
            }
            for d in devs.iter() {
                {
                    let stands = standing(d);
                    let on = d.id == ticket.dev;
                    rsx! {
                        button {
                            key: "{d.id}",
                            class: if on { "tv-opt on" } else { "tv-opt" },
                            "data-dev": "{d.id}",
                            role: "radio",
                            "aria-checked": "{on}",
                            onclick: assign(d.id.clone()),
                            span { class: "tv-radio" }
                            span { class: "tv-opt-who",
                                span { class: "tv-dev st-{stands.dot}", span { class: "tk-dot" } b { "{d.name}" } span { class: "tv-dev-state", "{stands.words}" } }
                                span { class: "tv-dim", "{dev_doing(d)}" if !place(d).is_empty() { " · " code { "{place(d)}" } } }
                            }
                        }
                    }
                }
            }
            button {
                class: "tv-opt new",
                id: "tv-pick-new",
                onclick: move |_| app.open_devs(Some(&new_id)),
                span { class: "tv-radio plus", {icon(I::Plus)} }
                span { class: "tv-opt-who", b { "Start a new dev…" } span { class: "tv-dim", if start.blocked { "In a repository you name." } else { "Beside the ones the board has." } } }
            }
            }
        }
    }
}

/// One part of a ticket's text: its markdown as tamale drew it, or, from a tamale that
/// doesn't draw it, the text as it was written; `missing` where nothing is.
fn part(html: &str, text: &str, missing: &str) -> Element {
    if text.trim().is_empty() {
        rsx! { p { class: "tv-missing", "{missing}" } }
    } else if html.is_empty() {
        rsx! { p { class: "tv-plain", "{text}" } }
    } else {
        rsx! { div { class: "prose tv-prose", dangerous_inner_html: html.to_string() } }
    }
}

/// What a ticket asks for, to read: its description, the acceptance criteria as a
/// checklist, and the ship plan set apart, since it's exactly what a go does.
#[component]
fn TicketText(ticket: Ticket) -> Element {
    rsx! {
        div { class: "tv-text", id: "tv-text",
            section { class: "tv-part",
                h3 { "Description" }
                {part(&ticket.description_html, &ticket.description, "None written: its dev goes by the title.")}
            }
            section { class: "tv-part tv-accept",
                h3 { "Acceptance criteria" }
                {part(&ticket.acceptance_html, &ticket.acceptance, "None written: it works, and what's there still does.")}
            }
            section { class: if ticket.skip_review { "tv-part tv-ship unreviewed" } else { "tv-part tv-ship" },
                h3 {
                    {icon(I::Up)}
                    if ticket.skip_review { "How it ships, as soon as it's done" } else { "What a go does" }
                }
                {part(&ticket.ship_plan_html, &ticket.ship_plan, "No ship plan, so the default: the work is merged into the branch its repository is on, and that's all. Nothing is pushed or deployed.")}
                if ticket.skip_review {
                    p { class: "tv-ship-note", {icon(I::Skip)} "No review: this happens without waiting for your go. If its dev can't verify the work or shipping fails, the ticket ends as failed instead." }
                }
            }
        }
    }
}

/// What can be done with a ticket where it is, along the bottom of its view: the same
/// moves its card has, and its form while it can still be written.
#[component]
fn TicketActions(ticket: Ticket) -> Element {
    let app = use_context::<App>();
    let id = ticket.id.clone();
    let status = ticket.status.clone();
    let start = start_of(&ticket);
    let starting = app.board_busy(&format!("start {id}"));
    let op = {
        let id = id.clone();
        move |op: &'static str| {
            let id = id.clone();
            move |_| app.board_op(json!({ "op": op, "ticket": id }), op != "start")
        }
    };
    let mv = {
        let id = id.clone();
        move |to: &'static str| {
            let id = id.clone();
            move |_| app.board_op(json!({ "op": "move", "ticket": id, "status": to }), false)
        }
    };
    let trash_id = id.clone();
    let trash = rsx! {
        button {
            class: "btn danger",
            id: "tv-trash",
            title: "Take it off the board. The trash keeps it for 30 days, to put back.",
            onclick: move |_| app.trash_ticket(&trash_id),
            {icon(I::Trash)}
            span { "Move to trash" }
        }
    };
    let edit = rsx! {
        button { class: "btn", id: "tv-edit", title: "Change the ticket (e)", onclick: move |_| app.edit_open_ticket(), {icon(I::Edit)} span { "Edit" } kbd { class: "keys-only", "E" } }
    };
    rsx! {
        div { class: "tv-actions", id: "tv-actions",
            match status.as_str() {
                "backlog" => rsx! {
                    {trash}
                    span { class: "spacer" }
                    {edit}
                    button { class: "btn primary", id: "tv-pickup", title: "Pick it up: move it to In progress", onclick: mv("ready"), span { "Pick up" } {icon(I::Chev)} }
                },
                "ready" => rsx! {
                    {trash}
                    button { class: "btn", id: "tv-backlog", title: "Put it back in the backlog", onclick: mv("backlog"), span { "To backlog" } }
                    span { class: "spacer" }
                    {edit}
                    button { class: "btn primary", id: "tv-start", disabled: start.blocked || starting, title: "{start.hint}", onclick: op("start"), {icon(I::Play)} span { if starting { "Starting…" } else { "Start" } } }
                },
                "working" | "shipping" => rsx! {
                    span { class: "tv-dim", "Its dev moves it from here." }
                    span { class: "spacer" }
                    button { class: "btn danger", id: "tv-takeback", title: "Stop its dev and make the ticket ready again", onclick: op("take_back"), span { "Take back" } }
                },
                "failed" => rsx! {
                    {trash}
                    span { class: "spacer" }
                    button { class: "btn", id: "tv-backlog", onclick: mv("backlog"), span { "To backlog" } }
                    button { class: "btn primary", id: "tv-start", disabled: start.blocked || starting, title: "{start.hint}", onclick: op("start"), {icon(I::Reload)} span { if starting { "Starting…" } else { "Start again" } } }
                },
                _ => rsx! {
                    {trash}
                    span { class: "spacer" }
                    span { class: "tv-dim", "Done {ago(ticket.updated as f64)}" }
                },
            }
        }
    }
}

// ---------------------------------------------------------------- a ticket, written

/// The form a ticket is written in.
#[component]
pub fn EditorDialog() -> Element {
    let mut app = use_context::<App>();
    let Some(draft) = app.board.read().draft.clone() else {
        return rsx! {};
    };
    let new = draft.id.is_empty();
    let drafting = draft.drafting.is_some();
    // Whether the form has anything in it yet, which a draft would build on.
    let written = [
        &draft.title,
        &draft.description,
        &draft.acceptance,
        &draft.ship_plan,
    ]
    .iter()
    .any(|field| !field.trim().is_empty());
    let mut board = app.board;
    // Each field writes itself into the draft.
    let mut set = move |write: fn(&mut Draft, String), value: String| {
        if let Some(draft) = board.write().draft.as_mut() {
            write(draft, value);
        }
    };
    let delete_id = draft.id.clone();
    rsx! {
        div {
            class: "pickmask",
            id: "ticket-editor",
            onmousedown: move |_| app.close_editor(),
            div {
                class: "pickbox tkbox",
                role: "dialog",
                "aria-modal": "true",
                "aria-labelledby": "tk-heading",
                onmousedown: move |ev| ev.stop_propagation(),
                onkeydown: move |ev| {
                    let mods = ev.modifiers();
                    if ev.key() == Key::Enter && (mods.meta() || mods.ctrl()) {
                        ev.prevent_default();
                        app.save_ticket();
                    }
                },
                div { class: "tk-form-hdr",
                    h2 { id: "tk-heading", if new { "New ticket" } else { "{draft.id}" } }
                    div { class: "spacer" }
                    button { class: "iconbtn sm", title: "Close (esc)", "aria-label": "Close", onclick: move |_| app.close_editor(), {icon(I::Close)} }
                }
                div { class: if drafting { "tk-form drafting" } else { "tk-form" },
                    // A sentence or two, and the factory fills the rest in: to accept as it
                    // is, or change, before it goes on the board.
                    div { class: "tk-blurb",
                        textarea {
                            id: "tk-blurb",
                            rows: "2",
                            "aria-label": "What you want, in a sentence or two",
                            placeholder: if new { "Say what you want in a sentence or two, and the factory drafts the ticket…" } else { "Say what should change, and the factory redrafts it…" },
                            value: "{draft.blurb}",
                            disabled: drafting,
                            oninput: move |ev| set(|d, v| d.blurb = v, ev.value()),
                            onkeydown: move |ev| {
                                let mods = ev.modifiers();
                                if ev.key() == Key::Enter && !mods.shift() && !mods.meta() && !mods.ctrl() {
                                    ev.prevent_default();
                                    ev.stop_propagation();
                                    app.draft_ticket();
                                }
                            },
                        }
                        button {
                            class: "btn primary",
                            id: "tk-draft",
                            r#type: "button",
                            title: "The factory fills the form in from this (⏎). Nothing goes on the board until you add it.",
                            disabled: drafting || draft.blurb.trim().is_empty(),
                            onclick: move |_| app.draft_ticket(),
                            if drafting {
                                span { class: "tk-spin" }
                                span { "Drafting…" }
                            } else {
                                {icon(I::Sparkles)}
                                span { if written { "Redraft" } else { "Draft" } }
                            }
                        }
                    }
                    label { class: "tk-field",
                        span { "Title" }
                        input {
                            id: "tk-title",
                            placeholder: "The outcome, in a line",
                            value: "{draft.title}",
                            oninput: move |ev| set(|d, v| d.title = v, ev.value()),
                        }
                    }
                    div { class: "tk-row",
                        label { class: "tk-field",
                            span { "Project" }
                            input {
                                id: "tk-project",
                                placeholder: "api",
                                value: "{draft.project}",
                                oninput: move |ev| set(|d, v| d.project = v, ev.value()),
                            }
                        }
                        div { class: "tk-field",
                            span { "Effort" }
                            div { class: "viewsw tk-seg", role: "group", "aria-label": "Effort",
                                for size in ["S", "M", "L"] {
                                    button {
                                        class: if draft.effort == size { "on" },
                                        "aria-pressed": "{draft.effort == size}",
                                        onclick: move |_| set(|d, v| d.effort = if d.effort == v { String::new() } else { v }, size.to_string()),
                                        "{size}"
                                    }
                                }
                            }
                        }
                        if new {
                            div { class: "tk-field",
                                span { "Goes to" }
                                div { class: "viewsw tk-seg", role: "group", "aria-label": "Where it goes",
                                    for (status, label) in [("backlog", "Backlog"), ("ready", "In progress")] {
                                        button {
                                            class: if draft.status == status { "on" },
                                            "aria-pressed": "{draft.status == status}",
                                            onclick: move |_| set(|d, v| d.status = v, status.to_string()),
                                            "{label}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    label { class: "tk-field",
                        span { "Repositories" }
                        div { class: "tk-repos",
                            input {
                                id: "tk-repos",
                                placeholder: "~/dev/api (several: commas between)",
                                value: "{draft.repos.replace('\\n', \", \")}",
                                oninput: move |ev| set(|d, v| d.repos = v, ev.value()),
                            }
                            button {
                                class: "iconbtn sm",
                                id: "tk-repos-browse",
                                r#type: "button",
                                title: "Browse for a repository",
                                "aria-label": "Browse for a repository",
                                onclick: move |_| app.open_repo_picker(),
                                {icon(I::Folder)}
                            }
                        }
                    }
                    label { class: "tk-field",
                        span { "Description" }
                        textarea {
                            id: "tk-description",
                            rows: "6",
                            placeholder: "What to build and why. The dev gets this and nothing else, so say what it needs to know: the context, the constraints, what's out of scope.",
                            value: "{draft.description}",
                            oninput: move |ev| set(|d, v| d.description = v, ev.value()),
                        }
                    }
                    label { class: "tk-field",
                        span { "Acceptance" }
                        textarea {
                            id: "tk-acceptance",
                            rows: "4",
                            placeholder: "What has to be true for it to be done, each a thing that can be checked.",
                            value: "{draft.acceptance}",
                            oninput: move |ev| set(|d, v| d.acceptance = v, ev.value()),
                        }
                    }
                    label { class: "tk-field",
                        span { "Ship plan" }
                        textarea {
                            id: "tk-ship",
                            rows: "3",
                            placeholder: "What a go does: merge into main and push; run ./deploy.sh and check the site; open a pull request… Left empty, a go merges the work into the repository's branch and stops there.",
                            value: "{draft.ship_plan}",
                            oninput: move |ev| set(|d, v| d.ship_plan = v, ev.value()),
                        }
                    }
                    // Whether it waits for a go: on unless it's turned off for this ticket.
                    div { class: if draft.skip_review { "tk-field tk-review off" } else { "tk-field tk-review" },
                        span { "Review" }
                        div { class: "tk-review-row",
                            div { class: "viewsw tk-seg", id: "tk-review", role: "group", "aria-label": "Whether it waits for your review",
                                button {
                                    class: if !draft.skip_review { "on" },
                                    id: "tk-review-needs",
                                    r#type: "button",
                                    "aria-pressed": "{!draft.skip_review}",
                                    onclick: move |_| set(|d, _| d.skip_review = false, String::new()),
                                    "Needs your review"
                                }
                                button {
                                    class: if draft.skip_review { "on" },
                                    id: "tk-review-skip",
                                    r#type: "button",
                                    "aria-pressed": "{draft.skip_review}",
                                    onclick: move |_| set(|d, _| d.skip_review = true, String::new()),
                                    {icon(I::Skip)}
                                    "Ship when done"
                                }
                            }
                            p { class: "tk-review-says",
                                if draft.skip_review {
                                    "Its dev ships it by the ship plan as soon as it has verified the work, without waiting for your go. It still writes its review, to read afterwards; what it can't verify or ship ends as failed."
                                } else {
                                    "Its dev puts the work up for your go or no go, and ships on a go."
                                }
                            }
                        }
                    }
                }
                div { class: "tk-form-foot",
                    if !new {
                        button {
                            class: "btn danger",
                            id: "tk-delete",
                            title: "Take it off the board. The trash keeps it for 30 days, to put back.",
                            onclick: move |_| {
                                app.trash_ticket(&delete_id);
                                app.close_editor();
                            },
                            {icon(I::Trash)}
                            span { "Move to trash" }
                        }
                    }
                    div { class: "spacer" }
                    button { class: "btn", id: "tk-cancel", onclick: move |_| app.close_editor(), "Cancel" }
                    button { class: "btn primary", id: "tk-save", disabled: drafting, onclick: move |_| app.save_ticket(), span { if new { "Add ticket" } else { "Save" } } kbd { class: "keys-only", "⌘⏎" } }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- the repository picker

/// Browsing the machine tamale runs on for a repository to put in the ticket's form.
#[component]
pub fn RepoPickerDialog() -> Element {
    let app = use_context::<App>();
    let Some(p) = app.board.read().repos.clone() else {
        return rsx! {};
    };
    let mut board = app.board;
    let rows: Vec<_> = visible_dirs(&p.dirs, &p.filter)
        .into_iter()
        .cloned()
        .collect();
    let first = rows.first().map(|d| d.name.clone());
    let hidden = p.dirs.iter().filter(|d| d.name.starts_with('.')).count();
    let can_choose = !p.loading && !p.path.is_empty() && p.error.is_none();
    rsx! {
        div {
            class: "pickmask",
            id: "repo-picker",
            onmousedown: move |_| app.close_repo_picker(),
            div {
                class: "pickbox modelbox repobox",
                role: "dialog",
                "aria-modal": "true",
                "aria-label": if p.scope { "Add a directory to the scope" } else { "Choose a repository" },
                onmousedown: move |ev| ev.stop_propagation(),
                div { class: "art-hdr repo-hdr",
                    button {
                        class: "iconbtn sm",
                        id: "repo-up",
                        title: "Up to the parent folder",
                        "aria-label": "Up to the parent folder",
                        disabled: p.parent.is_none() || p.loading,
                        onclick: move |_| app.repo_up(),
                        {icon(I::Up)}
                    }
                    div { class: "repo-path", id: "repo-path", title: "{p.path}",
                        if p.shown.is_empty() { "Loading…" } else { "{p.shown}" }
                        if p.git { span { class: "repo-git", "git" } }
                    }
                    button { class: "iconbtn sm", id: "repo-close", title: "Close (esc)", "aria-label": "Close", onclick: move |_| app.close_repo_picker(), {icon(I::Close)} }
                }
                input {
                    class: "pickinput",
                    id: "repo-find",
                    placeholder: if hidden > 0 { "Filter folders (start with . for hidden ones)…" } else { "Filter folders…" },
                    spellcheck: "false",
                    autocomplete: "off",
                    autocapitalize: "off",
                    "aria-controls": "repo-list",
                    value: "{p.filter}",
                    oninput: move |ev| {
                        if let Some(picker) = board.write().repos.as_mut() {
                            picker.filter = ev.value();
                        }
                    },
                    onkeydown: move |ev| {
                        // Enter goes into the one folder the filter leaves, or the first.
                        if ev.key() == Key::Enter && let Some(name) = first.clone() {
                            ev.prevent_default();
                            app.repo_into(&name);
                        }
                    },
                }
                if let Some(error) = &p.error {
                    div { class: "model-note mcp-error", id: "repo-error", role: "alert", "{error}" }
                }
                div { class: "model-list", id: "repo-list", role: "listbox", "aria-label": "Folders",
                    if p.loading && p.dirs.is_empty() {
                        div { class: "pickempty", "Loading folders…" }
                    } else if p.error.is_none() && rows.is_empty() {
                        div { class: "pickempty", if p.filter.trim().is_empty() { "No folders in here." } else { "No folders match." } }
                    } else {
                        for d in rows {
                            button {
                                key: "{d.name}",
                                class: "model-row repo-row",
                                role: "option",
                                "aria-selected": "false",
                                title: "Open {d.name}",
                                onclick: {
                                    let name = d.name.clone();
                                    move |_| app.repo_into(&name)
                                },
                                span { class: "repo-ico", {icon(I::Folder)} }
                                span { class: "names", span { class: "n", "{d.name}" } }
                                if d.git { span { class: "repo-git", "git" } }
                                span { class: "repo-chev", {icon(I::Chev)} }
                            }
                        }
                    }
                }
                div { class: "tk-form-foot",
                    div { class: "spacer" }
                    button { class: "btn", id: "repo-cancel", onclick: move |_| app.close_repo_picker(), "Cancel" }
                    button {
                        class: "btn primary",
                        id: "repo-choose",
                        disabled: !can_choose,
                        onclick: move |_| app.choose_repo(),
                        if p.scope { "Add this folder to the scope" } else { "Choose this folder" }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- the devs

/// The devs on the board, the ones that could join it, and a way to start one.
#[component]
pub fn DevsDialog() -> Element {
    let mut app = use_context::<App>();
    let mut dir = use_signal(String::new);
    // As they open, a new dev is offered the repository of the ticket they're for.
    let mut was_open = use_signal(|| false);
    let open = app.board.read().devs;
    if *was_open.peek() != open {
        was_open.set(open);
        if open {
            dir.set(devs_dir(&app.board.peek(), app.factory.peek().as_ref()));
        }
    }
    if !open {
        return rsx! {};
    }
    let for_ticket = app.board.read().devs_for.clone();
    let factory = app.factory.read().clone().unwrap_or_default();
    let starting = app.board_busy("start_dev ");
    let start = move || {
        let typed = dir.peek().trim().to_string();
        if typed.is_empty() {
            host::focus("dv-dir");
        } else {
            app.board_op(json!({ "op": "start_dev", "dir": typed }), true);
            dir.set(String::new());
        }
    };
    let mut start_click = start;
    let mut start_key = start;
    rsx! {
        div {
            class: "pickmask",
            id: "devs",
            onmousedown: move |_| app.close_devs(),
            div {
                class: "pickbox dvbox",
                role: "dialog",
                "aria-modal": "true",
                "aria-labelledby": "dv-heading",
                onmousedown: move |ev| ev.stop_propagation(),
                div { class: "tk-form-hdr",
                    h2 { id: "dv-heading", "Devs" }
                    div { class: "spacer" }
                    button { class: "iconbtn sm", title: "Close (esc)", "aria-label": "Close", onclick: move |_| app.close_devs(), {icon(I::Close)} }
                }
                div { class: "dv-body",
                    p { class: "dv-lede", "A dev is a tamale session in a repository. It takes one ticket at a time: a worker makes the change in a worktree, the dev reads it and puts it up for your verdict, and ships it on a go." }
                    if factory.devs.is_empty() {
                        div { class: "dv-none", "No devs on the board yet. Starting a ticket that says which repository it's for starts one there." }
                    }
                    for (host, devs) in by_machine(&factory.devs, &factory.host) {
                        MachineLine { key: "{host}", host: host.clone(), this: host == factory.host, devs: devs.iter().map(|d| (*d).clone()).collect::<Vec<_>>() }
                        for dev in devs {
                            DevRow { key: "{dev.id}", dev: dev.clone() }
                        }
                    }
                    if !factory.available.is_empty() {
                        h3 { "Running, not on the board" }
                        for (host, found) in by_machine(&factory.available, &factory.host) {
                            MachineLine { key: "a-{host}", host: host.clone(), this: host == factory.host, devs: found.iter().map(|d| (*d).clone()).collect::<Vec<_>>() }
                            for found in found {
                                {
                                    let session = found.id.clone();
                                    rsx! {
                                        div { class: "dv-row st-{found.state}", key: "{found.id}",
                                            span { class: "tk-dot" }
                                            div { class: "dv-who",
                                                span { class: "dv-name", "{found.cwd}" }
                                                span { class: "dv-doing", "{found.state} · {found.id}" }
                                            }
                                            button { class: "btn primary sm", onclick: move |_| app.board_op(json!({ "op": "add_dev", "session": session.clone() }), true), "Take on" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    h3 {
                        if factory.host.is_empty() { "Start one on this machine" } else { "Start one on {factory.host}" }
                    }
                    if let Some(id) = &for_ticket {
                        p { class: "dv-hint", "For {id}" }
                    }
                    div { class: "dv-start",
                        input {
                            id: "dv-dir",
                            placeholder: "The repository it works in, e.g. ~/dev/api",
                            value: "{dir}",
                            oninput: move |ev| dir.set(ev.value()),
                            onkeydown: move |ev| if ev.key() == Key::Enter { ev.prevent_default(); start_key() },
                        }
                        button { class: "btn primary", id: "dv-start", disabled: starting, onclick: move |_| start_click(), {icon(I::Play)} span { if starting { "Starting…" } else { "Start dev" } } }
                    }
                    p { class: "dv-hint",
                        "Or start one yourself: " code { "tamale dev" } " in the repository, or " code { "/dev" } " in a session there. The board is this machine's: a dev on another machine is for the factory there."
                    }
                    if let Some(problem) = &factory.problem {
                        p { class: "dv-problem", "The devs on other machines can't be reached: {problem}" }
                    }
                }
            }
        }
    }
}

/// A machine's name over its devs in the list: which is the factory's own, and whether any
/// of them can be reached.
#[component]
fn MachineLine(host: String, this: bool, devs: Vec<FactoryDev>) -> Element {
    let reached = devs.iter().filter(|d| d.state != "offline").count();
    let online = this || reached > 0;
    let name = if host.is_empty() {
        "Another machine".to_string()
    } else {
        host
    };
    rsx! {
        div { class: if online { "dv-machine online" } else { "dv-machine offline" },
            span { class: "machine-dot" }
            span { class: "dv-machine-name", "{name}" }
            if this { span { class: "here", "the factory's machine" } }
            span { class: "dv-machine-what",
                "{devs.len()} dev"
                if devs.len() != 1 { "s" }
                if !this { " · {reached} reachable" }
            }
        }
    }
}

#[component]
fn DevRow(dev: FactoryDev) -> Element {
    let app = use_context::<App>();
    let id = dev.id.clone();
    let again = dev.id.clone();
    let doing = dev_doing(&dev);
    let starting = app.board_busy(&format!("start_dev {}", dev.id));
    rsx! {
        div { class: "dv-row st-{dev.state}", "data-dev": "{dev.id}",
            span { class: "tk-dot" }
            div { class: "dv-who",
                span { class: "dv-name", "{dev.name}" span { class: "dv-id", "{dev.id}" } }
                span { class: "dv-place", "{place(&dev)}" }
                span { class: "dv-doing",
                    "{doing}"
                    if !dev.step.is_empty() { " · {dev.step}" }
                    if !dev.model.is_empty() { " · {dev.model}" }
                }
                if let Some(problem) = &dev.problem { span { class: "dv-problem", "{problem}" } }
            }
            // One on this machine that isn't running: the factory starts it again.
            if dev.restart {
                button {
                    class: "btn primary sm dv-again",
                    disabled: starting,
                    title: "Start its session again in {dev.cwd}",
                    onclick: move |_| app.board_op(json!({ "op": "start_dev", "dev": again.clone() }), true),
                    {icon(I::Play)}
                    span { if starting { "Starting…" } else { "Start" } }
                }
            }
            button {
                class: "btn sm danger",
                title: "Take it off the board; its session keeps running",
                onclick: move |_| app.board_op(json!({ "op": "remove_dev", "dev": id.clone() }), true),
                "Remove"
            }
        }
    }
}

// ---------------------------------------------------------------- a dev's own page

/// In a dev with work up for review: the verdict, above the prompt.
#[component]
pub fn VerdictCard() -> Element {
    let mut app = use_context::<App>();
    let mut feedback = use_signal(String::new);
    let mut refusing = use_signal(|| false);
    let mut going = use_signal(|| false);
    let dev = app.dev.read().clone().filter(|dev| dev.phase == "review");
    // The next round's review starts with nothing typed.
    let shown = dev.as_ref().map(|dev| (dev.ticket.clone(), dev.round));
    let mut last = use_signal(|| None::<(String, u32)>);
    if *last.peek() != shown {
        last.set(shown);
        feedback.set(String::new());
        refusing.set(false);
        going.set(false);
    }
    let Some(dev) = dev else {
        return rsx! { div { class: "verdict", id: "verdict", hidden: true } };
    };
    let name = match (dev.ticket.as_str(), dev.title.as_str()) {
        ("", title) => title.to_string(),
        (id, "") => id.to_string(),
        (id, title) => format!("{id} · {title}"),
    };
    let send_back = move || {
        let text = feedback.peek().trim().to_string();
        if text.is_empty() {
            host::focus("vd-feedback");
        } else {
            app.verdict(false, &text);
        }
    };
    let mut send_back_click = send_back;
    let mut send_back_key = send_back;
    rsx! {
        div { class: "verdict", id: "verdict",
            div { class: "vd-title",
                span { "Up for review" }
                if dev.round > 1 { span { class: "tk-round", "round {dev.round}" } }
            }
            div { class: "vd-name", "{name}" }
            if !dev.headline.is_empty() { div { class: "vd-headline", "{dev.headline}" } }
            if going() {
                div { class: "ap-actions",
                    span { class: "vd-sure", "Ship it by the ticket's ship plan?" }
                    span { class: "spacer" }
                    button { class: "btn", onclick: move |_| going.set(false), "Not yet" }
                    button { class: "btn go", id: "vd-go-sure", onclick: move |_| app.verdict(true, ""), {icon(I::Check)} span { "Yes, ship it" } }
                }
            } else {
                div { class: "ap-actions",
                    button { class: "btn go", id: "vd-go", onclick: move |_| going.set(true), {icon(I::Check)} span { "Go" } }
                    button {
                        class: "btn nogo",
                        id: "vd-nogo",
                        onclick: move |_| {
                            refusing.set(true);
                            spawn_session(async move {
                                host::next_frame().await;
                                host::focus("vd-feedback");
                            });
                        },
                        {icon(I::Cross)}
                        span { "No go…" }
                    }
                    button { class: "btn", id: "vd-code", title: "Read the change in the code view", onclick: move |_| { app.run_local("/review"); }, {icon(I::Code)} span { "Read the change" } }
                }
            }
            div { class: "ap-reason", hidden: !refusing() || going(),
                input {
                    id: "vd-feedback",
                    placeholder: "What should change? A fresh worker gets this.",
                    value: "{feedback}",
                    oninput: move |ev| feedback.set(ev.value()),
                    onkeydown: move |ev| {
                        if ev.key() == Key::Enter {
                            ev.prevent_default();
                            send_back_key();
                        } else if ev.key() == Key::Escape {
                            ev.prevent_default();
                            ev.stop_propagation();
                            refusing.set(false);
                        }
                    },
                }
                button { class: "btn nogo", id: "vd-nogo-send", disabled: feedback().trim().is_empty(), onclick: move |_| send_back_click(), "Send it back" }
            }
        }
    }
}
