//! A factory's calendar, which its page shows in the board's place when it's asked to: the
//! tickets on the days they're planned for, a week or a month at a time, beside the user's
//! own meetings, with the ones that have no day in a list to drag from. The cards are the
//! board's, and so are the devs under them. Its state, and what goes on which day, is in
//! `crate::calendar`.

use dioxus::prelude::*;

use super::factory::Card;
use crate::app::{App, View, ago, plural};
use crate::calendar::{
    Agenda, Day, LOOK_EVERY, Plan, Slot, Span, day_id, fitting, lasting, left_over, lines, tint,
};
use crate::host;
use crate::icons::{I, icon};
use crate::wire::{Calendar, Factory, Ticket};

/// How high a ticket's line is in a month's day, and how far from the next: what the
/// stylesheet has for `.cm-chip`, with a mouse and with a finger.
const LINE: f64 = 18.0;
const LINE_TOUCH: f64 = 28.0;
const LINE_GAP: f64 = 2.0;

/// The switch between the board and the calendar, in the header they share.
#[component]
pub fn Switch() -> Element {
    let app = use_context::<App>();
    let shown = app.calendar.read().shown;
    rsx! {
        div { class: "viewsw b-switch", id: "b-switch", role: "group", "aria-label": "The tickets, by where they are or by day",
            button {
                class: if !shown { "on" },
                id: "show-board",
                title: "The board: what there is to do, and where each ticket is",
                "aria-label": "Board",
                "aria-pressed": "{!shown}",
                onclick: move |_| app.show_calendar(false),
                {icon(I::Board)}
                span { "Board" }
            }
            button {
                class: if shown { "on" },
                id: "show-calendar",
                title: "The calendar: the day each ticket is planned for, and your meetings",
                "aria-label": "Calendar",
                "aria-pressed": "{shown}",
                onclick: move |_| app.show_calendar(true),
                {icon(I::Calendar)}
                span { "Calendar" }
            }
        }
    }
}

/// Where what's dragged would be planned if it were let go now: over a day (`Some(Some(…))`),
/// over the tickets with no day (`Some(None)`), or over neither.
#[derive(Clone, Copy)]
struct Over(Signal<Option<Option<Day>>>);

/// The calendar.
#[component]
pub fn CalendarView(factory: Factory) -> Element {
    let app = use_context::<App>();
    let mut over = use_context_provider(|| Over(Signal::new(None))).0;
    // How many of the calendar's elements what's dragged has entered and not left (see
    // `DevCard`): none, and it has left the calendar.
    let mut inside = use_signal(|| 0i32);
    use_effect(move || {
        if app.board.read().dragging.is_none() {
            inside.set(0);
            over.set(None);
        }
    });
    // The meetings are asked for as the calendar comes on screen, when it goes to other days,
    // and when the connection is back; and now and then after that.
    let wanted = use_memo(move || app.calendar_live().then(|| app.calendar.read().days()));
    use_effect(move || {
        if wanted().is_some() && !host::page_hidden() {
            app.ask_meetings(false);
        }
    });
    use_future(move || async move {
        loop {
            host::sleep(LOOK_EVERY).await;
            app.look_at_clock();
        }
    });
    let gone_to = use_memo(move || {
        let calendar = app.calendar.read();
        (calendar.span, calendar.day(), *app.view.read())
    });
    use_effect(move || {
        if gone_to().2 != View::Chat {
            app.scroll_to_day();
        }
    });

    let calendar = app.calendar.read();
    let narrow = app.media.read().narrow;
    let plan = Plan::of(&factory, calendar.today);
    let (from, to) = match calendar.span {
        Span::Week if narrow => (calendar.day(), calendar.day()),
        _ => calendar.days(),
    };
    let days: Vec<Day> = (0..42)
        .map(|n| from.plus(n))
        .take_while(|day| *day <= to)
        .collect();
    let today = calendar.today;
    let left: Vec<(Day, Ticket)> = plan.left.iter().map(|(d, t)| (*d, (*t).clone())).collect();
    rsx! {
        div {
            class: "cal",
            id: "calendar",
            ondragenter: move |_| inside += 1,
            ondragleave: move |_| {
                let left = (*inside.peek() - 1).max(0);
                inside.set(left);
                if left == 0 && over.peek().is_some() {
                    over.set(None);
                }
            },
            // Between the days, it's over none of them.
            ondragover: move |_| if over.peek().is_some() { over.set(None) },
            Toolbar {}
            if let Some(why) = &calendar.problem {
                p { class: "cal-problem", id: "cal-problem", role: "status", "Couldn't get your meetings. {why}" }
            }
            div { class: "cal-body",
                Unplanned { tickets: plan.unplanned.iter().map(|t| (*t).clone()).collect::<Vec<_>>() }
                match calendar.span {
                    Span::Week => rsx! {
                        div { class: "cal-week", id: "cal-week",
                            for day in days {
                                DayColumn {
                                    key: "{day.iso()}",
                                    day,
                                    today,
                                    agenda: calendar.agenda(day),
                                    left: if day == today { left.clone() } else { Vec::new() },
                                    tickets: plan.on(day),
                                }
                            }
                        }
                    },
                    Span::Month => rsx! {
                        div { class: "cal-month", id: "cal-month",
                            for day in days.iter().take(7) {
                                span { key: "{day.weekday()}", class: "cm-name", "{&day.weekday()[..3]}" }
                            }
                            for day in days.iter().copied() {
                                MonthDay {
                                    key: "{day.iso()}",
                                    day,
                                    today,
                                    outside: day.month(0) != calendar.day().month(0),
                                    agenda: calendar.agenda(day),
                                    left: if day == today { left.len() } else { 0 },
                                    tickets: plan.on(day),
                                }
                            }
                        }
                    },
                }
            }
        }
    }
}

/// Over the calendar: where it is, the way to other weeks and months, and the calendars the
/// meetings are from.
#[component]
fn Toolbar() -> Element {
    let app = use_context::<App>();
    let calendar = app.calendar.read();
    let narrow = app.media.read().narrow;
    let span = calendar.span;
    let single = narrow && span == Span::Week;
    let step = if single { "day" } else { span.name() };
    let refreshing = calendar.refreshing;
    let failing: Vec<String> = calendar
        .calendars
        .iter()
        .filter_map(|c| c.error.as_ref().map(|why| format!("{}: {why}", c.name)))
        .collect();
    let calendars_title = if failing.is_empty() {
        "The calendars your meetings are read from".to_string()
    } else {
        failing.join("\n")
    };
    rsx! {
        div { class: "cal-bar",
            div { class: "cal-nav", role: "group", "aria-label": "Go to",
                button { class: "iconbtn", id: "cal-prev", title: "The {step} before", "aria-label": "The {step} before", onclick: move |_| app.step_calendar(-1), {icon(I::Back)} }
                button { class: "btn sm", id: "cal-today", title: "Back to today", onclick: move |_| app.go_to_today(), "Today" }
                button { class: "iconbtn", id: "cal-next", title: "The {step} after", "aria-label": "The {step} after", onclick: move |_| app.step_calendar(1), {icon(I::Chev)} }
            }
            h2 { class: "cal-range", id: "cal-range", "aria-live": "polite", "{span.words(calendar.day(), single)}" }
            div { class: "cal-tools",
                div { class: "viewsw cal-span", role: "group", "aria-label": "How much is shown",
                    for (which, label) in [(Span::Week, "Week"), (Span::Month, "Month")] {
                        button {
                            class: if span == which { "on" },
                            id: "cal-{which.name()}-on",
                            "aria-pressed": "{span == which}",
                            onclick: move |_| app.show_span(which),
                            "{label}"
                        }
                    }
                }
                button {
                    class: if refreshing { "btn sm cal-refresh on" } else { "btn sm cal-refresh" },
                    id: "cal-refresh",
                    disabled: refreshing,
                    title: "Ask your calendars for their meetings again",
                    onclick: move |_| app.ask_meetings(true),
                    {icon(I::Reload)}
                    span { if refreshing { "Refreshing…" } else { "Refresh" } }
                }
                button {
                    class: if failing.is_empty() { "btn sm" } else { "btn sm alert" },
                    id: "cal-calendars",
                    title: "{calendars_title}",
                    "aria-label": if failing.is_empty() { "Calendars" } else { "Calendars: not all of them can be read" },
                    onclick: move |_| app.open_calendars(),
                    {icon(I::Calendar)}
                    span { "Calendars" }
                    if !failing.is_empty() { i { class: "cal-alert", "aria-hidden": "true" } }
                }
            }
        }
    }
}

/// Somewhere a ticket can be dropped, to be planned for `day`, or for no day where there's
/// none. A ticket that's there already isn't taken: letting it go changes nothing.
#[component]
fn Spot(
    day: Option<Day>,
    class: String,
    id: String,
    label: String,
    #[props(default)] today: bool,
    onclick: Option<EventHandler<MouseEvent>>,
    children: Element,
) -> Element {
    let mut app = use_context::<App>();
    let mut over = use_context::<Over>().0;
    let dragging = app.board.read().dragging.clone();
    let takes = dragging
        .and_then(|id| app.ticket(&id))
        .is_some_and(|ticket| Day::parse(&ticket.day) != day);
    let class = format!(
        "{class}{}{}",
        if takes { " droppable" } else { "" },
        if takes && over() == Some(day) {
            " over"
        } else {
            ""
        },
    );
    rsx! {
        section {
            class,
            id,
            "aria-label": "{label}",
            "aria-current": if today { "date" },
            onclick: move |ev| if let Some(onclick) = &onclick { onclick.call(ev) },
            ondragover: move |ev| {
                if takes {
                    ev.prevent_default();
                    ev.stop_propagation();
                    if *over.peek() != Some(day) {
                        over.set(Some(day));
                    }
                }
            },
            ondrop: move |ev| {
                ev.prevent_default();
                over.set(None);
                let dragged = app.board.write().dragging.take();
                if let Some(id) = dragged {
                    app.plan_ticket(&id, day);
                }
            },
            {children}
        }
    }
}

/// The tickets that aren't done and have no day: beside the days, to drag onto one, and
/// where a ticket is dropped to have none. On a narrow screen it's a line under the day,
/// which unfolds.
#[component]
fn Unplanned(tickets: Vec<Ticket>) -> Element {
    let mut app = use_context::<App>();
    let changed = app.tickets_changed.read().clone();
    let folds = app.media.read().narrow;
    let open = !folds || app.calendar.read().unplanned;
    let n = tickets.len();
    rsx! {
        Spot {
            day: None::<Day>,
            class: if folds { "b-col cal-un folds" } else { "b-col cal-un" },
            id: "cal-unplanned",
            label: "Unplanned",
            header { class: "b-col-hdr",
                if folds {
                    button {
                        class: "cal-un-fold",
                        id: "cal-un-fold",
                        "aria-expanded": "{open}",
                        onclick: move |_| app.calendar.write().unplanned = !open,
                        {icon(I::Chev)}
                        span { class: "b-col-name", "Unplanned" }
                        span { class: "b-col-n", "{n}" }
                    }
                } else {
                    span { class: "b-col-name", "Unplanned" }
                    span { class: "b-col-n", "{n}" }
                }
            }
            if open {
                div { class: "b-cards",
                    if tickets.is_empty() {
                        div { class: "b-none", "Tickets with no day wait here. Drag one onto a day to plan it, or back here to take its day off." }
                    }
                    for ticket in tickets {
                        Card { key: "{ticket.id}", changed: changed.contains(&ticket.id), slim: true, ticket }
                    }
                }
            }
        }
    }
}

/// One day of the week: its meetings, on today what's left over from the days before, and
/// the tickets planned for it.
#[component]
fn DayColumn(
    day: Day,
    today: Day,
    agenda: Agenda,
    left: Vec<(Day, Ticket)>,
    tickets: Vec<Ticket>,
) -> Element {
    let app = use_context::<App>();
    let mut over = use_context::<Over>().0;
    let changed = app.tickets_changed.read().clone();
    let is_today = day == today;
    let n = tickets.len();
    let dragging = app.board.read().dragging.clone();
    // One that's left over stays so when it's let go where the ones left over are.
    let stays = dragging.is_some_and(|id| left.iter().any(|(_, ticket)| ticket.id == id));
    let nothing = tickets.is_empty() && left.is_empty();
    rsx! {
        Spot {
            day,
            class: if is_today { "b-col cal-day today" } else { "b-col cal-day" },
            id: day_id(day),
            label: day.long(),
            today: is_today,
            header { class: "cal-day-hdr",
                div { class: "cal-day-name",
                    span { class: "b-col-name", "{&day.weekday()[..3]}" }
                    span { class: "cal-date", "{day.short()}" }
                    span { class: "spacer" }
                    span { class: "b-col-n", title: plural(n, "ticket planned", "tickets planned"), "{n}" }
                }
                if agenda.busy > 0 {
                    div { class: "cal-busy", "{lasting(agenda.busy)} of meetings" }
                }
            }
            div { class: "b-cards",
                if agenda.count() > 0 {
                    div { class: "cal-meet",
                        for (i, slot) in agenda.all_day.iter().enumerate() {
                            div { key: "a{i}", class: "cal-all cal-t{slot.tint}", title: "{about(slot)}", "{slot.title}" }
                        }
                        for (i, slot) in agenda.timed.iter().enumerate() {
                            div { key: "t{i}", class: "cal-slot cal-t{slot.tint}", title: "{about(slot)}",
                                span { class: "cal-when", "{slot.when}" }
                                " {slot.title}"
                            }
                        }
                    }
                }
                if !left.is_empty() {
                    div {
                        class: "cal-left",
                        id: "cal-left",
                        ondragover: move |ev| {
                            if stays {
                                ev.stop_propagation();
                                if over.peek().is_some() {
                                    over.set(None);
                                }
                            }
                        },
                        h3 { title: "Planned for a day that has passed, and not done", {icon(I::History)} "Left over" span { class: "b-col-n", "{left.len()}" } }
                        for (from, ticket) in left {
                            Card {
                                key: "{ticket.id}",
                                changed: changed.contains(&ticket.id),
                                slim: true,
                                late: format!("from {} {}", &from.weekday()[..3], from.short()),
                                ticket,
                            }
                        }
                    }
                }
                if is_today && nothing {
                    div { class: "b-none", "Nothing is planned for today. Drag a ticket here to plan it." }
                }
                for ticket in tickets {
                    Card {
                        key: "{ticket.id}",
                        changed: changed.contains(&ticket.id),
                        slim: true,
                        late: left_over(&ticket, today).map(|_| "left over".to_string()),
                        ticket,
                    }
                }
            }
        }
    }
}

/// A meeting in full, for where only some of it shows.
fn about(slot: &Slot) -> String {
    let when = if slot.when.is_empty() {
        "all day"
    } else {
        &slot.when
    };
    format!("{}\n{when} · {}", slot.title, slot.calendar)
}

/// One day of the month: how much of it is meetings, and its tickets, a line each, as many
/// as there's room for. The day itself leads to its week.
#[component]
fn MonthDay(
    day: Day,
    today: Day,
    outside: bool,
    agenda: Agenda,
    left: usize,
    tickets: Vec<Ticket>,
) -> Element {
    let app = use_context::<App>();
    let touch = app.media.read().touch;
    // How high the box the lines go in is.
    let mut height = use_signal(|| 3.0 * (LINE + LINE_GAP));
    let is_today = day == today;
    let line = if touch { LINE_TOUCH } else { LINE };
    let shown = fitting(tickets.len(), lines(height(), line, LINE_GAP));
    let more = tickets.len() - shown;
    let class = format!(
        "cm-day{}{}{}",
        if outside { " outside" } else { "" },
        if is_today { " today" } else { "" },
        if touch { " touch" } else { "" },
    );
    let meetings = plural(agenda.count(), "meeting", "meetings");
    let time = match agenda.busy {
        0 if agenda.timed.is_empty() => "all day".to_string(),
        busy => lasting(busy),
    };
    let listed: Vec<String> = agenda
        .all_day
        .iter()
        .chain(&agenda.timed)
        .map(|slot| format!("{} {}", slot.when, slot.title).trim().to_string())
        .collect();
    rsx! {
        Spot {
            day,
            class,
            id: day_id(day),
            label: day.long(),
            today: is_today,
            onclick: move |_| app.go_to_day(day),
            div { class: "cm-top",
                button {
                    class: "cm-num",
                    title: "Go to {day.long()}",
                    "aria-label": "Go to {day.long()}",
                    onclick: move |ev| {
                        ev.stop_propagation();
                        app.go_to_day(day);
                    },
                    if day.number() == 1 { "{day.short()}" } else { "{day.number()}" }
                }
                if agenda.count() > 0 {
                    span { class: "cm-meet", title: "{meetings}\n{listed.join(\"\\n\")}", "aria-label": "{meetings}, {time}",
                        span { class: "cm-n", "{agenda.count()}" }
                        span { class: "cm-sep", " · " }
                        span { class: "cm-time", "{time}" }
                    }
                }
            }
            if left > 0 {
                div { class: "cm-left", title: "Planned for a day that has passed, and not done", "aria-label": "{left} left over",
                    {icon(I::History)}
                    "{left}"
                    span { "left over" }
                }
            }
            div {
                class: "cm-list",
                onresize: move |ev| {
                    if let Ok(size) = ev.get_content_box_size() && *height.peek() != size.height {
                        height.set(size.height);
                    }
                },
                for ticket in tickets.into_iter().take(shown) {
                    Chip { key: "{ticket.id}", late: left_over(&ticket, today).is_some(), ticket }
                }
                if more > 0 {
                    div { class: "cm-more", "+{more} more" }
                }
            }
        }
    }
}

/// A ticket as a month has it: a line, which opens it, and which can be dragged as its card
/// can.
#[component]
fn Chip(ticket: Ticket, late: bool) -> Element {
    let mut app = use_context::<App>();
    let (open_id, key_id, drag_id) = (ticket.id.clone(), ticket.id.clone(), ticket.id.clone());
    rsx! {
        div {
            class: if late { "cm-chip st-{ticket.status} late" } else { "cm-chip st-{ticket.status}" },
            "data-id": "{ticket.id}",
            role: "button",
            tabindex: "0",
            draggable: "true",
            title: if late { "{ticket.id} · {ticket.title}\nLeft over: its day has passed" } else { "{ticket.id} · {ticket.title}" },
            onclick: move |ev| {
                ev.stop_propagation();
                app.open_ticket(&open_id);
            },
            onkeydown: move |ev: Event<KeyboardData>| if ev.key() == Key::Enter { app.open_ticket(&key_id) },
            ondragstart: move |_| app.board.write().dragging = Some(drag_id.clone()),
            ondragend: move |_| app.board.write().dragging = None,
            span { class: "tk-id", "{ticket.id}" }
            span { class: "cm-title", "{ticket.title}" }
            if late { {icon(I::History)} }
        }
    }
}

// ---------------------------------------------------------------- the calendars

/// The calendars the meetings are read from: what each last said, and a way to add one and
/// to remove one. An address is a secret, so none is shown: what's typed here is sent, and
/// gone once it's added.
#[component]
pub fn CalendarsDialog() -> Element {
    let mut app = use_context::<App>();
    let Some(open) = app.calendars.read().clone() else {
        return rsx! {};
    };
    let calendars = app.calendar.read().calendars.clone();
    let adding = open.adding.is_some();
    rsx! {
        div {
            class: "pickmask",
            id: "calendars",
            onmousedown: move |_| app.close_calendars(),
            div {
                class: "pickbox dvbox",
                role: "dialog",
                "aria-modal": "true",
                "aria-labelledby": "cals-heading",
                onmousedown: move |ev| ev.stop_propagation(),
                div { class: "tk-form-hdr",
                    h2 { id: "cals-heading", "Calendars" }
                    div { class: "spacer" }
                    button { class: "iconbtn sm", title: "Close (esc)", "aria-label": "Close", onclick: move |_| app.close_calendars(), {icon(I::Close)} }
                }
                div { class: "dv-body",
                    if let Some(problem) = &open.problem {
                        p { class: "dv-problem", id: "cals-problem", role: "alert", "{problem}" }
                    } else if calendars.is_empty() {
                        p { class: "dv-lede", id: "cals-none", "None yet. Add one, and its meetings show beside your tickets, with how much of each day they take: that's what decides which day a ticket fits." }
                    } else {
                        p { class: "dv-lede", "Their meetings show beside your tickets. They're asked again about every quarter of an hour while the calendar is open, and on Refresh." }
                    }
                    for (i, calendar) in calendars.iter().enumerate() {
                        CalendarRow { key: "{calendar.id}", place: i, calendar: calendar.clone(), asked: open.removing == Some(calendar.id) }
                    }
                    h3 { "Add a calendar" }
                    div {
                        class: "cals-form",
                        id: "cals-form",
                        onkeydown: move |ev| if ev.key() == Key::Enter { ev.prevent_default(); app.add_calendar() },
                        label { class: "tk-field cals-name",
                            span { "Name" }
                            input {
                                id: "cals-name",
                                placeholder: "Work",
                                autocomplete: "off",
                                disabled: adding,
                                value: "{open.name}",
                                oninput: move |ev| if let Some(open) = app.calendars.write().as_mut() { open.name = ev.value() },
                            }
                        }
                        label { class: "tk-field cals-url",
                            span { "ICS address" }
                            input {
                                id: "cals-url",
                                placeholder: "https://…/basic.ics",
                                inputmode: "url",
                                spellcheck: "false",
                                autocomplete: "off",
                                autocapitalize: "off",
                                disabled: adding,
                                value: "{open.url}",
                                oninput: move |ev| if let Some(open) = app.calendars.write().as_mut() { open.url = ev.value() },
                            }
                        }
                        button { class: "btn primary", id: "cals-add", disabled: adding, onclick: move |_| app.add_calendar(),
                            if adding { span { class: "tk-spin" } } else { {icon(I::Plus)} }
                            span { if adding { "Adding…" } else { "Add" } }
                        }
                    }
                    if let Some(why) = &open.refused {
                        p { class: "dv-problem", id: "cals-refused", role: "alert", "{why}" }
                    }
                    p { class: "dv-hint", b { "Google Calendar" } ": Settings → the calendar → Integrate calendar → " b { "Secret address in iCal format" } "." br {} b { "Outlook" } ": Settings → Calendar → Shared calendars → " b { "Publish a calendar" } ", then its ICS link." }
                    p { class: "dv-hint", "A calendar is only ever read. Anyone who has its address can read it, so tamale keeps the address on the factory's machine and doesn't show it again." }
                }
            }
        }
    }
}

/// One of the calendars: the colour its meetings have, where it's from, when that last
/// worked or why it didn't. `asked` is whether it's to be removed, asked once more.
#[component]
fn CalendarRow(place: usize, calendar: Calendar, asked: bool) -> Element {
    let mut app = use_context::<App>();
    let id = calendar.id;
    let mut ask = move |asked: bool| {
        if let Some(open) = app.calendars.write().as_mut() {
            open.removing = asked.then_some(id);
        }
    };
    let fetched = match calendar.fetched {
        0 => "never fetched".to_string(),
        at => format!("fetched {}", ago(at as f64)),
    };
    rsx! {
        div { class: "dv-row", "data-calendar": "{calendar.name}",
            span { class: "cal-swatch cal-t{tint(place)}", "aria-hidden": "true" }
            if asked {
                span { class: "rv-sure cals-sure", "Remove “{calendar.name}”? Its address is forgotten." }
                button { class: "btn sm", onclick: move |_| ask(false), "Not yet" }
                button { class: "btn sm danger", id: "cals-remove-sure", onclick: move |_| app.remove_calendar(id), "Remove it" }
            } else {
                div { class: "dv-who",
                    span { class: "dv-name", "{calendar.name}" }
                    span { class: "dv-doing", "{calendar.host} · {fetched}" }
                    if let Some(why) = &calendar.error { span { class: "dv-problem", "{why}" } }
                }
                button { class: "btn sm danger", title: "Stop reading it, and forget its address", "aria-label": "Remove {calendar.name}", onclick: move |_| ask(true), "Remove" }
            }
        }
    }
}
