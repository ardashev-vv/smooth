//! Write a single appointment without rebuilding the rest of the calendar.
use super::{length, property, stamp, tzid, unescape, utc, valid_time, zones, Date, Duration, Zone, DAY, TITLE};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Local seconds, with an exclusive end for all-day events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub title: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
}

impl Draft {
    /// What the form can represent. Resolving times on the local clock is a separate check.
    pub fn valid(&self) -> bool {
        valid_title(&self.title)
            && self.start >= Date::new(1900, 1, 1).at(0)
            && self.end <= Date::new(9999, 12, 31).at(0)
            && self.start <= self.end
            && (!self.all_day || self.start < self.end && self.start % DAY == 0 && self.end % DAY == 0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub uid: String,
    pub editable: bool,
}

// The reader accepts incomplete dates and unknown zones. Before replacing a resource
// we need an exact interpretation, including the fields which are not shown.
fn formatted(t: i64, day: bool, utc: bool) -> Option<String> {
    valid_time(t).then_some(())?;
    let d = Date::of(t);
    let date = format!("{:04}{:02}{:02}", d.y, d.m, d.d);
    if day {
        return Some(date);
    }
    let s = t.rem_euclid(DAY);
    Some(format!("{date}T{:02}{:02}{:02}{}", s / 3600, s / 60 % 60, s % 60, if utc { "Z" } else { "" }))
}

fn exact(v: &str) -> Option<(i64, bool)> {
    let (t, day) = stamp(v, &|u| u)?;
    (formatted(t, day, v.ends_with('Z'))? == v).then_some((t, day))
}

fn valid_title(title: &str) -> bool {
    !title.is_empty() && title == title.trim() && title.chars().count() <= TITLE && !title.chars().any(char::is_control)
}

fn summary(title: &str, params: &str) -> String {
    let mut s = format!("SUMMARY{params}:");
    for c in title.chars() {
        if matches!(c, ',' | ';' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// 75 bytes, including the leading space on a continuation.
fn add(out: &mut String, line: &str) {
    let mut bytes = 0;
    for c in line.chars() {
        if bytes + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            bytes = 1;
        }
        out.push(c);
        bytes += c.len_utf8();
    }
    out.push_str("\r\n");
}

fn modified(now: i64) -> Option<String> {
    let stamp = formatted(now, false, true)?;
    Some(format!("DTSTAMP:{stamp}\r\nLAST-MODIFIED:{stamp}\r\n"))
}

#[derive(Clone, Copy)]
struct Field<'a> {
    index: usize,
    params: &'a str,
    value: &'a str,
}

impl<'a> Field<'a> {
    fn suffix(self) -> String {
        if self.params.is_empty() {
            String::new()
        } else {
            format!(";{}", self.params)
        }
    }

    fn parameters(self, kind: &str, zoned: bool) -> bool {
        let mut keys = HashSet::new();
        self.params.is_empty()
            || self.params.split(';').all(|pair| {
                let Some((key, v)) = pair.split_once('=') else { return false };
                let key = key.to_ascii_uppercase();
                !v.is_empty()
                    && token(&key)
                    && keys.insert(key.clone())
                    && match key.as_str() {
                        "VALUE" => v.eq_ignore_ascii_case(kind),
                        "TZID" => zoned,
                        "LANGUAGE" | "ALTREP" => kind == "TEXT",
                        _ => key.starts_with("X-"),
                    }
            })
    }
}

struct Calendar<'a> {
    fields: HashMap<String, Field<'a>>,
    zones: Vec<Zone>,
    single: bool,
}

fn unfolded(text: &str) -> String {
    text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "")
}

fn token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn calendar(text: &str, through: i64) -> Option<Calendar<'_>> {
    let mut fields: HashMap<String, Field> = HashMap::new();
    let mut stack = Vec::new();
    let mut single = true;
    let mut count = 0;
    let mut version = false;
    let mut hi = through;
    let mut names = HashSet::new();
    let mut zone_id = None;
    let mut part = HashSet::new();
    for (index, line) in text.lines().enumerate() {
        let (name, params, value) = property(line)?;
        if !token(&name) || (params.is_empty() && line.as_bytes().get(name.len()) == Some(&b';')) || line.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        let component = stack.last().copied().unwrap_or("");
        match name.as_str() {
            "BEGIN" if params.is_empty() => {
                match (component, value) {
                    ("", "VCALENDAR") if index == 0 => {}
                    ("VCALENDAR", "VEVENT") => count += 1,
                    ("VCALENDAR", "VTIMEZONE") => part.clear(),
                    ("VEVENT", "VALARM") => {}
                    ("VTIMEZONE", "STANDARD" | "DAYLIGHT") => part.clear(),
                    _ => return None,
                }
                stack.push(value);
            }
            "END" if params.is_empty() => {
                if stack.pop()? != value {
                    return None;
                }
                if matches!(value, "STANDARD" | "DAYLIGHT") {
                    single &= ["DTSTART", "TZOFFSETFROM", "TZOFFSETTO"].iter().all(|s| part.contains(*s));
                } else if value == "VTIMEZONE" {
                    single &= !part.is_empty() && names.insert(unescape(zone_id.take()?));
                }
            }
            "BEGIN" | "END" => return None,
            _ => match component {
                "VCALENDAR" if name == "VERSION" => {
                    single &= !version && value == "2.0";
                    version = true;
                }
                "VCALENDAR" => single &= name != "METHOD",
                "VEVENT" => {
                    let field = Field { index, params, value };
                    match name.as_str() {
                        "RRULE" | "EXRULE" | "RDATE" | "EXDATE" | "RECURRENCE-ID" | "ORGANIZER" | "ATTENDEE" => single = false,
                        "STATUS" if value.eq_ignore_ascii_case("CANCELLED") => single = false,
                        "UID" if fields.get("UID").is_some_and(|old| old.value != value) => return None,
                        "DTSTART" | "DTEND" => hi = hi.max(exact(value)?.0),
                        "DTSTAMP" | "LAST-MODIFIED" => single &= value.ends_with('Z') && exact(value).is_some() && field.parameters("DATE-TIME", false),
                        "UID" | "SUMMARY" => single &= field.parameters("TEXT", false),
                        "DURATION" => single &= field.parameters("DURATION", false),
                        "STATUS" => {}
                        _ => continue,
                    }
                    single &= fields.insert(name, field).is_none();
                }
                "VTIMEZONE" if name == "TZID" => single &= !value.trim().is_empty() && zone_id.replace(value).is_none(),
                "VTIMEZONE" if matches!(name.as_str(), "RRULE" | "DTSTART" | "RDATE" | "TZOFFSETTO" | "TZOFFSETFROM") => single = false,
                "STANDARD" | "DAYLIGHT" => {
                    if matches!(name.as_str(), "DTSTART" | "TZOFFSETFROM" | "TZOFFSETTO" | "RRULE") {
                        single &= part.insert(name.clone());
                    }
                    single &= match name.as_str() {
                        "TZID" | "EXDATE" | "EXRULE" => false,
                        "DTSTART" => matches!(exact(value), Some((_, false))) && !value.ends_with('Z'),
                        "RDATE" => value.split(',').all(|v| matches!(exact(v), Some((_, false))) && !v.ends_with('Z')),
                        "TZOFFSETFROM" | "TZOFFSETTO" => valid_offset(value),
                        "RRULE" => yearly(value),
                        _ => true,
                    };
                }
                "VTIMEZONE" | "VALARM" => {}
                _ => return None,
            },
        }
    }
    if !stack.is_empty() || fields.get("UID")?.value.trim().is_empty() {
        return None;
    }
    single &= count == 1;
    let zones = if single { zones(text, hi + 2 * DAY) } else { vec![] };
    Some(Calendar { fields, zones, single })
}

fn valid_offset(v: &str) -> bool {
    matches!(v.len(), 5 | 7) && v.starts_with(['-', '+']) && v[1..].bytes().all(|n| n.is_ascii_digit()) && &v[1..3] < "24" && &v[3..5] < "60" && &v[5..] < "60" && !matches!(v, "-0000" | "-000000")
}

// The same subset of yearly rules understood by the zone reader.
fn yearly(rule: &str) -> bool {
    let mut fields = HashSet::new();
    rule.split(';').all(|pair| {
        let Some((name, v)) = pair.split_once('=') else { return false };
        let number = |s: &str, max: i32| s.parse::<i32>().is_ok_and(|n| n != 0 && (-max..=max).contains(&n));
        fields.insert(name)
            && match name {
                "FREQ" => v == "YEARLY",
                "BYMONTH" => v.split(',').all(|n| number(n, 12) && !n.starts_with('-')),
                "BYMONTHDAY" => v.split(',').all(|n| number(n, 31)),
                "BYSETPOS" => v.split(',').all(|n| number(n, 366)),
                "BYDAY" => v.split(',').all(|s| {
                    let Some((n, d)) = s.split_at_checked(s.len().saturating_sub(2)) else { return false };
                    (n.is_empty() || number(n, 53)) && matches!(d, "MO" | "TU" | "WE" | "TH" | "FR" | "SA" | "SU")
                }),
                "UNTIL" => exact(v).is_some(),
                "COUNT" | "INTERVAL" => v.parse::<u32>().is_ok_and(|n| n > 0),
                _ => false,
            }
    }) && fields.contains("FREQ")
        && !(fields.contains("UNTIL") && fields.contains("COUNT"))
        && (fields.contains("BYMONTH") || !["BYDAY", "BYMONTHDAY", "BYSETPOS"].iter().any(|key| fields.contains(*key)))
}

#[derive(Clone, Copy)]
struct Time<'a> {
    field: Field<'a>,
    // UTC for zoned times, otherwise the time as written.
    value: i64,
    zone: Option<&'a Zone>,
    day: bool,
}

impl<'a> Time<'a> {
    fn read(field: Field<'a>, zones: &'a [Zone]) -> Option<Self> {
        let (wall, day) = exact(field.value)?;
        let zulu = field.value.ends_with('Z');
        if !field.parameters(if day { "DATE" } else { "DATE-TIME" }, !day && !zulu) {
            return None;
        }
        let name = if zulu { Some("UTC") } else { tzid(field.params) };
        let (value, zone) = if let Some(name) = name {
            let mut matching = zones.iter().filter(|z| z.name == name);
            let z = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            (utc(wall, &|u| z.clock(u))?, Some(z))
        } else {
            (wall, None)
        };
        Some(Self { field, value, zone, day })
    }

    fn local(self, here: &dyn Fn(i64) -> i64) -> i64 {
        if self.zone.is_some() {
            here(self.value)
        } else {
            self.value
        }
    }
}

fn duration(v: &str, day: bool) -> Option<Duration> {
    let span = length(v)?;
    let shape: String = v.strip_prefix('+').unwrap_or(v).chars().filter(|c| !c.is_ascii_digit()).collect();
    let days = matches!(shape.as_str(), "PW" | "PD");
    let time = shape.strip_prefix("PT").or_else(|| shape.strip_prefix("PDT"));
    (span.total() > 0 && (days || !day && matches!(time, Some("H" | "HM" | "HMS" | "M" | "MS" | "S")))).then_some(span)
}

impl Calendar<'_> {
    fn times(&self, here: Option<&dyn Fn(i64) -> i64>) -> Option<(Time<'_>, Time<'_>)> {
        if !self.single || !valid_title(&unescape(self.fields.get("SUMMARY")?.value)) {
            return None;
        }
        let start = Time::read(*self.fields.get("DTSTART")?, &self.zones)?;
        let span = self.fields.get("DURATION");
        let end = if let Some(field) = self.fields.get("DTEND") {
            let end = Time::read(*field, &self.zones)?;
            if span.is_some() || start.day != end.day || start.zone.is_some() != end.zone.is_some() || end.value <= start.value {
                return None;
            }
            end
        } else {
            let value = if let Some(d) = span {
                let span = duration(d.value, start.day)?;
                match (start.zone, here) {
                    (Some(z), _) => span.end(z.clock(start.value), |wall| utc(wall, &|u| z.clock(u)))?,
                    (None, Some(local)) if span.exact > 0 => local(span.end(start.value, |wall| utc(wall, local))?),
                    _ => start.value + span.total(),
                }
            } else {
                start.value + if start.day { DAY } else { 0 }
            };
            valid_time(value).then_some(())?;
            Time { value, ..start }
        };
        Some((start, end))
    }
}

/// A series still has an identity, but replacing or deleting it as one occurrence is unsafe.
pub fn inspect(text: &str) -> Option<Info> {
    let text = unfolded(text);
    let doc = calendar(&text, 0)?;
    Some(Info { uid: doc.fields.get("UID")?.value.to_owned(), editable: doc.times(None).is_some() })
}

/// Resolve the two local clock readings while the user is still in the same time zone.
/// Whole days are dates, all other results are UTC seconds.
pub fn resolve(d: &Draft, here: &dyn Fn(i64) -> i64) -> Option<(i64, i64)> {
    d.valid().then_some(())?;
    if d.all_day {
        return Some((d.start, d.end));
    }
    let (a, b) = (utc(d.start, here)?, utc(d.end, here)?);
    (a <= b).then_some((a, b))
}

fn dates(out: &mut String, d: &Draft, (a, b): (i64, i64), previous: Option<(Time<'_>, Time<'_>)>) -> Option<()> {
    for (name, local, instant, old) in [("DTSTART", d.start, a, previous.map(|p| p.0)), ("DTEND", d.end, b, previous.map(|p| p.1))] {
        if name == "DTEND" && d.start == d.end {
            continue;
        }
        let (params, t, zulu) = if d.all_day {
            (";VALUE=DATE".to_owned(), local, false)
        } else if let Some(old) = old.filter(|t| !t.day) {
            let wall = if let Some(zone) = old.zone {
                let wall = zone.clock(instant);
                (utc(wall, &|u| zone.clock(u))? == instant).then_some(())?;
                wall
            } else {
                local
            };
            (old.field.suffix(), wall, old.field.value.ends_with('Z'))
        } else {
            (String::new(), instant, true)
        };
        add(out, &format!("{name}{params}:{}", formatted(t, d.all_day, zulu)?));
    }
    Some(())
}

pub fn create(draft: &Draft, uid: &str, now: i64, to_local: &dyn Fn(i64) -> i64) -> Option<String> {
    apply(None, uid, draft, now, Some(resolve(draft, to_local)?))
}

/// Apply a queued change using only the clocks known at the time of the edit.
/// No new times means a rename. Never infer a move from a change of time zone.
pub fn apply(text: Option<&str>, uid: &str, draft: &Draft, now: i64, when: Option<(i64, i64)>) -> Option<String> {
    draft.valid().then_some(())?;
    if let Some((a, b)) = when {
        if draft.all_day {
            ((a, b) == (draft.start, draft.end)).then_some(())?;
        } else if a.cmp(&b) != draft.start.cmp(&draft.end) || draft.start.abs_diff(a) >= DAY as u64 || draft.end.abs_diff(b) >= DAY as u64 {
            return None;
        }
    }
    if let Some(text) = text {
        return change(text, Some(uid), draft, now, when, None);
    }
    if uid.trim().is_empty() || uid.chars().any(char::is_control) || uid.contains(['\\', ';', ',']) {
        return None;
    }
    let mut out = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Smooth//Calendar//EN\r\nBEGIN:VEVENT\r\n");
    add(&mut out, &format!("UID:{uid}"));
    out.push_str(&modified(now)?);
    add(&mut out, &summary(&draft.title, ""));
    dates(&mut out, draft, when?, None)?;
    out.push_str("END:VEVENT\r\nEND:VCALENDAR\r\n");
    Some(out)
}

/// Replace only properties that changed. In particular keep every alarm, the original
/// folds and any extra properties supplied by the calendar server.
pub fn revise(text: &str, draft: &Draft, now: i64, to_local: &dyn Fn(i64) -> i64) -> Option<String> {
    change(text, None, draft, now, Some(resolve(draft, to_local)?), Some(to_local))
}

fn change(text: &str, uid: Option<&str>, draft: &Draft, now: i64, mut when: Option<(i64, i64)>, here: Option<&dyn Fn(i64) -> i64>) -> Option<String> {
    let body = unfolded(text);
    let doc = calendar(&body, draft.end)?;
    let (start, end) = doc.times(here)?;
    let fields = &doc.fields;
    let identity = fields.get("UID")?;
    if uid.is_some_and(|expected| identity.value != expected) {
        return None;
    }
    let title = fields.get("SUMMARY")?;
    let mut changes = modified(now)?;
    let mut replace = vec!["DTSTAMP", "LAST-MODIFIED"];
    if unescape(title.value) != draft.title {
        add(&mut changes, &summary(&draft.title, &title.suffix()));
        replace.push("SUMMARY");
    }
    if let Some(here) = here {
        let (a, b) = (start.local(here), end.local(here));
        if (draft.start, draft.end, draft.all_day) == (a, b, start.day) {
            when = None;
        } else if !start.day {
            utc(a, here)?;
            utc(b, here)?;
        }
    }
    if let Some(times) = when {
        dates(&mut changes, draft, times, Some((start, end)))?;
        replace.extend(["DTSTART", "DTEND", "DURATION"]);
    }
    let skip: Vec<_> = replace.iter().filter_map(|&name| fields.get(name).map(|p| p.index)).collect();
    let mut out = String::new();
    let mut index = 0;
    for line in text.split_inclusive('\n') {
        if !line.starts_with([' ', '\t']) {
            if index == identity.index {
                out.push_str(&changes);
            }
            index += 1;
        }
        if !skip.contains(&index.checked_sub(1)?) {
            out.push_str(line);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
