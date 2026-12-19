//! The desk, over a GitHub that isn't there (see `stand_in`).

use std::time::Duration;

use serde_json::json;

use super::stand_in::{self, GitHub, ago, comment};
use super::*;

async fn desk(github: &Arc<GitHub>) -> Arc<Desk> {
    let desk = github.desk(|_| {});
    desk.set_run(stand_in::reviewer(Duration::ZERO));
    assert!(desk.check().await);
    desk
}

fn pull(desk: &Desk, number: u64) -> wire::Pull {
    let view = desk.view();
    view.pulls
        .into_iter()
        .find(|p| p.number == number)
        .unwrap_or_else(|| panic!("no #{number}"))
}

async fn page(desk: &Arc<Desk>, request: Value) -> wire::PullPage {
    desk.op(&request).await.unwrap().1.unwrap()
}

/// Waits for `so`, which something running behind brings about.
async fn until(desk: &Desk, so: impl Fn(&Desk) -> bool) {
    for _ in 0..1000 {
        if so(desk) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it never came");
}

#[tokio::test]
async fn the_inbox_fills_and_what_comes_in_after_is_new() {
    let github = GitHub::new();
    stand_in::fill(&github);
    let desk = desk(&github).await;
    desk.op(&json!({ "op": "follow", "repo": "https://github.com/acme/api" }))
        .await
        .unwrap();
    assert!(desk.check().await);
    let places = |desk: &Desk| -> Vec<(u64, String)> {
        let pulls = desk.view().pulls.into_iter();
        pulls.map(|p| (p.number, p.place)).collect()
    };
    let has = |desk: &Desk, number: u64, place: &str| {
        assert!(
            places(desk).contains(&(number, place.into())),
            "{number} {place}: {:?}",
            places(desk)
        );
    };
    // Asked to review it and tagged on it; a team of theirs tagged; their own.
    has(&desk, 412, "needs");
    has(&desk, 409, "needs");
    has(&desk, 405, "watching");
    // What was open in the repository when it was followed is only there.
    has(&desk, 398, "open");
    assert!(pull(&desk, 412).requested && pull(&desk, 405).mine);
    assert_eq!(pull(&desk, 388).state, "draft");
    assert_eq!(desk.standing(), ("2 need you".into(), true));

    stand_in::arrive(&github);
    assert!(desk.check().await);
    has(&desk, 415, "new");
    has(&desk, 416, "new");
    assert_eq!(desk.standing().0, "2 need you · 2 new");
    // The list has what the user watches first, then what needs them.
    let order: Vec<String> = desk.view().pulls.into_iter().map(|p| p.place).collect();
    let mut groups = order.clone();
    groups.dedup();
    assert_eq!(groups, ["watching", "needs", "new", "open"]);

    desk.op(&json!({ "op": "mark", "id": "acme/api#409", "mark": "ignore" }))
        .await
        .unwrap();
    desk.op(&json!({ "op": "mark", "id": "#415", "mark": "watch" }))
        .await
        .unwrap();
    desk.op(&json!({ "op": "clear" })).await.unwrap();
    // Opening one isn't choosing: it still needs the user, until it's watched.
    desk.op(&json!({ "op": "seen", "id": "#412" }))
        .await
        .unwrap();
    assert_eq!(desk.standing(), ("1 needs you".into(), true));
    desk.op(&json!({ "op": "mark", "id": "#412", "mark": "watch" }))
        .await
        .unwrap();
    assert!(pull(&desk, 412).requested);
    has(&desk, 412, "watching");
    assert_eq!(desk.standing(), ("6 open".into(), false));
    has(&desk, 409, "ignored");
    has(&desk, 415, "watching");
    has(&desk, 416, "open");
    // It's all there when it's opened again.
    let again = github.desk(|_| {});
    let kept = |desk: &Desk| -> Vec<(String, String)> {
        let pulls = desk.view().pulls.into_iter();
        pulls.map(|p| (p.id, p.mark)).collect()
    };
    assert_eq!(kept(&again), kept(&desk));
    // Not followed any more, what was only there for that goes.
    desk.op(&json!({ "op": "unfollow", "repo": "acme/api" }))
        .await
        .unwrap();
    assert!(desk.check().await);
    let left: Vec<u64> = places(&desk).into_iter().map(|p| p.0).collect();
    assert!(
        !left.contains(&398) && left.contains(&412) && left.contains(&415),
        "{left:?}"
    );
}

#[tokio::test]
async fn opening_one_reads_it_and_brings_its_code_and_what_is_new_is_marked() {
    let github = GitHub::new();
    stand_in::fill(&github);
    let desk = desk(&github).await;
    let opened = page(&desk, json!({ "op": "open", "id": "acme/api#412" })).await;
    assert_eq!(opened.since, 0);
    assert!(opened.body.contains("token bucket per client"));
    assert_eq!(opened.reviewers, ["sam", "acme/core"]);
    let kinds: Vec<&str> = opened.talk.iter().map(|s| s.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["commit", "comment", "review", "thread", "thread", "comment"]
    );
    assert!(opened.talk[5].tagged() && !opened.talk[1].tagged());
    until(&desk, |desk| pull(desk, 412).code == "ready").await;
    let (id, tree, base) = desk.reviews().remove(0);
    assert_eq!(id, "acme/api#412");
    assert!(tree.join("tests/limits.rs").is_file());
    assert_eq!(base, github.git(&["rev-parse", "main"]));
    // Looked at, it only calls for the review it's still asked for.
    assert!(pull(&desk, 412).news.is_empty());

    // Someone answers, and there's a push: the page has both, and the code follows.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    github.git(&["checkout", "-q", "rate-limits"]);
    github.write("src/limit.rs", "// Rewritten\n");
    let head = github.commit("Saturate the clock");
    github.change(412, |pull| {
        pull["headRefOid"] = json!(head);
        pull["comments"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(comment("bo-k", 0, "@sam over to you"));
        pull["recent"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "commit": {
            "oid": head, "messageHeadline": "Saturate the clock", "committedDate": ago(0),
            "author": { "user": { "login": "ann-lee" } } } }));
    });
    assert!(desk.check().await);
    let news: Vec<String> = pull(&desk, 412).news.into_iter().map(|n| n.kind).collect();
    assert!(
        news.contains(&"tagged".into()) && news.contains(&"push".into()),
        "{news:?}"
    );
    let again = page(
        &desk,
        json!({ "op": "page", "id": "acme/api#412", "seen": true }),
    )
    .await;
    assert_eq!(again.head_sha, head);
    until(&desk, |desk| {
        desk.reviews().first().is_some_and(|(_, tree, _)| {
            std::fs::read_to_string(tree.join("src/limit.rs")).is_ok_and(|t| t == "// Rewritten\n")
        })
    })
    .await;
    // Opened again, it says when it was looked at last.
    let reopened = page(&desk, json!({ "op": "open", "id": "acme/api#412" })).await;
    assert!(reopened.since > 0);
    assert!(
        desk.op(&json!({ "op": "open", "id": "acme/api#1" }))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_reviewer_reviews_answers_fails_and_stops() {
    let github = GitHub::new();
    stand_in::fill(&github);
    let said = Arc::new(Mutex::new(Vec::new()));
    let heard = said.clone();
    let desk = github.desk(move |told| heard.lock().unwrap().extend(told));
    let id = "acme/api#412";
    assert!(desk.check().await);
    let ask = |op: &str, text: &str| json!({ "op": op, "id": id, "text": text });
    // Nothing to run it on yet.
    assert!(desk.op(&ask("review", "")).await.is_err());
    desk.set_run(stand_in::reviewer(Duration::ZERO));

    // Never opened: it's read and fetched for it.
    desk.op(&ask("review", "")).await.unwrap();
    assert_eq!(pull(&desk, 412).reviewer, "working");
    assert!(desk.op(&ask("ask", "Also this")).await.is_err());
    until(&desk, |desk| pull(desk, 412).reviewer == "done").await;
    let thread = page(&desk, json!({ "op": "page", "id": id })).await.thread;
    assert_eq!(thread.len(), 2);
    assert!(thread[0].user && thread[0].md == REVIEW_SAID);
    assert!(thread[1].md.contains("```openui") && thread[1].sha.len() == 40);
    let ready = said.lock().unwrap().clone();
    assert_eq!(ready, [Ok(format!("The review of {id} is ready."))]);
    let news = pull(&desk, 412).news;
    assert!(news.iter().any(|n| n.kind == "reviewed"), "{news:?}");

    desk.op(&ask("ask", "Is anything else limited?"))
        .await
        .unwrap();
    until(&desk, |desk| pull(desk, 412).reviewer == "done").await;
    desk.op(&ask("ask", "fail")).await.unwrap();
    until(&desk, |desk| pull(desk, 412).reviewer == "failed").await;
    let thread = page(&desk, json!({ "op": "page", "id": id })).await.thread;
    assert!(thread[3].md.starts_with("No: `take_token`") && thread[5].error);

    // Stopped, what was asked goes with it, and it can be asked again.
    desk.set_run(stand_in::reviewer(Duration::from_secs(60)));
    desk.op(&ask("ask", "A long one")).await.unwrap();
    until(&desk, |desk| pull(desk, 412).step == "Read the change").await;
    desk.op(&ask("stop", "")).await.unwrap();
    assert_eq!(pull(&desk, 412).reviewer, "failed");
    assert_eq!(
        page(&desk, json!({ "op": "page", "id": id }))
            .await
            .thread
            .len(),
        6
    );
    assert!(desk.op(&ask("stop", "")).await.is_err());
    desk.op(&ask("fresh", "")).await.unwrap();
    assert_eq!(pull(&desk, 412).reviewer, "");

    // A pattern audit is asked as a review is, and said to be ready by its name.
    desk.set_run(stand_in::reviewer(Duration::ZERO));
    desk.op(&ask("audit", "")).await.unwrap();
    until(&desk, |desk| pull(desk, 412).reviewer == "done").await;
    let thread = page(&desk, json!({ "op": "page", "id": id })).await.thread;
    assert!(thread[0].user && thread[0].md == AUDIT_SAID);
    let ready = said.lock().unwrap().clone();
    assert_eq!(
        ready.last(),
        Some(&Ok(format!("The pattern audit of {id} is ready.")))
    );
}

#[tokio::test]
async fn its_agent_looks_marks_follows_and_asks() {
    let github = GitHub::new();
    stand_in::fill(&github);
    let desk = desk(&github).await;
    let (list, error) = desk.call(LIST, &json!({})).await;
    assert!(
        !error && list.contains("## Needs the user") && list.contains("acme/api#412"),
        "{list}"
    );
    assert!(list.contains("ann-lee tagged the user"), "{list}");
    // When, so that it can say what came in since yesterday.
    assert!(list.contains("opened 5h ago, updated 1h ago"), "{list}");
    let (read, _) = desk.call(READ, &json!({ "id": "412" })).await;
    assert!(
        read.contains("written by others") && read.contains("now` can go backwards"),
        "{read}"
    );
    let (said, error) = desk
        .call(ASK, &json!({ "id": "412", "question": "Is it safe?" }))
        .await;
    assert!(!error && said.starts_with("No: `take_token`"), "{said}");
    let (said, error) = desk
        .call(FOLLOW, &json!({ "repository": "nobody/there" }))
        .await;
    assert!(error && said.contains("no repository"), "{said}");
    let (_, error) = desk
        .call(MARK, &json!({ "id": "412", "mark": "ignore" }))
        .await;
    assert!(!error && pull(&desk, 412).place == "ignored");
    let (_, error) = desk
        .call(MARK, &json!({ "id": "412", "mark": "approve" }))
        .await;
    assert!(error);
    // Its tools are its own, and there's none that writes to GitHub.
    let names: Vec<String> = crate::tools::definitions_for(crate::agent::Role::Prs)
        .into_iter()
        .map(|d| d.name)
        .collect();
    let shows = crate::web::ARTIFACT_TOOL;
    assert_eq!(names, [LIST, READ, MARK, FOLLOW, ASK, "ask_user", shows]);
    assert!(
        names
            .iter()
            .all(|n| is_tool(n) || n == "ask_user" || n == shows)
    );
}

#[tokio::test]
async fn when_github_is_away_the_inbox_stays_and_says_so() {
    let github = GitHub::new();
    stand_in::fill(&github);
    let desk = desk(&github).await;
    let before = desk.view().pulls;
    *github.down.lock().unwrap() = Some("GitHub can't be reached right now.".into());
    assert!(!desk.check().await);
    let view = desk.view();
    assert_eq!(view.pulls, before);
    assert_eq!(
        view.problem.as_deref(),
        Some("GitHub can't be reached right now.")
    );
    *github.down.lock().unwrap() = None;
    assert!(desk.check().await);
    assert_eq!(desk.view().problem, None);
    // Merged: it's said once, then it's with the others that are over.
    desk.op(&json!({ "op": "seen", "id": "#405" }))
        .await
        .unwrap();
    github.change(405, |pull| {
        pull["state"] = json!("MERGED");
        pull["mergedAt"] = json!(stand_in::time(crate::session::now() + 5));
    });
    assert!(desk.check().await);
    let merged = pull(&desk, 405);
    assert_eq!(
        (merged.state.as_str(), merged.place.as_str()),
        ("merged", "watching")
    );
    // Whatever was asked, all of it was a question.
    for read in github.asked.lock().unwrap().iter() {
        if let gh::Read::Query { query, .. } = read {
            assert!(gh::only_reads(query), "{query}");
        }
    }
}
