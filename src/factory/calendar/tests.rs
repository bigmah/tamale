//! The calendars of a factory, asked as its page asks, over feeds on a server here.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use futures::future::BoxFuture;
use tokio::sync::{Barrier, Notify};

use super::*;
use crate::config::HubSettings;
use crate::factory::Shop;

/// What nobody may be told: the part of an address that lets one read the calendar.
const SECRET: &str = "private-9f2c41d8";

type Answer = Arc<dyn Fn() -> BoxFuture<'static, Response> + Send + Sync>;

/// A request a server had: its method, its path and its `Referer`.
type Asked = (String, String, Option<String>);

/// A server of feeds, which remembers what it was asked.
#[derive(Clone, Default)]
struct Site {
    at: String,
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Site {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Self {
            at: format!("http://{}", listener.local_addr().unwrap()),
            ..Self::default()
        };
        async fn answer(State(site): State<Site>, request: Request) -> Response {
            let path = request.uri().path().to_string();
            let referer = request.headers().get("referer");
            site.asked.lock().unwrap().push((
                request.method().to_string(),
                path.clone(),
                referer.map(|from| from.to_str().unwrap().to_string()),
            ));
            let answer = site.answers.lock().unwrap().get(&path).cloned();
            match answer {
                Some(answer) => answer().await,
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
        let app = axum::Router::new()
            .fallback(answer)
            .with_state(site.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        site
    }

    /// The secret address of the feed called `name`.
    fn url(&self, name: &str) -> String {
        format!("{}{}", self.at, Self::path(name))
    }

    fn path(name: &str) -> String {
        format!("/ical/{name}/{SECRET}/basic.ics")
    }

    /// The feed called `name` answers `answer` from now on.
    fn says(&self, name: &str, answer: impl Fn() -> Response + Send + Sync + 'static) {
        let answer = Arc::new(answer);
        self.does(name, move || {
            let answer = answer.clone();
            Box::pin(async move { answer() })
        });
    }

    fn does(
        &self,
        name: &str,
        answer: impl Fn() -> BoxFuture<'static, Response> + Send + Sync + 'static,
    ) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(Self::path(name), Arc::new(answer));
    }

    /// How often the feed called `name` was asked for.
    fn times(&self, name: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        let path = Self::path(name);
        asked.iter().filter(|(_, at, _)| *at == path).count()
    }
}

/// A feed of one meeting on 2026-12-21, at 09:00 wherever one is.
fn meeting(title: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:{title}\r\nDTSTART:20261221T090000\r\n\
         DTEND:20261221T093000\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// A factory with a board of its own, and everything it said of itself.
struct Bench {
    shop: Arc<Shop>,
    said: Arc<Mutex<Vec<String>>>,
    dir: PathBuf,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn bench() -> Bench {
    // An id is the time, which two tests may start at.
    static BENCHES: AtomicUsize = AtomicUsize::new(0);
    let n = BENCHES.fetch_add(1, Ordering::Relaxed);
    let dir = format!("tamale-calendars-{}-{n}", crate::session::new_id());
    let dir = std::env::temp_dir().join(dir);
    let said = Arc::new(Mutex::new(Vec::new()));
    let heard = said.clone();
    let shop = Shop::at(
        dir.join("board.json"),
        HubSettings::default(),
        move |said| {
            if let Some(Ok(said) | Err(said)) = said {
                heard.lock().unwrap().push(said);
            }
        },
    )
    .unwrap();
    Bench { shop, said, dir }
}

impl Bench {
    /// Asks as the page does. Whatever comes back, the secret isn't in it.
    async fn ask(&self, request: Value) -> Value {
        let reply = self.shop.reply(7, &request).await;
        assert!(!reply.to_string().contains(SECRET), "{reply}");
        assert_eq!(
            (&reply["t"], &reply["seq"]),
            (&json!("factory_op"), &json!(7))
        );
        // Either it was done and says so, or it says why not.
        let ok = reply["ok"].as_bool().unwrap();
        assert_eq!(reply["message"].is_string(), ok, "{reply}");
        assert_eq!(reply["error"].is_string(), !ok, "{reply}");
        reply
    }

    async fn add(&self, name: &str, url: &str) -> Value {
        self.ask(json!({ "op": "add_calendar", "name": name, "url": url }))
            .await
    }

    /// The titles of what's on on 2026-12-21, and the calendars.
    async fn look(&self, refresh: bool) -> (Vec<String>, Vec<wire::Calendar>) {
        let day = "2026-12-21";
        let reply = self
            .ask(json!({ "op": "events", "from": day, "to": day, "refresh": refresh }))
            .await;
        assert_eq!(reply["ok"], true, "{reply}");
        let events: Vec<wire::Meeting> = serde_json::from_value(reply["events"].clone()).unwrap();
        (
            events.into_iter().map(|event| event.title).collect(),
            serde_json::from_value(reply["calendars"].clone()).unwrap(),
        )
    }

    fn file(&self) -> PathBuf {
        self.dir.join("calendars.json")
    }

    /// Another factory over the same files, as if this one had been started again.
    fn again(&self) -> Bench {
        let path = self.dir.join("board.json");
        Bench {
            shop: Shop::at(path, HubSettings::default(), |_| {}).unwrap(),
            said: Arc::default(),
            // Gone with the first.
            dir: self.dir.join("nothing"),
        }
    }

    /// As if every feed had last been tried `seconds` ago.
    fn passed(&self, seconds: u64) {
        for calendar in self.shop.calendars.all().unwrap() {
            calendar.feed.seen.lock().unwrap().tried -= seconds;
        }
    }
}

#[tokio::test]
async fn calendars_are_added_listed_and_removed_and_their_address_is_never_told() {
    let site = Site::start().await;
    site.says("work", || meeting("Standup").into_response());
    let bench = bench();
    let none = bench.ask(json!({ "op": "calendars" })).await;
    assert_eq!(none["calendars"], json!([]));
    assert!(!bench.file().exists(), "asking writes nothing");

    let before = crate::session::now();
    let added = bench.add(" Work ", &site.url("work")).await;
    assert_eq!(added["message"], "Added “Work”.");
    let work = &added["calendars"][0];
    assert_eq!(
        (&work["id"], &work["name"], &work["host"]),
        (&json!(1), &json!("Work"), &json!("127.0.0.1"))
    );
    assert!(work["fetched"].as_u64().unwrap() >= before);
    assert!(work.get("error").is_none(), "{work}");
    // One that can't be read yet is there all the same, and says why.
    let added = bench.add("Personal", &site.url("personal")).await;
    let why = "The server answered 404: the address may have been reset.";
    assert_eq!(
        added["message"],
        format!("Added “Personal”, but couldn't read it yet. {why}")
    );
    assert_eq!(
        added["calendars"][1],
        json!({ "id": 2, "name": "Personal", "host": "127.0.0.1", "fetched": 0, "error": why })
    );

    // The same again isn't: not the name however it's written, nor the address.
    let url = site.url("third");
    for (name, url, why) in [
        ("WORK", url.as_str(), "a calendar called “Work” already"),
        (" \n ", &url, "needs a name"),
        ("Third", &format!("{}#x", site.url("work")), "there already"),
        ("Third", "ftp://127.0.0.1/a.ics", "starts with https://"),
        ("Third", "file:///etc/passwd", "starts with https://"),
        ("Third", "127.0.0.1/a.ics", "starts with https://"),
        ("Third", "", "starts with https://"),
    ] {
        let refused = bench.add(name, url).await;
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains(why), "{name} {url}: {error}");
    }

    // They're kept in a file of their own, for this user's eyes only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&bench.file()), 0o600);
        assert_eq!(mode(&bench.dir), 0o700);
    }
    assert!(!bench.file().with_extension("json.tmp").exists());
    let kept = std::fs::read_to_string(bench.file()).unwrap();
    assert!(kept.contains(&site.url("work")), "{kept}");
    // And nowhere else: not on the board, in what's shown of it, or in what's said.
    bench
        .shop
        .write_ticket(&json!({ "title": "Rate limits", "day": "2026-12-21" }))
        .unwrap();
    let board = std::fs::read_to_string(bench.dir.join("board.json")).unwrap();
    let view = serde_json::to_string(&bench.shop.view()).unwrap();
    for told in [&board, &view, &format!("{:?}", bench.shop.view())] {
        assert!(!told.contains(SECRET) && !told.contains("127.0.0.1"));
    }
    assert!(bench.said.lock().unwrap().is_empty());

    // Started again, the factory has them, and none of what they said.
    let again = bench.again();
    let listed = again.ask(json!({ "op": "calendars" })).await;
    assert_eq!(listed["message"], "2 calendars.");
    assert_eq!(listed["calendars"][0]["name"], "Work");
    assert_eq!(listed["calendars"][0]["fetched"], 0);
    // A number isn't given again once its calendar is gone.
    let removed = again
        .ask(json!({ "op": "remove_calendar", "calendar": 2 }))
        .await;
    assert_eq!(removed["message"], "Removed “Personal”.");
    assert_eq!(removed["calendars"].as_array().unwrap().len(), 1);
    let gone = again
        .ask(json!({ "op": "remove_calendar", "calendar": 2 }))
        .await;
    assert_eq!(gone["ok"], false);
    let added = again.add("Personal", &site.url("personal")).await;
    assert_eq!(added["calendars"][1]["id"], 3);
}

#[test]
fn an_address_is_read_as_calendar_apps_write_it() {
    let read = |typed: &str| Address::read(typed).map(String::from);
    for (typed, url) in [
        (" https://a.example/x.ics ", "https://a.example/x.ics"),
        ("http://a.example/x.ics", "http://a.example/x.ics"),
        (
            "webcal://a.example/x.ics?k=1",
            "https://a.example/x.ics?k=1",
        ),
        ("WebCal://a.example/x.ics", "https://a.example/x.ics"),
        ("https://a.example/x.ics#top", "https://a.example/x.ics"),
    ] {
        assert_eq!(read(typed).unwrap(), url);
    }
    for typed in ["webcal://", "https://", "webcals://a.example/x", "é"] {
        assert!(read(typed).is_err(), "{typed}");
    }
    // Who signs in with the address isn't part of its host.
    let address = Address::read("https://me:secret@a.example:8443/x.ics").unwrap();
    assert_eq!(address.host(), "a.example");
}

#[tokio::test]
async fn the_page_gets_the_meetings_of_its_days_in_order() {
    let site = Site::start().await;
    let events = |events: &[&str]| {
        let mut text = String::from("BEGIN:VCALENDAR\r\n");
        for (n, event) in events.iter().enumerate() {
            text.push_str(&format!(
                "BEGIN:VEVENT\r\nUID:{n}\r\n{event}\r\nEND:VEVENT\r\n"
            ));
        }
        text + "END:VCALENDAR\r\n"
    };
    let work = events(&[
        "DTSTART:20261222T100000\r\nDTEND:20261222T110000\r\nSUMMARY:Planning",
        "DTSTART:20261221T170000Z\r\nDTEND:20261221T173000Z\r\nSUMMARY:Call",
        "DTSTART:20261228T100000\r\nSUMMARY:Next week",
    ]);
    let home = events(&[
        "DTSTART:20261222T080000\r\nDTEND:20261222T083000\r\nSUMMARY:Dentist",
        "DTSTART;VALUE=DATE:20261222\r\nDTEND;VALUE=DATE:20261225\r\nSUMMARY:Family here",
    ]);
    site.says("work", move || work.clone().into_response());
    site.says("home", move || home.clone().into_response());
    let bench = bench();
    bench.add("Work", &site.url("work")).await;
    bench.add("Home", &site.url("home")).await;
    let reply = bench
        .ask(json!({ "op": "events", "from": "2026-12-21", "to": "2026-12-27", "refresh": false }))
        .await;
    assert_eq!(reply["message"], "4 meetings.");
    assert_eq!(reply["today"], today().to_string());
    assert_eq!(reply["calendars"].as_array().unwrap().len(), 2);
    // Five in the afternoon in UTC is some time on or around the 21st here.
    let call = chrono::DateTime::parse_from_rfc3339("2026-12-21T17:00:00Z").unwrap();
    let here = |minutes: i64| {
        let at = call + chrono::TimeDelta::minutes(minutes);
        let at = at.with_timezone(&chrono::Local);
        at.format("%Y-%m-%dT%H:%M").to_string()
    };
    let mut events = reply["events"].as_array().unwrap().clone();
    let at = events.iter().position(|event| event["title"] == "Call");
    assert_eq!(
        events.remove(at.unwrap()),
        json!({ "calendar": "Work", "title": "Call", "start": here(0), "end": here(30),
                "all_day": false })
    );
    assert_eq!(
        events,
        [
            json!({ "calendar": "Home", "title": "Family here", "start": "2026-12-22",
                    "end": "2026-12-24", "all_day": true }),
            json!({ "calendar": "Home", "title": "Dentist", "start": "2026-12-22T08:00",
                    "end": "2026-12-22T08:30", "all_day": false }),
            json!({ "calendar": "Work", "title": "Planning", "start": "2026-12-22T10:00",
                    "end": "2026-12-22T11:00", "all_day": false }),
        ]
    );
    // Two months at most, forwards, of days there are.
    for (from, to, why) in [
        ("2026-12-01", "2027-01-31", ""),
        ("2026-12-01", "2027-02-01", "63 days"),
        ("2026-12-02", "2026-12-01", "before"),
        ("2026-02-30", "2026-03-01", "isn't a day"),
        ("2026-12-01", "", "isn't a day"),
    ] {
        let reply = bench
            .ask(json!({ "op": "events", "from": from, "to": to }))
            .await;
        let error = reply["error"].as_str().unwrap_or("");
        assert_eq!(error.is_empty(), why.is_empty(), "{from} {to}: {error}");
        assert!(error.contains(why), "{from} {to}: {error}");
    }
}

#[tokio::test]
async fn a_feed_that_fails_says_why_and_keeps_what_it_said() {
    let (site, elsewhere) = (Site::start().await, Site::start().await);
    elsewhere.says("work", || meeting("Moved").into_response());
    let bench = bench();
    site.says("work", || meeting("Standup").into_response());
    site.says("other", || meeting("Lunch").into_response());
    bench.add("Work", &site.url("work")).await;
    bench.add("Other", &site.url("other")).await;
    let (_, calendars) = bench.look(false).await;
    let fetched = calendars[0].fetched;
    assert!(fetched > 0);

    let to =
        |place: String| move || (StatusCode::FOUND, [("location", place.clone())]).into_response();
    let packed = {
        use std::io::Write;
        let mut packer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packer.write_all(b"BEGIN:VCALENDAR\r\n").unwrap();
        for _ in 0..=MAX_BYTES / 1024 {
            packer.write_all(&[b' '; 1024]).unwrap();
        }
        Bytes::from(packer.finish().unwrap())
    };
    assert!(packed.len() < MAX_BYTES / 50);
    let page = "<html>Sign in to see the calendar</html>";
    type Failure = Box<dyn Fn() -> Response + Send + Sync>;
    let failures: Vec<(Failure, &str)> = vec![
        (Box::new(|| StatusCode::NOT_FOUND.into_response()), "404"),
        (Box::new(|| StatusCode::FORBIDDEN.into_response()), "403"),
        (
            Box::new(|| StatusCode::BAD_GATEWAY.into_response()),
            "may answer later",
        ),
        (Box::new(move || page.into_response()), "isn't a calendar"),
        (
            Box::new(|| {
                let chunk = Bytes::from(vec![b'x'; 1024 * 1024]);
                let chunks = (0..40).map(move |_| Ok::<_, std::io::Error>(chunk.clone()));
                Body::from_stream(futures::stream::iter(chunks)).into_response()
            }),
            "bigger than 20 MB",
        ),
        (
            Box::new(move || ([("content-encoding", "gzip")], packed.clone()).into_response()),
            "bigger than 20 MB",
        ),
        (
            Box::new(|| {
                let chunks = [
                    Ok(Bytes::from("BEGIN:VCALENDAR\r\n")),
                    Err(std::io::Error::other("gone")),
                ];
                Body::from_stream(futures::stream::iter(chunks)).into_response()
            }),
            "broke off",
        ),
        // Round and round, to no web page, to no server, and to one that hasn't got it.
        (Box::new(to(site.url("work"))), "can't be followed"),
        (
            Box::new(to(format!("file:///{SECRET}.ics"))),
            "can't be followed",
        ),
        (
            Box::new(to(format!("ftp://127.0.0.1/{SECRET}.ics"))),
            "can't be followed",
        ),
        (
            Box::new(to(format!("http://127.0.0.1:1/{SECRET}"))),
            "Couldn't connect",
        ),
        (Box::new(to(elsewhere.url("nothing"))), "404"),
    ];
    for (answer, why) in failures {
        site.says("work", answer);
        let (events, calendars) = bench.look(true).await;
        let error = calendars[0].error.clone().unwrap_or_default();
        assert!(error.contains(why), "{why}: {error}");
        for told in [SECRET, "http", "ics:", "127.0.0.1"] {
            assert!(!error.contains(told), "{error}");
        }
        // What it said before still shows, from when it did; and the other is as it was.
        assert_eq!(events, ["Lunch", "Standup"], "{why}");
        assert_eq!(calendars[0].fetched, fetched);
        assert_eq!(calendars[1].error, None);
    }
    // One that's redirected to where the calendar is now is followed there.
    site.says("work", to(elsewhere.url("work")));
    let (events, calendars) = bench.look(true).await;
    assert_eq!(
        (events, &calendars[0].error),
        (vec!["Lunch".into(), "Moved".into()], &None)
    );

    // Whatever happened, the servers were only read from, and the one it was sent on to
    // wasn't told from where.
    let asked = [&site, &elsewhere].map(|site| site.asked.lock().unwrap().clone());
    assert!(asked[1].len() >= 2);
    for (method, path, referer) in asked.concat() {
        assert_eq!((method.as_str(), referer), ("GET", None), "{path}");
    }
    assert!(bench.said.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_server_that_isnt_there_or_takes_too_long_is_an_error_of_its_calendar() {
    let site = Site::start().await;
    let bench = bench();
    let quick = client(Duration::from_millis(300)).unwrap();
    assert!(bench.shop.calendars.http.set(quick).is_ok());
    site.does("slow", || Box::pin(std::future::pending()));
    // It begins, and never ends.
    site.says("stuck", || {
        let begun = futures::stream::iter([Ok::<_, std::io::Error>("BEGIN:VCALENDAR\r\n")]);
        Body::from_stream(begun.chain(futures::stream::pending())).into_response()
    });
    for (name, url, why) in [
        ("Slow", site.url("slow"), "took more than 15 seconds"),
        ("Stuck", site.url("stuck"), "took more than 15 seconds"),
        (
            "Nobody",
            format!("http://127.0.0.1:1/{SECRET}"),
            "Couldn't connect",
        ),
    ] {
        let added = bench.add(name, &url).await;
        let calendars = added["calendars"].as_array().unwrap();
        let error = calendars.last().unwrap()["error"].as_str().unwrap();
        assert!(error.contains(why), "{name}: {error}");
        assert!(!error.contains("127.0.0.1"), "{error}");
    }
}

#[tokio::test]
async fn a_feed_is_asked_again_after_a_quarter_of_an_hour_or_when_its_refreshed() {
    let site = Site::start().await;
    site.says("work", || meeting("Standup").into_response());
    let bench = bench();
    bench.add("Work", &site.url("work")).await;
    bench.add("Gone", &site.url("gone")).await;
    let times = || (site.times("work"), site.times("gone"));
    assert_eq!(times(), (1, 1));
    // Nobody asks for what's on: nothing is fetched.
    bench.ask(json!({ "op": "calendars" })).await;
    bench.look(false).await;
    bench.passed(FRESH - 5);
    bench.look(false).await;
    assert_eq!(times(), (1, 1), "neither, nor the one that failed");
    bench.passed(10);
    site.says("work", || meeting("Planning").into_response());
    assert_eq!(bench.look(false).await.0, ["Planning"]);
    bench.look(false).await;
    assert_eq!(times(), (2, 2));
    bench.look(true).await;
    assert_eq!(times(), (3, 3));
    // Two at once ask for it once between them, refreshing or not.
    for refresh in [true, false] {
        bench.passed(FRESH);
        let before = site.times("work");
        let looks = tokio::join!(
            bench.look(refresh),
            bench.look(refresh),
            bench.look(refresh)
        );
        assert_eq!(looks.0.0, ["Planning"]);
        assert_eq!(looks.2.0, ["Planning"]);
        assert_eq!(site.times("work"), before + 1, "refresh: {refresh}");
    }
}

#[tokio::test]
async fn feeds_are_fetched_side_by_side_and_the_board_goes_on_meanwhile() {
    let site = Site::start().await;
    let bench = bench();
    for name in ["one", "two"] {
        site.says(name, || meeting("Standup").into_response());
        bench.add(name, &site.url(name)).await;
    }
    // Neither answers before both were asked and the board was written to.
    let (both, release) = (Arc::new(Barrier::new(3)), Arc::new(Notify::new()));
    for name in ["one", "two"] {
        let (both, release) = (both.clone(), release.clone());
        site.does(name, move || {
            let (both, release) = (both.clone(), release.clone());
            Box::pin(async move {
                let released = release.notified();
                both.wait().await;
                released.await;
                meeting("Planning").into_response()
            })
        });
    }
    let work = async {
        both.wait().await;
        let saved = bench
            .ask(json!({ "op": "save", "title": "Rate limits", "day": "2026-12-21" }))
            .await;
        assert_eq!(saved["message"], "T-1 “Rate limits” is in backlog.");
        // Nor do the calendars wait, those that need no feed.
        let listed = bench.ask(json!({ "op": "calendars" })).await;
        assert_eq!(listed["calendars"].as_array().unwrap().len(), 2);
        release.notify_waiters();
    };
    let (events, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(bench.look(true), work)
    })
    .await
    .expect("one waited for the other");
    assert_eq!(events.0, ["Planning", "Planning"]);
}

#[tokio::test]
async fn a_file_that_doesnt_read_is_left_as_it_is_and_nothing_of_it_is_told() {
    let site = Site::start().await;
    site.says("work", || meeting("Standup").into_response());
    let bench = bench();
    bench.add("Work", &site.url("work")).await;
    let good = std::fs::read_to_string(bench.file()).unwrap();
    // What a parser would say of the first of these quotes the address.
    let wrong_place = format!(r#"{{ "calendars": [{{ "id": "{}" }}] }}"#, site.url("work"));
    let no_address = good.replace("http://", "gopher://");
    for broken in [wrong_place.as_str(), &no_address, "{", ""] {
        std::fs::write(bench.file(), broken).unwrap();
        let again = bench.again();
        for request in [
            json!({ "op": "calendars" }),
            json!({ "op": "add_calendar", "name": "Home", "url": site.url("home") }),
            json!({ "op": "remove_calendar", "calendar": 1 }),
            json!({ "op": "events", "from": "2026-12-21", "to": "2026-12-21" }),
        ] {
            let reply = again.ask(request).await;
            let error = reply["error"].as_str().unwrap();
            assert!(error.contains("calendars.json, doesn't read"), "{error}");
        }
        assert_eq!(std::fs::read_to_string(bench.file()).unwrap(), broken);
        // The board is none the worse, and mended it goes on without a new start.
        assert!(again.shop.write_ticket(&json!({ "title": "x" })).is_ok());
        std::fs::write(bench.file(), &good).unwrap();
        assert_eq!(again.look(false).await.0, ["Standup"]);
    }
}

#[tokio::test]
async fn the_calendars_are_the_pages_alone() {
    let bench = bench();
    for op in ["calendars", "add_calendar", "remove_calendar", "events"] {
        // Not another session's, nor `tamale tickets`', nor the agent's.
        assert!(bench.shop.ticket_op(&json!({ "op": op })).is_err());
        assert!(!crate::factory::is_tool(op));
    }
    let tools = serde_json::to_string(&crate::factory::definitions()).unwrap();
    assert!(!tools.contains("calendar"));
}
