//! What a calendar's feed says: iCalendar text (RFC 5545), as Google Calendar, Outlook and
//! the others write it, read into its events ([`Events::read`]), and which of those are on
//! in a range of days ([`Events::between`]).
//!
//! `calcard` reads the text and knows the time zones by the names calendars use, and `rrule`
//! says when a recurring event is on. What's between them is here: a zone the file defines
//! itself, the occurrences that were left out or moved, and keeping a rule that never ends
//! to the days asked for.
//!
//! Everything is worked out in the event's own wall-clock time and only then put on the
//! clocks of whoever looks, so a meeting at 09:00 in New York stays at 09:00 there when the
//! clocks change. An event without a zone (all-day ones, and "floating" times) is on at
//! the same wall-clock time everywhere.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use calcard::common::PartialDateTime;
use calcard::common::timezone::Tz;
use calcard::icalendar::timezone::TzResolver;
use calcard::icalendar::{
    ICalendar, ICalendarComponent, ICalendarComponentType as Kind, ICalendarPeriod,
    ICalendarProperty as Property, ICalendarStatus, ICalendarValue as Value,
};
use calcard::{Entry, Parser};
use chrono::{LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone};
use rrule::{Frequency, RRule, RRuleSet, Unvalidated};

use crate::web::wire;

/// How long reading a feed's time zones, or laying its events out, may take. No real
/// calendar comes near it: it's for one made to keep the factory busy.
const PATIENCE: Duration = Duration::from_secs(3);
/// The most occurrences of one event, and of all of a feed's, that are laid out at a time.
const MAX_EACH: usize = 2_000;
const MAX_SHOWN: usize = 10_000;
/// How many occurrences a series may be counted through from its start, where it has to be
/// (it ends after so many): one every hour for more than fifty years.
const MAX_STEPS: usize = 500_000;
/// The time zones a file may define, and the changes of the clocks in one.
const MAX_ZONES: usize = 100;
const MAX_SHIFTS: usize = 2_000;
/// The longest an event lasts, in days: a hundred years.
const MAX_DAYS: i64 = 36_525;
/// How much of a title is kept.
const MAX_TITLE: usize = 200;

/// A feed's events, each recurring one still a single event with its rule.
#[derive(Default)]
pub struct Events(Vec<Event>);

struct Event {
    title: String,
    all_day: bool,
    /// When it starts (the first time), on its zone's clocks.
    start: NaiveDateTime,
    zone: Zone,
    length: Length,
    rules: Vec<Rule>,
    /// Further times it's on, each perhaps for another length.
    also: Vec<(NaiveDateTime, Zone, Option<Length>)>,
    /// The occurrences that were left out of it.
    except: Except,
    /// The occurrences that are events of their own in the file, moved or changed: those say
    /// when they're on. Shared by the events of the same id.
    moved: Option<Arc<Except>>,
}

/// How long an event lasts: whole days as the calendar counts them, which may be 23 hours
/// long, and then seconds that passed.
#[derive(Clone, Copy, Default)]
struct Length {
    days: i64,
    seconds: i64,
}

impl Length {
    fn new(days: i64, seconds: i64) -> Self {
        Self {
            days: days.clamp(0, MAX_DAYS),
            seconds: seconds.clamp(0, MAX_DAYS * 24 * 3600),
        }
    }

    fn whole(self) -> TimeDelta {
        TimeDelta::days(self.days) + TimeDelta::seconds(self.seconds)
    }
}

/// Whose clocks a time is on.
#[derive(Clone)]
enum Zone {
    /// One that's known by its name, or no zone at all.
    Known(Tz),
    /// One the file defines, by the changes of its clocks: earliest first, and at least one.
    Defined(Arc<Vec<Shift>>),
}

/// A change of the clocks: when, as they showed it just before, and what they're ahead of
/// UTC by before and after, in seconds.
struct Shift {
    at: NaiveDateTime,
    before: i64,
    after: i64,
}

impl Zone {
    const NONE: Self = Self::Known(Tz::Floating);

    fn is_none(&self) -> bool {
        matches!(self, Self::Known(Tz::Floating))
    }

    /// What `wall`, on this zone's clocks, is in UTC (with no zone, `wall` as it stands). A
    /// time the clocks show twice is the first of the two, and one they skip is taken as if
    /// they hadn't changed yet, as the RFC has it.
    fn utc(&self, wall: NaiveDateTime) -> NaiveDateTime {
        match self {
            Self::Known(tz) => match tz.from_local_datetime(&wall) {
                LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => at.naive_utc(),
                LocalResult::None => {
                    let day = TimeDelta::days(1);
                    tz.from_local_datetime(&(wall - day))
                        .earliest()
                        .map_or(wall, |before| before.naive_utc() + day)
                }
            },
            Self::Defined(shifts) => {
                let ahead = match shifts.partition_point(|shift| shift.at <= wall) {
                    0 => shifts[0].before,
                    n => {
                        let shift = &shifts[n - 1];
                        let skipped = TimeDelta::seconds(shift.after - shift.before);
                        if wall < shift.at + skipped {
                            shift.before
                        } else {
                            shift.after
                        }
                    }
                };
                wall - TimeDelta::seconds(ahead)
            }
        }
    }
}

/// A date or a time as a property gives it.
struct Moment {
    wall: NaiveDateTime,
    /// The zone it names (or UTC); `None` where it names none.
    zone: Option<Zone>,
    is_date: bool,
}

/// Occurrences of an event that aren't on, however the file says which: by date, by the time
/// on the event's own clocks, or by a time in some zone.
#[derive(Default)]
struct Except {
    dates: HashSet<NaiveDate>,
    walls: HashSet<NaiveDateTime>,
    utc: HashSet<NaiveDateTime>,
    /// The dates of the times above, for an all-day event that's given one.
    days: HashSet<NaiveDate>,
}

impl Except {
    fn add(&mut self, moment: &Moment) {
        if moment.is_date {
            self.dates.insert(moment.wall.date());
            return;
        }
        self.days.insert(moment.wall.date());
        match &moment.zone {
            Some(zone) => self.utc.insert(zone.utc(moment.wall)),
            None => self.walls.insert(moment.wall),
        };
    }

    /// Whether the occurrence at `wall`, which is `utc`, is one of them.
    fn has(&self, wall: NaiveDateTime, utc: NaiveDateTime, all_day: bool) -> bool {
        self.dates.contains(&wall.date())
            || if all_day {
                self.days.contains(&wall.date())
            } else {
                self.walls.contains(&wall) || self.utc.contains(&utc)
            }
    }
}

/// When a recurring event is on.
struct Rule {
    /// The rule, but for when it ends.
    rule: RRule<Unvalidated>,
    until: Option<Until>,
}

/// The last moment a rule goes to: on the event's own clocks, or in UTC.
enum Until {
    Wall(NaiveDateTime),
    Utc(NaiveDateTime),
}

impl Rule {
    /// `value`, a rule of an event at `start` in `zone`; `None` if it isn't one that can be
    /// followed.
    fn read(value: &Value, start: NaiveDateTime, zone: &Zone) -> Option<Self> {
        let Value::RecurrenceRule(rule) = value else {
            return None;
        };
        let mut rule = (**rule).clone();
        let until = match rule.until.take() {
            None => None,
            Some(until) => {
                let at = until.to_date_time()?;
                Some(match at.offset {
                    // A date is all of that day.
                    _ if !until.has_time() => {
                        Until::Wall(at.date_time + TimeDelta::days(1) - TimeDelta::seconds(1))
                    }
                    Some(ahead) if !zone.is_none() => Until::Utc(at.date_time - ahead),
                    _ => Until::Wall(at.date_time),
                })
            }
        };
        let rule: RRule<Unvalidated> = rule.to_string().parse().ok()?;
        rule.clone().validate(on_the_wall(start)).ok()?;
        Some(Self { rule, until })
    }

    /// Whether following it could take for ever between one occurrence and the next, or give
    /// more of them at once than there's memory for: by the minute or the second with only
    /// some of them picked, or at more times of a day than it has minutes. No calendar has
    /// such an event.
    fn is_hostile(&self) -> bool {
        let rule = &self.rule;
        let times = [
            rule.get_by_hour().len(),
            rule.get_by_minute().len(),
            rule.get_by_second().len(),
        ];
        let picks = times.iter().any(|n| *n > 0)
            || !rule.get_by_set_pos().is_empty()
            || !rule.get_by_month().is_empty()
            || !rule.get_by_month_day().is_empty()
            || !rule.get_by_year_day().is_empty()
            || !rule.get_by_week_no().is_empty()
            || !rule.get_by_weekday().is_empty();
        let often = matches!(rule.get_freq(), Frequency::Minutely | Frequency::Secondly);
        (often && picks) || times.iter().map(|n| (*n).max(1)).product::<usize>() > 24 * 60
    }

    /// The times from `from` to `to` that an event starting at `start` is on by this rule,
    /// all on the event's own clocks. Whether that's all of them comes with it.
    ///
    /// A series that has gone on for years isn't counted from its start, which would have to
    /// stop somewhere and might not get to today: it's taken up again just before `from`, a
    /// whole number of its steps on, unless it ends after a number of times. Those that go
    /// by the month or the year are followed from the start, which is never far.
    fn times(
        &self,
        start: NaiveDateTime,
        zone: &Zone,
        from: NaiveDateTime,
        to: NaiveDateTime,
        deadline: Instant,
    ) -> (Vec<NaiveDateTime>, bool) {
        let mut found = Vec::new();
        if self.is_hostile() {
            return (found, false);
        }
        let step = i64::from(self.rule.get_interval())
            * match self.rule.get_freq() {
                Frequency::Secondly => 1,
                Frequency::Minutely => 60,
                Frequency::Hourly => 3600,
                Frequency::Daily => 24 * 3600,
                Frequency::Weekly => 7 * 24 * 3600,
                Frequency::Monthly | Frequency::Yearly => 0,
            };
        let mut start = start;
        if self.rule.get_count().is_none() && step > 0 && start < from {
            let steps = (from - start).num_seconds() / step;
            start += TimeDelta::seconds(steps * step);
        }
        // Where the rule itself may stop: what it ends by in UTC is some hours off on the
        // event's clocks, and is looked at again below.
        let last = match self.until {
            None => to,
            Some(Until::Wall(until)) => until.min(to),
            Some(Until::Utc(until)) => (until + TimeDelta::days(2)).min(to),
        };
        if last < start {
            return (found, true);
        }
        let rule = self.rule.clone().until(on_the_wall(last));
        let Ok(set) = rule.build(on_the_wall(start)).map(RRuleSet::limit) else {
            return (found, false);
        };
        for (steps, at) in set.into_iter().enumerate() {
            let at = at.naive_utc();
            if at > to || matches!(self.until, Some(Until::Utc(until)) if zone.utc(at) > until) {
                break;
            }
            if steps >= MAX_STEPS || found.len() >= MAX_EACH || Instant::now() >= deadline {
                return (found, false);
            }
            if at >= from {
                found.push(at);
            }
        }
        (found, true)
    }
}

/// `wall` as `rrule` takes a time: its UTC stands for the event's own clocks here, so it
/// counts in wall-clock time and the zone is applied after.
fn on_the_wall(wall: NaiveDateTime) -> chrono::DateTime<rrule::Tz> {
    rrule::Tz::UTC.from_utc_datetime(&wall)
}

/// The time zones a file uses: known by name, or else defined in it.
struct Zones<'a> {
    calendar: &'a ICalendar,
    known: TzResolver<&'a str>,
    /// Those it defines under names that say nothing, by name, and what was made of the ones
    /// looked up so far.
    definitions: HashMap<&'a str, &'a ICalendarComponent>,
    defined: HashMap<String, Option<Zone>>,
    deadline: Instant,
}

impl<'a> Zones<'a> {
    fn of(calendar: &'a ICalendar, deadline: Instant) -> Self {
        let definitions = calendar
            .timezones()
            .filter_map(|zone| Some((text(zone, &Property::Tzid)?, zone)))
            .collect();
        Self {
            calendar,
            known: calendar.build_tz_resolver(),
            definitions,
            defined: HashMap::new(),
            deadline,
        }
    }

    /// The zone called `name`; `None` if nothing says what that is.
    fn get(&mut self, name: &str) -> Option<Zone> {
        if let Some(tz) = self.known.resolve(name) {
            return Some(Zone::Known(tz));
        }
        if let Some(zone) = self.defined.get(name) {
            return zone.clone();
        }
        if self.defined.len() >= MAX_ZONES {
            return None;
        }
        let shifts = self.definitions.get(name).map(|zone| self.shifts(zone));
        let zone = shifts
            .filter(|shifts| !shifts.is_empty())
            .map(|shifts| Zone::Defined(Arc::new(shifts)));
        self.defined.insert(name.to_string(), zone.clone());
        zone
    }

    /// The changes of the clocks in a `VTIMEZONE`: each of its parts (standard time,
    /// daylight-saving time) says when it begins, usually by a yearly rule.
    fn shifts(&self, zone: &ICalendarComponent) -> Vec<Shift> {
        let mut shifts = Vec::new();
        for id in &zone.component_ids {
            let Some(part) = self.calendar.component_by_id(*id) else {
                continue;
            };
            if !matches!(part.component_type, Kind::Standard | Kind::Daylight) {
                continue;
            }
            let Some(after) = ahead(part, &Property::Tzoffsetto) else {
                continue;
            };
            let before = ahead(part, &Property::Tzoffsetfrom).unwrap_or(after);
            let Some(start) = value(part, &Property::Dtstart)
                .and_then(Value::as_partial_date_time)
                .and_then(PartialDateTime::to_date_time)
                .map(|start| start.date_time)
            else {
                continue;
            };
            let mut at = vec![start];
            for entry in part.properties(&Property::Rrule) {
                // As long as anyone plans meetings for. Its rules go by the year.
                let to = NaiveDate::from_ymd_opt(2100, 1, 1).expect("a date");
                let rule = (entry.values.first())
                    .and_then(|rule| Rule::read(rule, start, &Zone::NONE))
                    .filter(|rule| rule.rule.get_freq() == Frequency::Yearly);
                if let Some(rule) = rule {
                    let to = to.and_time(NaiveTime::MIN);
                    at.extend(rule.times(start, &Zone::NONE, start, to, self.deadline).0);
                }
            }
            for entry in part.properties(&Property::Rdate) {
                let dates = entry.values.iter().filter_map(Value::as_partial_date_time);
                at.extend(dates.filter_map(|at| Some(at.to_date_time()?.date_time)));
            }
            at.truncate(MAX_SHIFTS);
            shifts.extend(at.into_iter().map(|at| Shift { at, before, after }));
            if shifts.len() > MAX_SHIFTS {
                break;
            }
        }
        shifts.sort_by_key(|shift| shift.at);
        shifts
    }

    /// The moment `at` is, with the zone called `zone` if it isn't in UTC.
    fn moment(&mut self, at: &PartialDateTime, zone: Option<&str>) -> Option<Moment> {
        let read = at.to_date_time()?;
        let is_date = !at.has_time();
        let zone = match read.tz() {
            _ if is_date => None,
            Some(tz) => Some(Zone::Known(tz)),
            None => zone.and_then(|name| self.get(name)),
        };
        Some(Moment {
            wall: read.date_time,
            zone,
            is_date,
        })
    }

    /// The first value of `property` as a moment, if it has one that reads.
    fn when(&mut self, event: &ICalendarComponent, property: &Property) -> Option<Moment> {
        let entry = event.property(property)?;
        let at = entry.values.first()?.as_partial_date_time()?;
        self.moment(at, entry.tz_id())
    }
}

fn value<'a>(part: &'a ICalendarComponent, property: &Property) -> Option<&'a Value> {
    part.property(property)?.values.first()
}

fn text<'a>(part: &'a ICalendarComponent, property: &Property) -> Option<&'a str> {
    value(part, property)?.as_text()
}

/// What an offset (`TZOFFSETTO:-0500`) is ahead of UTC by, in seconds.
fn ahead(part: &ICalendarComponent, property: &Property) -> Option<i64> {
    let offset = value(part, property)?.as_partial_date_time()?;
    let hours = i64::from(offset.tz_hour?);
    let seconds = hours * 3600 + i64::from(offset.tz_minute.unwrap_or(0)) * 60;
    Some(if offset.tz_minus { -seconds } else { seconds })
}

/// `text` on one line, without control characters, and no longer than `max`.
pub fn one_line(text: &str, max: usize) -> String {
    let text = text.replace(char::is_control, " ");
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(max) {
        None => line,
        Some((cut, _)) => format!("{}…", line[..cut].trim_end()),
    }
}

/// `body` as text. A line that was folded in the middle of a character, which the RFC warns
/// that simple programs do, is only text once it's unfolded.
fn decode(body: Vec<u8>) -> String {
    String::from_utf8(body).unwrap_or_else(|broken| {
        let body = broken.into_bytes();
        let mut whole = Vec::with_capacity(body.len());
        let mut rest = body.as_slice();
        while let Some((byte, after)) = rest.split_first() {
            match rest {
                [b'\r', b'\n', b' ' | b'\t', after @ ..] | [b'\n', b' ' | b'\t', after @ ..] => {
                    rest = after;
                }
                _ => {
                    whole.push(*byte);
                    rest = after;
                }
            }
        }
        String::from_utf8_lossy(&whole).into_owned()
    })
}

impl Events {
    /// Reads a feed's events. One that doesn't read is left out; `None` if the whole thing
    /// isn't a calendar.
    pub fn read(body: Vec<u8>) -> Option<Self> {
        let deadline = Instant::now() + PATIENCE;
        let body = decode(body);
        let text = body.trim_start_matches(|c: char| c == '\u{feff}' || c.is_whitespace());
        let begin = "BEGIN:VCALENDAR";
        if !(text.get(..begin.len())).is_some_and(|start| start.eq_ignore_ascii_case(begin)) {
            return None;
        }
        let mut events = Vec::new();
        let mut parser = Parser::new(text);
        // Usually one, but a file may have several.
        loop {
            match parser.entry() {
                Entry::ICalendar(calendar) => Self::of(&calendar, deadline, &mut events),
                Entry::Eof => break,
                _ => {}
            }
        }
        Some(Self(events))
    }

    fn of(calendar: &ICalendar, deadline: Instant, events: &mut Vec<Event>) {
        let mut zones = Zones::of(calendar, deadline);
        let parts = || {
            let parts = calendar.components.iter();
            parts.filter(|part| part.component_type == Kind::VEvent)
        };
        // The occurrences that are events of their own, first: the series they're of may
        // come after them. One that was cancelled is only that, an occurrence that isn't on.
        let mut moved: HashMap<&str, Except> = HashMap::new();
        for part in parts() {
            if let Some(of) = zones.when(part, &Property::RecurrenceId)
                && let Some(uid) = part.uid()
            {
                moved.entry(uid).or_default().add(&of);
            }
        }
        let moved: HashMap<&str, Arc<Except>> = moved
            .into_iter()
            .map(|(uid, except)| (uid, Arc::new(except)))
            .collect();
        for part in parts() {
            if part.status() == Some(&ICalendarStatus::Cancelled) {
                continue;
            }
            if let Some(mut event) = Event::read(part, &mut zones) {
                if !part.has_property(&Property::RecurrenceId) {
                    event.moved = part.uid().and_then(|uid| moved.get(uid)).cloned();
                }
                events.push(event);
            }
        }
    }

    /// The meetings of `calendar` that are on from the day `from` to the day `to`, both
    /// included, on the clocks of `here`: each occurrence of a recurring one, and one that
    /// lasts several days once. In no order. Whether that's all of them comes with it: an
    /// event that repeats without end or sense is only followed so far.
    pub fn between<Z: TimeZone>(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        here: &Z,
        calendar: &str,
    ) -> (Vec<wire::Meeting>, bool) {
        let deadline = Instant::now() + PATIENCE;
        let mut meetings = Vec::new();
        let mut all = true;
        for event in &self.0 {
            if meetings.len() >= MAX_SHOWN || Instant::now() >= deadline {
                return (meetings, false);
            }
            all &= event.between(from, to, here, deadline, |start, end| {
                let form = if event.all_day {
                    "%Y-%m-%d"
                } else {
                    "%Y-%m-%dT%H:%M"
                };
                meetings.push(wire::Meeting {
                    calendar: calendar.to_string(),
                    title: event.title.clone(),
                    start: start.format(form).to_string(),
                    end: end.format(form).to_string(),
                    all_day: event.all_day,
                });
            });
        }
        (meetings, all)
    }
}

impl Event {
    /// The event `part` is; `None` if it has no start, or a rule that can't be followed.
    fn read(part: &ICalendarComponent, zones: &mut Zones) -> Option<Self> {
        let start = zones.when(part, &Property::Dtstart)?;
        let all_day = start.is_date;
        let zone = start.zone.unwrap_or(Zone::NONE);
        let duration = match value(part, &Property::Duration) {
            Some(Value::Duration(duration)) if !duration.neg => {
                let days = i64::from(duration.weeks) * 7 + i64::from(duration.days);
                let seconds = i64::from(duration.hours) * 3600
                    + i64::from(duration.minutes) * 60
                    + i64::from(duration.seconds);
                Some(Length::new(days, seconds))
            }
            _ => None,
        };
        let length = match zones.when(part, &Property::Dtend) {
            // The day after its last; and it's on for a day at least.
            Some(end) if all_day => {
                Length::new((end.wall.date() - start.wall.date()).num_days().max(1), 0)
            }
            Some(end) => {
                let ends = end.zone.as_ref().unwrap_or(&zone).utc(end.wall);
                Length::new(0, (ends - zone.utc(start.wall)).num_seconds())
            }
            None if all_day => Length::new(duration.unwrap_or_default().days.max(1), 0),
            None => duration.unwrap_or_default(),
        };
        let mut rules = Vec::new();
        for entry in part.properties(&Property::Rrule) {
            rules.push(Rule::read(entry.values.first()?, start.wall, &zone)?);
        }
        let mut also = Vec::new();
        for entry in part.properties(&Property::Rdate) {
            for value in &entry.values {
                let (at, length) = match value {
                    Value::PartialDateTime(at) => (zones.moment(at, entry.tz_id()), None),
                    Value::Period(ICalendarPeriod::Range { start, end }) => {
                        let start = zones.moment(start, entry.tz_id());
                        let end = zones.moment(end, entry.tz_id());
                        let length = start.as_ref().zip(end).map(|(start, end)| {
                            let utc = |at: &Moment| at.zone.as_ref().unwrap_or(&zone).utc(at.wall);
                            Length::new(0, (utc(&end) - utc(start)).num_seconds())
                        });
                        (start, length)
                    }
                    Value::Period(ICalendarPeriod::Duration { start, duration }) => (
                        zones.moment(start, entry.tz_id()),
                        Some(Length::new(0, duration.as_seconds())),
                    ),
                    _ => continue,
                };
                if let Some(at) = at {
                    also.push((at.wall, at.zone.unwrap_or_else(|| zone.clone()), length));
                }
            }
        }
        let mut except = Except::default();
        for entry in part.properties(&Property::Exdate) {
            for at in entry.values.iter().filter_map(Value::as_partial_date_time) {
                if let Some(at) = zones.moment(at, entry.tz_id()) {
                    except.add(&at);
                }
            }
        }
        let title = one_line(text(part, &Property::Summary).unwrap_or(""), MAX_TITLE);
        Some(Self {
            title: if title.is_empty() {
                "Busy".into()
            } else {
                title
            },
            all_day,
            start: start.wall,
            zone,
            length,
            rules,
            also,
            except,
            moved: None,
        })
    }

    /// Calls `on` with the start and the end of each time it's on from the day `from` to the
    /// day `to`, on the clocks of `here`; for an all-day one, with its first and last day.
    /// Whether that was all of them.
    fn between<Z: TimeZone>(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        here: &Z,
        deadline: Instant,
        mut on: impl FnMut(NaiveDateTime, NaiveDateTime),
    ) -> bool {
        let first = from.and_time(NaiveTime::MIN);
        let after = to.and_time(NaiveTime::MIN) + TimeDelta::days(1);
        // Where its starts are looked for, on its own clocks, which are less than two days
        // from anyone else's.
        let margin = TimeDelta::days(2);
        let (earliest, latest) = (first - margin - self.length.whole(), after + margin);
        let mut all = true;
        let mut starts = vec![(self.start, &self.zone, self.length)];
        for rule in &self.rules {
            let (times, whole) = rule.times(self.start, &self.zone, earliest, latest, deadline);
            all &= whole;
            starts.extend(times.into_iter().map(|at| (at, &self.zone, self.length)));
        }
        let also = self.also.iter();
        starts.extend(also.map(|(at, zone, length)| (*at, zone, length.unwrap_or(self.length))));

        let mut seen = HashSet::new();
        for (wall, zone, length) in starts {
            // Asked before anything that takes longer: most of a feed is long past.
            if wall > latest || wall + length.whole() + margin < first {
                continue;
            }
            let utc = zone.utc(wall);
            let left_out = |except: &Except| except.has(wall, utc, self.all_day);
            if !seen.insert(utc)
                || left_out(&self.except)
                || self.moved.as_deref().is_some_and(left_out)
            {
                continue;
            }
            if self.all_day {
                let last = wall + TimeDelta::days(length.days - 1);
                if wall < after && last >= first {
                    on(wall, last);
                }
                continue;
            }
            let ends = zone.utc(wall + TimeDelta::days(length.days));
            let ends = ends + TimeDelta::seconds(length.seconds);
            let shown = |utc: NaiveDateTime| match zone.is_none() {
                true => utc,
                false => here.from_utc_datetime(&utc).naive_local(),
            };
            let start = shown(utc);
            // The clocks may go back during it, past where they were when it began.
            let end = shown(ends).max(start);
            if start < after && (end > first || (end == start && start >= first)) {
                on(start, end);
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    /// `events` as a feed, its lines ended as the RFC has them.
    fn feed(events: &str) -> Vec<u8> {
        let lines = events.lines().map(str::trim_start).collect::<Vec<_>>();
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{}\r\nEND:VCALENDAR\r\n",
            lines.join("\r\n")
        )
        .into_bytes()
    }

    /// What's on from `from` to `to` on the clocks of `zone`, a line each, in order:
    /// `start > end title`, and whether that's all.
    fn seen(body: Vec<u8>, from: &str, to: &str, zone: &str) -> (Vec<String>, bool) {
        let zone: Tz = zone.parse().unwrap();
        let events = Events::read(body).expect("a calendar");
        let (meetings, whole) = events.between(day(from), day(to), &zone, "Work");
        let mut lines: Vec<String> = meetings
            .iter()
            .map(|m| {
                assert_eq!(m.calendar, "Work");
                assert_eq!(m.all_day, !m.start.contains('T'), "{m:?}");
                format!("{} > {} {}", m.start, m.end, m.title)
            })
            .collect();
        lines.sort();
        (lines, whole)
    }

    /// The same for one that's all laid out, seen from New York.
    fn on(events: &str, from: &str, to: &str) -> Vec<String> {
        let (lines, whole) = seen(feed(events), from, to, "America/New_York");
        assert!(whole);
        lines
    }

    #[test]
    fn times_are_put_on_the_clocks_of_whoever_looks() {
        let events = "BEGIN:VEVENT
            UID:utc
            DTSTART:20261221T150000Z
            DTEND:20261221T153000Z
            SUMMARY:UTC
            END:VEVENT
            BEGIN:VEVENT
            UID:paris
            DTSTART;TZID=Europe/Paris:20261221T180000
            DTEND;TZID=Europe/Paris:20261221T190000
            SUMMARY:Paris
            END:VEVENT
            BEGIN:VEVENT
            UID:windows
            DTSTART;TZID=Eastern Standard Time:20261221T090000
            DTEND;TZID=Eastern Standard Time:20261221T093000
            SUMMARY:Outlook
            END:VEVENT
            BEGIN:VEVENT
            UID:windows-2
            DTSTART;TZID=\"(UTC-08:00) Pacific Time (US & Canada)\":20261221T090000
            DTEND;TZID=\"(UTC-08:00) Pacific Time (US & Canada)\":20261221T093000
            SUMMARY:Exchange
            END:VEVENT
            BEGIN:VEVENT
            UID:floating
            DTSTART:20261221T080000
            DTEND:20261221T083000
            SUMMARY:Floating
            END:VEVENT
            BEGIN:VEVENT
            UID:across
            DTSTART;TZID=America/New_York:20261221T230000
            DTEND;TZID=Europe/London:20261222T060000
            SUMMARY:Two zones
            END:VEVENT";
        assert_eq!(
            on(events, "2026-12-21", "2026-12-21"),
            [
                "2026-12-21T08:00 > 2026-12-21T08:30 Floating",
                "2026-12-21T09:00 > 2026-12-21T09:30 Outlook",
                "2026-12-21T10:00 > 2026-12-21T10:30 UTC",
                "2026-12-21T12:00 > 2026-12-21T12:30 Exchange",
                "2026-12-21T12:00 > 2026-12-21T13:00 Paris",
                "2026-12-21T23:00 > 2026-12-22T01:00 Two zones",
            ]
        );
        // From Tokyo, most of that is on the next day; a floating time is where it was.
        let (lines, _) = seen(feed(events), "2026-12-21", "2026-12-21", "Asia/Tokyo");
        assert_eq!(
            lines,
            [
                "2026-12-21T08:00 > 2026-12-21T08:30 Floating",
                "2026-12-21T23:00 > 2026-12-21T23:30 Outlook",
            ]
        );
    }

    #[test]
    fn a_zone_the_file_defines_itself_goes_by_its_own_clocks() {
        // As Outlook writes one with no name of its own: New York's rules, under a name that
        // says nothing. And one that's always 5:45 ahead.
        let events = "BEGIN:VTIMEZONE
            TZID:Customized Time Zone
            BEGIN:STANDARD
            DTSTART:16010101T020000
            TZOFFSETFROM:-0400
            TZOFFSETTO:-0500
            RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11
            END:STANDARD
            BEGIN:DAYLIGHT
            DTSTART:16010101T020000
            TZOFFSETFROM:-0500
            TZOFFSETTO:-0400
            RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3
            END:DAYLIGHT
            END:VTIMEZONE
            BEGIN:VTIMEZONE
            TZID:Our office
            BEGIN:STANDARD
            DTSTART:19700101T000000
            TZOFFSETFROM:+0545
            TZOFFSETTO:+0545
            END:STANDARD
            END:VTIMEZONE
            BEGIN:VEVENT
            UID:custom
            DTSTART;TZID=Customized Time Zone:20260302T090000
            DTEND;TZID=Customized Time Zone:20260302T093000
            RRULE:FREQ=WEEKLY;BYDAY=MO
            SUMMARY:Weekly
            END:VEVENT
            BEGIN:VEVENT
            UID:office
            DTSTART;TZID=Our office:20260302T090000
            DURATION:PT15M
            SUMMARY:Office
            END:VEVENT
            BEGIN:VEVENT
            UID:unknown
            DTSTART;TZID=Nowhere/Known:20260302T070000
            DURATION:PT15M
            SUMMARY:As it stands
            END:VEVENT";
        let (lines, whole) = seen(feed(events), "2026-03-02", "2026-03-09", "UTC");
        assert!(whole);
        assert_eq!(
            lines,
            [
                "2026-03-02T03:15 > 2026-03-02T03:30 Office",
                "2026-03-02T07:00 > 2026-03-02T07:15 As it stands",
                "2026-03-02T14:00 > 2026-03-02T14:30 Weekly",
                // The clocks went forward on the 8th.
                "2026-03-09T13:00 > 2026-03-09T13:30 Weekly",
            ]
        );
        let (lines, _) = seen(feed(events), "2026-10-26", "2026-11-02", "UTC");
        assert_eq!(
            lines,
            [
                "2026-10-26T13:00 > 2026-10-26T13:30 Weekly",
                "2026-11-02T14:00 > 2026-11-02T14:30 Weekly",
            ]
        );
    }

    #[test]
    fn a_defined_zone_and_a_known_one_agree_when_the_clocks_change() {
        let shift = |at: &str, before: i64, after: i64| Shift {
            at: at.parse().unwrap(),
            before: before * 3600,
            after: after * 3600,
        };
        let defined = Zone::Defined(Arc::new(vec![
            shift("2026-03-08T02:00:00", -5, -4),
            shift("2026-11-01T02:00:00", -4, -5),
        ]));
        let known = Zone::Known("America/New_York".parse().unwrap());
        for (wall, utc) in [
            ("2026-03-08T01:59:00", "2026-03-08T06:59:00"),
            // It never was half past two that night: it's an hour after half past one.
            ("2026-03-08T02:30:00", "2026-03-08T07:30:00"),
            ("2026-03-08T03:00:00", "2026-03-08T07:00:00"),
            // And that night it was half past one twice.
            ("2026-11-01T01:30:00", "2026-11-01T05:30:00"),
            ("2026-11-01T02:00:00", "2026-11-01T07:00:00"),
        ] {
            let (wall, utc) = (wall.parse().unwrap(), utc.parse().unwrap());
            assert_eq!(known.utc(wall), utc, "known, {wall}");
            assert_eq!(defined.utc(wall), utc, "defined, {wall}");
        }
    }

    #[test]
    fn a_weekly_meeting_stays_at_its_hour_where_it_is_when_the_clocks_change() {
        let events = "BEGIN:VEVENT
            UID:weekly
            DTSTART;TZID=America/New_York:20260105T090000
            DTEND;TZID=America/New_York:20260105T100000
            RRULE:FREQ=WEEKLY
            SUMMARY:Planning
            END:VEVENT";
        // New York changes its clocks on March 8th, Paris on the 29th.
        let (lines, _) = seen(feed(events), "2026-03-02", "2026-03-30", "Europe/Paris");
        assert_eq!(
            lines,
            [
                "2026-03-02T15:00 > 2026-03-02T16:00 Planning",
                "2026-03-09T14:00 > 2026-03-09T15:00 Planning",
                "2026-03-16T14:00 > 2026-03-16T15:00 Planning",
                "2026-03-23T14:00 > 2026-03-23T15:00 Planning",
                "2026-03-30T15:00 > 2026-03-30T16:00 Planning",
            ]
        );
        assert_eq!(
            on(events, "2026-03-09", "2026-03-15"),
            ["2026-03-09T09:00 > 2026-03-09T10:00 Planning"]
        );
        // One that lasts past the hour that comes twice doesn't end before it began.
        let night = "BEGIN:VEVENT
            UID:night
            DTSTART:20261101T053000Z
            DTEND:20261101T061000Z
            SUMMARY:Deploy
            END:VEVENT";
        assert_eq!(
            on(night, "2026-11-01", "2026-11-01"),
            ["2026-11-01T01:30 > 2026-11-01T01:30 Deploy"]
        );
    }

    #[test]
    fn all_day_events_say_their_last_day_and_long_ones_show_once() {
        let events = "BEGIN:VEVENT
            UID:one
            DTSTART;VALUE=DATE:20261224
            DTEND;VALUE=DATE:20261225
            SUMMARY:Christmas Eve
            END:VEVENT
            BEGIN:VEVENT
            UID:three
            DTSTART;VALUE=DATE:20261220
            DTEND;VALUE=DATE:20261223
            SUMMARY:Offsite
            END:VEVENT
            BEGIN:VEVENT
            UID:no-end
            DTSTART;VALUE=DATE:20261223
            SUMMARY:Payday
            END:VEVENT
            BEGIN:VEVENT
            UID:same-end
            DTSTART;VALUE=DATE:20261226
            DTEND;VALUE=DATE:20261226
            SUMMARY:Same end
            END:VEVENT
            BEGIN:VEVENT
            UID:lasts
            DTSTART;VALUE=DATE:20261226
            DURATION:P1W
            SUMMARY:Holiday
            END:VEVENT
            BEGIN:VEVENT
            UID:yearly
            DTSTART;VALUE=DATE:19791225
            RRULE:FREQ=YEARLY
            SUMMARY:Christmas
            END:VEVENT";
        assert_eq!(
            on(events, "2026-12-22", "2026-12-26"),
            [
                "2026-12-20 > 2026-12-22 Offsite",
                "2026-12-23 > 2026-12-23 Payday",
                "2026-12-24 > 2026-12-24 Christmas Eve",
                "2026-12-25 > 2026-12-25 Christmas",
                "2026-12-26 > 2026-12-26 Same end",
                "2026-12-26 > 2027-01-01 Holiday",
            ]
        );
        // Its end is the day after: it isn't on that day.
        assert_eq!(
            on(events, "2026-12-23", "2026-12-23"),
            ["2026-12-23 > 2026-12-23 Payday"]
        );
        // The same days wherever one looks from.
        for zone in ["Pacific/Kiritimati", "Pacific/Pago_Pago"] {
            let (lines, _) = seen(feed(events), "2026-12-24", "2026-12-24", zone);
            assert_eq!(lines, ["2026-12-24 > 2026-12-24 Christmas Eve"], "{zone}");
        }
    }

    #[test]
    fn an_event_shows_on_every_day_it_touches_and_no_other() {
        let events = "BEGIN:VEVENT
            UID:night
            DTSTART:20261221T230000
            DTEND:20261222T010000
            SUMMARY:Past midnight
            END:VEVENT
            BEGIN:VEVENT
            UID:midnight
            DTSTART:20261221T220000
            DTEND:20261222T000000
            SUMMARY:To midnight
            END:VEVENT
            BEGIN:VEVENT
            UID:lasts
            DTSTART:20261221T120000
            DURATION:P1DT2H
            SUMMARY:Lasts
            END:VEVENT
            BEGIN:VEVENT
            UID:moment
            DTSTART:20261222T000000
            SUMMARY:A moment
            END:VEVENT
            BEGIN:VEVENT
            UID:backwards
            DTSTART:20261222T100000
            DTEND:20261222T090000
            SUMMARY:Backwards
            END:VEVENT";
        assert_eq!(
            on(events, "2026-12-22", "2026-12-22"),
            [
                "2026-12-21T12:00 > 2026-12-22T14:00 Lasts",
                "2026-12-21T23:00 > 2026-12-22T01:00 Past midnight",
                "2026-12-22T00:00 > 2026-12-22T00:00 A moment",
                "2026-12-22T10:00 > 2026-12-22T10:00 Backwards",
            ]
        );
        assert_eq!(on(events, "2026-12-21", "2026-12-21").len(), 3);
        assert_eq!(on(events, "2026-12-23", "2026-12-23").len(), 0);
    }

    #[test]
    fn recurring_events_follow_their_rules() {
        let event = |rule: &str| {
            format!(
                "BEGIN:VEVENT
                UID:one
                DTSTART;TZID=America/New_York:20261201T090000
                DURATION:PT1H
                {rule}
                SUMMARY:x
                END:VEVENT"
            )
        };
        let days = |rule: &str| -> Vec<String> {
            let lines = on(&event(rule), "2026-12-01", "2026-12-31");
            lines.iter().map(|line| line[8..16].to_string()).collect()
        };
        for (rule, expected) in [
            ("RRULE:FREQ=WEEKLY;COUNT=3", "01T09:00 08T09:00 15T09:00"),
            (
                "RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,TH;WKST=SU",
                "01T09:00 03T09:00 15T09:00 17T09:00 29T09:00 31T09:00",
            ),
            // Up to nine in New York on the 3rd, and not a minute less; and a whole day.
            (
                "RRULE:FREQ=DAILY;UNTIL=20261203T140000Z",
                "01T09:00 02T09:00 03T09:00",
            ),
            (
                "RRULE:FREQ=DAILY;UNTIL=20261203T135900Z",
                "01T09:00 02T09:00",
            ),
            (
                "RRULE:FREQ=DAILY;UNTIL=20261203",
                "01T09:00 02T09:00 03T09:00",
            ),
            ("RRULE:FREQ=MONTHLY;BYDAY=-1TH", "01T09:00 31T09:00"),
            (
                "RRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
                "01T09:00 31T09:00",
            ),
            (
                "RDATE;TZID=America/New_York:20261205T100000,20261206T110000",
                "01T09:00 05T10:00 06T11:00",
            ),
            (
                "RDATE:20261205T150000Z
                RRULE:FREQ=DAILY;COUNT=2",
                "01T09:00 02T09:00 05T10:00",
            ),
            (
                "RRULE:FREQ=DAILY;COUNT=5
                EXDATE;TZID=America/New_York:20261202T090000
                EXDATE:20261203T140000Z,20261204T090000",
                "01T09:00 05T09:00",
            ),
            (
                "RRULE:FREQ=DAILY;COUNT=3
                EXDATE;VALUE=DATE:20261202",
                "01T09:00 03T09:00",
            ),
        ] {
            assert_eq!(days(rule).join(" "), expected, "{rule}");
        }
        // Each extra time may last its own time.
        assert_eq!(
            on(
                &event(
                    "RDATE;VALUE=PERIOD:20261205T150000Z/PT3H,20261206T150000Z/20261206T153000Z"
                ),
                "2026-12-05",
                "2026-12-06"
            ),
            [
                "2026-12-05T10:00 > 2026-12-05T13:00 x",
                "2026-12-06T10:00 > 2026-12-06T10:30 x",
            ]
        );
        // East of UTC, where a day's meeting comes before that day's midnight in UTC.
        let tokyo = "BEGIN:VEVENT
            UID:tokyo
            DTSTART;TZID=Asia/Tokyo:20261201T080000
            DURATION:PT1H
            RRULE:FREQ=DAILY;UNTIL=20261202T230000Z
            SUMMARY:x
            END:VEVENT";
        let (lines, _) = seen(feed(tokyo), "2026-12-01", "2026-12-31", "Asia/Tokyo");
        assert_eq!(lines.len(), 3, "{lines:?}");
    }

    const SERIES: &str = "BEGIN:VEVENT
        UID:review
        DTSTART;TZID=America/New_York:20261207T140000
        DTEND;TZID=America/New_York:20261207T150000
        RRULE:FREQ=WEEKLY;BYDAY=MO
        SUMMARY:Review
        END:VEVENT";

    #[test]
    fn a_moved_occurrence_shows_only_where_it_was_moved_to() {
        // By the series' own zone, in UTC, and to a day of its own title. The changed ones
        // come before their series here.
        let events = format!(
            "BEGIN:VEVENT
            UID:review
            RECURRENCE-ID;TZID=America/New_York:20261214T140000
            DTSTART;TZID=America/New_York:20261216T100000
            DTEND;TZID=America/New_York:20261216T103000
            SUMMARY:Review (moved)
            END:VEVENT
            {SERIES}
            BEGIN:VEVENT
            UID:review
            RECURRENCE-ID:20261221T190000Z
            DTSTART;TZID=America/New_York:20261221T160000
            DTEND;TZID=America/New_York:20261221T170000
            SUMMARY:Review (later)
            END:VEVENT
            BEGIN:VEVENT
            UID:another
            RECURRENCE-ID;TZID=America/New_York:20261207T140000
            DTSTART;TZID=America/New_York:20261208T140000
            SUMMARY:Of a series that isn't here
            END:VEVENT"
        );
        assert_eq!(
            on(&events, "2026-12-07", "2026-12-28"),
            [
                "2026-12-07T14:00 > 2026-12-07T15:00 Review",
                "2026-12-08T14:00 > 2026-12-08T14:00 Of a series that isn't here",
                "2026-12-16T10:00 > 2026-12-16T10:30 Review (moved)",
                "2026-12-21T16:00 > 2026-12-21T17:00 Review (later)",
                "2026-12-28T14:00 > 2026-12-28T15:00 Review",
            ]
        );
        // Only the day it was on is looked at, and only the day it went to.
        assert!(on(&events, "2026-12-14", "2026-12-14").is_empty());
        assert_eq!(
            on(&events, "2026-12-16", "2026-12-16"),
            ["2026-12-16T10:00 > 2026-12-16T10:30 Review (moved)"]
        );
        // The same for an all-day one.
        let all_day = "BEGIN:VEVENT
            UID:rota
            DTSTART;VALUE=DATE:20261207
            RRULE:FREQ=WEEKLY
            SUMMARY:On call
            END:VEVENT
            BEGIN:VEVENT
            UID:rota
            RECURRENCE-ID;VALUE=DATE:20261214
            DTSTART;VALUE=DATE:20261215
            SUMMARY:On call
            END:VEVENT";
        assert_eq!(
            on(all_day, "2026-12-08", "2026-12-21"),
            [
                "2026-12-15 > 2026-12-15 On call",
                "2026-12-21 > 2026-12-21 On call",
            ]
        );
    }

    #[test]
    fn what_was_cancelled_or_left_out_doesnt_show() {
        let events = format!(
            "{SERIES}
            BEGIN:VEVENT
            UID:review
            RECURRENCE-ID;TZID=America/New_York:20261214T140000
            DTSTART;TZID=America/New_York:20261214T140000
            STATUS:CANCELLED
            SUMMARY:Review
            END:VEVENT
            BEGIN:VEVENT
            UID:gone
            DTSTART:20261214T100000Z
            STATUS:CANCELLED
            SUMMARY:Called off
            END:VEVENT
            BEGIN:VEVENT
            UID:maybe
            DTSTART:20261214T170000Z
            STATUS:TENTATIVE
            SUMMARY:Maybe
            END:VEVENT"
        );
        assert_eq!(
            on(&events, "2026-12-08", "2026-12-21"),
            [
                "2026-12-14T12:00 > 2026-12-14T12:00 Maybe",
                "2026-12-21T14:00 > 2026-12-21T15:00 Review",
            ]
        );
        let excluded = SERIES.replace(
            "SUMMARY:",
            "EXDATE;TZID=America/New_York:20261214T140000\nSUMMARY:",
        );
        assert_eq!(
            on(&excluded, "2026-12-08", "2026-12-21"),
            ["2026-12-21T14:00 > 2026-12-21T15:00 Review"]
        );
    }

    #[test]
    fn a_series_that_has_gone_on_for_years_is_still_on_today() {
        for rule in [
            "FREQ=DAILY",
            "FREQ=DAILY;COUNT=100000",
            "FREQ=HOURLY;INTERVAL=24",
            "FREQ=HOURLY;BYHOUR=9",
            "FREQ=MINUTELY;INTERVAL=1440",
            "FREQ=YEARLY;BYDAY=MO,TU,WE,TH,FR,SA,SU",
        ] {
            let events = format!(
                "BEGIN:VEVENT
                UID:standup
                DTSTART:20120102T090000
                DURATION:PT15M
                RRULE:{rule}
                SUMMARY:Standup
                END:VEVENT"
            );
            assert_eq!(
                on(&events, "2026-12-21", "2026-12-22"),
                [
                    "2026-12-21T09:00 > 2026-12-21T09:15 Standup",
                    "2026-12-22T09:00 > 2026-12-22T09:15 Standup",
                ],
                "{rule}"
            );
        }
        // Every third day is still the same third day, and every other week the same weeks:
        // 2026-12-21 is 5467 days, which is 781 weeks, after the start.
        for (rule, expected) in [
            ("FREQ=DAILY;INTERVAL=3", ["23", "26"]),
            ("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,FR", ["28", "01"]),
        ] {
            let events = format!(
                "BEGIN:VEVENT
                UID:standup
                DTSTART:20120102T090000
                RRULE:{rule}
                SUMMARY:x
                END:VEVENT"
            );
            let to = if rule.contains("DAILY") {
                "2026-12-27"
            } else {
                "2027-01-02"
            };
            let days: Vec<String> = on(&events, "2026-12-21", to)
                .iter()
                .map(|line| line[8..10].to_string())
                .collect();
            assert_eq!(days, expected, "{rule}");
        }
    }

    #[test]
    fn a_rule_made_to_hang_is_only_followed_so_far() {
        let began = Instant::now();
        let mut events = String::new();
        for (n, rule) in [
            "FREQ=SECONDLY",
            "FREQ=SECONDLY;COUNT=4000000000",
            "FREQ=SECONDLY;BYHOUR=23;BYMONTH=2;BYMONTHDAY=30",
            "FREQ=MINUTELY;BYMONTH=2;BYMONTHDAY=30",
            "FREQ=DAILY;BYMONTH=2;BYMONTHDAY=30",
            "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30",
            "FREQ=DAILY;INTERVAL=0",
        ]
        .iter()
        .enumerate()
        {
            events.push_str(&format!(
                "BEGIN:VEVENT\nUID:{n}\nDTSTART:19700101T000000\nRRULE:{rule}\nSUMMARY:x\nEND:VEVENT\n"
            ));
        }
        let every = |of: u32| (0..of).map(|n| n.to_string()).collect::<Vec<_>>().join(",");
        events.push_str(&format!(
            "BEGIN:VEVENT\nUID:all\nDTSTART:19700101T000000\nSUMMARY:x\n\
             RRULE:FREQ=YEARLY;BYDAY=MO,TU,WE,TH,FR,SA,SU;BYHOUR={};BYMINUTE={1};BYSECOND={1}\n\
             END:VEVENT\n",
            every(24),
            every(60),
        ));
        // What makes sense beside them still shows.
        events
            .push_str("BEGIN:VEVENT\nUID:real\nDTSTART:20261221T090000\nSUMMARY:Real\nEND:VEVENT");
        let (lines, whole) = seen(feed(&events), "2026-12-01", "2027-01-31", "UTC");
        assert!(!whole, "and it's said that something is missing");
        assert!(lines.len() <= MAX_SHOWN, "{}", lines.len());
        assert!(lines.iter().any(|line| line.ends_with("Real")), "{lines:?}");
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn an_event_that_doesnt_read_is_left_out_and_the_rest_stay() {
        let events = "BEGIN:VEVENT
            UID:no-start
            SUMMARY:No start
            END:VEVENT
            BEGIN:VEVENT
            UID:bad-start
            DTSTART:20261399T990000
            SUMMARY:Bad start
            END:VEVENT
            BEGIN:VEVENT
            UID:bad-rule
            DTSTART:20261221T090000
            RRULE:FREQ=SOMETIMES
            SUMMARY:Bad rule
            END:VEVENT
            this line is nothing
            BEGIN:VEVENT
            UID:fine
            DTSTART:20261221T100000
            X-SOMETHING;WEIRD=\"yes:no\":1
            BEGIN:VALARM
            TRIGGER:-PT15M
            DURATION:PT5M
            END:VALARM
            SUMMARY:Fine
            END:VEVENT";
        assert_eq!(
            on(events, "2026-12-21", "2026-12-21"),
            ["2026-12-21T10:00 > 2026-12-21T10:00 Fine"]
        );
        // Nor does one that stops in the middle take what came before it along.
        let mut cut = feed(events);
        cut.truncate(cut.len() - 40);
        cut.extend(b"\r\nBEGIN:VEV");
        assert!(Events::read(cut).is_some());
    }

    #[test]
    fn what_isnt_a_calendar_isnt_read_as_an_empty_one() {
        for not in [
            "<!DOCTYPE html><html><title>Sign in</title></html>",
            "",
            "{\"error\": \"BEGIN:VCALENDAR\"}",
            "BEGIN:VCARD\r\nEND:VCARD\r\n",
        ] {
            assert!(Events::read(not.into()).is_none(), "{not}");
        }
        for empty in [
            "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
            "\u{feff}\r\nbegin:vcalendar\nend:vcalendar",
        ] {
            assert!(Events::read(empty.into()).unwrap().0.is_empty());
        }
    }

    #[test]
    fn a_title_is_one_plain_line() {
        let titled = |summary: &str| {
            let event =
                format!("BEGIN:VEVENT\nUID:1\nDTSTART:20261221T100000\n{summary}\nEND:VEVENT\n");
            let lines = on(&event, "2026-12-21", "2026-12-21");
            lines[0]["2026-12-21T10:00 > 2026-12-21T10:00 ".len()..].to_string()
        };
        assert_eq!(
            titled("SUMMARY:Lunch\\, then\\nplanning\\; bring C:\\\\notes"),
            "Lunch, then planning; bring C:\\notes"
        );
        assert_eq!(
            titled("SUMMARY;LANGUAGE=en:  Two\u{1b}]0;x\u{7}  words"),
            "Two ]0;x words"
        );
        for empty in ["SUMMARY:", "SUMMARY:  \\n ", "LOCATION:Room 1"] {
            assert_eq!(titled(empty), "Busy", "{empty:?}");
        }
        let long = titled(&format!("SUMMARY:{}", "é".repeat(5000)));
        assert_eq!(long.chars().count(), MAX_TITLE + 1);
        assert!(long.ends_with('…'));
        // Folded lines are put together again, in the middle of a character too.
        let (lines, _) = seen(
            [
                b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20261221T100000\r\n".as_slice(),
                b"SUMMARY:Caf\xc3\r\n \xa9 with \r\n Ana\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            ]
            .concat(),
            "2026-12-21",
            "2026-12-21",
            "UTC",
        );
        assert_eq!(lines, ["2026-12-21T10:00 > 2026-12-21T10:00 Café with Ana"]);
    }
}
