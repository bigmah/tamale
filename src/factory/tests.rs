use std::sync::Mutex;

use super::*;

/// A shop on a board of its own, with what it said and what it sent each dev.
struct Bench {
    shop: Arc<Shop>,
    said: Arc<Mutex<Vec<Result<String, String>>>>,
    sent: Arc<Mutex<Vec<(String, Value)>>>,
    dir: PathBuf,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn bench() -> Bench {
    let dir = std::env::temp_dir().join(format!("tamale-factory-{}", crate::session::new_id()));
    let said = Arc::new(Mutex::new(Vec::new()));
    let heard = said.clone();
    let shop = Shop::at(
        dir.join("board.json"),
        HubSettings::default(),
        move |said| {
            if let Some(said) = said {
                heard.lock().unwrap().push(said);
            }
        },
    )
    .unwrap();
    Bench {
        shop,
        said,
        sent: Arc::new(Mutex::new(Vec::new())),
        dir,
    }
}

impl Bench {
    /// Puts a dev on the board, connected: what's sent to it is kept.
    fn dev(&self, cwd: &str) -> String {
        let mut state = self.shop.state.lock().unwrap();
        let id = state
            .board
            .add_dev(DevEntry {
                sid: format!("sid-{cwd}"),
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
                ..Live::default()
            },
        );
        let (sent, to) = (self.sent.clone(), id.clone());
        state.lines.insert(
            id.clone(),
            Arc::new(move |message| sent.lock().unwrap().push((to.clone(), message))),
        );
        id
    }

    fn ticket(&self, title: &str) -> String {
        self.shop
            .write_ticket(&json!({ "title": title, "acceptance": "It works." }))
            .unwrap();
        self.shop
            .state
            .lock()
            .unwrap()
            .board
            .tickets
            .last()
            .unwrap()
            .id
            .clone()
    }

    fn status(&self, ticket: &str) -> Status {
        self.shop
            .state
            .lock()
            .unwrap()
            .board
            .ticket(ticket)
            .unwrap()
            .status
    }

    fn last_sent(&self) -> (String, Value) {
        self.sent
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("nothing was sent")
    }

    /// The dev says where it is with `ticket`, between turns.
    fn says(&self, dev: &str, ticket: &str, phase: &str, round: u32, review: &str) {
        self.shop.heard(
            dev,
            Heard::Dev(Box::new(wire::Dev {
                ticket: ticket.into(),
                title: "t".into(),
                phase: phase.into(),
                round,
                branch: "tamale/rate-limits".into(),
                worktree: "/nowhere/worktree".into(),
                base: "a".repeat(40),
                headline: format!("{phase} headline"),
                review: review.into(),
                ..wire::Dev::default()
            })),
        );
    }

    fn running(&self, dev: &str, running: bool) {
        self.shop.heard(
            dev,
            Heard::Status(Box::new(wire::Status {
                dev: true,
                running,
                ..wire::Status::default()
            })),
        );
    }
}

#[test]
fn every_tool_has_a_label_and_a_summary() {
    let args = json!({
        "ticket": "T-1", "dev": "dev-1", "session": "a1b2c3", "dir": "~/dev/api",
        "title": "Rate limits", "verdict": "go", "question": "q", "message": "m",
        "hold": true,
    });
    for def in definitions() {
        assert!(is_tool(&def.name), "{}", def.name);
        assert!(describe(&def.name, &args).is_some(), "{}", def.name);
        assert!(summarize(&def.name, &args).is_some(), "{}", def.name);
    }
    assert_eq!(
        describe(WRITE_TICKET, &json!({})).unwrap(),
        "Write a ticket"
    );
    assert_eq!(
        summarize(
            VERDICT,
            &json!({ "ticket": "T-1", "verdict": "no_go", "feedback": "Use a bucket" })
        )
        .unwrap(),
        "T-1: no_go · Use a bucket"
    );
    for acting in ACTING {
        assert!(is_tool(acting));
    }
}

#[test]
fn a_ticket_is_written_assigned_and_moved_by_hand_until_a_dev_has_it() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let said = bench
        .shop
        .write_ticket(&json!({ "title": "Rate limits", "effort": "M", "repos": ["~/dev/api"] }))
        .unwrap();
    assert_eq!(said, "T-1 “Rate limits” is in backlog.");
    assert!(bench.shop.write_ticket(&json!({ "title": " " })).is_err());
    // Giving it to a dev picks it up; its fields stay.
    let said = bench
        .shop
        .write_ticket(&json!({ "ticket": "1", "dev": dev, "ship_plan": "Merge to main" }))
        .unwrap();
    assert_eq!(said, "T-1 “Rate limits” is in ready, assigned to dev-1.");
    let view = bench.shop.view();
    assert_eq!(view.tickets[0].effort, "M");
    assert_eq!(view.tickets[0].ship_plan, "Merge to main");
    // A ticket only gets past ready through a dev.
    let refused = bench
        .shop
        .write_ticket(&json!({ "ticket": "T-1", "status": "review" }));
    assert!(refused.unwrap_err().contains("through a dev"));
    assert!(
        bench
            .shop
            .write_ticket(&json!({ "ticket": "T-1", "dev": "dev-9" }))
            .unwrap_err()
            .contains("no dev")
    );
    bench
        .shop
        .write_ticket(&json!({ "ticket": "T-1", "status": "done" }))
        .unwrap();
    assert_eq!(bench.status("T-1"), Status::Done);
    // The board on disk is the board.
    let read = Board::load(&bench.dir.join("board.json")).unwrap();
    assert_eq!(read.tickets[0].status, Status::Done);
    assert_eq!(read.devs.len(), 1);
}

/// What the page asks to plan `ticket` for `day`, and the reply.
async fn plan(bench: &Bench, ticket: &str, day: &str) -> Value {
    let request = json!({ "op": "save", "ticket": ticket, "day": day });
    bench.shop.reply(1, &request).await
}

#[tokio::test]
async fn planning_a_ticket_for_a_day_changes_nothing_else_about_it() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let busy = bench.ticket("Rate limits");
    let queued = bench.ticket("Dark mode");
    bench.shop.start_ticket(&busy, Some(&dev)).unwrap();
    bench.running(&dev, true);
    bench.says(&dev, &busy, "working", 1, "");
    bench.shop.queue(&queued, Some(&dev), None).await.unwrap();
    // Long enough ago that a change to it would show.
    let as_it_was = {
        let mut state = bench.shop.state.lock().unwrap();
        for ticket in &mut state.board.tickets {
            ticket.updated -= 1000;
        }
        state.board.clone()
    };
    let sent = bench.sent.lock().unwrap().len();
    // The day aside, the board stays as it was, whatever the ticket is at: ready and in its
    // dev's queue, or being worked on.
    let without_days = || {
        let mut board = bench.shop.state.lock().unwrap().board.clone();
        for ticket in &mut board.tickets {
            ticket.day.clear();
        }
        board
    };
    let day = |id: &str| {
        let view = bench.shop.view();
        let ticket = view.tickets.iter().find(|t| t.id == id).unwrap();
        ticket.day.clone()
    };
    for id in [&busy, &queued] {
        for to in ["2026-12-24", "2026-12-28", ""] {
            assert_eq!(plan(&bench, id, to).await["ok"], true);
            assert_eq!(day(id), to);
            assert_eq!(without_days(), as_it_was, "{id} to {to:?}");
        }
    }
    assert_eq!(bench.shop.view().devs[0].queue, [queued.as_str()]);
    assert_eq!(bench.sent.lock().unwrap().len(), sent, "no dev hears of it");

    // It's there when the factory starts again, and through the trash and back.
    plan(&bench, &queued, "2026-12-24").await;
    let read = Board::load(&bench.dir.join("board.json")).unwrap();
    assert_eq!(read.ticket(&queued).unwrap().day, "2026-12-24");
    bench.shop.delete_ticket(&queued).unwrap();
    assert_eq!(bench.shop.view().trash[0].day, "2026-12-24");
    bench.shop.restore_ticket(&queued).unwrap();
    assert_eq!(day(&queued), "2026-12-24");
    // A dev that's sent it isn't told the day.
    bench.says(&dev, &busy, "failed", 1, "");
    bench.running(&dev, false);
    bench.says(&dev, &busy, "idle", 0, "");
    bench.shop.start_ticket(&queued, Some(&dev)).unwrap();
    assert!(!bench.last_sent().1.to_string().contains("2026-12-24"));
    assert_eq!(day(&queued), "2026-12-24");
}

#[tokio::test]
async fn a_day_that_isnt_one_is_refused_and_nothing_is_written() {
    let bench = bench();
    let ticket = bench.ticket("Rate limits");
    plan(&bench, &ticket, "2026-12-24").await;
    let before = bench.shop.state.lock().unwrap().board.clone();
    for not in ["2026-02-30", "tomorrow", "2026-2-3"] {
        let refused = plan(&bench, &ticket, not).await;
        assert_eq!(
            refused["error"],
            format!("“{not}” isn't a day. Write one like 2026-12-24.")
        );
        // Not the rest of an edit either, nor a new ticket.
        for request in [
            json!({ "ticket": ticket, "day": not, "title": "Other", "status": "done" }),
            json!({ "title": "New", "day": not }),
        ] {
            assert!(bench.shop.write_ticket(&request).is_err());
        }
    }
    assert!(
        bench
            .shop
            .write_ticket(&json!({ "ticket": ticket, "day": 3 }))
            .is_err()
    );
    assert_eq!(bench.shop.state.lock().unwrap().board, before);
    // A new one can be planned as it's written.
    let request = json!({ "title": "New", "day": "2026-12-31" });
    bench.shop.write_ticket(&request).unwrap();
    assert_eq!(bench.shop.view().tickets[1].day, "2026-12-31");
}

#[test]
fn starting_a_ticket_sends_it_to_its_dev_which_then_moves_it() {
    let bench = bench();
    // What a list of sessions says of the factory: where its board stands, and whether a
    // ticket waits for the user.
    assert_eq!(bench.shop.standing(), ("Nothing to do".into(), false));
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Rate limits");
    assert_eq!(bench.shop.standing(), ("1 to start".into(), false));
    assert!(
        bench
            .shop
            .start_ticket(&ticket, None)
            .unwrap_err()
            .contains("isn't assigned")
    );
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    let (to, message) = bench.last_sent();
    assert_eq!(to, dev);
    assert_eq!(message["t"], "ticket");
    assert_eq!(message["id"], "T-1");
    assert!(
        message["text"]
            .as_str()
            .unwrap()
            .contains("## Acceptance\n\nIt works.")
    );
    assert_eq!(bench.status(&ticket), Status::Working);
    bench.ticket("Dark mode");
    assert_eq!(bench.shop.standing(), ("1 working".into(), false));

    // What the dev says of an earlier run of the ticket doesn't count...
    bench.says(&dev, &ticket, "failed", 1, "");
    assert_eq!(bench.status(&ticket), Status::Working);
    // ...until it has taken this one.
    bench.running(&dev, true);
    bench.says(&dev, &ticket, "working", 1, "");
    // Up for review, but still writing the review.
    bench.says(&dev, &ticket, "review", 1, "");
    assert_eq!(bench.status(&ticket), Status::Working);
    bench.says(
        &dev,
        &ticket,
        "review",
        1,
        "## Review\n\nAdded a token bucket.",
    );
    assert_eq!(
        bench.status(&ticket),
        Status::Working,
        "its turn hasn't ended"
    );
    bench.running(&dev, false);
    assert_eq!(bench.status(&ticket), Status::Review);
    assert_eq!(bench.shop.standing(), ("1 for your verdict".into(), true));
    let view = bench.shop.view();
    let review = view.tickets[0].review.as_ref().unwrap();
    assert_eq!(review.md, "## Review\n\nAdded a token bucket.");
    assert_eq!(
        (review.round, review.branch.as_str()),
        (1, "tamale/rate-limits")
    );
    assert!(!review.code, "its worktree isn't a directory here");
    assert_eq!(view.tickets[0].note, "review headline");
    assert_eq!(view.devs[0].ticket, "T-1");
}

#[test]
fn a_ticket_that_skips_review_is_handed_over_as_one_and_keeps_the_review_it_shipped_with() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Bump the year");
    // Written as any field is, and shown wherever the ticket is: the page, and the tools.
    assert!(!bench.shop.view().tickets[0].skip_review);
    let said = bench
        .shop
        .write_ticket(&json!({ "ticket": ticket, "skip_review": true }))
        .unwrap();
    assert!(said.contains("ships without review"), "{said}");
    assert!(bench.shop.view().tickets[0].skip_review);
    let listed = bench.shop.list_tickets("").unwrap();
    assert!(listed.contains("· ships without review"), "{listed}");
    let read = bench.shop.read_ticket(&ticket).unwrap();
    assert!(read.contains("Review: skipped, by the user's choice"));
    assert!(read.contains("- Review: not needed."), "{read}");
    // An edit that says nothing of it leaves it as it is.
    bench
        .shop
        .write_ticket(&json!({ "ticket": ticket, "effort": "S" }))
        .unwrap();
    assert!(bench.shop.view().tickets[0].skip_review);

    // The dev is told with the ticket, and in the ticket's own text.
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    let (_, message) = bench.last_sent();
    assert_eq!(message["skip_review"], true);
    assert!(
        message["text"]
            .as_str()
            .unwrap()
            .contains("- Review: not needed.")
    );
    // It can't be changed under the dev that has it: the ticket is taken back first.
    let refused = bench
        .shop
        .write_ticket(&json!({ "ticket": ticket, "skip_review": false }))
        .unwrap_err();
    assert!(refused.contains("Take it back first"), "{refused}");
    assert!(bench.shop.view().tickets[0].skip_review);
    // Giving it as it is changes nothing, and isn't refused.
    bench
        .shop
        .write_ticket(&json!({ "ticket": ticket, "skip_review": true, "effort": "M" }))
        .unwrap();

    // The dev works, writes its review and goes straight on to shipping: the ticket is
    // never up for a verdict, and nothing waits for the user.
    bench.running(&dev, true);
    bench.says(&dev, &ticket, "working", 1, "");
    assert_eq!(bench.shop.standing(), ("1 working".into(), false));
    bench.says(
        &dev,
        &ticket,
        "shipping",
        1,
        "## Review\n\nThe year, bumped.",
    );
    assert_eq!(bench.status(&ticket), Status::Shipping);
    assert_eq!(bench.shop.standing(), ("1 working".into(), false));
    let view = bench.shop.view();
    assert_eq!(
        view.tickets[0].note,
        "Shipping without review, as the ticket says."
    );
    // The review is kept, to read what was shipped.
    let review = view.tickets[0].review.as_ref().unwrap();
    assert_eq!(review.md, "## Review\n\nThe year, bumped.");
    assert_eq!(review.headline, "shipping headline");
    // A verdict has nothing to land on.
    assert!(bench.shop.verdict(&ticket, true, "").is_err());
    // It can still be taken back while it's with the dev.
    assert!(bench.shop.take_back(&ticket).is_ok());
    assert_eq!(bench.status(&ticket), Status::Ready);
    // Its dev is stopped, and told the ticket is no longer its.
    let sent = bench.sent.lock().unwrap().clone();
    let told: Vec<&Value> = sent.iter().rev().take(2).map(|(_, m)| m).collect();
    assert_eq!(told[1]["t"], "interrupt");
    assert_eq!(
        (&told[0]["t"], &told[0]["id"]),
        (&json!("ticket_back"), &json!(ticket))
    );

    // Started again, it goes on from what it had, its review among that; shipped, it's done
    // and has the review it shipped with.
    bench.running(&dev, false);
    bench.says(&dev, &ticket, "idle", 0, "");
    bench.shop.start_ticket(&ticket, None).unwrap();
    assert_eq!(bench.last_sent().1["left"]["during"], "shipping");
    assert_eq!(
        bench.shop.view().tickets[0].review.as_ref().unwrap().md,
        "## Review\n\nThe year, bumped."
    );
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "shipping", 1, "## Review\n\nAgain.");
    bench.says(&dev, &ticket, "shipped", 1, "## Review\n\nAgain.");
    assert_eq!(bench.status(&ticket), Status::Done);
    let view = bench.shop.view();
    assert_eq!(view.tickets[0].note, "shipped headline");
    assert_eq!(
        view.tickets[0].review.as_ref().unwrap().md,
        "## Review\n\nAgain."
    );
    assert!(
        bench
            .shop
            .read_ticket(&ticket)
            .unwrap()
            .contains("shipped without waiting for a verdict")
    );
}

#[test]
fn a_skipped_review_first_heard_of_once_shipped_is_kept_and_an_older_dev_waits_for_a_go() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Bump the year");
    bench
        .shop
        .write_ticket(&json!({ "ticket": ticket, "skip_review": true }))
        .unwrap();
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    bench.says(&dev, &ticket, "working", 1, "");
    // The factory wasn't there while the dev wrote its review and shipped: what it says
    // when it's heard from again has the review, which is kept; and a ticket that failed
    // in shipping keeps it too.
    bench.says(&dev, &ticket, "failed", 1, "## Review\n\nThe year.");
    assert_eq!(bench.status(&ticket), Status::Failed);
    let view = bench.shop.view();
    assert_eq!(view.tickets[0].note, "failed headline");
    let review = view.tickets[0].review.as_ref().unwrap();
    assert_eq!(
        (review.md.as_str(), review.headline.as_str()),
        ("## Review\n\nThe year.", "")
    );

    // A dev that doesn't know the option puts the work up and waits, as it always did:
    // the ticket is in review, for the user's go.
    // Failing again before the factory hears more, it has that run's review, not the last's.
    bench.says(&dev, &ticket, "idle", 0, "");
    bench.shop.start_ticket(&ticket, None).unwrap();
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "failed", 1, "## Review\n\nThis year.");
    assert_eq!(
        bench.shop.view().tickets[0].review.as_ref().unwrap().md,
        "## Review\n\nThis year."
    );
    bench.says(&dev, &ticket, "idle", 0, "");
    bench.shop.start_ticket(&ticket, None).unwrap();
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "review", 1, "## Review\n\nThe year.");
    assert_eq!(bench.status(&ticket), Status::Review);
    assert_eq!(bench.shop.standing(), ("1 for your verdict".into(), true));
    bench.shop.verdict(&ticket, true, "").unwrap();
    assert_eq!(bench.status(&ticket), Status::Shipping);

    // An ordinary ticket's dev says nothing of a review while it ships, and none is made up.
    let other = bench.ticket("Rate limits");
    let dev2 = bench.dev("~/dev/web");
    bench.shop.start_ticket(&other, Some(&dev2)).unwrap();
    assert_eq!(bench.last_sent().1["skip_review"], false);
    bench.says(&dev2, &other, "working", 1, "");
    bench.says(&dev2, &other, "shipping", 1, "## Review");
    let view = bench.shop.view();
    assert!(view.tickets[1].review.is_none());
    assert_eq!(view.tickets[1].note, "Go: shipping.");
}

#[test]
fn a_no_go_goes_back_with_feedback_and_a_go_ships_it() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Rate limits");
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    assert!(
        bench
            .shop
            .verdict(&ticket, true, "")
            .unwrap_err()
            .contains("isn't up for review")
    );
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "review", 1, "First go.");
    assert_eq!(bench.status(&ticket), Status::Review);

    assert!(
        bench
            .shop
            .verdict(&ticket, false, " ")
            .unwrap_err()
            .contains("feedback")
    );
    bench
        .shop
        .verdict(&ticket, false, "Use a token bucket")
        .unwrap();
    let (_, message) = bench.last_sent();
    assert_eq!(
        (
            message["t"].as_str(),
            message["go"].as_bool(),
            message["feedback"].as_str()
        ),
        (Some("verdict"), Some(false), Some("Use a token bucket"))
    );
    assert_eq!(bench.status(&ticket), Status::Working);

    // The second round's review replaces the first; the no goes are kept with it.
    bench.says(&dev, &ticket, "working", 2, "");
    bench.says(&dev, &ticket, "review", 2, "Second go.");
    let view = bench.shop.view();
    let review = view.tickets[0].review.as_ref().unwrap();
    assert_eq!((review.round, review.md.as_str()), (2, "Second go."));
    assert_eq!(review.feedback, ["Use a token bucket"]);
    assert_eq!(view.tickets[0].round, 2);

    bench.shop.verdict(&ticket, true, "").unwrap();
    assert_eq!(bench.last_sent().1["go"], true);
    assert_eq!(bench.status(&ticket), Status::Shipping);
    bench.says(&dev, &ticket, "shipping", 2, "Second go.");
    bench.says(&dev, &ticket, "shipped", 2, "Second go.");
    assert_eq!(bench.status(&ticket), Status::Done);
    assert_eq!(bench.shop.view().tickets[0].note, "shipped headline");
    // Done is done: what the dev says after doesn't move it.
    bench.says(&dev, &ticket, "failed", 2, "");
    assert_eq!(bench.status(&ticket), Status::Done);
    assert!(
        bench.said.lock().unwrap().is_empty(),
        "nothing went wrong saving"
    );
}

#[tokio::test]
async fn a_ticket_that_failed_is_picked_up_where_it_was_left() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Rate limits");
    let left = |bench: &Bench| bench.shop.view().tickets[0].left.clone();
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    assert!(
        bench.last_sent().1.get("left").is_none(),
        "it starts afresh"
    );
    assert!(
        !bench.last_sent().1["text"]
            .as_str()
            .unwrap()
            .contains("Picking it up again")
    );
    // A no go, then a go that couldn't be shipped.
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "review", 1, "First go.");
    bench
        .shop
        .verdict(&ticket, false, "Use a token bucket")
        .unwrap();
    bench.says(&dev, &ticket, "working", 2, "");
    bench.says(&dev, &ticket, "review", 2, "Second go.");
    bench.shop.verdict(&ticket, true, "").unwrap();
    bench.says(&dev, &ticket, "shipping", 2, "Second go.");
    bench.says(&dev, &ticket, "failed", 2, "Second go.");
    let was = left(&bench).unwrap();
    assert_eq!(
        (was.why.as_str(), was.during.as_str(), was.round),
        ("failed headline", "shipping", 2)
    );
    assert_eq!(
        (was.branch.as_str(), was.worktree.as_str()),
        ("tamale/rate-limits", "/nowhere/worktree")
    );
    assert!(
        bench
            .shop
            .read_ticket(&ticket)
            .unwrap()
            .contains("What its last run left")
    );

    // Started again, with a word from the user: the dev is told all of it, and the board
    // keeps the round and the no goes.
    let op = json!({ "op": "start", "ticket": ticket, "say": " The key is renewed. " });
    bench.shop.op(&op).await.unwrap();
    let (_, message) = bench.last_sent();
    assert_eq!(message["left"]["round"], 2);
    assert_eq!(message["left"]["base"], "a".repeat(40));
    let text = message["text"].as_str().unwrap();
    for told in [
        "## Acceptance",
        "## Picking it up again",
        "while it was being shipped, in round 2: failed headline",
        "branch `tamale/rate-limits`, in the worktree `/nowhere/worktree`",
        "with this feedback: Use a token bucket",
        "The key is renewed.",
        "nothing is done twice",
        "wait for a new one",
    ] {
        assert!(text.contains(told), "{told}: {text}");
    }
    // What it said of the run that failed doesn't count for this one.
    bench.says(&dev, &ticket, "failed", 2, "");
    assert_eq!(bench.status(&ticket), Status::Working);
    let view = bench.shop.view();
    assert_eq!(view.tickets[0].round, 2);
    assert_eq!(
        view.tickets[0].review.as_ref().unwrap().feedback,
        ["Use a token bucket"]
    );
    bench.says(&dev, &ticket, "working", 2, "");
    assert_eq!(bench.shop.view().tickets[0].note, PICKED_UP);
    bench.says(&dev, &ticket, "working", 3, "");
    assert_eq!(
        bench.shop.view().tickets[0].note,
        "Round 3: a fresh worker is on it."
    );
    // It's reviewed again, and once it has shipped nothing is left to pick up.
    bench.says(&dev, &ticket, "review", 3, "Third go.");
    assert_eq!(bench.status(&ticket), Status::Review);
    let review = bench.shop.view().tickets[0].review.clone().unwrap();
    assert_eq!(
        (review.round, review.feedback.len()),
        (3, 1),
        "its no goes stay with it"
    );
    bench.shop.verdict(&ticket, true, "").unwrap();
    bench.says(&dev, &ticket, "shipping", 3, "Third go.");
    bench.says(&dev, &ticket, "shipped", 3, "Third go.");
    assert_eq!(bench.status(&ticket), Status::Done);
    assert_eq!(left(&bench), None);
}

#[tokio::test]
async fn what_a_failed_ticket_left_goes_with_it_to_another_dev() {
    let bench = bench();
    let (first, second) = (bench.free_dev("~/dev/api"), bench.free_dev("~/dev/web"));
    let ticket = bench.ticket("Rate limits");
    // With nothing to pick up there's nothing to say about that.
    let op = json!({ "op": "start", "ticket": ticket, "dev": first, "say": "Try again" });
    let refused = bench.shop.op(&op).await.unwrap_err();
    assert!(refused.contains("in the ticket itself"), "{refused}");
    bench.shop.start_ticket(&ticket, Some(&first)).unwrap();
    bench.says(&first, &ticket, "working", 1, "");
    bench.says(&first, &ticket, "failed", 1, "");
    let view = bench.shop.view();
    assert_eq!(view.tickets[0].left.as_ref().unwrap().during, "working");
    // Set aside in the backlog and queued for another dev later, it still has it; and the
    // board on disk does too.
    bench
        .shop
        .op(&json!({ "op": "move", "ticket": ticket, "status": "backlog" }))
        .await
        .unwrap();
    let read = Board::load(&bench.dir.join("board.json")).unwrap();
    assert_eq!(read.tickets[0].left, view.tickets[0].left);
    bench
        .shop
        .op(&json!({ "op": "queue", "ticket": ticket, "dev": second, "say": "main builds now" }))
        .await
        .unwrap();
    let (to, message) = bench.last_sent();
    assert_eq!(
        (to.as_str(), &message["t"]),
        (second.as_str(), &json!("ticket"))
    );
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("main builds now") && text.contains("Keep what's good of the work"));
    // Finished by hand instead, it's done with.
    bench.says(&second, &ticket, "working", 1, "");
    bench.says(&second, &ticket, "failed", 1, "");
    bench
        .shop
        .op(&json!({ "op": "move", "ticket": ticket, "status": "done" }))
        .await
        .unwrap();
    assert_eq!(bench.shop.view().tickets[0].left, None);
}

#[test]
fn a_failed_ticket_moves_again_when_its_dev_is_told_to_try_again_in_its_session() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Rate limits");
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "failed", 1, "");
    assert_eq!(bench.status(&ticket), Status::Failed);
    // Said again, as it is when its connection comes back, it changes nothing.
    bench.says(&dev, &ticket, "failed", 1, "");
    assert_eq!(bench.status(&ticket), Status::Failed);
    bench.says(&dev, &ticket, "working", 2, "");
    assert_eq!(bench.status(&ticket), Status::Working);
    bench.says(&dev, &ticket, "review", 2, "Second go.");
    assert_eq!(bench.status(&ticket), Status::Review);
    bench.shop.verdict(&ticket, true, "").unwrap();
    bench.says(&dev, &ticket, "failed", 2, "Second go.");
    // Shipped from there with nothing else to do, it's done.
    bench.says(&dev, &ticket, "shipped", 2, "Second go.");
    assert_eq!(bench.status(&ticket), Status::Done);
    // Moved on from meanwhile, it's the board's to say.
    let other = bench.ticket("Dark mode");
    bench.shop.start_ticket(&other, Some(&dev)).unwrap();
    bench.says(&dev, &other, "working", 1, "");
    bench.says(&dev, &other, "failed", 1, "");
    bench
        .shop
        .write_ticket(&json!({ "ticket": other, "status": "backlog" }))
        .unwrap();
    bench.says(&dev, &other, "working", 2, "");
    assert_eq!(bench.status(&other), Status::Backlog);
}

#[test]
fn a_ticket_taken_back_keeps_the_work_its_dev_had_done() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Rate limits");
    // Before there was any, there's nothing to go on from.
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    bench.says(&dev, &ticket, "working", 0, "");
    bench.shop.take_back(&ticket).unwrap();
    assert_eq!(bench.shop.view().tickets[0].left, None);
    bench.says(&dev, &ticket, "idle", 0, "");
    bench.shop.start_ticket(&ticket, None).unwrap();
    bench.says(&dev, &ticket, "working", 1, "");
    bench.shop.take_back(&ticket).unwrap();
    let left = bench.shop.view().tickets[0].left.clone().unwrap();
    assert_eq!((left.during.as_str(), left.round), ("working", 1));
    assert_eq!(left.branch, "tamale/rate-limits");
    assert!(left.why.contains("took it back from dev-1"), "{}", left.why);
}

#[test]
fn a_dev_takes_one_ticket_at_a_time_and_has_to_be_reachable() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let first = bench.ticket("Rate limits");
    let second = bench.ticket("Dark mode");
    bench.shop.start_ticket(&first, Some(&dev)).unwrap();
    let refused = bench.shop.start_ticket(&second, Some(&dev)).unwrap_err();
    assert!(
        refused.contains("is on T-1") && refused.contains("one ticket at a time"),
        "{refused}"
    );
    assert_eq!(
        bench.status(&second),
        Status::Ready,
        "assigned, not started"
    );
    // A ticket a dev has stays with it, and on the board, until it's taken back.
    assert!(
        bench
            .shop
            .delete_ticket(&first)
            .unwrap_err()
            .contains("Take it back")
    );
    assert!(bench.shop.remove_dev(&dev).unwrap_err().contains("T-1"));
    assert!(
        bench
            .shop
            .write_ticket(&json!({ "ticket": first, "status": "backlog" }))
            .unwrap_err()
            .contains("moves as the dev works")
    );
    bench.shop.take_back(&first).unwrap();
    assert_eq!(bench.status(&first), Status::Ready);
    // The dev's word on the ticket it no longer has doesn't move it.
    bench.says(&dev, &first, "working", 1, "");
    assert_eq!(bench.status(&first), Status::Ready);

    bench.shop.heard(
        &dev,
        Heard::Connecting(Some("tamale is offline there.".into())),
    );
    let refused = bench.shop.start_ticket(&second, None).unwrap_err();
    assert!(
        refused.contains("can't be reached") && refused.contains("offline"),
        "{refused}"
    );
    assert_eq!(bench.shop.view().devs[0].state, "offline");
}

#[test]
fn a_question_about_a_review_shows_with_it_once_the_dev_answers() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Rate limits");
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    assert!(
        bench
            .shop
            .ask_about(&ticket, "Why?")
            .unwrap_err()
            .contains("no review")
    );
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "review", 1, "Done.");
    bench
        .shop
        .ask_about(&ticket, "Why a token bucket?")
        .unwrap();
    let (_, message) = bench.last_sent();
    assert_eq!(message["t"], "ask");
    assert_eq!(message["question"], "Why a token bucket?");
    let asked = |bench: &Bench| bench.shop.view().tickets[0].review.clone().unwrap().asked;
    assert_eq!(asked(&bench)[0].answer, None);
    bench.shop.heard(
        &dev,
        Heard::Answer {
            id: message["id"].as_str().unwrap().into(),
            text: "It **smooths** bursts.".into(),
            error: false,
        },
    );
    assert_eq!(
        asked(&bench)[0].answer.as_deref(),
        Some("It **smooths** bursts.")
    );
    // The dev being asked again about the same round keeps what was asked.
    bench.says(&dev, &ticket, "review", 1, "Done.");
    assert_eq!(asked(&bench).len(), 1);
}

#[test]
fn what_is_said_about_a_review_goes_into_its_devs_conversation_and_the_reply_shows_with_it() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let ticket = bench.ticket("Rate limits");
    // There's no one to tell until a dev has it.
    let refused = bench.shop.tell_about(&ticket, "Use a token bucket.");
    assert!(refused.unwrap_err().contains("isn't with a dev"));
    bench.shop.start_ticket(&ticket, Some(&dev)).unwrap();
    bench.says(&dev, &ticket, "working", 1, "");
    bench.says(&dev, &ticket, "review", 1, "Done.");
    let entries = |from: usize, items: Vec<Entry>| {
        bench.shop.heard(&dev, Heard::Entries { from, items });
    };
    entries(
        0,
        vec![
            Entry::User("the ticket".into()),
            Entry::Assistant("Done.".into()),
        ],
    );
    assert!(bench.shop.tell_about(&ticket, " ").is_err());

    // It goes to the dev as typed there, not to the factory's own chat.
    let said = bench
        .shop
        .tell_about(&ticket, "Why a token bucket?")
        .unwrap();
    assert_eq!(said, format!("Sent to {dev}."));
    let (to, message) = bench.last_sent();
    assert_eq!(to, dev);
    assert_eq!(
        message,
        json!({ "t": "send", "text": "Why a token bucket?" })
    );
    let asked = |bench: &Bench| bench.shop.view().tickets[0].review.clone().unwrap().asked;
    assert_eq!(asked(&bench)[0].question, "Why a token bucket?");
    assert_eq!(asked(&bench)[0].answer, None);

    // The dev takes it in and works: nothing shows until its turn is over.
    entries(2, vec![Entry::User("Why a token bucket?".into())]);
    bench.running(&dev, true);
    entries(3, vec![Entry::Assistant("Let me check.".into())]);
    assert_eq!(asked(&bench)[0].answer, None);
    entries(4, vec![Entry::Assistant("It **smooths** bursts.".into())]);
    bench.running(&dev, false);
    assert_eq!(
        asked(&bench)[0].answer.as_deref(),
        Some("It **smooths** bursts.")
    );
    assert!(!asked(&bench)[0].error);
    // The ticket is where it was: only a verdict moves it.
    assert_eq!(bench.status(&ticket), Status::Review);

    // What starts with a slash is still prose to the dev, and a dev that stops says so.
    bench
        .shop
        .tell_about(&ticket, "/search needs it too")
        .unwrap();
    let (_, message) = bench.last_sent();
    assert_eq!(
        message["text"],
        format!("About {ticket}: /search needs it too")
    );
    assert_eq!(asked(&bench)[1].question, "/search needs it too");
    bench
        .shop
        .heard(&dev, Heard::Stopped("it was closed".into()));
    let stopped = asked(&bench)[1].clone();
    assert!(stopped.error && stopped.answer.unwrap().contains("it was closed"));
}

#[tokio::test]
async fn the_page_and_the_agent_work_the_same_board() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    let reply = bench
        .shop
        .op(&json!({ "op": "save", "title": "Rate limits", "status": "ready" }))
        .await
        .unwrap();
    assert!(reply.contains("T-1"), "{reply}");
    bench
        .shop
        .op(&json!({ "op": "assign", "ticket": "T-1", "dev": dev }))
        .await
        .unwrap();
    bench
        .shop
        .op(&json!({ "op": "start", "ticket": "T-1" }))
        .await
        .unwrap();
    assert!(bench.shop.op(&json!({ "op": "explode" })).await.is_err());

    let (listed, failed) = bench.shop.call(TICKETS, &json!({})).await;
    assert!(
        !failed && listed.contains("[T-1] working · “Rate limits” · dev-1"),
        "{listed}"
    );
    let (devs, failed) = bench.shop.call(DEVS, &json!({})).await;
    assert!(
        !failed && devs.contains("[dev-1] api — laptop:~/dev/api"),
        "{devs}"
    );
    let (read, failed) = bench
        .shop
        .call(READ_TICKET, &json!({ "ticket": "1" }))
        .await;
    assert!(!failed && read.contains("Status: working"), "{read}");
    let (refused, failed) = bench
        .shop
        .call(VERDICT, &json!({ "ticket": "T-1", "verdict": "maybe" }))
        .await;
    assert!(failed && refused.contains("`go` or `no_go`"), "{refused}");
    // A dev that isn't on the board can't be asked.
    let (refused, failed) = bench
        .shop
        .call(
            ASK_DEV,
            &json!({ "dev": "dev-7", "question": "How's it going?" }),
        )
        .await;
    assert!(failed && refused.contains("no dev"), "{refused}");
    // Its transcript is read from what its connection said.
    bench.shop.heard(
        &dev,
        Heard::Entries {
            from: 0,
            items: vec![
                Entry::User("# Ticket T-1".into()),
                Entry::Assistant("On it.".into()),
            ],
        },
    );
    let (read, failed) = bench.shop.call(READ_DEV, &json!({ "dev": "api" })).await;
    assert!(!failed && read.contains("**Agent:** On it."), "{read}");
}

#[tokio::test]
async fn a_deleted_ticket_goes_in_the_trash_until_its_put_back_or_deleted_for_good() {
    let bench = bench();
    let first = bench.ticket("Rate limits");
    let second = bench.ticket("Dark mode");
    let (said, failed) = bench
        .shop
        .call(DELETE_TICKET, &json!({ "ticket": first }))
        .await;
    assert!(!failed && said.contains("trash"), "{said}");
    let view = bench.shop.view();
    assert_eq!(view.tickets.len(), 1);
    assert_eq!(view.trash[0].id, "T-1");
    assert!(view.trash[0].trashed > 0);
    // The agent sees it's there, and can read it and put it back.
    let (listed, _) = bench.shop.call(TICKETS, &json!({})).await;
    assert!(listed.contains("1 in the trash"), "{listed}");
    let (listed, _) = bench
        .shop
        .call(TICKETS, &json!({ "status": "trash" }))
        .await;
    assert!(
        listed.contains("[T-1] was backlog · “Rate limits”"),
        "{listed}"
    );
    let (read, failed) = bench
        .shop
        .call(READ_TICKET, &json!({ "ticket": "1" }))
        .await;
    assert!(!failed && read.contains("in the trash"), "{read}");
    // What's in the trash can't be started or written to: it isn't on the board.
    assert!(bench.shop.start_ticket(&first, None).is_err());
    let (said, failed) = bench
        .shop
        .call(RESTORE_TICKET, &json!({ "ticket": "T-1" }))
        .await;
    assert!(
        !failed && said.contains("back on the board, in backlog"),
        "{said}"
    );
    assert!(bench.shop.view().trash.is_empty());
    // Only the page deletes for good.
    bench
        .shop
        .op(&json!({ "op": "delete", "ticket": second }))
        .await
        .unwrap();
    bench
        .shop
        .op(&json!({ "op": "delete", "ticket": first }))
        .await
        .unwrap();
    bench
        .shop
        .op(&json!({ "op": "purge", "ticket": second }))
        .await
        .unwrap();
    assert!(bench.shop.restore_ticket(&second).is_err());
    let said = bench
        .shop
        .op(&json!({ "op": "empty_trash" }))
        .await
        .unwrap();
    assert_eq!(said, "Deleted 1 ticket for good.");
    let read = Board::load(&bench.dir.join("board.json")).unwrap();
    assert!(read.tickets.is_empty() && read.trash.is_empty());
}

#[test]
fn the_factory_is_told_the_verdict_is_the_users() {
    let workspace = Workspace {
        cwd: std::env::temp_dir(),
        additional_dirs: Vec::new(),
    };
    let prompt = system_prompt(&workspace, false);
    assert!(prompt.contains("Never give a go the user hasn't given"));
    // Nor does it decide that a ticket ships without one.
    assert!(prompt.contains("never set it because a change looks small or safe"));
    let write = definitions()
        .into_iter()
        .find(|def| def.name == WRITE_TICKET)
        .unwrap();
    assert!(write.description.contains("the user's choice alone"));
    assert!(
        write.parameters["properties"]["skip_review"]["description"]
            .as_str()
            .unwrap()
            .contains("never on your own judgement")
    );
    for def in definitions() {
        assert!(
            prompt.contains(&def.name),
            "the prompt doesn't mention {}",
            def.name
        );
    }
}

#[tokio::test]
async fn a_factorys_turn_offers_only_its_own_tools_and_a_tickets_text_isnt_the_steps_label() {
    use crate::agent::Role;
    let defs = crate::tools::definitions_for(Role::Factory);
    let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
    assert!(names.contains(&WRITE_TICKET) && names.contains(&"ask_user"));
    for tool in ["bash", "edit_file", "worker", "message_session"] {
        assert!(!names.contains(&tool), "{tool}");
    }
    // Besides its own: questions for the user, and an artifact to show them.
    assert!(names.contains(&crate::web::ARTIFACT_TOOL));
    assert_eq!(names.len(), definitions().len() + 2);
    // Every tool's `description` is the label of the step, so a ticket's is its `details`.
    let write = defs.iter().find(|d| d.name == WRITE_TICKET).unwrap();
    assert!(write.parameters["properties"]["details"].is_object());
    assert_eq!(write.parameters["required"][0], "description");

    let bench = bench();
    let (said, failed) = bench
        .shop
        .call(
            WRITE_TICKET,
            &json!({
                "description": "Write the rate limit ticket",
                "title": "Rate limits",
                "details": "Limit each client to 10 requests a second.",
            }),
        )
        .await;
    assert!(!failed, "{said}");
    let ticket = bench.shop.view().tickets[0].clone();
    assert_eq!(
        ticket.description,
        "Limit each client to 10 requests a second."
    );
    // A change that gives no details leaves them be.
    let (said, failed) = bench
        .shop
        .call(
            WRITE_TICKET,
            &json!({ "description": "Size it", "ticket": "T-1", "effort": "M" }),
        )
        .await;
    assert!(!failed, "{said}");
    let ticket = bench.shop.view().tickets[0].clone();
    assert_eq!(
        (ticket.effort.as_str(), ticket.description.as_str()),
        ("M", "Limit each client to 10 requests a second.")
    );
}

#[tokio::test]
async fn a_ticket_with_no_dev_goes_to_the_dev_in_its_repository_or_a_new_one() {
    let bench = bench();
    let ticket_for = |repos: Value| {
        bench
            .shop
            .write_ticket(&json!({ "title": "Rate limits", "repos": repos }))
            .unwrap();
        let state = bench.shop.state.lock().unwrap();
        state.board.tickets.last().unwrap().id.clone()
    };
    // With no dev and nowhere to start one, it says what's missing.
    let nowhere = ticket_for(json!([]));
    let refused = bench.shop.start(&nowhere, None).await.unwrap_err();
    assert!(
        refused.contains("doesn't say which repository"),
        "{refused}"
    );
    let named = ticket_for(json!(["api", "/no/such/directory/anywhere"]));
    let refused = bench.shop.start(&named, None).await.unwrap_err();
    assert!(
        refused.contains("(api, /no/such/directory/anywhere) is a directory on this machine"),
        "{refused}"
    );
    // A directory here is somewhere to start one, on a board with no devs at all.
    let dir = bench.dir.join("repo");
    std::fs::create_dir_all(&dir).unwrap();
    let placed = ticket_for(json!(["api", dir.display().to_string()]));
    assert_eq!(bench.shop.pick_dev(&placed), Ok(Pick::Start(dir)));
    // A dev that's already running there, and isn't on the board yet, is taken on rather
    // than a second one started beside it: unless it's in the middle of something.
    let running = |state: &'static str| {
        bench.shop.state.lock().unwrap().available = vec![Found {
            sid: "feedc0de".into(),
            host: "studio".into(),
            cwd: "~/work/api".into(),
            state,
            ..Found::default()
        }];
    };
    running("working");
    assert!(matches!(bench.shop.pick_dev(&placed), Ok(Pick::Start(_))));
    running("idle");
    assert_eq!(
        bench.shop.pick_dev(&placed),
        Ok(Pick::Add("feedc0de".into()))
    );
    let entry = bench.shop.take_on("feedc0de", "").unwrap();
    assert_eq!(
        (entry.host.as_str(), entry.cwd.as_str()),
        ("studio", "~/work/api")
    );
    assert!(bench.shop.state.lock().unwrap().available.is_empty());
    assert!(bench.shop.take_on("feedc0de", "").is_err());
    bench.shop.remove_dev(&entry.id).unwrap();

    // The board's dev in its repository takes it: by its path, or by its folder's name.
    let api = bench.dev("~/dev/api");
    let web = bench.dev("~/dev/web");
    let by_path = ticket_for(json!(["~/dev/api/"]));
    assert_eq!(bench.shop.pick_dev(&by_path), Ok(Pick::Dev(api.clone())));
    let by_name = ticket_for(json!(["Web"]));
    assert_eq!(bench.shop.pick_dev(&by_name), Ok(Pick::Dev(web.clone())));
    assert_eq!(bench.shop.pick_dev(&named), Ok(Pick::Dev(api.clone())));
    let said = bench.shop.start(&by_path, None).await.unwrap();
    assert_eq!(said, format!("Started {by_path}: {api} has it."));
    assert_eq!(bench.last_sent().0, api);
    assert_eq!(bench.status(&by_path), Status::Working);
    // That dev takes one at a time, and another isn't started beside it unasked.
    let refused = bench.shop.start(&named, None).await.unwrap_err();
    assert!(
        refused.contains(&format!("{api} works there, and is on {by_path} (working)")),
        "{refused}"
    );
    assert_eq!(bench.status(&named), Status::Backlog);
    // One on another machine that can't be reached isn't started from here.
    bench.shop.state.lock().unwrap().live.remove(&web);
    let refused = bench.shop.start(&by_name, None).await.unwrap_err();
    assert!(
        refused.contains(&format!("{web} works there, and can't be reached")),
        "{refused}"
    );
}

#[test]
fn a_dev_works_in_a_repository_written_as_a_path_or_a_name() {
    let dev = |cwd: &str| DevEntry {
        cwd: cwd.into(),
        ..DevEntry::default()
    };
    assert!(in_repo(&dev("~/dev/api"), "~/dev/api"));
    assert!(in_repo(&dev("~/dev/api"), " ~/dev/api/ "));
    assert!(in_repo(&dev("/srv/api"), "/srv/api"));
    assert!(in_repo(&dev("~/dev/api"), "API"));
    assert!(!in_repo(&dev("~/dev/api"), "~/dev/api-v2"));
    assert!(!in_repo(&dev("~/dev/api"), "dev/api"));
    assert!(!in_repo(&dev("~/dev/api"), ""));
    // Written from the root, it's the same place as the board writes from `~`.
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        assert!(in_repo(&dev("~/dev/api"), &format!("{home}/dev/api")));
    }
}

#[test]
fn a_dev_that_stopped_on_this_machine_can_be_started_again() {
    let bench = bench();
    let dev = bench.dev("~/dev/api");
    assert!(!bench.shop.view().devs[0].restart);
    // Its watcher found it isn't running.
    {
        let mut state = bench.shop.state.lock().unwrap();
        let live = state.live.get_mut(&dev).unwrap();
        live.online = false;
        live.stopped = true;
        live.problem = Some("It isn't running.".into());
    }
    let view = bench.shop.view();
    assert!(view.devs[0].restart && view.devs[0].state == "offline");
    // Once it's heard from again there's nothing to start.
    bench.shop.heard(&dev, Heard::Live);
    assert!(!bench.shop.view().devs[0].restart);
}

#[test]
fn the_devs_it_starts_use_the_factorys_backend() {
    use crate::backend::Backend;
    // None yet, or none chosen: a dev goes by its own settings.
    assert_eq!(backend_args(&Backend::Unset), Default::default());
    let bench = bench();
    assert_eq!(bench.shop.dev_backend(), Default::default());

    let api = Backend::Api(rig_core::providers::anthropic::Client::new("test-key").unwrap());
    let (args, env) = backend_args(&api);
    assert_eq!(args, ["--backend", "api"]);
    assert!(env.is_empty());
    bench.shop.set_backend(&api);
    assert_eq!(bench.shop.dev_backend().0, ["--backend", "api"]);
}

impl Bench {
    /// A dev as it's heard from once it's connected: between turns, and on nothing.
    fn free_dev(&self, cwd: &str) -> String {
        let dev = self.dev(cwd);
        self.running(&dev, false);
        self.says(&dev, "", "idle", 0, "");
        dev
    }

    fn queue_of(&self, dev: &str) -> Vec<String> {
        let state = self.shop.state.lock().unwrap();
        state.board.dev(dev).unwrap().queue.clone()
    }

    fn held(&self, dev: &str) -> String {
        let state = self.shop.state.lock().unwrap();
        state.board.dev(dev).unwrap().held.clone()
    }

    /// The tickets sent to devs so far, in order.
    fn tickets_sent(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        sent.iter()
            .filter(|(_, m)| m["t"] == "ticket")
            .map(|(_, m)| m["id"].as_str().unwrap().to_string())
            .collect()
    }

    /// The dev works its ticket through to a review, and ships it on a go.
    fn ships(&self, dev: &str, ticket: &str) {
        self.running(dev, true);
        self.says(dev, ticket, "working", 1, "");
        self.says(dev, ticket, "review", 1, "The review.");
        self.running(dev, false);
        assert_eq!(self.status(ticket), Status::Review);
        self.shop.verdict(ticket, true, "").unwrap();
        self.running(dev, true);
        self.says(dev, ticket, "shipping", 1, "");
        self.says(dev, ticket, "shipped", 1, "");
    }
}

#[tokio::test]
async fn a_devs_queue_is_worked_through_in_order_as_it_ships_each_ticket() {
    let bench = bench();
    let dev = bench.free_dev("~/dev/api");
    let [first, second, third] =
        ["Rate limits", "Dark mode", "Health check"].map(|t| bench.ticket(t));
    // A dev that's free takes what's queued for it at once: queueing is starting, then.
    let said = bench.shop.queue(&first, Some(&dev), None).await.unwrap();
    assert_eq!(said, "Started T-1: dev-1 has it.");
    assert_eq!(bench.status(&first), Status::Working);
    assert!(bench.queue_of(&dev).is_empty());
    // What's queued behind that waits its turn, in the order it was lined up.
    let said = bench.shop.queue(&second, Some(&dev), None).await.unwrap();
    assert_eq!(
        said,
        "T-2 is next for dev-1, once it's done with T-1 (working)."
    );
    let said = bench.shop.queue(&third, Some(&dev), None).await.unwrap();
    assert_eq!(said, "T-3 is 2nd in dev-1's queue, after T-2.");
    assert_eq!(bench.queue_of(&dev), ["T-2", "T-3"]);
    assert_eq!(
        bench.status(&second),
        Status::Ready,
        "queued is still ready"
    );
    let view = bench.shop.view();
    assert_eq!(view.devs[0].queue, ["T-2", "T-3"]);
    assert_eq!(view.devs[0].held, "");
    // Nothing is sent while the dev works, nor while its review waits for the verdict.
    bench.running(&dev, true);
    bench.says(&dev, &first, "working", 1, "");
    bench.says(&dev, &first, "review", 1, "The review.");
    bench.running(&dev, false);
    assert_eq!(bench.status(&first), Status::Review);
    assert_eq!(bench.tickets_sent(), ["T-1"]);
    // The go ships it; once the dev has said its last about it, the next one goes.
    bench.shop.verdict(&first, true, "").unwrap();
    bench.running(&dev, true);
    bench.says(&dev, &first, "shipping", 1, "");
    bench.says(&dev, &first, "shipped", 1, "");
    assert_eq!(bench.status(&first), Status::Done);
    assert_eq!(bench.tickets_sent(), ["T-1"], "it's still wrapping up");
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1", "T-2"]);
    assert_eq!(bench.status(&second), Status::Working);
    assert_eq!(bench.queue_of(&dev), ["T-3"]);
    let said = bench.said.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        said.unwrap(),
        "dev-1 is free: started T-2 “Dark mode”, which was next in its queue (1 more after it)."
    );
    // And so on to the end of it, with nothing sent twice.
    bench.ships(&dev, &second);
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1", "T-2", "T-3"]);
    assert!(bench.queue_of(&dev).is_empty());
    bench.ships(&dev, &third);
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1", "T-2", "T-3"]);
    // The board on disk has the queue while there is one, and reads back with it.
    bench.shop.queue(&first, Some(&dev), None).await.unwrap();
    let fourth = bench.ticket("Audit log");
    bench.shop.queue(&fourth, Some(&dev), None).await.unwrap();
    let read = Board::load(&bench.dir.join("board.json")).unwrap();
    assert_eq!(read.devs[0].queue, ["T-4"]);
}

#[tokio::test]
async fn a_queue_is_reordered_emptied_and_kept_to_what_still_waits() {
    let bench = bench();
    let api = bench.free_dev("~/dev/api");
    let web = bench.free_dev("~/dev/web");
    let busy = bench.ticket("Busy");
    bench.shop.start_ticket(&busy, Some(&api)).unwrap();
    let [a, b, c] = ["A", "B", "C"].map(|t| bench.ticket(t));
    for ticket in [&a, &b, &c] {
        bench.shop.queue(ticket, Some(&api), None).await.unwrap();
    }
    assert_eq!(bench.queue_of(&api), ["T-2", "T-3", "T-4"]);
    // Queued again with a place, it moves there; places are counted from 0 here, and from
    // 1 where the agent says them.
    let said = bench.shop.queue(&c, None, Some(0)).await.unwrap();
    assert_eq!(
        said,
        "T-4 is next for dev-1, once it's done with T-1 (working)."
    );
    assert_eq!(bench.queue_of(&api), ["T-4", "T-2", "T-3"]);
    let (said, error) = bench
        .shop
        .call(QUEUE_TICKET, &json!({ "ticket": "T-4", "position": 3 }))
        .await;
    assert!(!error, "{said}");
    assert_eq!(said, "T-4 is 3rd in dev-1's queue, after T-2 and T-3.");
    assert_eq!(bench.queue_of(&api), ["T-2", "T-3", "T-4"]);
    // Out of the queue it's still ready, and its dev's.
    let said = bench.shop.unqueue(&b).unwrap();
    assert!(said.contains("out of dev-1's queue"), "{said}");
    assert_eq!(bench.queue_of(&api), ["T-2", "T-4"]);
    assert_eq!(bench.status(&b), Status::Ready);
    assert!(bench.shop.unqueue(&b).unwrap_err().contains("isn't in"));
    // Given to another dev, moved off ready or put in the trash, it's in no queue.
    bench
        .shop
        .write_ticket(&json!({ "ticket": a, "dev": web }))
        .unwrap();
    assert_eq!(bench.queue_of(&api), ["T-4"]);
    bench
        .shop
        .write_ticket(&json!({ "ticket": c, "status": "backlog" }))
        .unwrap();
    assert!(bench.queue_of(&api).is_empty());
    // Queued for a dev that's free it starts there, and out of the other's queue.
    bench.shop.queue(&c, Some(&api), None).await.unwrap();
    assert_eq!(bench.status(&c), Status::Ready, "queueing picks it up");
    let said = bench.shop.queue(&c, Some(&web), None).await.unwrap();
    assert_eq!(said, "Started T-4: dev-2 has it.");
    assert!(bench.queue_of(&api).is_empty() && bench.queue_of(&web).is_empty());
    // One a dev has can't be queued, and a dev has to be one of the board's.
    assert!(
        bench
            .shop
            .queue(&busy, Some(&web), None)
            .await
            .unwrap_err()
            .contains("already with dev-1")
    );
    assert!(
        bench
            .shop
            .queue(&b, Some("dev-9"), None)
            .await
            .unwrap_err()
            .contains("no dev")
    );
    bench.shop.queue(&b, Some(&api), None).await.unwrap();
    bench.shop.delete_ticket(&b).unwrap();
    assert!(bench.queue_of(&api).is_empty());
    // Taking a dev off the board unassigns what waited for it.
    bench.shop.take_back(&busy).unwrap();
    bench.says(&api, &busy, "idle", 1, "");
    bench.shop.queue(&busy, Some(&api), None).await.unwrap();
    assert_eq!(bench.status(&busy), Status::Working);
}

#[tokio::test]
async fn a_ticket_with_no_dev_is_queued_for_the_dev_in_its_repository() {
    let bench = bench();
    let api = bench.free_dev("~/dev/api");
    let _web = bench.free_dev("~/dev/web");
    let busy = bench.ticket("Busy");
    bench.shop.start_ticket(&busy, Some(&api)).unwrap();
    bench
        .shop
        .write_ticket(&json!({ "title": "Health check", "repos": ["api"] }))
        .unwrap();
    // Start refuses, and says what would work.
    let refused = bench.shop.start("T-2", None).await.unwrap_err();
    assert!(refused.contains("Queue it for that dev"), "{refused}");
    let said = bench.shop.queue("T-2", None, None).await.unwrap();
    assert_eq!(
        said,
        "T-2 is next for dev-1, once it's done with T-1 (working)."
    );
    let state = bench.shop.state.lock().unwrap();
    assert_eq!(state.board.ticket("T-2").unwrap().dev, "dev-1");
    assert_eq!(state.board.ticket("T-2").unwrap().status, Status::Ready);
}

#[tokio::test]
async fn a_queue_stops_when_its_devs_ticket_fails_or_is_taken_back_until_its_set_going() {
    let bench = bench();
    let dev = bench.free_dev("~/dev/api");
    let [first, second, third] = ["One", "Two", "Three"].map(|t| bench.ticket(t));
    for ticket in [&first, &second, &third] {
        bench.shop.queue(ticket, Some(&dev), None).await.unwrap();
    }
    // The ticket it's on fails: what was lined up after it waits for the user.
    bench.running(&dev, true);
    bench.says(&dev, &first, "working", 1, "");
    bench.says(&dev, &first, "failed", 1, "");
    bench.running(&dev, false);
    assert_eq!(bench.status(&first), Status::Failed);
    assert_eq!(bench.held(&dev), "T-1 failed.");
    assert_eq!(bench.tickets_sent(), ["T-1"]);
    let view = bench.shop.view();
    assert_eq!(
        (view.devs[0].held.as_str(), view.devs[0].paused),
        ("T-1 failed.", false)
    );
    let said = bench.said.lock().unwrap().last().cloned().unwrap().unwrap();
    assert_eq!(
        said,
        "T-1 failed, so dev-1's queue is on hold (2 tickets in it) until you resume it."
    );
    // Queued meanwhile, a ticket keeps its place and isn't sent; the agent is told why.
    let listed = bench.shop.list_devs();
    assert!(
        listed.contains(
            "queue: T-2, T-3 (in that order) · on hold, nothing is sent from it: T-1 failed."
        ),
        "{listed}"
    );
    let tickets = bench.shop.list_tickets("ready").unwrap();
    assert!(tickets.contains("dev-1 (queued, 2nd)"), "{tickets}");
    // Set going, the next goes at once.
    let said = bench.shop.hold_queue(&dev, false).await.unwrap();
    assert_eq!(
        said,
        "dev-1's queue is going again. Started T-2: dev-1 has it."
    );
    assert_eq!(bench.held(&dev), "");
    assert_eq!(bench.tickets_sent(), ["T-1", "T-2"]);

    // Taken back, its dev is told the ticket is no longer its, and the queue waits again.
    bench.running(&dev, true);
    bench.says(&dev, &second, "working", 1, "");
    let said = bench.shop.take_back(&second).unwrap();
    assert!(
        said.ends_with("dev-1's queue is on hold until you resume it."),
        "{said}"
    );
    let sent = bench.sent.lock().unwrap().clone();
    let last: Vec<&str> = sent
        .iter()
        .rev()
        .take(2)
        .map(|(_, m)| m["t"].as_str().unwrap())
        .collect();
    assert_eq!(last, ["ticket_back", "interrupt"]);
    assert_eq!(sent.last().unwrap().1["id"], "T-2");
    bench.says(&dev, &second, "idle", 1, "");
    bench.running(&dev, false);
    assert_eq!(bench.held(&dev), "T-2 was taken back.");
    assert_eq!(bench.tickets_sent(), ["T-1", "T-2"]);
    // Something that ships puts whatever stopped it behind it: here the ticket that was
    // taken back, started again by hand.
    bench.shop.start_ticket(&second, None).unwrap();
    bench.ships(&dev, &second);
    assert_eq!(bench.held(&dev), "");
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1", "T-2", "T-2", "T-3"]);
}

#[tokio::test]
async fn a_paused_queue_sends_nothing_until_the_user_sets_it_going() {
    let bench = bench();
    let dev = bench.free_dev("~/dev/api");
    let [first, second] = ["One", "Two"].map(|t| bench.ticket(t));
    bench.shop.queue(&first, Some(&dev), None).await.unwrap();
    bench.shop.queue(&second, Some(&dev), None).await.unwrap();
    let (said, error) = bench
        .shop
        .call(HOLD_QUEUE, &json!({ "dev": "dev-1", "hold": true }))
        .await;
    assert!(!error, "{said}");
    assert!(
        said.starts_with("dev-1's queue is paused, with 1 ticket in it."),
        "{said}"
    );
    let view = bench.shop.view();
    assert_eq!(
        (view.devs[0].held.as_str(), view.devs[0].paused),
        ("Paused.", true)
    );
    // The ticket in hand isn't touched, and shipping it doesn't lift the user's pause.
    bench.ships(&dev, &first);
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1"]);
    assert_eq!(bench.held(&dev), PAUSED);
    // Queued onto a paused queue, a ticket waits even though its dev is free.
    let third = bench.ticket("Three");
    let said = bench.shop.queue(&third, Some(&dev), None).await.unwrap();
    assert_eq!(
        said,
        "T-3 is 2nd in dev-1's queue, after T-2. The queue is paused: nothing is sent until it's resumed."
    );
    // Started by hand it goes all the same, and leaves the queue.
    bench.shop.start(&third, None).await.unwrap();
    assert_eq!(bench.queue_of(&dev), ["T-2"]);
    bench.ships(&dev, &third);
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1", "T-3"]);
    bench.shop.hold_queue(&dev, false).await.unwrap();
    assert_eq!(bench.tickets_sent(), ["T-1", "T-3", "T-2"]);
    // A pause with nothing queued holds what's queued later; the hold says so.
    assert!(
        bench
            .shop
            .call(HOLD_QUEUE, &json!({ "dev": "dev-1" }))
            .await
            .1
    );
}

#[tokio::test]
async fn a_queue_waits_for_a_dev_that_hasnt_been_heard_from() {
    let bench = bench();
    // Connected, but it hasn't said what it's on: nothing is sent to it unasked.
    let dev = bench.dev("~/dev/api");
    let first = bench.ticket("One");
    {
        let mut state = bench.shop.state.lock().unwrap();
        assign(&mut state, &first, &dev).unwrap();
        state.board.enqueue(&dev, &first, None);
        bench.shop.commit(&mut state);
    }
    bench.running(&dev, false);
    assert!(bench.tickets_sent().is_empty());
    // On work of its own, it's left to it.
    bench.says(&dev, "", "working", 1, "");
    assert!(bench.tickets_sent().is_empty());
    bench.running(&dev, true);
    bench.says(&dev, "", "shipped", 1, "");
    assert!(bench.tickets_sent().is_empty(), "still in its turn");
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1"]);
    // One waiting on an approval, or to be signed in, isn't free either.
    let second = bench.ticket("Two");
    bench.ships(&dev, &first);
    {
        let mut state = bench.shop.state.lock().unwrap();
        assign(&mut state, &second, &dev).unwrap();
        state.board.enqueue(&dev, &second, None);
        bench.shop.commit(&mut state);
    }
    bench.shop.heard(&dev, Heard::Approval(true));
    bench.running(&dev, false);
    assert_eq!(bench.tickets_sent(), ["T-1"]);
    bench.shop.heard(&dev, Heard::Approval(false));
    assert_eq!(bench.tickets_sent(), ["T-1", "T-2"]);
}

/// The factory that's looked at while its page is worked on has every case a calendar has
/// to show, whatever day it's looked at.
#[tokio::test]
async fn the_stand_in_factory_has_tickets_and_meetings_around_today() {
    let dir = std::env::temp_dir().join(format!("tamale-stand-in-{}", crate::session::new_id()));
    let shop = Shop::stand_in(&dir, &std::env::temp_dir(), &"a".repeat(40), |_| {});
    let today = calendar::today();
    let day = |days: i64| (today + chrono::TimeDelta::days(days)).to_string();

    let tickets = shop.view().tickets;
    let planned = |status: &str, day: &str| {
        let on = tickets
            .iter()
            .filter(|t| t.status == status && t.day == day);
        on.count()
    };
    assert_eq!(planned("working", &day(0)), 1);
    assert_eq!(planned("done", &day(-1)), 1);
    assert_eq!(planned("backlog", &day(-2)), 1, "left over");
    assert!(tickets.iter().filter(|t| t.day.is_empty()).count() >= 3);
    let mut per_day = HashMap::new();
    for ticket in tickets.iter().filter(|t| !t.day.is_empty()) {
        *per_day.entry(ticket.day.as_str()).or_insert(0) += 1;
    }
    assert!(per_day.values().any(|n| *n >= 5), "{per_day:?}");
    // Planning them left what's lined up as it was.
    assert_eq!(shop.view().devs[0].queue, ["T-3"]);

    let request = json!({ "op": "events", "from": day(-7), "to": day(7) });
    let reply = shop.reply(1, &request).await;
    assert_eq!(reply["today"], day(0));
    let calendars: Vec<wire::Calendar> =
        serde_json::from_value(reply["calendars"].clone()).unwrap();
    let went: Vec<_> = (calendars.iter())
        .map(|c| (c.name.as_str(), c.fetched > 0, c.error.is_some()))
        .collect();
    assert_eq!(
        went,
        [
            ("Work", true, false),
            ("Personal", true, false),
            ("Team", false, true)
        ]
    );
    let events: Vec<wire::Meeting> = serde_json::from_value(reply["events"].clone()).unwrap();
    let called = |title: &str| -> Vec<&wire::Meeting> {
        events.iter().filter(|event| event.title == title).collect()
    };
    assert_eq!(called("Standup").len(), 15);
    let (review, interview) = (called("Design review")[0], called("Interview, backend")[0]);
    assert!(review.start < interview.start && interview.start < review.end);
    assert_eq!(called("Release day")[0].start, day(0));
    let offsite = called("Offsite")[0];
    assert_eq!(
        (&offsite.start, &offsite.end, offsite.all_day),
        (&day(1), &day(3), true)
    );
    let train = called("Night train")[0];
    assert_eq!((&train.start[..10], &train.end[..10]), (&*day(4), &*day(5)));
    assert_eq!(called("Call with the London office").len(), 1);
    assert_eq!(called("Ben's birthday").len(), 1);
    assert_eq!(called("Busy").len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
