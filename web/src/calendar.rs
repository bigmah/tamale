//! A factory's calendar, as the page keeps it: the board's tickets on the days they're
//! planned for (see tamale's `src/factory/calendar.rs`), a week or a month at a time, with
//! the user's own meetings beside them. The tickets are the board's, as `factory` messages
//! have them. The meetings are asked for, for the days on screen, and shown when they come.
//! The components that draw it are in `ui/calendar.rs`.
//!
//! A day is a plan and nothing more: nothing here starts anything.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use serde_json::{Value, json};

use crate::app::{App, Layer, View, spawn_session};
use crate::board::{OP_TIMEOUT, column};
use crate::host;
use crate::wire::{self, Calendar, Factory, Meeting, Ticket};

/// How often the meetings are asked for again while they're on screen. The factory asks the
/// calendars themselves less often than that.
const ASK_EVERY: f64 = 5.0 * 60_000.0;

/// How long the factory's word on what day it is stands. Without a newer one after that, the
/// page counts on from it by its own clock.
const TOLD_FOR: f64 = 2.0 * ASK_EVERY;

/// How often the page looks whether it's another day, or time to ask again.
pub const LOOK_EVERY: u64 = 20_000;

/// How many colours the calendars have between them (`.cal-t0` on, in the stylesheet).
const TINTS: usize = 6;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

// ---------------------------------------------------------------- days

/// A day, counted from the first of January 1970.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Debug)]
pub struct Day(i64);

impl Day {
    /// The day of a date (Howard Hinnant's algorithm). The year is counted from March, so
    /// that a leap day is the last of it.
    pub fn new(year: i64, month: i64, day: i64) -> Day {
        let year = if month <= 2 { year - 1 } else { year };
        let of_era = year.rem_euclid(400);
        let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
        Day(year.div_euclid(400) * 146_097 + days - 719_468)
    }

    /// Its year, month and day of the month.
    pub fn date(self) -> (i64, i64, i64) {
        let days = self.0 + 719_468;
        let of_era = days.rem_euclid(146_097);
        let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year + year / 4 - year / 100);
        let from_march = (5 * of_year + 2) / 153;
        let month = (from_march + 2) % 12 + 1;
        let year = year + days.div_euclid(146_097) * 400 + i64::from(month <= 2);
        (year, month, of_year - (153 * from_march + 2) / 5 + 1)
    }

    /// The day written `YYYY-MM-DD`, if that's one there is.
    pub fn parse(text: &str) -> Option<Day> {
        let mut parts = text.splitn(3, '-');
        let mut number = |digits: usize| {
            let part = parts.next()?;
            let whole = part.len() == digits && part.bytes().all(|b| b.is_ascii_digit());
            whole.then(|| part.parse::<i64>().ok()).flatten()
        };
        let date = (number(4)?, number(2)?, number(2)?);
        // The 30th of February comes out as some other day.
        Some(Day::new(date.0, date.1, date.2)).filter(|day| day.date() == date)
    }

    /// It written `YYYY-MM-DD`.
    pub fn iso(self) -> String {
        let (year, month, day) = self.date();
        format!("{year:04}-{month:02}-{day:02}")
    }

    /// The day it is at `ms` (since the epoch) on a clock that's `zone` minutes ahead of UTC.
    fn at(ms: f64, zone: f64) -> Day {
        Day(((ms / 60_000.0 + zone) / 1440.0).floor() as i64)
    }

    pub fn plus(self, days: i64) -> Day {
        Day(self.0 + days)
    }

    /// The Monday of its week.
    pub fn monday(self) -> Day {
        // The first of January 1970 was a Thursday.
        self.plus(-(self.0 + 3).rem_euclid(7))
    }

    /// `Monday`.
    pub fn weekday(self) -> &'static str {
        WEEKDAYS[(self.0 + 3).rem_euclid(7) as usize]
    }

    /// The first of its month, or of the month `by` after it.
    pub fn month(self, by: i64) -> Day {
        let (year, month, _) = self.date();
        let months = year * 12 + month - 1 + by;
        Day::new(months.div_euclid(12), months.rem_euclid(12) + 1, 1)
    }

    /// `21`.
    pub fn number(self) -> i64 {
        self.date().2
    }

    /// `21 Dec`.
    pub fn short(self) -> String {
        let (_, month, day) = self.date();
        format!("{day} {}", &MONTHS[month as usize - 1][..3])
    }

    /// `Monday 21 December 2026`.
    pub fn long(self) -> String {
        let (year, month, day) = self.date();
        format!(
            "{} {day} {} {year}",
            self.weekday(),
            MONTHS[month as usize - 1]
        )
    }
}

/// How much the calendar shows.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Span {
    #[default]
    Week,
    Month,
}

impl Span {
    pub fn name(self) -> &'static str {
        match self {
            Span::Week => "week",
            Span::Month => "month",
        }
    }

    pub fn parse(name: &str) -> Option<Span> {
        [Span::Week, Span::Month]
            .into_iter()
            .find(|span| span.name() == name)
    }

    /// The first and the last day shown with `at` in it: its week, or the whole weeks its
    /// month is in.
    pub fn days(self, at: Day) -> (Day, Day) {
        let (first, last) = match self {
            Span::Week => (at, at),
            Span::Month => (at.month(0), at.month(1).plus(-1)),
        };
        (first.monday(), last.monday().plus(6))
    }

    /// The day to go to from `at`, `by` weeks or months on. Where there's room for one day
    /// at a time (`single`), a week goes by days.
    pub fn step(self, at: Day, by: i64, single: bool) -> Day {
        match self {
            Span::Week if single => at.plus(by),
            Span::Week => at.plus(7 * by),
            Span::Month => at.month(by),
        }
    }

    /// What's shown with `at` in it, in words: `21–27 December 2026`, `December 2026`, or
    /// the day where it's one at a time.
    pub fn words(self, at: Day, single: bool) -> String {
        let month = |day: Day| MONTHS[day.date().1 as usize - 1];
        if self == Span::Month {
            return format!("{} {}", month(at), at.date().0);
        }
        if single {
            return at.long();
        }
        let (from, to) = self.days(at);
        let (from_year, from_month, from_day) = from.date();
        let (year, to_month, to_day) = to.date();
        let until = format!("{to_day} {} {year}", month(to));
        if from_year != year {
            format!("{from_day} {} {from_year} – {until}", month(from))
        } else if from_month != to_month {
            format!("{from_day} {} – {until}", month(from))
        } else {
            format!("{from_day}–{until}")
        }
    }
}

// ---------------------------------------------------------------- the tickets' days

/// The order a day's tickets go in: what waits for the user first, what's done last.
const ORDER: [&str; 7] = [
    "review", "failed", "working", "shipping", "ready", "backlog", "done",
];

/// The board's tickets, by when they're planned for.
#[derive(Default, Debug)]
pub struct Plan<'a> {
    /// Each day's tickets, in the order they go there.
    pub days: BTreeMap<Day, Vec<&'a Ticket>>,
    /// What isn't done and has had its day, with that day: the oldest first. They're in
    /// `days` too.
    pub left: Vec<(Day, &'a Ticket)>,
    /// What isn't done and has no day, or one that doesn't read: first what can be planned
    /// without a second thought, the backlog and what's ready.
    pub unplanned: Vec<&'a Ticket>,
}

impl<'a> Plan<'a> {
    pub fn of(factory: &'a Factory, today: Day) -> Self {
        let mut plan = Plan::default();
        for ticket in ORDER.iter().flat_map(|status| column(factory, &[status])) {
            match Day::parse(&ticket.day) {
                Some(day) => plan.days.entry(day).or_default().push(ticket),
                None if ticket.status != "done" => plan.unplanned.push(ticket),
                None => {}
            }
            if let Some(day) = left_over(ticket, today) {
                plan.left.push((day, ticket));
            }
        }
        plan.left.sort_by_key(|(day, _)| *day);
        plan.unplanned.sort_by_key(|t| match t.status.as_str() {
            "backlog" => 0,
            "ready" => 1,
            _ => 2,
        });
        plan
    }

    pub fn on(&self, day: Day) -> Vec<Ticket> {
        let tickets = self.days.get(&day).into_iter().flatten();
        tickets.map(|t| (*t).clone()).collect()
    }
}

/// The day `ticket` was planned for, if that has passed and it isn't done.
pub fn left_over(ticket: &Ticket, today: Day) -> Option<Day> {
    Day::parse(&ticket.day).filter(|day| *day < today && ticket.status != "done")
}

/// How many of a day's `count` tickets are shown where there's room for `room` lines: all
/// of them if they fit, or else as many as leave a line to say how many more there are.
pub fn fitting(count: usize, room: usize) -> usize {
    if count <= room {
        count
    } else {
        room.saturating_sub(1)
    }
}

/// How many lines `line` high, `gap` apart, there's room for in `height`.
pub fn lines(height: f64, line: f64, gap: f64) -> usize {
    ((height + gap) / (line + gap)).max(0.0) as usize
}

// ---------------------------------------------------------------- a day's meetings

/// A meeting as one day has it.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Slot {
    pub title: String,
    pub calendar: String,
    /// Which of the calendars' colours it has.
    pub tint: usize,
    /// When it's on, by this day's clock: `09:30–10:00`, `until 06:55` for one that began
    /// the day before, `from 22:40` for one that goes on after midnight. Empty for one
    /// that's all day by itself.
    pub when: String,
    /// The part of the day it takes, in minutes since midnight.
    from: i64,
    to: i64,
}

/// A day's meetings.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Agenda {
    pub all_day: Vec<Slot>,
    /// The ones with a time, in the order they come.
    pub timed: Vec<Slot>,
    /// How many minutes of the day the timed ones take between them.
    pub busy: i64,
}

impl Agenda {
    /// What `meetings` has on `day`, in the colours of `calendars`.
    pub fn of(meetings: &[Meeting], calendars: &[Calendar], day: Day) -> Self {
        let mut agenda = Agenda::default();
        for meeting in meetings {
            let slot = Slot {
                title: meeting.title.clone(),
                calendar: meeting.calendar.clone(),
                tint: tint_of(calendars, &meeting.calendar),
                ..Slot::default()
            };
            if meeting.all_day {
                if Day::parse(&meeting.start).is_some_and(|start| {
                    let end = Day::parse(&meeting.end).unwrap_or(start);
                    start <= day && day <= end.max(start)
                }) {
                    agenda.all_day.push(slot);
                }
            } else if let Some(slot) = part_of(slot, meeting, day) {
                agenda.timed.push(slot);
            }
        }
        agenda
            .timed
            .sort_by(|a, b| (a.from, a.to, &a.title).cmp(&(b.from, b.to, &b.title)));
        // Time two of them share is counted once.
        let mut until = 0;
        for slot in &agenda.timed {
            agenda.busy += (slot.to - slot.from.max(until)).max(0);
            until = until.max(slot.to);
        }
        agenda
    }

    pub fn count(&self) -> usize {
        self.all_day.len() + self.timed.len()
    }
}

/// The part of `meeting` that's on `day`, if any is.
fn part_of(slot: Slot, meeting: &Meeting, day: Day) -> Option<Slot> {
    let midnight = day.0 * 1440;
    let start = moment(&meeting.start)? - midnight;
    let end = (moment(&meeting.end)? - midnight).max(start);
    // One that ends as the day begins was the day before's.
    if start >= 1440 || (start < 0 && end <= 0) {
        return None;
    }
    let (from, to) = (start.max(0), end.min(1440));
    let when = match (start < 0, end > 1440) {
        (true, _) if to == 1440 => "all day".to_string(),
        (true, _) => format!("until {}", clock(to)),
        (false, true) => format!("from {}", clock(from)),
        (false, false) if from == to => clock(from),
        (false, false) => format!("{}–{}", clock(from), clock(to)),
    };
    Some(Slot {
        when,
        from,
        to,
        ..slot
    })
}

/// A time written `YYYY-MM-DDTHH:MM`, in minutes.
fn moment(text: &str) -> Option<i64> {
    let (day, time) = text.split_once('T')?;
    let (hours, minutes) = time.split_once(':')?;
    let (hours, minutes) = (hours.parse::<i64>().ok()?, minutes.parse::<i64>().ok()?);
    let there_is = (0..24).contains(&hours) && (0..60).contains(&minutes);
    there_is.then_some(Day::parse(day)?.0 * 1440 + hours * 60 + minutes)
}

/// `09:30`, from the minutes since midnight. The end of a day is the next one's 00:00.
fn clock(minutes: i64) -> String {
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

/// `2h 30m`, `45m`, `2h`.
pub fn lasting(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// The colour of the calendar at `place` among them.
pub fn tint(place: usize) -> usize {
    place % TINTS
}

/// The colour of the calendar called `name`.
fn tint_of(calendars: &[Calendar], name: &str) -> usize {
    let place = calendars.iter().position(|c| c.name == name);
    tint(place.unwrap_or_default())
}

// ---------------------------------------------------------------- what the page keeps

/// A time by the page's own clock, and the day it is there.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Now {
    ms: f64,
    day: Day,
}

impl Now {
    fn here() -> Now {
        let ms = host::now_ms();
        Now {
            ms,
            day: Day::at(ms, host::zone()),
        }
    }
}

/// The calendar, and what the factory last said for it.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct CalendarUi {
    /// Whether it's shown, in the board's place.
    pub shown: bool,
    pub span: Span,
    /// The day gone to: what's shown has it in it. None for today, whatever day that is by
    /// then.
    pub at: Option<Day>,
    /// The day it is on the factory's machine, as far as the page knows.
    pub today: Day,
    pub calendars: Vec<Calendar>,
    /// Why the meetings couldn't be had, the last time they were asked for.
    pub problem: Option<String>,
    /// Whether the calendars are being asked afresh, at the user's word.
    pub refreshing: bool,
    /// Whether the tickets with no day are unfolded, where they aren't always there.
    pub unplanned: bool,
    meetings: Vec<Meeting>,
    /// The days `meetings` has the meetings of.
    covers: Option<(Day, Day)>,
    /// What the factory said the day was, and when.
    told: Option<(Day, Now)>,
    /// Counts what's been asked, so that only the last asking's answer is taken; when that
    /// was; and whether it's still to come.
    asked: u64,
    asked_at: Option<Now>,
    waiting: bool,
}

impl CalendarUi {
    /// A day in what's shown.
    pub fn day(&self) -> Day {
        self.at.unwrap_or(self.today)
    }

    /// The first and the last day shown.
    pub fn days(&self) -> (Day, Day) {
        self.span.days(self.day())
    }

    /// Goes to what has `day` in it. Where that's what today is in, it's today that's
    /// followed again.
    fn go(&mut self, day: Day, single: bool) {
        let with_today = match self.span {
            Span::Week if single => day == self.today,
            span => span.days(day) == span.days(self.today),
        };
        self.at = (!with_today).then_some(day);
    }

    /// The meetings on `day`: none yet for a day that hasn't been asked about.
    pub fn agenda(&self, day: Day) -> Agenda {
        match self.covers {
            Some((from, to)) if from <= day && day <= to => {
                Agenda::of(&self.meetings, &self.calendars, day)
            }
            _ => Agenda::default(),
        }
    }

    /// The day it is, `now`: as the factory last said, or counted on from that when it was a
    /// while ago (the page was out of sight, or the factory can't say). The page's own until
    /// there's been a word.
    fn today_at(&self, now: Now) -> Day {
        match self.told {
            None => now.day,
            Some((today, then)) if now.ms - then.ms < TOLD_FOR => today,
            Some((today, then)) => today.plus((now.day.0 - then.day.0).max(0)),
        }
    }

    /// Whether it's time to ask for the meetings again: it's been a while, or it's another
    /// day.
    fn due(&self, now: Now) -> bool {
        !self.waiting
            && self
                .asked_at
                .is_none_or(|then| now.ms - then.ms >= ASK_EVERY || now.day != then.day)
    }

    /// Counts an asking for the days shown, and says which it is and for which days.
    fn ask(&mut self, refresh: bool, now: Now) -> (u64, (Day, Day)) {
        self.asked += 1;
        self.asked_at = Some(now);
        self.waiting = true;
        self.refreshing |= refresh;
        (self.asked, self.days())
    }

    /// Takes the answer to asking number `asked`, for the days `days`: dropped if there's
    /// been another since, or if other days are shown by now. What was known before stays
    /// when there's no answer to it.
    fn took(&mut self, asked: u64, days: (Day, Day), reply: Result<Value, String>, now: Now) {
        if asked != self.asked {
            return;
        }
        self.waiting = false;
        self.refreshing = false;
        if days != self.days() {
            return;
        }
        match reply {
            Ok(m) if m["ok"].as_bool() == Some(true) => {
                self.problem = None;
                self.calendars = wire::read(m.get("calendars"));
                self.meetings = wire::read(m.get("events"));
                self.covers = Some(days);
                self.told = m["today"]
                    .as_str()
                    .and_then(Day::parse)
                    .map(|today| (today, now));
            }
            reply => self.problem = Some(said_no(reply)),
        }
        self.today = self.today_at(now);
    }

    /// Takes the calendars there are now, once one was added or removed. What a removed one
    /// had goes with it.
    fn took_calendars(&mut self, calendars: Vec<Calendar>) {
        self.meetings
            .retain(|m| calendars.iter().any(|c| c.name == m.calendar));
        self.calendars = calendars;
    }
}

/// Why something asked for wasn't done.
fn said_no(reply: Result<Value, String>) -> String {
    match reply {
        Ok(m) => m["error"]
            .as_str()
            .unwrap_or("The factory couldn't do that.")
            .to_string(),
        Err(why) => why,
    }
}

/// The calendars, open to add one or remove one. It has the address being typed, which is a
/// secret: it's here until it's added or this is closed, and nowhere else in the page.
#[derive(Clone, PartialEq, Default)]
pub struct CalendarsUi {
    pub name: String,
    pub url: String,
    /// Whether the factory is adding it now, and which asking that is.
    pub adding: Option<u64>,
    /// Why it wasn't added.
    pub refused: Option<String>,
    /// Why the calendars can't be listed.
    pub problem: Option<String>,
    /// The one that's asked about once more before it's removed.
    pub removing: Option<u32>,
}

impl App {
    /// The calendar as it was left: whether it's what the factory's page shows, and whether
    /// by weeks or by months. It opens on today either way.
    pub(crate) fn set_up_calendar(mut self) {
        let kept = |key: &str| host::store_get(key).and_then(|v| v.as_str().map(str::to_string));
        let mut calendar = self.calendar.write();
        calendar.shown = kept("factoryView").as_deref() == Some("calendar");
        calendar.span = kept("calendarSpan")
            .and_then(|name| Span::parse(&name))
            .unwrap_or_default();
        calendar.today = calendar.today_at(Now::here());
    }

    /// Shows the calendar where the board is, or the board again, and keeps which.
    pub fn show_calendar(mut self, shown: bool) {
        {
            let mut calendar = self.calendar.write();
            calendar.shown = shown;
            calendar.at = None;
            calendar.today = calendar.today_at(Now::here());
        }
        let name = if shown { "calendar" } else { "board" };
        host::store_set("factoryView", &json!(name));
    }

    /// Shows a week or a month, around the same day, and keeps which.
    pub fn show_span(mut self, span: Span) {
        self.calendar.write().span = span;
        host::store_set("calendarSpan", &json!(span.name()));
    }

    /// Goes to the week or month before (`by` −1) or after what's shown; to the day before
    /// or after where it's one day at a time.
    pub fn step_calendar(mut self, by: i64) {
        let single = self.media.peek().narrow;
        let mut calendar = self.calendar.write();
        let day = calendar.span.step(calendar.day(), by, single);
        calendar.go(day, single);
    }

    /// Goes to today, and brings it into view.
    pub fn go_to_today(mut self) {
        self.calendar.write().at = None;
        self.scroll_to_day();
    }

    /// Goes from a month to the week of one of its days, or to the day where it's one at a
    /// time.
    pub fn go_to_day(mut self, day: Day) {
        self.show_span(Span::Week);
        let single = self.media.peek().narrow;
        self.calendar.write().go(day, single);
    }

    /// Scrolls the day gone to into view, where what's shown is bigger than its room.
    pub fn scroll_to_day(self) {
        let id = day_id(self.calendar.peek().day());
        spawn_session(async move {
            host::next_frame().await;
            host::scroll_into_view(&id, false);
        });
    }

    /// Plans ticket `id` for `day`, or for no day. Where it already is, there's nothing to
    /// ask for.
    pub fn plan_ticket(self, id: &str, day: Option<Day>) {
        if self
            .ticket(id)
            .is_some_and(|ticket| Day::parse(&ticket.day) != day)
        {
            let day = day.map(Day::iso).unwrap_or_default();
            self.board_op(json!({ "op": "save", "ticket": id, "day": day }), false);
        }
    }

    /// Whether the calendar is on screen, and there's a factory to ask for its meetings.
    pub fn calendar_live(&self) -> bool {
        self.calendar.read().shown
            && *self.view.read() != View::Chat
            && self.conn_view.read().kind == "live"
    }

    /// Asks the factory for the meetings of the days shown. It asks the calendars in turn if
    /// it hasn't for a while, or on `refresh` whatever they said and when.
    pub fn ask_meetings(mut self, refresh: bool) {
        let (asked, days) = self.calendar.write().ask(refresh, Now::here());
        let request = json!({
            "op": "events",
            "from": days.0.iso(),
            "to": days.1.iso(),
            "refresh": refresh,
        });
        spawn_session(async move {
            let reply = self.request_reply("factory_op", request, OP_TIMEOUT).await;
            let now = Now::here();
            self.calendar.write().took(asked, days, reply, now);
        });
    }

    /// Looks at the clock: moves on to the next day when it's come, and asks for the
    /// meetings again when that's due. Nothing's asked for a page that's out of sight.
    pub fn look_at_clock(mut self) {
        let now = Now::here();
        let today = self.calendar.peek().today_at(now);
        if today != self.calendar.peek().today {
            self.calendar.write().today = today;
        }
        if self.calendar_live() && !host::page_hidden() && self.calendar.peek().due(now) {
            self.ask_meetings(false);
        }
    }

    // ------------------------------------------------------------ the calendars

    /// Opens the calendars that are read.
    pub fn open_calendars(mut self) {
        if self.calendars.peek().is_some() {
            return;
        }
        self.calendars.set(Some(CalendarsUi::default()));
        self.push_layer(Layer::Calendars);
        let touch = self.media.peek().touch;
        spawn_session(async move {
            if !touch {
                host::next_frame().await;
                host::focus("cals-name");
            }
            let request = json!({ "op": "calendars" });
            match self.request_reply("factory_op", request, OP_TIMEOUT).await {
                Ok(m) if m["ok"].as_bool() == Some(true) => self.took_calendars(&m),
                reply => {
                    if let Some(open) = self.calendars.write().as_mut() {
                        open.problem = Some(said_no(reply));
                    }
                }
            }
        });
    }

    pub fn close_calendars(mut self) {
        if self.calendars.peek().is_none() {
            return;
        }
        self.calendars.set(None);
        self.drop_layer(Layer::Calendars);
        if !self.media.peek().touch {
            host::focus("cal-calendars");
        }
    }

    fn took_calendars(mut self, reply: &Value) {
        let calendars = wire::read(reply.get("calendars"));
        self.calendar.write().took_calendars(calendars);
    }

    /// Has the factory read the calendar whose name and address are typed. Once it's added,
    /// the address is gone from here.
    pub fn add_calendar(mut self) {
        let Some(typed) = self.calendars.peek().clone() else {
            return;
        };
        if typed.adding.is_some() {
            return;
        }
        for (field, id) in [(&typed.name, "cals-name"), (&typed.url, "cals-url")] {
            if field.trim().is_empty() {
                host::focus(id);
                return;
            }
        }
        let asking = host::now_ms() as u64;
        if let Some(open) = self.calendars.write().as_mut() {
            open.adding = Some(asking);
            open.refused = None;
        }
        let request = json!({
            "op": "add_calendar",
            "name": typed.name.trim(),
            "url": typed.url.trim(),
        });
        spawn_session(async move {
            let reply = self.request_reply("factory_op", request, OP_TIMEOUT).await;
            let refused = match reply {
                Ok(m) if m["ok"].as_bool() == Some(true) => {
                    self.took_calendars(&m);
                    None
                }
                reply => Some(said_no(reply)),
            };
            let added = refused.is_none();
            // Closed since, or closed and opened again: there's no form of this one's left.
            let ours = |open: &CalendarsUi| open.adding == Some(asking);
            if self.calendars.peek().as_ref().is_some_and(ours) {
                if let Some(open) = self.calendars.write().as_mut() {
                    open.adding = None;
                    open.refused = refused;
                    if added {
                        open.name.clear();
                        open.url.clear();
                    }
                }
            } else if let Some(why) = refused {
                self.toast(why, 8000);
            }
            if added {
                self.ask_meetings(false);
            }
        });
    }

    /// Has the factory stop reading calendar `id`, and forget its address.
    pub fn remove_calendar(mut self, id: u32) {
        if let Some(open) = self.calendars.write().as_mut() {
            open.removing = None;
        }
        spawn_session(async move {
            let request = json!({ "op": "remove_calendar", "calendar": id });
            match self.request_reply("factory_op", request, OP_TIMEOUT).await {
                Ok(m) if m["ok"].as_bool() == Some(true) => {
                    self.took_calendars(&m);
                    self.ask_meetings(false);
                }
                reply => self.toast(said_no(reply), 8000),
            }
        });
    }
}

/// The id of what shows `day`, in a week or a month.
pub fn day_id(day: Day) -> String {
    format!("cal-{}", day.iso())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Day {
        Day::parse(text).unwrap_or_else(|| panic!("{text} is a day"))
    }

    fn ticket(id: &str, status: &str, day: &str) -> Ticket {
        // The higher its number, the later it was written and moved.
        let n = id[2..].parse().unwrap();
        Ticket {
            id: id.into(),
            status: status.into(),
            day: day.into(),
            created: n,
            updated: n,
            ..Ticket::default()
        }
    }

    fn factory(tickets: &[(&str, &str, &str)]) -> Factory {
        Factory {
            tickets: tickets
                .iter()
                .map(|(id, status, day)| ticket(id, status, day))
                .collect(),
            ..Factory::default()
        }
    }

    fn meeting(title: &str, start: &str, end: &str) -> Meeting {
        Meeting {
            calendar: "Work".into(),
            title: title.into(),
            start: start.into(),
            end: end.into(),
            all_day: !start.contains('T'),
        }
    }

    fn calendar(name: &str) -> Calendar {
        Calendar {
            name: name.into(),
            ..Calendar::default()
        }
    }

    /// A day's timed meetings as they read, and how long they take.
    fn reads(meetings: &[Meeting], on: &str) -> (Vec<String>, i64) {
        let agenda = Agenda::of(meetings, &[], day(on));
        let words = |slot: &Slot| format!("{} {}", slot.when, slot.title);
        (agenda.timed.iter().map(words).collect(), agenda.busy)
    }

    #[test]
    fn days_are_counted_across_months_years_and_a_leap_day() {
        assert_eq!(Day::new(1970, 1, 1), Day(0));
        for (from, by, to) in [
            ("2026-12-21", 7, "2026-12-28"),
            ("2026-12-31", 1, "2027-01-01"),
            ("2027-01-01", -1, "2026-12-31"),
            ("2026-02-28", 1, "2026-03-01"),
            ("2028-02-28", 1, "2028-02-29"),
            ("2028-02-29", 1, "2028-03-01"),
            // A century isn't a leap year, unless it's the fourth.
            ("2100-02-28", 1, "2100-03-01"),
            ("2000-02-28", 1, "2000-02-29"),
            ("2026-01-01", 365, "2027-01-01"),
            ("2028-01-01", 366, "2029-01-01"),
            ("1969-12-31", 1, "1970-01-01"),
        ] {
            assert_eq!(day(from).plus(by), day(to), "{from} and {by}");
            assert_eq!(day(from).plus(by).iso(), to);
        }
        // Every day of four centuries is one after the day before it.
        let (first, last) = (day("1900-01-01"), day("2300-01-01"));
        for at in first.0..last.0 {
            let (year, month, number) = Day(at).date();
            assert_eq!(Day::new(year, month, number), Day(at));
        }
    }

    #[test]
    fn a_day_reads_only_as_a_day_there_is() {
        assert_eq!(day("2026-12-24").date(), (2026, 12, 24));
        for not in [
            "",
            "tomorrow",
            "2026-02-30",
            "2026-13-01",
            "2026-00-10",
            "2027-02-29",
            "2026-2-3",
            "2026-12-24T10:00",
            "+026-12-24",
            "24-12-2026",
        ] {
            assert_eq!(Day::parse(not), None, "{not:?}");
        }
    }

    #[test]
    fn a_week_is_from_its_monday_to_its_sunday() {
        for at in ["2026-12-21", "2026-12-24", "2026-12-27"] {
            assert_eq!(
                Span::Week.days(day(at)),
                (day("2026-12-21"), day("2026-12-27"))
            );
        }
        assert_eq!(day("2026-12-21").weekday(), "Monday");
        assert_eq!(day("2026-12-27").weekday(), "Sunday");
        assert_eq!(day("1969-12-29").weekday(), "Monday");
        // Across the end of a year.
        assert_eq!(
            Span::Week.days(day("2027-01-01")),
            (day("2026-12-28"), day("2027-01-03"))
        );
    }

    #[test]
    fn a_month_is_the_whole_weeks_it_is_in() {
        let weeks = |at: &str| {
            let (from, to) = Span::Month.days(day(at));
            assert_eq!((from.weekday(), to.weekday()), ("Monday", "Sunday"));
            (from.iso(), to.iso(), (to.0 - from.0 + 1) / 7)
        };
        let is = |from: &str, to: &str, n: i64| (from.to_string(), to.to_string(), n);
        assert_eq!(weeks("2026-12-21"), is("2026-11-30", "2027-01-03", 5));
        // One that starts on a Monday has nothing of the month before it.
        assert_eq!(weeks("2026-06-30"), is("2026-06-01", "2026-07-05", 5));
        // One that starts at the end of a week takes six.
        assert_eq!(weeks("2026-08-15"), is("2026-07-27", "2026-09-06", 6));
        // February, in a leap year and in one where it's four weeks to the day.
        assert_eq!(weeks("2028-02-10"), is("2028-01-31", "2028-03-05", 5));
        assert_eq!(weeks("2027-02-28"), is("2027-02-01", "2027-02-28", 4));
    }

    #[test]
    fn what_is_shown_is_said_in_words() {
        let week = |at: &str| Span::Week.words(day(at), false);
        assert_eq!(week("2026-12-24"), "21–27 December 2026");
        assert_eq!(week("2026-10-01"), "28 September – 4 October 2026");
        assert_eq!(week("2027-01-01"), "28 December 2026 – 3 January 2027");
        assert_eq!(Span::Month.words(day("2026-12-24"), false), "December 2026");
        assert_eq!(Span::Month.words(day("2026-12-24"), true), "December 2026");
        assert_eq!(
            Span::Week.words(day("2026-12-24"), true),
            "Thursday 24 December 2026"
        );
        assert_eq!(day("2026-12-24").short(), "24 Dec");
        for span in [Span::Week, Span::Month] {
            assert_eq!(Span::parse(span.name()), Some(span));
        }
        assert_eq!(Span::parse("year"), None);
    }

    #[test]
    fn previous_and_next_go_by_what_is_shown() {
        let step = |span: Span, at: &str, by, single| span.step(day(at), by, single).iso();
        assert_eq!(step(Span::Week, "2026-12-24", 1, false), "2026-12-31");
        assert_eq!(step(Span::Week, "2026-12-24", -1, false), "2026-12-17");
        assert_eq!(step(Span::Week, "2026-12-31", 1, true), "2027-01-01");
        // From the 31st, the month after is still the next one.
        assert_eq!(step(Span::Month, "2026-01-31", 1, false), "2026-02-01");
        assert_eq!(step(Span::Month, "2026-12-31", 1, false), "2027-01-01");
        assert_eq!(step(Span::Month, "2026-01-31", -1, true), "2025-12-01");
    }

    #[test]
    fn going_back_to_where_today_is_follows_it_again() {
        let mut ui = CalendarUi {
            today: day("2026-12-24"),
            ..CalendarUi::default()
        };
        assert_eq!(ui.days(), Span::Week.days(day("2026-12-24")));
        ui.go(day("2026-12-31"), false);
        assert_eq!(ui.at, Some(day("2026-12-31")));
        ui.go(day("2026-12-22"), false);
        assert_eq!(ui.at, None, "another day of this week");
        // One day at a time, that's another day than today.
        ui.go(day("2026-12-22"), true);
        assert_eq!(ui.at, Some(day("2026-12-22")));
        ui.go(day("2026-12-24"), true);
        assert_eq!(ui.at, None);
        ui.span = Span::Month;
        ui.go(day("2026-12-01"), true);
        assert_eq!(ui.at, None);
        ui.go(day("2027-01-01"), true);
        assert_eq!(ui.at, Some(day("2027-01-01")));
    }

    #[test]
    fn tickets_are_on_their_days_with_what_needs_a_look_first_and_what_is_done_last() {
        let factory = factory(&[
            ("T-1", "done", "2026-12-24"),
            ("T-2", "backlog", "2026-12-24"),
            ("T-3", "ready", "2026-12-24"),
            ("T-4", "shipping", "2026-12-24"),
            ("T-5", "working", "2026-12-24"),
            ("T-6", "failed", "2026-12-24"),
            ("T-7", "review", "2026-12-24"),
            ("T-8", "backlog", "2026-12-24"),
            ("T-9", "ready", "2026-12-24"),
            ("T-10", "ready", "2026-12-25"),
        ]);
        let plan = Plan::of(&factory, day("2026-12-24"));
        let ids = |on: &str| -> Vec<String> {
            let tickets = plan.on(day(on));
            tickets.into_iter().map(|t| t.id).collect()
        };
        // Within a status it's as the column has it: the backlog as written, the rest by
        // what moved last.
        assert_eq!(
            ids("2026-12-24"),
            [
                "T-7", "T-6", "T-5", "T-4", "T-9", "T-3", "T-2", "T-8", "T-1"
            ]
        );
        assert_eq!(ids("2026-12-25"), ["T-10"]);
        assert!(ids("2026-12-26").is_empty());
        // Every status the board has a column for has a place on a day.
        for status in crate::board::COLUMNS.iter().flat_map(|c| c.2) {
            assert!(ORDER.contains(status), "{status}");
        }
    }

    #[test]
    fn what_has_no_day_is_unplanned_until_it_is_done() {
        let factory = factory(&[
            ("T-1", "review", ""),
            ("T-2", "ready", ""),
            ("T-3", "backlog", ""),
            ("T-4", "done", ""),
            ("T-5", "backlog", "2026-12-24"),
            // A day a newer tamale wrote in some way of its own.
            ("T-6", "backlog", "next week"),
            ("T-7", "failed", ""),
        ]);
        let plan = Plan::of(&factory, day("2026-12-24"));
        let ids: Vec<&str> = plan.unplanned.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["T-3", "T-6", "T-2", "T-1", "T-7"]);
        assert!(plan.left.is_empty());
    }

    #[test]
    fn what_was_not_done_on_its_day_is_left_over_and_stays_there_too() {
        let factory = factory(&[
            ("T-1", "ready", "2026-12-22"),
            ("T-2", "done", "2026-12-22"),
            ("T-3", "working", "2026-11-02"),
            ("T-4", "ready", "2026-12-24"),
            ("T-5", "ready", "2026-12-25"),
            ("T-6", "review", "2026-12-22"),
            ("T-7", "ready", ""),
        ]);
        // It's by the day it is, whatever week is looked at: the oldest day first.
        let plan = Plan::of(&factory, day("2026-12-24"));
        let left: Vec<(String, &str)> = plan
            .left
            .iter()
            .map(|(day, t)| (day.iso(), t.id.as_str()))
            .collect();
        assert_eq!(
            left,
            [
                ("2026-11-02".into(), "T-3"),
                ("2026-12-22".into(), "T-6"),
                ("2026-12-22".into(), "T-1"),
            ]
        );
        assert_eq!(plan.on(day("2026-12-22")).len(), 3);
        assert_eq!(plan.on(day("2026-11-02")).len(), 1);
        // The day after, today's has had its day as well.
        assert_eq!(Plan::of(&factory, day("2026-12-25")).left.len(), 4);
    }

    #[test]
    fn a_days_meetings_come_in_order_with_their_part_of_the_day() {
        let meetings = [
            meeting("Review", "2026-12-24T11:00", "2026-12-24T12:00"),
            meeting("Standup", "2026-12-24T09:30", "2026-12-24T10:00"),
            meeting("Night train", "2026-12-24T22:40", "2026-12-25T06:55"),
            meeting("Late show", "2026-12-23T23:00", "2026-12-24T00:30"),
            // Ends as the day does: it's that day's alone.
            meeting("Countdown", "2026-12-24T23:00", "2026-12-25T00:00"),
            meeting("Reminder", "2026-12-24T15:00", "2026-12-24T15:00"),
            meeting("Hackathon", "2026-12-25T12:00", "2026-12-27T12:00"),
            meeting("Garbled", "2026-12-24T25:00", "soon"),
        ];
        let (words, busy) = reads(&meetings, "2026-12-24");
        assert_eq!(
            words,
            [
                "until 00:30 Late show",
                "09:30–10:00 Standup",
                "11:00–12:00 Review",
                "15:00 Reminder",
                "from 22:40 Night train",
                "23:00–00:00 Countdown",
            ]
        );
        // 0:30, 0:30, 1:00 and 1:20: the countdown is all within the night train.
        assert_eq!(busy, 200);
        assert_eq!(
            reads(&meetings, "2026-12-25"),
            (
                vec![
                    "until 06:55 Night train".into(),
                    "from 12:00 Hackathon".into()
                ],
                6 * 60 + 55 + 12 * 60
            )
        );
        assert_eq!(
            reads(&meetings, "2026-12-26"),
            (vec!["all day Hackathon".into()], 24 * 60)
        );
        assert_eq!(reads(&meetings, "2026-12-28"), (vec![], 0));
        // Up to midnight from the day before is all of the day, and none of the next.
        let long = [meeting("Move", "2026-12-23T20:00", "2026-12-25T00:00")];
        assert_eq!(reads(&long, "2026-12-24").0, ["all day Move"]);
        assert!(reads(&long, "2026-12-25").0.is_empty());
    }

    #[test]
    fn what_is_all_day_is_on_every_day_it_covers_and_takes_no_time() {
        let meetings = [
            meeting("Offsite", "2026-12-30", "2027-01-01"),
            meeting("Birthday", "2026-12-31", "2026-12-31"),
            meeting("Standup", "2026-12-31T09:30", "2026-12-31T09:45"),
        ];
        let on = |at: &str| {
            let agenda = Agenda::of(&meetings, &[], day(at));
            let titles: Vec<String> = agenda.all_day.iter().map(|s| s.title.clone()).collect();
            (titles.join(", "), agenda.busy, agenda.count())
        };
        assert_eq!(on("2026-12-29"), (String::new(), 0, 0));
        assert_eq!(on("2026-12-30"), ("Offsite".into(), 0, 1));
        assert_eq!(on("2026-12-31"), ("Offsite, Birthday".into(), 15, 3));
        assert_eq!(on("2027-01-01"), ("Offsite".into(), 0, 1));
        assert_eq!(on("2027-01-02"), (String::new(), 0, 0));
    }

    #[test]
    fn time_two_meetings_share_is_counted_once() {
        let at = |from: &str, to: &str| {
            meeting(
                "",
                &format!("2026-12-24T{from}"),
                &format!("2026-12-24T{to}"),
            )
        };
        let busy = |meetings: &[Meeting]| reads(meetings, "2026-12-24").1;
        assert_eq!(busy(&[at("11:00", "12:00"), at("11:30", "12:30")]), 90);
        // One inside another, one that only touches, and one apart.
        assert_eq!(
            busy(&[
                at("09:00", "12:00"),
                at("10:00", "10:30"),
                at("12:00", "12:15"),
                at("15:00", "15:30"),
            ]),
            225
        );
        assert_eq!(busy(&[at("11:00", "12:00"), at("11:00", "12:00")]), 60);
        assert_eq!(busy(&[]), 0);
        assert_eq!(lasting(150), "2h 30m");
        assert_eq!(lasting(120), "2h");
        assert_eq!(lasting(45), "45m");
    }

    #[test]
    fn a_calendar_has_the_colour_of_its_place() {
        let calendars: Vec<Calendar> = (0..8).map(|n| calendar(&format!("c{n}"))).collect();
        assert_eq!(tint_of(&calendars, "c0"), 0);
        assert_eq!(tint_of(&calendars, "c5"), 5);
        // There are only so many colours, so the seventh has the first's again.
        assert_eq!(tint_of(&calendars, "c6"), 0);
        assert_eq!(tint_of(&calendars, "gone"), 0);
    }

    #[test]
    fn a_months_day_shows_what_fits_and_counts_the_rest() {
        // Room for all of them, down to the last line.
        assert_eq!(fitting(0, 3), 0);
        assert_eq!(fitting(3, 3), 3);
        // One line goes to saying how many more there are: those it stands for are counted.
        assert_eq!(fitting(4, 3), 2);
        assert_eq!(fitting(9, 3), 2);
        assert_eq!(fitting(2, 1), 0);
        assert_eq!(fitting(2, 0), 0);
        // Lines of 18 with 2 between them.
        assert_eq!(lines(58.0, 18.0, 2.0), 3);
        assert_eq!(lines(57.9, 18.0, 2.0), 2);
        assert_eq!(lines(0.0, 18.0, 2.0), 0);
        assert_eq!(lines(-5.0, 18.0, 2.0), 0);
    }

    /// A time by the page's clock: `minutes` into `on`.
    fn now(on: &str, minutes: i64) -> Now {
        Now {
            ms: ((day(on).0 * 1440 + minutes) * 60_000) as f64,
            day: day(on),
        }
    }

    fn answer(today: &str, titles: &[&str]) -> Result<Value, String> {
        let events: Vec<Meeting> = titles
            .iter()
            .map(|title| meeting(title, "2026-12-24T09:00", "2026-12-24T10:00"))
            .collect();
        let calendars = [calendar("Work")];
        Ok(json!({ "ok": true, "today": today, "events": events, "calendars": calendars }))
    }

    fn titles(ui: &CalendarUi) -> Vec<String> {
        let timed = ui.agenda(day("2026-12-24")).timed;
        timed.into_iter().map(|slot| slot.title).collect()
    }

    #[test]
    fn only_the_last_askings_answer_is_taken_and_only_for_what_is_shown() {
        let at = now("2026-12-24", 600);
        let mut ui = CalendarUi {
            today: day("2026-12-24"),
            ..CalendarUi::default()
        };
        let (first, week) = ui.ask(false, at);
        let (second, _) = ui.ask(true, at);
        assert!(ui.refreshing);
        ui.took(first, week, answer("2026-12-24", &["Old"]), at);
        assert!(ui.refreshing && titles(&ui).is_empty());
        ui.took(second, week, answer("2026-12-24", &["New"]), at);
        assert!(!ui.refreshing);
        assert_eq!(titles(&ui), ["New"]);

        // Another week is gone to before the answer is here.
        let (third, week) = ui.ask(false, at);
        ui.go(day("2026-12-31"), false);
        ui.took(third, week, answer("2026-12-24", &["Late"]), at);
        assert_eq!(titles(&ui), ["New"]);
        // What's known of days that were asked about shows; the others wait for word.
        assert_eq!(ui.agenda(day("2026-12-31")), Agenda::default());

        // One that fails says why, and what was known stays.
        ui.go(day("2026-12-24"), false);
        let (fourth, week) = ui.ask(true, at);
        let no = json!({ "ok": false, "error": "The board has no “events”." });
        ui.took(fourth, week, Ok(no), at);
        assert_eq!(ui.problem.as_deref(), Some("The board has no “events”."));
        assert!(!ui.refreshing);
        assert_eq!(titles(&ui), ["New"]);
        let (fifth, week) = ui.ask(false, at);
        ui.took(fifth, week, answer("2026-12-24", &[]), at);
        assert_eq!(ui.problem, None);

        // A calendar that's removed takes its meetings along.
        let (sixth, week) = ui.ask(false, at);
        ui.took(sixth, week, answer("2026-12-24", &["New"]), at);
        ui.took_calendars(vec![calendar("Personal")]);
        assert!(titles(&ui).is_empty());
    }

    #[test]
    fn today_is_the_factorys_and_moves_on_by_itself() {
        let mut ui = CalendarUi::default();
        // Until the factory says, it's the page's own day.
        assert_eq!(ui.today_at(now("2026-12-24", 0)), day("2026-12-24"));
        // The factory's machine is ahead of the page's: there it's tomorrow already.
        ui.today = day("2026-12-24");
        let (asked, week) = ui.ask(false, now("2026-12-24", 1000));
        ui.took(
            asked,
            week,
            answer("2026-12-25", &[]),
            now("2026-12-24", 1000),
        );
        assert_eq!(ui.today, day("2026-12-25"));
        assert_eq!(ui.today_at(now("2026-12-24", 1005)), day("2026-12-25"));
        // With no newer word, the days go by here as they do there.
        assert_eq!(ui.today_at(now("2026-12-24", 1400)), day("2026-12-25"));
        assert_eq!(ui.today_at(now("2026-12-26", 500)), day("2026-12-27"));

        // It's asked again every few minutes, and as soon as it's another day; not while an
        // answer is on its way.
        assert!(!ui.due(now("2026-12-24", 1004)));
        assert!(ui.due(now("2026-12-24", 1005)));
        ui.ask(false, now("2026-12-24", 1438));
        assert!(!ui.due(now("2026-12-25", 0)));
        ui.waiting = false;
        assert!(!ui.due(now("2026-12-24", 1439)));
        assert!(ui.due(now("2026-12-25", 0)));
        assert!(CalendarUi::default().due(now("2026-12-24", 0)));
    }

    #[test]
    fn the_day_here_is_by_the_zone_the_clock_is_in() {
        let ms = now("2026-12-24", 23 * 60).ms;
        assert_eq!(Day::at(ms, 0.0), day("2026-12-24"));
        assert_eq!(Day::at(ms, 60.0), day("2026-12-25"));
        assert_eq!(Day::at(ms, -480.0), day("2026-12-24"));
        assert_eq!(Day::at(ms, -24.0 * 60.0), day("2026-12-23"));
    }
}
