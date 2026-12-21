//! A factory with stand-in devs, for looking at its page without a model or a second
//! session: `fake_factory_page` in `src/web/tests.rs` serves it. The board is a real
//! [`Shop`], so everything the page asks of it happens as it would; only the devs are
//! made up. Each goes through the motions of a ticket, a few seconds a step: it takes
//! the ticket, works, puts up a review (of the change in `worktree`, so the code view has
//! something to read), and on a verdict ships it or goes another round. What's said to it
//! about a review it takes into its conversation and replies to, as a dev would. Two of
//! them have a ticket queued behind the one they're on.
//!
//! Some of the tickets are planned for days around today, and there are calendars with
//! made-up meetings around it beside them. Those are fetched as any are, from a server here
//! ([`feeds`]): nothing leaves the machine.

use std::path::Path;
use std::time::Duration;

use axum::extract::Path as UrlPath;
use axum::http::StatusCode;
use chrono::{Datelike, TimeDelta, Weekday};
use tokio::sync::mpsc;

use super::*;

/// How long a stand-in dev takes over each step.
const STEP: Duration = Duration::from_millis(2500);

pub(crate) const REVIEW: &str = r#"**Search is rate limited per client, with tests.** Requests past 10 a second get a `429` with a `Retry-After`.

- `src/limit.rs` is new: a token bucket per client key, refilled on read.
- `src/search.rs` checks the bucket before it queries, and answers `429` when it's empty.
- `tests/limit.rs` covers the burst, the refill and two clients not sharing a bucket.

```openui
title = "Rate limits on search"
root = Stack([summary, criteria, risks])
summary = Card([CardHeader("What changed", "3 files, +142 −6"), TextContent("A token bucket per client key guards `/api/search`. The bucket holds 10 tokens and refills at 10 a second, so a burst of 10 is fine and the 11th request in a second is refused with how long to wait.")])
criteria = Card([CardHeader("Against the acceptance criteria"), Table([Col("Criterion", ["429 past 10 requests a second", "Retry-After says how long", "Clients don't share a limit", "Existing search tests pass"]), Col("Status", ["Met", "Met", "Met", "Met"]), Col("Checked by", ["tests/limit.rs: burst", "tests/limit.rs: retry_after", "tests/limit.rs: two_clients", "cargo test, 48 passed"])])])
risks = Callout("warning", "One thing to know", "The buckets live in memory, so the limit is per process: two instances behind a balancer each allow 10 a second. The ticket didn't ask for a shared store.")
```

Shipping merges `tamale/rate-limits` into `main` and pushes, as the ship plan says."#;

/// [`REVIEW`], showing the change working if there's something to show it with: a
/// screenshot at `TAMALE_FAKE_SHOT` and a recording at `TAMALE_FAKE_VIDEO`, as a worker
/// would have left them.
pub(crate) fn review() -> String {
    let quoted = |path: String| path.replace('\\', "\\\\").replace('"', "\\\"");
    let shot = std::env::var("TAMALE_FAKE_SHOT").ok().map(quoted);
    let video = std::env::var("TAMALE_FAKE_VIDEO").ok().map(quoted);
    let mut parts = Vec::new();
    if let Some(shot) = &shot {
        parts.push(format!(
            "Image(\"The search page after eleven quick searches\", \"{shot}\", \"The 11th search in a second: refused, with how long to wait\")"
        ));
    }
    if let Some(video) = &video {
        parts.push(format!(
            "Video(\"{video}\", \"Ten searches go through, the eleventh waits\")"
        ));
    }
    if parts.is_empty() {
        return REVIEW.to_string();
    }
    let seen = format!(
        "seen = Card([CardHeader(\"It working\", \"Taken by the worker against its build\"), Grid([{}])])\n",
        parts.join(", ")
    );
    REVIEW
        .replace(
            "root = Stack([summary, criteria, risks])",
            "root = Stack([summary, seen, criteria, risks])",
        )
        .replace("criteria = Card(", &format!("{seen}criteria = Card("))
}

const SECOND_REVIEW: &str = r#"**Round 2: the limit is configurable now, as asked.** `SEARCH_RATE` sets it (default 10), and the tests cover a custom rate.

- `src/limit.rs` reads the rate once at startup.
- `tests/limit.rs` has a case for `SEARCH_RATE=2`.

Everything from the first round still holds; `cargo test` passes (49)."#;

impl Shop {
    /// A board in `dir` with a ticket in every status (two of them shipping without
    /// review) and three stand-in devs. The review that's
    /// up, and the ones the devs put up later, are of the change in `worktree` since `base`.
    pub(crate) fn stand_in(
        dir: &Path,
        worktree: &Path,
        base: &str,
        notify: impl Fn(Option<Result<String, String>>) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let shop = Self::at(dir.join("board.json"), HubSettings::default(), notify).unwrap();
        let ticket = |title: &str, more: Value| {
            let mut request = json!({ "title": title });
            request
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            shop.write_ticket(&request).unwrap();
        };
        ticket(
            "Rate limits on search",
            json!({
                "project": "api", "effort": "M", "repos": ["~/dev/api"],
                "description": "Clients hammer `/api/search`. Limit each client to **10 requests a second**.\n\nKey the limit by the client's API key, and by its address when there's none. `src/search.rs` is where the query runs.",
                "acceptance": "- A client past 10 requests a second gets a `429`\n- The `429` says when to retry (`Retry-After`)\n- Clients don't share a limit\n- The existing search tests pass",
                "ship_plan": "Merge into `main` and push.",
            }),
        );
        ticket(
            "Dark mode for the dashboard",
            json!({
                "project": "web", "effort": "L", "repos": ["~/dev/web"],
                "description": "Follow the system setting, with a switch in the header.\n\n- The palette is in `src/theme.css`: add a dark set of the same variables.\n- The switch remembers the choice (`localStorage`), and *system* is the default.\n\nOut of scope: the charts, which have colours of their own.",
                "acceptance": "- The dashboard follows `prefers-color-scheme`\n- The header's switch overrides it, and the choice survives a reload\n- No text falls under 4.5:1 contrast in either theme",
                "ship_plan": "1. Merge into `main`.\n2. Run `./deploy.sh web` and check https://example.com/dashboard in both themes.",
            }),
        );
        ticket(
            "Fix the flaky login test",
            json!({ "project": "api", "effort": "S", "repos": ["~/dev/api"], "description": "`login_expires` fails about one run in twenty: it reads the clock twice.", "acceptance": "- `cargo test login` passes 50 times in a row" }),
        );
        ticket(
            "Paginate the audit log",
            json!({
                "project": "api", "effort": "M", "repos": ["~/dev/api", "~/dev/web"],
                "description": "`GET /api/audit` returns every row, which is past 40 MB for the oldest accounts.\n\nPage it by a cursor, not an offset:\n\n```http\nGET /api/audit?after=evt_9f2c&limit=100\n```\n\nThe page's last event id is the next cursor. See [the API guide](https://example.com/guide#paging) for how the other lists do it.\n\n> Open question: whether `limit` is capped at 100 or 500.",
                "acceptance": "- [ ] A request without `limit` returns 100 rows\n- [ ] `after` continues from that event, with none skipped or repeated\n- [ ] The last page says there's no next one\n- [ ] The web client's audit view loads more as it scrolls",
            }),
        );
        ticket(
            "Export invoices as CSV",
            json!({ "project": "web", "effort": "S", "repos": ["~/dev/web"], "skip_review": true, "description": "A **Download CSV** button on the invoices page, with the columns the table shows.", "acceptance": "- The file opens in a spreadsheet with one row an invoice\n- Amounts are plain numbers, dates ISO 8601" }),
        );
        ticket(
            "Drop the legacy /v1 routes",
            json!({ "project": "api", "effort": "S", "repos": ["~/dev/api"], "skip_review": true, "description": "Nothing has called `/v1` since March. Remove the routes and their handlers.", "acceptance": "- No `/v1` route is left in `src/routes.rs`\n- `cargo test` passes", "ship_plan": "Merge into `main` and push." }),
        );
        ticket(
            "Cache avatars at the edge",
            json!({ "project": "web", "effort": "M", "repos": ["~/dev/web"], "description": "Serve `/avatars/*` from the CDN, purged when one changes.", "acceptance": "- An avatar is served from the edge on its second request\n- A new upload shows within a minute", "ship_plan": "Run `./deploy.sh cdn` and check a purge goes through." }),
        );
        ticket(
            "Bump the copyright year in the footer",
            json!({ "project": "docs", "effort": "S", "repos": ["~/dev/docs"], "skip_review": true, "description": "The footer of every page says last year.", "acceptance": "- Every page's footer has this year", "ship_plan": "Merge into `main`; the site builds itself from there." }),
        );
        ticket(
            "Add a health check endpoint",
            json!({ "project": "api", "effort": "S", "repos": ["~/dev/api"], "description": "`GET /healthz` answers `200` with the build's commit once the database answers a ping.", "acceptance": "- `200` and the commit when all is well\n- `503` while the database can't be reached" }),
        );
        ticket(
            "Tidy the README badges",
            json!({ "project": "web", "effort": "S" }),
        );
        ticket(
            "Write the changelog for 2.4",
            json!({ "project": "docs", "effort": "S", "repos": ["~/dev/docs"], "description": "What changed since 2.3, for people who use it.", "acceptance": "- Every merged change a user would notice is in it" }),
        );
        ticket(
            "Retry webhooks that time out",
            json!({ "project": "api", "effort": "M", "repos": ["~/dev/api"], "description": "A webhook that gets no answer in 10 seconds is dropped. Try it again, a few times, further and further apart.", "acceptance": "- A webhook that times out is tried 5 times over an hour\n- One that's answered isn't sent again" }),
        );
        ticket(
            "Keyboard shortcuts in the editor",
            json!({ "project": "web", "effort": "M", "repos": ["~/dev/web"], "description": "Bold, italic, link and save, as everywhere else.", "acceptance": "- `?` lists them\n- They don't get in the way of the browser's own" }),
        );
        let (mut lines, mut inboxes) = (Vec::new(), Vec::new());
        {
            let mut state = shop.state.lock().unwrap();
            for (cwd, model) in [
                ("~/dev/api", "Claude Opus 5.5"),
                ("~/dev/web", "Claude Sonnet 5.5"),
                ("~/dev/docs", "Claude Opus 5.5"),
            ] {
                let id = state
                    .board
                    .add_dev(DevEntry {
                        sid: format!("standin{}", cwd.replace(['~', '/'], "")),
                        host: "laptop".into(),
                        cwd: cwd.into(),
                        ..DevEntry::default()
                    })
                    .id
                    .clone();
                state.live.insert(
                    id.clone(),
                    Live {
                        online: true,
                        here: true,
                        status: Some(wire::Status {
                            dev: true,
                            model: model.into(),
                            ..wire::Status::default()
                        }),
                        ..Live::default()
                    },
                );
                let (tx, rx) = mpsc::unbounded_channel::<Value>();
                let line: Line = Arc::new(move |message| {
                    let _ = tx.send(message);
                });
                state.lines.insert(id.clone(), line);
                lines.push(id);
                inboxes.push(rx);
            }
            state.available.push(Found {
                sid: "c0ffee1234".into(),
                host: "vps".into(),
                cwd: "~/billing".into(),
                model: "Claude Opus 5.5".into(),
                state: "idle",
                ..Found::default()
            });
            let now = Self::now();
            let set =
                |state: &mut State, id: &str, status: Status, dev: &str, note: &str, ago: u64| {
                    let ticket = state.board.ticket_mut(id).unwrap();
                    ticket.status = status;
                    ticket.dev = dev.into();
                    ticket.note = note.into();
                    ticket.taken = true;
                    ticket.round = status.with_dev() as u32;
                    ticket.created = now - ago - 3600;
                    ticket.updated = now - ago;
                };
            set(
                &mut state,
                "T-1",
                Status::Review,
                "dev-1",
                "Rate limits on search, with tests",
                240,
            );
            set(
                &mut state,
                "T-2",
                Status::Working,
                "dev-2",
                "The dev is on it.",
                900,
            );
            set(&mut state, "T-3", Status::Ready, "dev-1", "", 4000);
            set(&mut state, "T-4", Status::Backlog, "", "", 8000);
            set(&mut state, "T-5", Status::Backlog, "", "", 9000);
            set(
                &mut state,
                "T-6",
                Status::Done,
                "dev-1",
                "Merged into main and pushed (a1b2c3d).",
                86_000,
            );
            set(
                &mut state,
                "T-7",
                Status::Failed,
                "dev-2",
                "The CDN's API rejected the purge key: it needs a new one.",
                20_000,
            );
            set(
                &mut state,
                "T-8",
                Status::Shipping,
                "dev-3",
                "Shipping without review, as the ticket says.",
                60,
            );
            set(&mut state, "T-9", Status::Ready, "", "", 3000);
            set(&mut state, "T-10", Status::Ready, "dev-2", "", 5000);
            set(&mut state, "T-11", Status::Backlog, "", "", 10_000);
            set(&mut state, "T-12", Status::Backlog, "", "", 11_000);
            set(&mut state, "T-13", Status::Backlog, "", "", 12_000);
            // What the one that failed left, to be picked up from.
            let failed = state.board.ticket_mut("T-7").unwrap();
            failed.round = 1;
            failed.review = Some(Review {
                round: 1,
                headline: "Avatars are served from the edge".into(),
                text: "**Avatars come from the edge on their second request.** An upload purges the old one.\n\n- `src/avatars.rs` sets the cache headers; `src/upload.rs` asks for the purge.\n- The purge itself is only tried by the deploy.".into(),
                branch: "tamale/edge-avatars".into(),
                ..Review::default()
            });
            failed.left = Some(wire::Left {
                why: failed.note.clone(),
                during: "shipping".into(),
                round: 1,
                branch: "tamale/edge-avatars".into(),
                worktree: "/nowhere/.tamale/worktrees/edge-avatars".into(),
                base: base.into(),
                ..wire::Left::default()
            });
            // The two that ship without review kept what their devs wrote of them.
            for (id, text) in [
                (
                    "T-6",
                    "**The `/v1` routes are gone.** Nothing referred to them outside their own tests.\n\n- `src/routes.rs` loses the four `/v1` routes; `src/v1.rs` is deleted.\n- `cargo test` passes (212), and `rg /v1 src` finds nothing.\n\nShipped by the ship plan: merged into `main` and pushed.",
                ),
                (
                    "T-8",
                    "**Every footer has this year.** It was written once, in `layouts/footer.html`, and now it's the build's year.\n\n- Checked each of the 14 pages of a local build.\n\nShipping merges into `main`; the site builds itself from there.",
                ),
            ] {
                state.board.ticket_mut(id).unwrap().review = Some(Review {
                    round: 1,
                    headline: "Verified against its criteria".into(),
                    text: text.into(),
                    branch: "tamale/unreviewed".into(),
                    ..Review::default()
                });
            }
            state.board.ticket_mut("T-1").unwrap().review = Some(Review {
                round: 1,
                headline: "Rate limits on search, with tests".into(),
                text: review(),
                branch: "tamale/rate-limits".into(),
                worktree: worktree.display().to_string(),
                base: base.into(),
                asked: vec![Asked {
                    question: "Why a token bucket rather than a fixed window?".into(),
                    answer: Some("A fixed window lets a client send 10 at the end of one second and 10 at the start of the next: **20 in a moment**. The bucket refills as it's read, so a burst is never more than 10.".into()),
                    error: false,
                }],
                feedback: Vec::new(),
            });
            // What each dev says it's on, as it would.
            for (dev, ticket, phase, step, running) in [
                ("dev-1", "T-1", "review", "", false),
                (
                    "dev-2",
                    "T-2",
                    "working",
                    "Worker 4821 is working on tamale/dark-mode",
                    true,
                ),
                (
                    "dev-3",
                    "T-8",
                    "shipping",
                    "Merge tamale/copyright-year into main",
                    true,
                ),
            ] {
                let live = state.live.get_mut(dev).unwrap();
                let up = phase == "review";
                live.dev = Some(wire::Dev {
                    ticket: ticket.into(),
                    phase: phase.into(),
                    round: 1,
                    // The review that's up is still its dev's to say, after a later turn.
                    headline: if up {
                        "Rate limits on search, with tests".into()
                    } else {
                        String::new()
                    },
                    review: if up { review() } else { String::new() },
                    branch: if up {
                        "tamale/rate-limits".into()
                    } else {
                        String::new()
                    },
                    worktree: if up {
                        worktree.display().to_string()
                    } else {
                        String::new()
                    },
                    base: if up { base.into() } else { String::new() },
                    ..wire::Dev::default()
                });
                if let Some(status) = &mut live.status {
                    status.running = running;
                    status.step = step.into();
                }
            }
            // What's lined up for the two that are busy: the first goes on by itself
            // once T-1 gets its go and ships.
            state.board.enqueue("dev-1", "T-3", None);
            state.board.enqueue("dev-2", "T-10", None);
            shop.commit(&mut state);
        }
        // Planned around today: what's in hand now, one that was done on its day and one
        // that wasn't, more on one day of this week than a month's cell has room for, and
        // one later on. T-7, T-8 and T-10 are planned for no day.
        let today = calendar::today();
        let full = match today.weekday() {
            Weekday::Sun => 0,
            _ => 1,
        };
        for (id, days) in [
            ("T-1", 0),
            ("T-2", 0),
            ("T-6", -1),
            ("T-4", -2),
            ("T-3", full),
            ("T-5", full),
            ("T-9", full),
            ("T-11", full),
            ("T-12", full),
            ("T-13", 9),
        ] {
            let day = (today + TimeDelta::days(days)).to_string();
            shop.write_ticket(&json!({ "ticket": id, "day": day }))
                .unwrap();
        }
        let site = feeds();
        for name in ["Work", "Personal", "Team"] {
            let address = format!("{site}/{}/private-5ad1f0/basic.ics", name.to_lowercase());
            shop.calendars.put(name, &address);
        }
        for (id, inbox) in lines.into_iter().zip(inboxes) {
            let weak = Arc::downgrade(&shop);
            let (worktree, base) = (worktree.display().to_string(), base.to_string());
            tokio::spawn(stand_in_dev(weak, id, inbox, worktree, base));
        }
        shop
    }
}

/// Serves the made-up calendars on this machine, for as long as the runtime goes on, and
/// says where. There's a `work` and a `personal`; any other isn't found, which is how a
/// calendar whose address was reset looks.
fn feeds() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    let feed = async |UrlPath((name, _)): UrlPath<(String, String)>| match name.as_str() {
        "work" => Ok(work()),
        "personal" => Ok(personal()),
        _ => Err(StatusCode::NOT_FOUND),
    };
    let app = axum::Router::new().route("/{name}/{key}/basic.ics", axum::routing::get(feed));
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    site
}

/// The text of a feed with `events`: each one's title, the property its start is written as,
/// how many days from today that is and its time, and the rest of its lines.
fn feed(events: &[(&str, &str, i64, &str, &str)]) -> String {
    let today = calendar::today();
    let mut text = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//stand-in//EN\r\n");
    for (n, (title, start, days, time, rest)) in events.iter().enumerate() {
        let day = (today + TimeDelta::days(*days)).format("%Y%m%d");
        text.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:{n}@stand-in\r\nSUMMARY:{title}\r\n{start}:{day}{time}\r\n\
             {rest}\r\nEND:VEVENT\r\n"
        ));
    }
    text + "END:VCALENDAR\r\n"
}

/// A calendar of meetings: every day's, two at the same time, one in another time zone, a
/// day that's all of one thing and three that are. The times without a zone are on at that
/// hour wherever this runs.
fn work() -> String {
    let date = "DTSTART;VALUE=DATE";
    feed(&[
        (
            "Standup",
            "DTSTART",
            -30,
            "T093000",
            "DURATION:PT15M\r\nRRULE:FREQ=DAILY",
        ),
        ("Retro", "DTSTART", -1, "T160000", "DURATION:PT1H"),
        ("Design review", "DTSTART", 0, "T110000", "DURATION:PT1H"),
        (
            "Interview\\, backend",
            "DTSTART",
            0,
            "T113000",
            "DURATION:PT1H",
        ),
        ("Planning", "DTSTART", 1, "T140000", "DURATION:PT90M"),
        (
            "Call with the London office",
            "DTSTART;TZID=GMT Standard Time",
            2,
            "T160000",
            "DURATION:PT45M\r\nRRULE:FREQ=WEEKLY",
        ),
        ("Offsite", date, 1, "", "DURATION:P3D"),
        ("Release day", date, 0, "", "DURATION:P1D"),
    ])
}

/// A calendar of the rest: an evening, a birthday that comes every year, and a night.
fn personal() -> String {
    let date = "DTSTART;VALUE=DATE";
    feed(&[
        ("Dentist", "DTSTART", 0, "T081500", "DURATION:PT45M"),
        (
            "Dinner with Ana",
            "DTSTART",
            1,
            "T190000",
            "DURATION:PT2H30M",
        ),
        ("Ben's birthday", date, 2, "", "RRULE:FREQ=YEARLY"),
        ("Night train", "DTSTART", 4, "T224000", "DURATION:PT8H15M"),
        ("", "DTSTART", -3, "T120000", "DURATION:PT1H"),
    ])
}

/// One stand-in dev: what it's sent, and what it says back, a step at a time.
async fn stand_in_dev(
    shop: std::sync::Weak<Shop>,
    id: String,
    mut inbox: mpsc::UnboundedReceiver<Value>,
    worktree: String,
    base: String,
) {
    let mut ticket = String::new();
    let mut round = 0;
    // How much of a conversation it has had.
    let mut entries = 0;
    let says = |shop: &Shop,
                ticket: &str,
                phase: &str,
                round: u32,
                step: &str,
                review: &str,
                headline: &str| {
        let running = matches!(phase, "working" | "shipping");
        shop.heard(
            &id,
            Heard::Status(Box::new(wire::Status {
                dev: true,
                model: "Claude Opus 5.5".into(),
                running,
                step: step.into(),
                ..wire::Status::default()
            })),
        );
        shop.heard(
            &id,
            Heard::Dev(Box::new(wire::Dev {
                ticket: ticket.into(),
                phase: phase.into(),
                round,
                branch: "tamale/rate-limits".into(),
                worktree: worktree.clone(),
                base: base.clone(),
                headline: headline.into(),
                review: review.into(),
                ..wire::Dev::default()
            })),
        );
    };
    while let Some(message) = inbox.recv().await {
        let Some(shop) = shop.upgrade() else { return };
        println!("DEV {id} <- {message}");
        // A verdict on a ticket it had when the page opened, rather than one it was sent.
        if let Some(on) = message["ticket"].as_str().filter(|on| *on != ticket) {
            ticket = on.to_string();
            round = 1;
        }
        match message["t"].as_str().unwrap_or("") {
            "ticket" => {
                ticket = message["id"].as_str().unwrap_or("").to_string();
                // One that's picked up again counts on from the run before.
                round = message["left"]["round"].as_u64().unwrap_or(0) as u32;
                says(&shop, &ticket, "working", round, "Read the ticket", "", "");
                tokio::time::sleep(STEP).await;
                round += 1;
                says(
                    &shop,
                    &ticket,
                    "working",
                    round,
                    "Worker 5120 is working on tamale/rate-limits",
                    "",
                    "",
                );
                tokio::time::sleep(STEP * 2).await;
                // One that ships without review goes straight on, its review written.
                if message["skip_review"].as_bool() == Some(true) {
                    let wrote =
                        "**Done, and verified against each criterion.** Nothing waits for a go.";
                    says(
                        &shop,
                        &ticket,
                        "shipping",
                        round,
                        "Merge tamale/unreviewed into main",
                        wrote,
                        "Verified against its criteria",
                    );
                    tokio::time::sleep(STEP * 2).await;
                    says(
                        &shop,
                        &ticket,
                        "shipped",
                        round,
                        "",
                        wrote,
                        "Merged into main (7c1d0e9), unreviewed as the ticket says.",
                    );
                    continue;
                }
                says(
                    &shop,
                    &ticket,
                    "review",
                    round,
                    "",
                    &review(),
                    "Ready: the change, with tests",
                );
            }
            "verdict" if message["go"].as_bool() == Some(true) => {
                says(
                    &shop,
                    &ticket,
                    "shipping",
                    round,
                    "Merge tamale/rate-limits into main",
                    "",
                    "",
                );
                tokio::time::sleep(STEP).await;
                says(
                    &shop,
                    &ticket,
                    "shipped",
                    round,
                    "",
                    "",
                    "Merged into main and pushed (4f9e2c1).",
                );
            }
            "verdict" => {
                round += 1;
                says(
                    &shop,
                    &ticket,
                    "working",
                    round,
                    "Worker 5377 is working on tamale/rate-limits-2",
                    "",
                    "",
                );
                tokio::time::sleep(STEP * 2).await;
                says(
                    &shop,
                    &ticket,
                    "review",
                    round,
                    "",
                    SECOND_REVIEW,
                    "Round 2: the limit is configurable",
                );
            }
            "ask" => {
                tokio::time::sleep(STEP).await;
                shop.heard(
                    &id,
                    Heard::Answer {
                        id: message["id"].as_str().unwrap_or("").to_string(),
                        text: "It's in `src/limit.rs`: the bucket is keyed by the client's API key, and falls back to its address when there's none.".into(),
                        error: false,
                    },
                );
            }
            // Something said about its review, in its conversation: it takes it in, works
            // a moment, and replies. The ticket stays where it is.
            "send" => {
                let text = message["text"].as_str().unwrap_or("").to_string();
                let turn = |running: bool, step: &str| {
                    shop.heard(
                        &id,
                        Heard::Status(Box::new(wire::Status {
                            dev: true,
                            model: "Claude Opus 5.5".into(),
                            running,
                            step: step.into(),
                            ..wire::Status::default()
                        })),
                    );
                };
                let reply = format!(
                    "Looked at it again. On “{}”: the bucket is keyed by the client's API key in `src/limit.rs`, and falls back to its address when there's none. **Nothing changes** unless you send it back.",
                    first_line(&text, 80)
                );
                let items = vec![Entry::User(text)];
                shop.heard(
                    &id,
                    Heard::Entries {
                        from: entries,
                        items,
                    },
                );
                entries += 1;
                turn(true, "Read src/limit.rs");
                tokio::time::sleep(STEP).await;
                let items = vec![Entry::Assistant(reply)];
                shop.heard(
                    &id,
                    Heard::Entries {
                        from: entries,
                        items,
                    },
                );
                entries += 1;
                turn(false, "");
            }
            // Stopped, or told its ticket was taken back: either way it's free.
            "interrupt" | "ticket_back" => says(&shop, &ticket, "idle", round, "", "", ""),
            _ => {}
        }
    }
}
