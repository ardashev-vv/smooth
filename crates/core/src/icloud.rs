//! A bounded calendar window and durable, conditional edits. Keep the display fields,
//! not the original appointments with their notes, invitations and attachments.
use crate::caldav::{member, strong};
use crate::connected::Fault;
use crate::date::{minutes, Date, DAY};
use crate::ics::{write::Draft, Event};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub from: Date,
    pub to: Date,
}
impl Span {
    pub fn contains(self, day: Date) -> bool {
        self.from <= day && day < self.to
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub href: String,
    pub etag: String,
    pub uid: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Ready,
    ReadOnly,
    Pending,
    Removing,
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub key: Key,
    pub event: Event,
    pub state: Status,
}
impl Row {
    pub fn dates(&self) -> String {
        let (start, end) = form(&self.draft());
        if start == end {
            start
        } else {
            format!("{start} – {end}")
        }
    }
    pub fn draft(&self) -> Draft {
        let e = &self.event;
        Draft { title: e.title.clone(), start: e.start, end: e.end, all_day: e.all_day }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Add,
    Edit,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub action: Action,
    pub row: Row,
    pub at: i64,
    /// UTC at the time of editing. None for an unchanged time or a deletion.
    pub when: Option<(i64, i64)>,
    /// A create may have reached the server even though no reply arrived.
    pub uncertain: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calendar {
    span: Option<Span>,
    requested: Option<Date>,
    tag: Option<String>,
    server: Vec<Row>,
    pending: Vec<Intent>,
}

impl Calendar {
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
    pub fn conflict(&self) -> bool {
        self.pending.iter().any(|e| e.row.state == Status::Conflict)
    }
    pub fn discard(&mut self) {
        self.pending.clear();
    }
    pub fn covers(&self, day: Date) -> bool {
        self.span.is_some_and(|s| s.contains(day.add(-35)) && s.contains(day.add(35)))
    }
    pub fn focus(&mut self, day: Date) {
        self.requested = (!self.covers(day)).then_some(day);
    }
    pub fn window(&self, today: Date) -> Span {
        if self.requested.is_none() {
            if let Some(span) = self.span {
                return span;
            }
        }
        let center = self.requested.unwrap_or(today);
        Span { from: center.add(-120), to: center.add(366) }
    }
    pub fn unchanged(&self, span: Span, tag: Option<&str>) -> bool {
        self.pending.is_empty() && self.span == Some(span) && tag.is_some() && self.tag.as_deref() == tag
    }
    pub fn replace(&mut self, span: Span, tag: Option<String>, server: Vec<Row>) {
        self.span = Some(span);
        self.server = server;
        self.tag = tag;
        self.requested = None;
    }
    pub fn append_since(&mut self, now: &Self, skip: usize) {
        self.pending.extend_from_slice(&now.pending[skip..]);
        if let Some(day) = now.requested {
            self.focus(day);
        }
    }
    pub fn rows(&self) -> Vec<Row> {
        let waiting: BTreeSet<_> = self.pending.iter().map(|p| &p.row.key.href).collect();
        let mut rows: Vec<_> = self.server.iter().filter(|r| !waiting.contains(&r.key.href)).cloned().collect();
        rows.extend(self.pending.iter().map(|p| p.row.clone()));
        rows.sort_by_key(|r| r.event.start);
        rows
    }
    pub fn add(&mut self, calendar: &str, draft: Draft, uuid: &str, at: i64, here: &dyn Fn(i64) -> i64) -> Result<(), Fault> {
        if uuid.is_empty() || !uuid.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
            return Err(Fault::Invalid);
        }
        let href = member(calendar, &format!("{uuid}.ics"))?;
        if self.server.iter().any(|r| r.key.href == href) {
            return Err(Fault::Conflict);
        }
        let key = Key { href, uid: uuid.to_owned(), etag: String::new() };
        let when = crate::ics::write::resolve(&draft, here).ok_or(Fault::Invalid)?;
        self.queue(key, Action::Add, draft, String::new(), at, Some(when))
    }
    /// None means an explicit, confirmed deletion. Absence from a report is never a write.
    pub fn change(&mut self, row: &Row, change: Option<Draft>, at: i64, here: &dyn Fn(i64) -> i64) -> Result<(), Fault> {
        let key = &row.key;
        if row.state != Status::Ready || !self.server.contains(row) {
            return Err(Fault::Conflict);
        }
        if !strong(&key.etag) || key.uid.is_empty() {
            return Err(Fault::Conflict);
        }
        let (action, draft) = match change {
            Some(d) => (Action::Edit, d),
            None => (Action::Delete, row.draft()),
        };
        let same_dates = (row.event.start, row.event.end, row.event.all_day) == (draft.start, draft.end, draft.all_day);
        let when = if same_dates { None } else { Some(crate::ics::write::resolve(&draft, here).ok_or(Fault::Invalid)?) };
        self.queue(key.clone(), action, draft, row.event.place.clone(), at, when)
    }
    fn queue(&mut self, key: Key, action: Action, draft: Draft, place: String, at: i64, when: Option<(i64, i64)>) -> Result<(), Fault> {
        if self.pending.len() >= 32 {
            return Err(Fault::Save);
        }
        if !draft.valid() {
            return Err(Fault::Invalid);
        }
        if self.pending.iter().any(|p| p.row.key.href == key.href) {
            return Err(Fault::Conflict);
        }
        let Draft { title, start, end, all_day } = draft;
        let event = Event { title, start, end, all_day, place };
        let state = if action == Action::Delete { Status::Removing } else { Status::Pending };
        self.pending.push(Intent { action, row: Row { key, event, state }, at, when, uncertain: false });
        Ok(())
    }
    pub fn to_send(&self) -> Vec<Intent> {
        self.pending.iter().filter(|p| p.row.state != Status::Conflict).cloned().collect()
    }
    pub fn reject(&mut self, key: &Key) {
        if let Some(p) = self.pending.iter_mut().find(|p| p.row.key == *key) {
            p.row.state = Status::Conflict;
        }
    }
    pub fn uncertain(&mut self, key: &Key) {
        if let Some(p) = self.pending.iter_mut().find(|p| p.row.key == *key && p.action == Action::Add) {
            p.uncertain = true;
        }
    }
    pub fn accept(&mut self, key: &Key) {
        if let Some(i) = self.pending.iter().position(|p| p.row.key == *key) {
            let mut p = self.pending.remove(i);
            self.server.retain(|r| r.key.href != key.href);
            if p.action != Action::Delete {
                // In case the refresh fails, show the accepted text without reusing an old ETag.
                p.row.state = Status::ReadOnly;
                self.server.push(p.row);
            }
            self.tag = None;
        }
    }
}

pub fn form(d: &Draft) -> (String, String) {
    let print = |at| {
        let date = Date::of(at).key();
        if d.all_day {
            date
        } else {
            let m = minutes(at);
            format!("{date} {:02}:{:02}", m / 60, m % 60)
        }
    };
    (print(d.start), print(if d.all_day { d.end - DAY } else { d.end }))
}

/// The UI shows the last included date. iCalendar stores the exclusive end.
pub fn fields(title: &str, start: &str, end: &str) -> Option<Draft> {
    let parse = |s: &str| {
        let s = s.trim();
        let date = Date::parse(s.get(..10)?)?;
        if !(1900..=9999).contains(&date.y) || date.key() != s.get(..10)? {
            return None;
        }
        if s.len() == 10 {
            return Some((date.at(0), true));
        }
        let h: i64 = s.get(11..13)?.parse().ok()?;
        let m: i64 = s.get(14..16)?.parse().ok()?;
        if !(0..24).contains(&h) || !(0..60).contains(&m) || s.get(10..)? != format!(" {h:02}:{m:02}") {
            return None;
        }
        Some((date.at(h * 60 + m), false))
    };
    let (a, all_day) = parse(start)?;
    let (b, same) = parse(end)?;
    let d = Draft { title: title.trim().into(), start: a, end: if all_day { b + DAY } else { b }, all_day };
    (all_day == same && d.valid()).then_some(d)
}

pub fn edited(original: &Draft, title: &str, start: &str, end: &str) -> Option<Draft> {
    let mut d = fields(title, start, end)?;
    let (a, b) = form(original);
    if start.trim() == a {
        d.start = original.start;
    }
    if end.trim() == b {
        d.end = original.end;
    }
    d.valid().then_some(d)
}

#[cfg(test)]
mod tests;
