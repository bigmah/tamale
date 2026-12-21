//! The user's calendars, shown beside the tickets on the factory's page: feeds in iCalendar
//! form, which Google Calendar and Outlook give out an address for. They're only read.
//!
//! Whoever has such an address can read the calendar, so it's kept as a secret: in a file of
//! its own beside the board (`calendars.json`) that only this user can read, and never told
//! again. Everything said of a calendar, errors too, has its name and its host at most, so
//! nothing here passes on another library's error text, which may quote the address.
//!
//! What a feed says is kept in memory only, and asked for again when the page wants to see
//! some days and it's been a while. Reading the text is [`ics`]'s.

mod ics;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::NaiveDate;
use futures::future::join_all;
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::board::date;
use crate::web::wire;

/// How long a feed gets to answer, all of it: less than the page waits for its reply.
const TIMEOUT: Duration = Duration::from_secs(15);
/// How big a feed may be, unpacked.
const MAX_BYTES: usize = 20 * 1024 * 1024;
/// How long what a feed said is good for, in seconds.
const FRESH: u64 = 15 * 60;
/// The most days the page may ask for at once: two months, which a month's grid is within.
const MAX_DAYS: i64 = 62;
/// The longest name a calendar has.
const MAX_NAME: usize = 60;

/// The day it is on this machine.
pub fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

/// The address of a feed. It's a secret: it's written to the calendars' file and asked for
/// its text, and all that's said of it is its host.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
struct Address(Url);

impl Address {
    /// The address typed. `webcal://` is what calendar apps call a feed at `https://`.
    fn read(typed: &str) -> Result<Self, String> {
        let typed = typed.trim();
        let webcal = "webcal://";
        let typed = match typed.get(..webcal.len()) {
            Some(scheme) if scheme.eq_ignore_ascii_case(webcal) => {
                format!("https://{}", &typed[webcal.len()..])
            }
            _ => typed.to_string(),
        };
        let mut url = Url::parse(&typed)
            .ok()
            .filter(|url| matches!(url.scheme(), "https" | "http") && url.has_host())
            .ok_or(
                "That isn't a calendar's address: one starts with https:// (or http://, or \
                 webcal://).",
            )?;
        url.set_fragment(None);
        Ok(Self(url))
    }

    fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }
}

impl TryFrom<String> for Address {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::read(&text)
    }
}

impl From<Address> for String {
    fn from(address: Address) -> Self {
        address.0.into()
    }
}

/// A calendar the user added.
#[derive(Clone, Serialize, Deserialize)]
struct Calendar {
    id: u32,
    name: String,
    url: Address,
    #[serde(skip)]
    feed: Arc<Feed>,
}

/// What came of a calendar's feed so far.
#[derive(Default)]
struct Feed {
    /// Held while it's fetched, so two who want it fetch it once.
    fetching: tokio::sync::Mutex<()>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    /// How many times it was tried, and when last (Unix seconds).
    tries: u64,
    tried: u64,
    /// When it last worked, and what it said then.
    fetched: u64,
    events: Arc<ics::Events>,
    /// Why the last try didn't work, if it didn't.
    error: Option<String>,
    /// Whether some of what it says couldn't be laid out, the last time it was.
    cut: bool,
}

impl Calendar {
    /// The calendar as the page is told of it.
    fn view(&self) -> wire::Calendar {
        let seen = self.feed.seen.lock().unwrap();
        let cut = seen.cut.then(|| {
            "There's more in it than can be shown, so some events are missing here.".to_string()
        });
        wire::Calendar {
            id: self.id,
            name: self.name.clone(),
            host: self.url.host().to_string(),
            fetched: seen.fetched,
            error: seen.error.clone().or(cut),
        }
    }
}

/// The calendars as they're kept on disk.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    calendars: Vec<Calendar>,
    /// The number the last one added got: it isn't given again.
    last: u32,
}

impl Kept {
    /// The calendars in `path`, or none if it isn't there. What's wrong with a file that
    /// doesn't read is said by place only: a parser's own words may quote an address.
    fn load(path: &Path) -> Result<Self, String> {
        let why = match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(kept) => return Ok(kept),
                Err(e) => format!("doesn't read (line {}, column {})", e.line(), e.column()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => format!("couldn't be read ({e})"),
        };
        Err(format!(
            "The file of your calendars, {}, {why}. Mend it, or move it away to start again.",
            super::tilde(path)
        ))
    }

    /// Written whole, then moved into place, as the board is.
    fn save(&self, path: &Path) -> Result<(), String> {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                crate::secure::private_dir(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            crate::secure::write_private(&tmp, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(&tmp, path)
        };
        write().map_err(|e| format!("Couldn't save the calendars: {e}"))
    }
}

/// The calendars of a factory.
pub struct Calendars {
    path: PathBuf,
    /// Read when they're first asked for, and again as long as the file doesn't read.
    kept: Mutex<Option<Kept>>,
    http: OnceLock<reqwest::Client>,
}

impl Calendars {
    /// The calendars kept beside `board`, the board's file.
    pub fn beside(board: &Path) -> Self {
        Self {
            path: board.with_file_name("calendars.json"),
            kept: Mutex::new(None),
            http: OnceLock::new(),
        }
    }

    /// Whether `op` is one of the page's that are about calendars.
    pub fn has(op: &str) -> bool {
        matches!(
            op,
            "calendars" | "add_calendar" | "remove_calendar" | "events"
        )
    }

    /// One thing the page asks of the calendars. The answer is a line to show, as `message`,
    /// with what was asked for beside it; or why it couldn't be done.
    pub async fn op(&self, request: &Value) -> Result<Value, String> {
        let s = |key: &str| super::arg(request, key);
        let message = match s("op") {
            "calendars" => match self.all()?.len() {
                1 => "1 calendar.".to_string(),
                n => format!("{n} calendars."),
            },
            "add_calendar" => {
                let calendar = self.keep(s("name"), s("url"))?;
                self.fetch(&calendar, false).await;
                let name = &calendar.name;
                match calendar.view().error {
                    None => format!("Added “{name}”."),
                    Some(why) => format!("Added “{name}”, but couldn't read it yet. {why}"),
                }
            }
            "remove_calendar" => {
                let id = request.get("calendar").and_then(Value::as_u64);
                format!("Removed “{}”.", self.remove(id)?)
            }
            "events" => {
                let (from, to) = (date(s("from"))?, date(s("to"))?);
                let refresh = super::flag(request, "refresh");
                let events = self.events(from, to, refresh).await?;
                return Ok(json!({
                    "message": match events.len() {
                        1 => "1 meeting.".to_string(),
                        n => format!("{n} meetings."),
                    },
                    "events": events,
                    "calendars": self.views()?,
                    "today": today().to_string(),
                }));
            }
            other => return Err(format!("The calendars have no “{other}”.")),
        };
        Ok(json!({ "message": message, "calendars": self.views()? }))
    }

    /// Does `work` on the calendars that are kept, if their file reads.
    fn with<T>(&self, work: impl FnOnce(&mut Kept) -> Result<T, String>) -> Result<T, String> {
        let mut kept = self.kept.lock().unwrap();
        if kept.is_none() {
            *kept = Some(Kept::load(&self.path)?);
        }
        work(kept.as_mut().expect("just read"))
    }

    fn all(&self) -> Result<Vec<Calendar>, String> {
        self.with(|kept| Ok(kept.calendars.clone()))
    }

    fn views(&self) -> Result<Vec<wire::Calendar>, String> {
        self.with(|kept| Ok(kept.calendars.iter().map(Calendar::view).collect()))
    }

    /// Adds the calendar at `address`, called `name`, without asking for its feed yet.
    fn keep(&self, name: &str, address: &str) -> Result<Calendar, String> {
        let name = ics::one_line(name, MAX_NAME);
        if name.is_empty() {
            return Err("A calendar needs a name.".into());
        }
        let url = Address::read(address)?;
        self.with(|kept| {
            let same = |other: &&Calendar| other.name.to_lowercase() == name.to_lowercase();
            if let Some(other) = kept.calendars.iter().find(same) {
                return Err(format!(
                    "There's a calendar called “{}” already.",
                    other.name
                ));
            }
            if let Some(other) = kept.calendars.iter().find(|other| other.url == url) {
                return Err(format!(
                    "That address is there already, as “{}”.",
                    other.name
                ));
            }
            // A file edited by hand may not say what the last number was.
            let highest = kept.calendars.iter().map(|calendar| calendar.id).max();
            kept.last = kept.last.max(highest.unwrap_or(0)) + 1;
            let calendar = Calendar {
                id: kept.last,
                name,
                url,
                feed: Arc::default(),
            };
            kept.calendars.push(calendar.clone());
            kept.save(&self.path).inspect_err(|_| {
                kept.calendars.pop();
            })?;
            Ok(calendar)
        })
    }

    /// Takes a calendar away, and says what it was called.
    fn remove(&self, id: Option<u64>) -> Result<String, String> {
        self.with(|kept| {
            let at = kept
                .calendars
                .iter()
                .position(|calendar| Some(u64::from(calendar.id)) == id)
                .ok_or("That calendar isn't there any more.")?;
            let calendar = kept.calendars.remove(at);
            if let Err(why) = kept.save(&self.path) {
                kept.calendars.insert(at, calendar);
                return Err(why);
            }
            Ok(calendar.name)
        })
    }

    /// The meetings on from the day `from` to the day `to`, both included, of every
    /// calendar, by when they start and the all-day ones first in a day. The feeds that
    /// weren't asked for a while are asked first (all of them, to `refresh`), side by side.
    /// One that doesn't answer has what it said before.
    async fn events(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        refresh: bool,
    ) -> Result<Vec<wire::Meeting>, String> {
        let days = (to - from).num_days() + 1;
        if days < 1 {
            return Err(format!("{to} is before {from}."));
        }
        if days > MAX_DAYS {
            return Err(format!(
                "That's {days} days: ask for {MAX_DAYS} at most at a time."
            ));
        }
        let calendars = self.all()?;
        let each = calendars.into_iter().map(|calendar| async move {
            self.fetch(&calendar, refresh).await;
            let events = calendar.feed.seen.lock().unwrap().events.clone();
            let name = calendar.name.clone();
            let laid_out = tokio::task::spawn_blocking(move || {
                events.between(from, to, &chrono::Local, &name)
            });
            let (meetings, whole) = laid_out.await.unwrap_or_default();
            calendar.feed.seen.lock().unwrap().cut = !whole;
            meetings
        });
        let mut meetings = join_all(each).await.concat();
        meetings.sort_by(|a, b| {
            let when = |m: &wire::Meeting| (m.start.get(..10).map(str::to_string), !m.all_day);
            (when(a), &a.start, &a.end, &a.title).cmp(&(when(b), &b.start, &b.end, &b.title))
        });
        Ok(meetings)
    }

    /// Asks for `calendar`'s feed, unless it was asked for lately (that doesn't matter to
    /// `refresh`) or someone else did while this waited for them.
    async fn fetch(&self, calendar: &Calendar, refresh: bool) {
        let feed = &calendar.feed;
        let before = feed.seen.lock().unwrap().tries;
        let _one = feed.fetching.lock().await;
        {
            let seen = feed.seen.lock().unwrap();
            let fresh = seen.tries > 0 && crate::session::now().abs_diff(seen.tried) < FRESH;
            if seen.tries != before || (fresh && !refresh) {
                return;
            }
        }
        let said = self.ask(&calendar.url).await;
        let mut seen = feed.seen.lock().unwrap();
        seen.tries += 1;
        seen.tried = crate::session::now();
        seen.error = None;
        match said {
            Ok(events) => {
                seen.events = Arc::new(events);
                seen.fetched = seen.tried;
            }
            Err(why) => seen.error = Some(why),
        }
    }

    /// Gets what's at `address`, and reads it.
    async fn ask(&self, address: &Address) -> Result<ics::Events, String> {
        let http = match self.http.get() {
            Some(http) => http,
            None => {
                let http = client(TIMEOUT).map_err(|_| "Couldn't set up a connection.")?;
                self.http.get_or_init(|| http)
            }
        };
        let request = http.get(address.0.clone());
        let mut answer = request.send().await.map_err(|e| trouble(&e))?;
        if !answer.status().is_success() {
            return Err(refused(answer.status()));
        }
        let mut body = Vec::new();
        // Counted as it's unpacked: a small answer can be a big one, packed.
        while let Some(chunk) = answer.chunk().await.map_err(|e| trouble(&e))? {
            if body.len() + chunk.len() > MAX_BYTES {
                return Err(format!(
                    "It's bigger than {} MB, which is more than the factory reads.",
                    MAX_BYTES / 1024 / 1024
                ));
            }
            body.extend_from_slice(&chunk);
        }
        // Big ones take a moment, which isn't the other tasks' to wait.
        let read = tokio::task::spawn_blocking(move || ics::Events::read(body)).await;
        read.map_err(|_| "Its events couldn't be read.")?.ok_or(
            "What's there isn't a calendar. The address has to be the one of its iCal feed, \
             which often ends in .ics, and not of a page that shows it."
                .into(),
        )
    }
}

/// What asks for the feeds. An address that's redirected isn't told to where it leads (no
/// `Referer`); and reqwest itself follows a redirect to nothing but http and https.
fn client(timeout: Duration) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("tamale/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .referer(false)
        // They're asked too seldom for a connection to be worth keeping.
        .pool_max_idle_per_host(0)
        .build()
}

/// A redirect round and round, or to what isn't on the web.
const LOST: &str = "The server sends you on to somewhere that can't be followed.";

/// What went wrong on the way, in words of our own: the error's may have the address.
fn trouble(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        format!("The server took more than {} seconds.", TIMEOUT.as_secs())
    } else if error.is_redirect() || error.is_builder() {
        LOST.into()
    } else if error.is_connect() {
        "Couldn't connect to the server.".into()
    } else {
        "The server's answer broke off, or made no sense.".into()
    }
}

/// What a status that isn't a success comes to.
fn refused(status: StatusCode) -> String {
    let why = match status.as_u16() {
        // One that was followed has another status: this one leads nowhere.
        300..=399 => return LOST.into(),
        404 | 410 => "the address may have been reset",
        401 | 403 => "it doesn't let this address read the calendar (any more)",
        429 => "it was asked too often, and may answer later",
        500.. => "something is wrong there, and it may answer later",
        _ => "that isn't a calendar",
    };
    format!("The server answered {}: {why}.", status.as_u16())
}

#[cfg(test)]
impl Calendars {
    /// Adds a calendar without asking for its feed, for a factory made up to look at.
    pub fn put(&self, name: &str, address: &str) {
        self.keep(name, address).unwrap();
    }
}
