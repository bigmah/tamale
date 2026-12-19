//! A GitHub that isn't there: made-up pull requests over a real repository in a scratch
//! directory, and a reviewer that answers without a model. For the tests, and for the page
//! `fake_prs_page` serves. Nothing here runs `gh` or leaves this machine.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::reviewer::Job;
use super::{Desk, Run, Source, Step, gh};

/// What GitHub would say, for a test to change as it goes.
pub struct GitHub {
    pub dir: PathBuf,
    pub pulls: Mutex<Vec<Value>>,
    /// Everything it was asked.
    pub asked: Mutex<Vec<gh::Read>>,
    /// What it says instead, while it can't be reached.
    pub down: Mutex<Option<String>>,
}

const DAY: u64 = 86_400;

/// `at`, as GitHub writes a time.
pub fn time(at: u64) -> String {
    let (days, rest) = ((at / DAY) as i64 + 719_468, at % DAY);
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// How long before now, as GitHub writes a time.
pub fn ago(secs: u64) -> String {
    time(crate::session::now() - secs)
}

pub fn comment(who: &str, secs: u64, body: &str) -> Value {
    json!({ "author": { "login": who }, "createdAt": ago(secs), "body": body,
            "url": "https://github.com/acme/api/pull/412#issuecomment-1" })
}

impl GitHub {
    /// An empty one, with a repository that has three branches to propose.
    pub fn new() -> Arc<Self> {
        // Tests make these side by side, and two ids made in the same microsecond are one.
        static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tamale-prs-{}-{}",
            crate::session::new_id(),
            MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("acme/api.git/src")).unwrap();
        let here = Self {
            dir,
            pulls: Mutex::default(),
            asked: Mutex::default(),
            down: Mutex::default(),
        };
        here.git(&["init", "-q", "-b", "main"]);
        here.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
        here.write("src/search.rs", SEARCH);
        here.write("src/limit.rs", LIMIT);
        here.write("README.md", "# api\n\nThe public API.\n");
        here.commit("The API as it was");
        here.git(&["checkout", "-qb", "rate-limits"]);
        here.write("src/search.rs", SEARCH_LIMITED);
        here.write("src/limit.rs", LIMIT_KEYED);
        here.write("tests/limits.rs", TESTS);
        here.commit("Limit search by client");
        here.git(&["checkout", "-qb", "docs", "main"]);
        here.write(
            "README.md",
            "# api\n\nThe public API. See `docs/` for how to call it.\n",
        );
        here.commit("Point at the docs");
        here.git(&["checkout", "-q", "main"]);
        Arc::new(here)
    }

    /// Named as GitHub's address for it is, which the code is fetched by.
    pub fn repo(&self) -> PathBuf {
        self.dir.join("acme/api.git")
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.repo().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn git(&self, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(self.repo())
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    pub fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Opens a pull request from `branch`, with whatever `more` says of it.
    pub fn open(&self, number: u64, title: &str, author: &str, branch: &str, more: Value) {
        let head = self.git(&["rev-parse", branch]);
        let mut pull = json!({
            "id": format!("PR_{number}"), "number": number, "title": title,
            // Where its code is fetched from goes by this.
            "url": format!("file://{}/pull/{number}", self.dir.join("acme/api").display()),
            "state": "OPEN", "isDraft": false,
            "createdAt": ago(2 * DAY), "updatedAt": ago(3600),
            "repository": { "nameWithOwner": "acme/api" }, "author": { "login": author },
            "baseRefName": "main", "headRefName": branch,
            "baseRefOid": self.git(&["rev-parse", "main"]), "headRefOid": head,
            "additions": 41, "deletions": 6, "changedFiles": 3, "reviewDecision": null,
            "labels": { "nodes": [] },
            "commits": { "totalCount": 1, "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS" } } }] },
            // For the stand-in alone: which of the lists it's in.
            "in": ["repo"],
            "body": "", "comments": { "nodes": [] }, "reviews": { "nodes": [] },
            "reviewThreads": { "nodes": [] }, "reviewRequests": { "nodes": [] },
            "recent": { "nodes": [{ "commit": { "oid": head, "messageHeadline": title,
                "committedDate": ago(DAY), "author": { "name": author, "user": { "login": author } } } }] },
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            pull[key] = value.clone();
        }
        self.pulls.lock().unwrap().push(pull);
    }

    /// Changes pull request `number`, as something that happened just now.
    pub fn change(&self, number: u64, with: impl FnOnce(&mut Value)) {
        let mut pulls = self.pulls.lock().unwrap();
        let pull = pulls.iter_mut().find(|p| p["number"] == number).unwrap();
        with(pull);
        let before = pull["updatedAt"].as_str().unwrap().to_string();
        let now = ago(0);
        // Two changes in one second are two still.
        pull["updatedAt"] = json!(match now == before {
            true => time(crate::session::now() + 1),
            false => now,
        });
    }

    fn answer(&self, read: gh::Read) -> Result<Value, String> {
        // Whatever's asked has to be something that could be asked of GitHub.
        read.command()?;
        self.asked.lock().unwrap().push(read.clone());
        if let Some(why) = &*self.down.lock().unwrap() {
            return Err(why.clone());
        }
        let pulls = self.pulls.lock().unwrap().clone();
        let within = |list: &str| -> Value {
            let nodes: Vec<&Value> = pulls
                .iter()
                .filter(|p| p["state"] == "OPEN")
                .filter(|p| p["in"].as_array().unwrap().iter().any(|i| i == list))
                .collect();
            json!({ "nodes": nodes })
        };
        Ok(match read {
            gh::Read::Teams => json!(["acme/core"]),
            gh::Read::MergeBase { base, head, .. } => {
                json!(self.git(&["merge-base", &base, &head]))
            }
            gh::Read::Query { query, variables } if query.starts_with("query Find") => {
                let mut data = json!({ "viewer": { "login": "sam" } });
                for list in ["requested", "mentioned", "mine", "involved"] {
                    data[list] = within(list);
                }
                for i in 0.. {
                    let Some(owner) = variables[format!("o{i}")].as_str() else {
                        break;
                    };
                    let name = variables[format!("n{i}")].as_str().unwrap();
                    data[format!("r{i}")] = json!({
                        "nameWithOwner": format!("{owner}/{name}"), "pullRequests": within("repo"),
                    });
                }
                data
            }
            gh::Read::Query { query, variables } if query.starts_with("query One") => {
                let pull = pulls.iter().find(|p| p["number"] == variables["number"]);
                json!({ "repository": { "pullRequest": pull } })
            }
            gh::Read::Query { query, variables } if query.starts_with("query Repo") => {
                match variables["owner"] == "acme" {
                    true => {
                        json!({ "repository": { "nameWithOwner": format!("acme/{}", variables["name"].as_str().unwrap()) } })
                    }
                    false => json!({ "repository": null }),
                }
            }
            gh::Read::Query { variables, .. } => {
                let ids = variables["ids"].as_array().unwrap();
                let nodes: Vec<Option<&Value>> = ids
                    .iter()
                    .map(|id| pulls.iter().find(|p| p["id"] == *id))
                    .collect();
                json!({ "nodes": nodes })
            }
        })
    }

    pub fn source(self: &Arc<Self>) -> Source {
        let here = self.clone();
        Box::new(move |read| {
            let said = here.answer(read);
            Box::pin(async move { said })
        })
    }

    /// A desk over it, kept in a directory of its own.
    pub fn desk(
        self: &Arc<Self>,
        notify: impl Fn(Option<Result<String, String>>) + Send + Sync + 'static,
    ) -> Arc<Desk> {
        Desk::at(self.dir.join("prs"), self.source(), notify).unwrap()
    }
}

impl Drop for GitHub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A reviewer that takes `pace` for each step and then says what one might.
pub fn reviewer(pace: Duration) -> Run {
    Arc::new(move |job: Job, step: Step| {
        Box::pin(async move {
            for said in [
                "Read the change",
                "Find who calls take_token",
                "Check the tests for the clock",
            ] {
                step(said.into());
                tokio::time::sleep(pace).await;
            }
            match job.prompt {
                p if p.contains("fail") && !p.contains("risks, worst first") => {
                    Err("The model is overloaded. Try again in a moment.".into())
                }
                p if p.contains("risks, worst first") => Ok(REVIEW.into()),
                _ => Ok(
                    "No: `take_token` is only called from `search` (`src/search.rs:9`). \
                         `health` goes around it, as it did before."
                        .into(),
                ),
            }
        })
    })
}

/// The inbox the page is looked at with: something in every place it has.
pub fn fill(github: &GitHub) {
    github.open(
        412,
        "Rate limits on search, by client",
        "ann-lee",
        "rate-limits",
        json!({
            "in": ["requested", "involved", "repo"], "createdAt": ago(5 * 3600), "reviewDecision": "REVIEW_REQUIRED",
            "labels": { "nodes": [{ "name": "api" }, { "name": "needs review" }] },
            "reviewRequests": { "nodes": [{ "requestedReviewer": { "login": "sam" } }, { "requestedReviewer": { "slug": "core", "organization": { "login": "acme" } } }] },
            "body": BODY,
            "comments": { "nodes": [
                comment("bo-k", 4 * 3600, "Nice. Does this survive a restart, or does every client get a fresh bucket when we deploy?"),
                comment("ann-lee", 1500, "Fresh buckets, on purpose: a shared store is [the next step](https://github.com/acme/api/issues/398).\n\n@sam can you check the key? I went with the client id, but some clients share one."),
            ] },
            "reviews": { "nodes": [{ "author": { "login": "bo-k" }, "state": "CHANGES_REQUESTED", "submittedAt": ago(3 * 3600),
                "body": "The limiter itself looks right. One thing about the clock, inline.", "url": "https://github.com/acme/api/pull/412#pullrequestreview-1" }] },
            "reviewThreads": { "nodes": [
                { "isResolved": false, "path": "src/limit.rs", "line": 24, "comments": { "nodes": [
                    comment("bo-k", 3 * 3600, "`now` can go backwards here on some VMs, and this subtraction would panic."),
                    comment("ann-lee", 2 * 3600, "Good catch, I'll use `saturating_duration_since`.") ] } },
                { "isResolved": true, "path": "src/search.rs", "line": 9, "comments": { "nodes": [
                    comment("bo-k", 3 * 3600, "Could this be a middleware?") ] } } ] },
        }),
    );
    github.open(
        409,
        "Point the README at the docs",
        "cy",
        "docs",
        json!({ "in": ["involved", "repo"], "additions": 1, "deletions": 1, "changedFiles": 1,
                "comments": { "nodes": [comment("cy", 7200, "cc @acme/core, only docs.")] },
                "body": "Short, and only docs." }),
    );
    github.open(
        405,
        "Export: stream rows instead of buffering them all",
        "sam",
        "rate-limits",
        json!({ "in": ["mine", "involved", "repo"], "reviewDecision": "APPROVED",
                "commits": { "totalCount": 4, "nodes": [{ "commit": { "statusCheckRollup": { "state": "FAILURE" } } }] },
                "body": "Buffers nothing now.",
                "reviews": { "nodes": [{ "author": { "login": "ann-lee" }, "state": "APPROVED", "submittedAt": ago(60), "body": "Ship it 🚀", "url": "https://x" }] } }),
    );
    github.open(
        398,
        "Bump tokio from 1.48.0 to 1.49.0",
        "renovate",
        "docs",
        json!({ "labels": { "nodes": [{ "name": "dependencies" }] } }),
    );
    github.open(388, "WIP: move `auth` to its own crate", "dee", "docs", json!({ "isDraft": true, "commits": { "totalCount": 12, "nodes": [{ "commit": { "statusCheckRollup": { "state": "PENDING" } } }] } }));
}

/// And what comes in once it's been looked at.
pub fn arrive(github: &GitHub) {
    github.open(
        415,
        "Cache avatars at the edge",
        "eli",
        "docs",
        json!({ "createdAt": ago(40), "updatedAt": ago(40), "body": "Saves about 40% of our egress." }),
    );
    github.open(
        416,
        "Fix the flaky login test",
        "dee",
        "docs",
        json!({ "createdAt": ago(20), "updatedAt": ago(20) }),
    );
}

const BODY: &str = "## Why\n\nOne client can take search down for everyone: last Tuesday a \
script sent 4,000 requests in a minute.\n\n## What\n\n- [x] A token bucket per client, 20 a \
second with a burst of 40\n- [x] `429` with `Retry-After`\n- [ ] A shared store for the \
buckets (#398)\n\n| Route | Before | After |\n| --- | --- | --- |\n| `/search` | no limit | \
20/s |\n| `/health` | no limit | no limit |\n\n> [!NOTE]\n> Buckets are kept in memory, so \
each instance has its own.\n\n<details><summary>How I tested it</summary>\n\n`cargo test \
limits`, and a load test against staging.\n\n</details>\n";

const SEARCH: &str = "use crate::db::Db;\n\npub struct Request {\n    pub client: String,\n    pub query: String,\n}\n\npub fn search(db: &Db, request: &Request) -> Response {\n    Response::ok(db.find(&request.query))\n}\n\npub fn health() -> Response {\n    Response::ok(\"fine\")\n}\n";
const SEARCH_LIMITED: &str = "use crate::db::Db;\nuse crate::limit::Limiter;\n\npub struct Request {\n    pub client: String,\n    pub query: String,\n}\n\npub fn search(db: &Db, limits: &Limiter, request: &Request) -> Response {\n    if let Err(wait) = limits.take_token(&request.client) {\n        return Response::too_many(wait);\n    }\n    Response::ok(db.find(&request.query))\n}\n\npub fn health() -> Response {\n    Response::ok(\"fine\")\n}\n";
const LIMIT: &str = "use std::time::Instant;\n\n/// A token bucket.\npub struct Bucket {\n    tokens: f64,\n    last: Instant,\n}\n";
const LIMIT_KEYED: &str = "use std::collections::HashMap;\nuse std::sync::Mutex;\nuse std::time::{Duration, Instant};\n\nconst RATE: f64 = 20.0;\nconst BURST: f64 = 40.0;\n\n/// A token bucket.\npub struct Bucket {\n    tokens: f64,\n    last: Instant,\n}\n\n/// A bucket for each client.\n#[derive(Default)]\npub struct Limiter(Mutex<HashMap<String, Bucket>>);\n\nimpl Limiter {\n    /// Takes a token for `client`, or says how long until there is one.\n    pub fn take_token(&self, client: &str) -> Result<(), Duration> {\n        let now = Instant::now();\n        let mut all = self.0.lock().unwrap();\n        let b = all.entry(client.into()).or_insert(Bucket { tokens: BURST, last: now });\n        b.tokens = (b.tokens + (now - b.last).as_secs_f64() * RATE).min(BURST);\n        b.last = now;\n        if b.tokens < 1.0 {\n            return Err(Duration::from_secs_f64((1.0 - b.tokens) / RATE));\n        }\n        b.tokens -= 1.0;\n        Ok(())\n    }\n}\n";
const TESTS: &str = "#[test]\nfn a_client_past_its_burst_waits() {\n    let limits = Limiter::default();\n    for _ in 0..40 {\n        assert!(limits.take_token(\"a\").is_ok());\n    }\n    assert!(limits.take_token(\"a\").is_err());\n    assert!(limits.take_token(\"b\").is_ok());\n}\n";

const REVIEW: &str = r#"Search gets a token bucket per client, and the limiter itself is right. I'd ask one question before merging: the map of buckets never shrinks, and its key comes from the request.

```openui
title = "Review: rate limits on search, by client"
root = Card([header, facts, what, risks, r1, r2, tests, tcov, look, lookList, comments, c1])
header = CardHeader("Right idea, one thing to settle: buckets are never dropped", "`acme/api#412` · 3 files")
facts = Grid([Metric("2", "Risks", null, "warning"), Metric("1", "Open thread"), Metric("3", "Files")])
what = Markdown("**Before**, `/search` ran every request. **Now** each client has a bucket of 40 that refills at 20 a second; past it, a `429` says how long to wait. `/health` isn't limited.")
risks = SectionHeader("Risks, worst first")
r1 = Callout("warning", "Memory grows with every client id ever seen", "`src/limit.rs:24` adds a bucket for any `client` and nothing removes one. The id comes from the request, so a script that makes them up fills the map, and gets a fresh burst each time.")
r2 = Callout("info", "The clock thread isn't answered by this commit", "`src/limit.rs:25` still subtracts two `Instant`s. The author said they'd use `saturating_duration_since`; this commit doesn't.")
tests = SectionHeader("What the tests cover")
tcov = Table([Col("Case"), Col("Covered")], [["A client past its burst", "Yes"], ["Two clients don't share", "Yes"], ["Tokens come back with time", "No"], ["`Retry-After` in the response", "No"]])
look = SectionHeader("Look here yourself")
lookList = Markdown("1. `src/limit.rs:24`: what makes a client, and who can make one up\n2. `src/search.rs:11`: the limit runs before the query, as it should")
comments = SectionHeader("A comment you could leave")
c1 = CodeBlock("markdown", "`src/limit.rs:24`\n\nNothing drops a bucket once it's here, and the key is whatever the request says. Could we cap the map, or drop buckets that are full again?")
```
"#;
