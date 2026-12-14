//! Reading factories' boards: each factory on the hub, asked for its board, and this
//! machine's, read from disk when its factory can't be asked. Only read: the board is the
//! factory's, and what's done on it is the user's.

use futures::future::join_all;

use super::hub::Link;
use super::*;
use crate::remote::HubSession;
use crate::web::wire::{self, KitchenFactory};

/// How much of a ticket's note a line of the board shows.
const NOTE_CHARS: usize = 200;

/// A factory the chef can read: one on the hub, or this machine's board on disk.
#[derive(Clone)]
struct Place {
    /// Its session on the hub; `None` for a board on disk that no factory on the hub has.
    session: Option<HubSession>,
    host: String,
}

impl Place {
    fn name(&self) -> String {
        match &self.session {
            Some(s) => format!("{} [{}]", host_or_unnamed(&s.host), short_id(&s.sid)),
            None => format!("{} (this machine)", host_or_unnamed(&self.host)),
        }
    }

    fn state(&self) -> &'static str {
        match &self.session {
            Some(s) if s.online => "online",
            Some(_) => "offline",
            None => "not on the hub",
        }
    }
}

/// A factory, and its board if it could be read.
struct Found {
    place: Place,
    board: Result<wire::Factory, String>,
    /// Whether the board was read from disk, not from the factory: what its devs are doing
    /// isn't known then.
    on_disk: bool,
}

fn host_or_unnamed(host: &str) -> &str {
    if host.is_empty() { "(unnamed)" } else { host }
}

impl Kitchen {
    /// Every factory there is to read, and why the hub couldn't be asked, if it couldn't.
    async fn places(&self) -> (Vec<Place>, Option<String>) {
        let (sessions, problem) = match self.sessions().await {
            Ok(sessions) => (sessions, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let here = crate::web::hostname();
        let factories: Vec<HubSession> = sessions.into_iter().filter(|s| s.factory).collect();
        // A machine has one factory: an offline one where another is online is an old one.
        let mut places: Vec<Place> = factories
            .iter()
            .filter(|s| s.online || !factories.iter().any(|o| o.online && o.host == s.host))
            .map(|s| Place {
                session: Some(s.clone()),
                host: s.host.clone(),
            })
            .collect();
        if !places.iter().any(|p| crate::web::this_machine(&p.host))
            && matches!(crate::factory::board_on_disk(), Ok(Some(_)) | Err(_))
        {
            places.push(Place {
                session: None,
                host: here,
            });
        }
        (places, problem)
    }

    /// `place`'s board: from the factory when it's online, else (or failing that) from
    /// disk when it's on this machine.
    async fn board(&self, place: Place) -> Found {
        let asked = match &place.session {
            Some(session) if session.online => match Link::open(&self.hub, session).await {
                Ok(link) => link.board().await,
                Err(e) => Err(e),
            },
            Some(_) => Err("it's offline".into()),
            None => Err("it isn't on the hub".into()),
        };
        let (board, on_disk) = match asked {
            Ok(board) => (Ok(board), false),
            Err(e) if crate::web::this_machine(&place.host) => {
                match crate::factory::board_on_disk() {
                    Ok(Some(board)) => (Ok(board), true),
                    Ok(None) => (Err(format!("{e}, and there's no board on disk")), false),
                    Err(disk) => (Err(format!("{e}, and its board on disk: {disk}")), false),
                }
            }
            Err(e) => (Err(e), false),
        };
        Found {
            place,
            board,
            on_disk,
        }
    }

    pub(super) async fn list_factories(&self) -> Result<String, String> {
        let (places, problem) = self.places().await;
        let found = join_all(places.into_iter().map(|p| self.board(p))).await;
        let mut out = String::new();
        if let Some(problem) = &problem {
            out.push_str(&format!(
                "(The hub couldn't be asked: {problem}. Only this machine's board can be shown.)\n\n"
            ));
        }
        if found.is_empty() {
            out.push_str(
                "No factories: none on the hub, and no board on this machine. `tamale factory` \
                 starts one.",
            );
            return Ok(out);
        }
        out.push_str(&format!(
            "{} factor{}:\n\n",
            found.len(),
            if found.len() == 1 { "y" } else { "ies" }
        ));
        for f in &found {
            out.push_str(&summary(f));
            out.push('\n');
        }
        Ok(clip(&out, MAX_TRANSCRIPT_CHARS))
    }

    pub(super) async fn read_factory(&self, args: &Value) -> Result<String, String> {
        let key = args.get("factory").and_then(Value::as_str).unwrap_or("");
        let ticket = args.get("ticket").and_then(Value::as_str).unwrap_or("");
        let (places, problem) = self.places().await;
        let place = resolve_factory(&places, key, &crate::web::hostname())
            .map_err(|e| match &problem {
                Some(problem) => format!("{e} (The hub couldn't be asked: {problem}.)"),
                None => e,
            })?
            .clone();
        let found = self.board(place).await;
        let board = match &found.board {
            Ok(board) => board,
            Err(e) => return Err(format!("Couldn't read {}'s board: {e}", found.place.name())),
        };
        let out = if ticket.trim().is_empty() {
            whole_board(&found, board)
        } else {
            let id = crate::factory::ticket_id(ticket);
            let (t, trashed) = board
                .tickets
                .iter()
                .find(|t| t.id.eq_ignore_ascii_case(&id))
                .map(|t| (t, false))
                .or_else(|| {
                    board
                        .trash
                        .iter()
                        .find(|t| t.id.eq_ignore_ascii_case(&id))
                        .map(|t| (t, true))
                })
                .ok_or_else(|| {
                    format!(
                        "{} has no ticket {id}. Call read_factory without `ticket` for its \
                         tickets.",
                        found.place.name()
                    )
                })?;
            let mut out = format!("Factory {}\n\n", found.place.name());
            if trashed {
                out.push_str("(This ticket is in the board's trash.)\n");
            }
            out.push_str(&ticket_full(t));
            out
        };
        Ok(clip(&out, MAX_TRANSCRIPT_CHARS))
    }
}

/// The factory `key` names: a short id, a host or a place; any when there's only one.
fn resolve_factory<'a>(places: &'a [Place], key: &str, here: &str) -> Result<&'a Place, String> {
    let names = || {
        places
            .iter()
            .map(Place::name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let key = key
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim()
        .to_lowercase();
    if key.is_empty() {
        return match places {
            [] => Err("There are no factories to read.".into()),
            [one] => Ok(one),
            _ => Err(format!(
                "There are several factories: {}. Say which in `factory`.",
                names()
            )),
        };
    }
    let local = matches!(key.as_str(), "here" | "local" | "this machine");
    let matching: Vec<&Place> = places
        .iter()
        .filter(|p| {
            (local && p.host == here)
                || p.host.to_lowercase() == key
                || p.session.as_ref().is_some_and(|s| {
                    s.sid.starts_with(&key) || place(&s.host, &s.cwd).to_lowercase().contains(&key)
                })
        })
        .collect();
    match matching.as_slice() {
        [one] => Ok(one),
        [] => Err(format!(
            "No factory matches “{key}”. There {}: {}.",
            if places.len() == 1 { "is" } else { "are" },
            if places.is_empty() {
                "none".into()
            } else {
                names()
            }
        )),
        several => Err(format!(
            "“{key}” matches several factories: {}. Use a short id.",
            several
                .iter()
                .map(|p| p.name())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// A factory at a glance, for `list_factories`: where it is, its tickets by status, what's
/// waiting for review, and its devs.
fn summary(found: &Found) -> String {
    let mut out = format!("## {} — {}", found.place.name(), found.place.state());
    if found.on_disk {
        out.push_str(" · board read from disk, so what its devs are doing isn't known");
    }
    out.push('\n');
    let board = match &found.board {
        Ok(board) => board,
        Err(e) => {
            out.push_str(&format!("Couldn't read its board: {e}\n"));
            return out;
        }
    };
    out.push_str(&format!("Tickets: {}\n", KitchenFactory::of(board).line()));
    let review: Vec<_> = board
        .tickets
        .iter()
        .filter(|t| t.status == "review")
        .collect();
    if !review.is_empty() {
        out.push_str("Waiting for the user's review:\n");
        for t in review {
            let headline = t
                .review
                .as_ref()
                .map(|r| r.headline.as_str())
                .filter(|h| !h.trim().is_empty())
                .unwrap_or(&t.note);
            out.push_str(&format!(
                "- {} “{}” ({}round {}){}\n",
                t.id,
                t.title,
                if t.dev.is_empty() {
                    String::new()
                } else {
                    format!("{}, ", t.dev)
                },
                t.round,
                note(headline)
            ));
        }
    }
    let failed: Vec<_> = board
        .tickets
        .iter()
        .filter(|t| t.status == "failed")
        .collect();
    if !failed.is_empty() {
        out.push_str("Failed:\n");
        for t in failed {
            out.push_str(&format!("- {} “{}”{}\n", t.id, t.title, note(&t.note)));
        }
    }
    out.push_str(&devs(board, !found.on_disk));
    out
}

/// A factory's board, every ticket a line, for `read_factory`.
fn whole_board(found: &Found, board: &wire::Factory) -> String {
    let mut out = format!(
        "Factory {} — {} · {}\n",
        found.place.name(),
        found.place.state(),
        KitchenFactory::of(board).line()
    );
    if found.on_disk {
        out.push_str("(Board read from disk: what its devs are doing isn't known.)\n");
    }
    if let Some(problem) = &board.problem {
        out.push_str(&format!("(It says: {problem})\n"));
    }
    out.push_str("\nTickets:\n");
    if board.tickets.is_empty() {
        out.push_str("(none)\n");
    }
    // By where they are, the way through the board.
    let order = |status: &str| {
        [
            "review", "working", "shipping", "ready", "backlog", "failed", "done",
        ]
        .iter()
        .position(|s| *s == status)
        .unwrap_or(9)
    };
    let mut tickets: Vec<&wire::Ticket> = board.tickets.iter().collect();
    tickets.sort_by_key(|t| order(&t.status));
    for t in tickets {
        out.push_str(&ticket_line(t));
        out.push('\n');
    }
    if !board.trash.is_empty() {
        out.push_str(&format!(
            "({} in the trash, not shown)\n",
            board.trash.len()
        ));
    }
    out.push('\n');
    out.push_str(&devs(board, !found.on_disk));
    out
}

fn ticket_line(t: &wire::Ticket) -> String {
    let mut line = format!("- {} [{}] “{}”", t.id, t.status, t.title);
    if !t.project.is_empty() {
        line.push_str(&format!(" · project {}", t.project));
    }
    if !t.dev.is_empty() {
        line.push_str(&format!(" · {}", t.dev));
    }
    if t.round > 0 {
        line.push_str(&format!(" · round {}", t.round));
    }
    line.push_str(&note(&t.note));
    line
}

/// ` — note`, clipped to a line, or nothing.
fn note(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        String::new()
    } else {
        format!(" — {}", clip(&text.replace('\n', " "), NOTE_CHARS))
    }
}

/// The devs, a line each. With `live`, what each is doing.
fn devs(board: &wire::Factory, live: bool) -> String {
    if board.devs.is_empty() {
        return "Devs: none yet\n".into();
    }
    let mut out = String::from("Devs:\n");
    for dev in &board.devs {
        let name = if dev.name.is_empty() || dev.name == dev.id {
            String::new()
        } else {
            format!(" “{}”", dev.name)
        };
        let mut line = format!("- {}{name} at {}", dev.id, place(&dev.host, &dev.cwd));
        if live {
            let state = match dev.state.as_str() {
                "approval" => "waiting for approval",
                "signin" => "needs sign-in",
                "" => "unknown",
                other => other,
            };
            line.push_str(&format!(" — {state}"));
        }
        if !dev.ticket.is_empty() {
            line.push_str(&format!(" · on {}", dev.ticket));
            if !dev.phase.is_empty() {
                line.push_str(&format!(" ({})", dev.phase));
            }
        }
        if live && !dev.step.is_empty() {
            line.push_str(&format!(": {}", clip(&dev.step, 120)));
        }
        if live && let Some(problem) = &dev.problem {
            line.push_str(&format!(" · {}", clip(problem, 160)));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// One ticket in full, its review and the no goes so far with it.
fn ticket_full(t: &wire::Ticket) -> String {
    let mut out = format!("# {}: {}\n", t.id, t.title);
    let mut facts = vec![format!("status {}", t.status)];
    for (label, value) in [
        ("project", &t.project),
        ("effort", &t.effort),
        ("dev", &t.dev),
    ] {
        if !value.is_empty() {
            facts.push(format!("{label} {value}"));
        }
    }
    if t.round > 0 {
        facts.push(format!("round {}", t.round));
    }
    if !t.repos.is_empty() {
        facts.push(format!("repositories {}", t.repos.join(", ")));
    }
    out.push_str(&facts.join(" · "));
    out.push('\n');
    for (label, value) in [
        ("Description", &t.description),
        ("Acceptance", &t.acceptance),
        ("Ship plan", &t.ship_plan),
        ("Latest note", &t.note),
    ] {
        if !value.trim().is_empty() {
            out.push_str(&format!("\n## {label}\n{}\n", clip(value, MAX_ENTRY_CHARS)));
        }
    }
    if let Some(review) = &t.review {
        out.push_str(&format!("\n## Review (round {})", review.round));
        if !review.headline.is_empty() {
            out.push_str(&format!(": {}", review.headline));
        }
        out.push('\n');
        if !review.branch.is_empty() {
            out.push_str(&format!("Branch: {}\n", review.branch));
        }
        out.push_str(&clip(&review.md, MAX_TRANSCRIPT_CHARS / 2));
        out.push('\n');
        if !review.asked.is_empty() {
            out.push_str("\n### Asked of the dev about it\n");
            for asked in &review.asked {
                let answer = match (&asked.answer, asked.error) {
                    (None, _) => "(not answered yet)".to_string(),
                    (Some(a), true) => format!("(couldn't answer: {})", clip(a, 400)),
                    (Some(a), false) => clip(a, 1_000),
                };
                out.push_str(&format!(
                    "- Q: {}\n  A: {answer}\n",
                    clip(&asked.question, 400)
                ));
            }
        }
        if !review.feedback.is_empty() {
            out.push_str("\n### No goes so far\n");
            for (i, feedback) in review.feedback.iter().enumerate() {
                out.push_str(&format!("{}. {}\n", i + 1, clip(feedback, 1_000)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> wire::Factory {
        let ticket = |id: &str, status: &str, title: &str| wire::Ticket {
            id: id.into(),
            status: status.into(),
            title: title.into(),
            ..wire::Ticket::default()
        };
        let mut review = ticket("T-2", "review", "Rate limits");
        review.dev = "dev-1".into();
        review.round = 2;
        review.note = "fallback".into();
        review.acceptance = "429 after 100 requests".into();
        review.review = Some(wire::Review {
            round: 2,
            headline: "Limits on every route".into(),
            md: "## What changed\nA limiter.".into(),
            feedback: vec!["Cover the admin routes too".into()],
            ..wire::Review::default()
        });
        wire::Factory {
            tickets: vec![
                ticket("T-1", "backlog", "Dark mode"),
                review,
                ticket("T-3", "working", "Login page"),
            ],
            devs: vec![wire::FactoryDev {
                id: "dev-1".into(),
                name: "api".into(),
                host: "laptop".into(),
                cwd: "~/dev/api".into(),
                state: "working".into(),
                step: "Run the tests".into(),
                ticket: "T-3".into(),
                phase: "working".into(),
                ..wire::FactoryDev::default()
            }],
            host: "laptop".into(),
            ..wire::Factory::default()
        }
    }

    fn found(on_disk: bool) -> Found {
        Found {
            place: Place {
                session: Some(HubSession {
                    sid: "abc123ffff".into(),
                    host: "laptop".into(),
                    online: true,
                    factory: true,
                    ..HubSession::default()
                }),
                host: "laptop".into(),
            },
            board: Ok(board()),
            on_disk,
        }
    }

    #[test]
    fn a_factory_at_a_glance_calls_out_its_reviews() {
        let text = summary(&found(false));
        assert!(text.starts_with("## laptop [abc123] — online\n"), "{text}");
        assert!(
            text.contains("Tickets: 1 working · 1 review · 1 backlog"),
            "{text}"
        );
        assert!(
            text.contains("- T-2 “Rate limits” (dev-1, round 2) — Limits on every route"),
            "{text}"
        );
        assert!(
            text.contains(
                "- dev-1 “api” at laptop:~/dev/api — working · on T-3 (working): Run the tests"
            ),
            "{text}"
        );
        // From disk, what the devs are doing isn't known.
        let text = summary(&found(true));
        assert!(text.contains("read from disk"), "{text}");
        assert!(
            text.contains("- dev-1 “api” at laptop:~/dev/api · on T-3 (working)\n"),
            "{text}"
        );
        let unread = Found {
            board: Err("it's offline".into()),
            ..found(false)
        };
        assert!(summary(&unread).contains("Couldn't read its board: it's offline"));
    }

    #[test]
    fn a_whole_board_and_one_ticket_in_full() {
        let f = found(false);
        let text = whole_board(&f, f.board.as_ref().unwrap());
        let review = text
            .find("- T-2 [review] “Rate limits” · dev-1 · round 2 — fallback")
            .unwrap();
        let backlog = text.find("- T-1 [backlog]").unwrap();
        assert!(review < backlog, "{text}");
        let t = &f.board.as_ref().unwrap().tickets[1];
        let full = ticket_full(t);
        assert!(
            full.starts_with("# T-2: Rate limits\nstatus review · dev dev-1 · round 2\n"),
            "{full}"
        );
        assert!(
            full.contains("## Acceptance\n429 after 100 requests"),
            "{full}"
        );
        assert!(
            full.contains("## Review (round 2): Limits on every route\n## What changed"),
            "{full}"
        );
        assert!(
            full.contains("### No goes so far\n1. Cover the admin routes too"),
            "{full}"
        );
    }

    #[test]
    fn factories_are_found_by_id_host_or_here() {
        let at = |sid: &str, host: &str| Place {
            session: Some(HubSession {
                sid: sid.into(),
                host: host.into(),
                ..HubSession::default()
            }),
            host: host.into(),
        };
        let one = [at("aaaa1111", "laptop")];
        assert_eq!(resolve_factory(&one, "", "x").unwrap().host, "laptop");
        let places = [
            at("aaaa1111", "laptop"),
            at("bbbb2222", "vps"),
            Place {
                session: None,
                host: "mini".into(),
            },
        ];
        let find = |key| resolve_factory(&places, key, "mini").map(|p| p.host.clone());
        assert_eq!(find("bbbb").unwrap(), "vps");
        assert_eq!(find("[aaaa11]").unwrap(), "laptop");
        assert_eq!(find("VPS").unwrap(), "vps");
        assert_eq!(find("here").unwrap(), "mini");
        assert_eq!(find("mini").unwrap(), "mini");
        assert!(find("").unwrap_err().contains("several"));
        assert!(find("nope").unwrap_err().contains("No factory"));
    }
}
