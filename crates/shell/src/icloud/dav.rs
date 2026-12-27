//! Direct, authenticated CalDAV. Discovery can follow Apple shard redirects. Individual
//! resource writes stay inside one collection and always carry a precondition.
use crate::account::Login;
use base64::{engine::general_purpose::STANDARD, Engine};
use smooth_core::caldav::{self, Lookup};
use smooth_core::connected::{Collection, Fault};
use smooth_core::date::Date;
use smooth_core::icloud::{Action, Calendar, Intent, Key, Row, Span, Status};
use smooth_core::ics::{
    self,
    write::{self, Draft},
};
use smooth_platform::{
    secure::{self, Response},
    util,
};

struct Request {
    url: String,
    method: &'static str,
    depth: Option<&'static str>,
    condition: Option<(&'static str, String)>,
    body: String,
}
type Transport<'a> = dyn FnMut(Request) -> Result<Response, Fault> + 'a;

fn authorization(login: &Login) -> Result<String, Fault> {
    let apple_id = &login.user;
    if apple_id.contains([':', '\r', '\n']) || !apple_id.contains('@') || apple_id.chars().any(char::is_whitespace) {
        return Err(Fault::SignIn);
    }
    // Accept the format shown on the Apple Account website. Do not request the account password.
    if login.secret.len() != 19 || login.secret.split('-').count() != 4 || !login.secret.split('-').all(|s| s.len() == 4 && s.bytes().all(|c| c.is_ascii_alphanumeric())) {
        return Err(Fault::SignIn);
    }
    Ok(format!("Basic {}", STANDARD.encode(format!("{apple_id}:{}", login.secret))))
}

fn transport(login: &Login) -> Result<impl FnMut(Request) -> Result<Response, Fault>, Fault> {
    let auth = authorization(login)?;
    Ok(move |r: Request| {
        if caldav::resolve(caldav::ROOT, &r.url)? != r.url {
            return Err(Fault::Invalid);
        }
        let mut headers = vec![("Authorization", auth.as_str())];
        if let Some(depth) = r.depth {
            headers.push(("Depth", depth));
        }
        if let Some((name, ref value)) = r.condition {
            headers.push((name, value));
        }
        if !r.body.is_empty() {
            headers.push(("Content-Type", if r.method == "PUT" { "text/calendar; charset=utf-8" } else { "application/xml; charset=utf-8" }));
        }
        secure::request(r.method, &r.url, &headers, r.body.as_bytes()).map_err(|_| Fault::Offline)
    })
}

fn failure(reply: &Response) -> Fault {
    match reply.status {
        403 | 404 | 410 => Fault::Unavailable,
        409 | 412 => Fault::Conflict,
        code => Fault::from_status(code, reply.retry_after),
    }
}
const NS: &str = r#"xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:s="http://calendarserver.org/ns/""#;
fn props(url: &str, depth: &'static str, properties: &str, redirect: bool, send: &mut Transport) -> Result<(String, String), Fault> {
    let body = format!("<d:propfind {NS}><d:prop>{properties}</d:prop></d:propfind>");
    let mut url = caldav::resolve(caldav::ROOT, url)?;
    for _ in 0..4 {
        let reply = send(Request { url: url.clone(), method: "PROPFIND", depth: Some(depth), condition: None, body: body.clone() })?;
        match reply.status {
            207 => return Ok((url, reply.body)),
            301 | 302 | 307 | 308 if redirect => {
                url = caldav::resolve(&url, reply.location.as_deref().ok_or(Fault::Invalid)?)?;
            }
            _ => return Err(failure(&reply)),
        }
    }
    Err(Fault::Invalid)
}

fn discover(send: &mut Transport) -> Result<(String, Vec<Collection>), Fault> {
    let (base, xml) = props(caldav::ROOT, "0", "<d:current-user-principal/>", true, send)?;
    let principal = caldav::discover(&base, &xml, Lookup::Principal)?;
    let (base, xml) = props(&principal, "0", "<c:calendar-home-set/>", true, send)?;
    let home = caldav::discover(&base, &xml, Lookup::Home)?;
    let (base, xml) = props(&home, "1", "<d:displayname/><d:resourcetype/><d:current-user-privilege-set/><c:supported-calendar-component-set/>", true, send)?;
    let groups = caldav::calendars(&base, &xml)?;
    let owner = principal.strip_prefix("https://").and_then(|s| s.split_once('/')).map(|(_, path)| path).filter(|s| !s.is_empty()).ok_or(Fault::Invalid)?;
    Ok((owner.into(), groups))
}

fn read(calendar: &str, span: Span, send: &mut Transport) -> Result<Vec<Row>, Fault> {
    // Broaden the UTC request for the local time zone, then filter on local days.
    let stamp = |day: Date| format!("{:04}{:02}{:02}T000000Z", day.y, day.m, day.d);
    let from = stamp(span.from.add(-1));
    let to = stamp(span.to.add(1));
    let body = format!(
        r#"<c:calendar-query {NS}><d:prop><d:getetag/><c:calendar-data/></d:prop>
        <c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{from}" end="{to}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
    );
    let reply = send(Request { url: calendar.into(), method: "REPORT", depth: Some("1"), condition: None, body })?;
    if reply.status != 207 {
        return Err(failure(&reply));
    }
    let mut rows = Vec::new();
    for file in caldav::report(calendar, &reply.body)? {
        let events = ics::events(&file.text, span.from, span.to, &util::to_local);
        let info = write::inspect(&file.text);
        let state = if events.len() == 1 && info.as_ref().is_some_and(|i| i.editable) && file.etag.is_some() { Status::Ready } else { Status::ReadOnly };
        let key = Key { href: file.href, etag: file.etag.unwrap_or_default(), uid: info.map(|i| i.uid).unwrap_or_default() };
        if rows.len() + events.len() > 20_000 {
            return Err(Fault::Invalid);
        }
        rows.extend(events.into_iter().map(|event| Row { key: key.clone(), event, state }));
    }
    Ok(rows)
}

fn get(url: &str, send: &mut Transport) -> Result<Response, Fault> {
    send(Request { url: url.to_owned(), method: "GET", depth: None, condition: None, body: String::new() })
}

fn same_event(text: &str, d: &Draft) -> bool {
    let at = Date::of(d.start);
    let events = ics::events(text, at, at.add(1), &util::to_local);
    matches!(events.as_slice(), [e] if e.title==d.title && e.all_day==d.all_day && e.start==d.start && e.end==d.end)
}

fn verify_create(url: &str, key: &Key, send: &mut Transport) -> Result<(), Fault> {
    let check = get(url, send)?;
    if check.status == 200 && write::inspect(&check.body).is_some_and(|info| info.uid == key.uid) {
        Ok(())
    } else if check.status >= 500 || check.status == 401 || check.status == 429 {
        Err(failure(&check))
    } else {
        Err(Fault::Conflict)
    }
}

fn write_one(calendar: &str, intent: &Intent, send: &mut Transport) -> Result<(), Fault> {
    let key = &intent.row.key;
    let url = caldav::member(calendar, &key.href)?;
    let draft = intent.row.draft();
    let (method, condition, body) = if intent.action == Action::Add {
        if intent.uncertain {
            return verify_create(&url, key, send);
        }
        let body = write::apply(None, &key.uid, &draft, intent.at, intent.when).ok_or(Fault::Conflict)?;
        ("PUT", ("If-None-Match", "*".into()), body)
    } else {
        if !caldav::strong(&key.etag) {
            return Err(Fault::Conflict);
        }
        // Never reconstruct an appointment from a title. Fetch the complete original and
        // keep its alarms, notes and extensions. The conditional write closes the GET race.
        let current = get(&url, send)?;
        match current.status {
            200 => {}
            404 | 410 if intent.action == Action::Delete => return Ok(()),
            403 | 404 | 410 => return Err(Fault::Conflict),
            _ => return Err(failure(&current)),
        }
        let info = write::inspect(&current.body).ok_or(Fault::Conflict)?;
        if !info.editable || info.uid != key.uid {
            return Err(Fault::Conflict);
        }
        if current.etag.as_deref() != Some(&key.etag) {
            if intent.action == Action::Edit && same_event(&current.body, &draft) {
                return Ok(());
            }
            return Err(Fault::Conflict);
        }
        let condition = ("If-Match", key.etag.clone());
        if intent.action == Action::Delete {
            ("DELETE", condition, String::new())
        } else {
            let body = write::apply(Some(&current.body), &key.uid, &draft, intent.at, intent.when).ok_or(Fault::Conflict)?;
            ("PUT", condition, body)
        }
    };
    let reply = send(Request { url: url.clone(), method, condition: Some(condition), depth: None, body })?;
    match reply.status {
        200 | 201 | 204 => Ok(()),
        404 | 410 if intent.action == Action::Delete => Ok(()),
        412 if intent.action == Action::Add => verify_create(&url, key, send),
        400 | 403 | 404 | 409 | 410 | 412 | 422 => Err(Fault::Conflict),
        _ => Err(failure(&reply)),
    }
}

fn sync(data: &mut Calendar, calendar: &str, today: Date, send: &mut Transport) -> Result<(), Fault> {
    let (_, xml) = props(calendar, "0", "<s:getctag/><d:sync-token/>", false, send)?;
    let tag = caldav::tag(&xml).zip(util::time_zone_key()).map(|pair| format!("{}\n{}", pair.0, pair.1));
    let span = data.window(today);
    if data.unchanged(span, tag.as_deref()) {
        return Ok(());
    }
    for intent in data.to_send() {
        match write_one(calendar, &intent, send) {
            Ok(()) => data.accept(&intent.row.key),
            Err(Fault::Conflict) => data.reject(&intent.row.key),
            Err(Fault::Offline) => {
                data.uncertain(&intent.row.key);
                return Err(Fault::Offline);
            }
            Err(e) => return Err(e),
        }
    }
    let rows = read(calendar, span, send)?;
    data.replace(span, tag, rows);
    if data.conflict() {
        Err(Fault::Conflict)
    } else {
        Ok(())
    }
}

impl crate::account::Source for Calendar {
    const NAME: &'static str = "iCloud";
    const FILE: &'static str = "icloud.dpapi";
    const USER: Option<&'static str> = None;
    const PROMPT: &'static str = "Enter your Apple Account email and an app-specific password.";
    const UNAVAILABLE: &'static str = "This calendar is unavailable.";
    const INTERVAL: u64 = 120;
    fn discover(login: &Login) -> Result<(String, Vec<Collection>), Fault> {
        discover(&mut transport(login)?)
    }
    fn transfer(&mut self, login: &Login, selected: &str) -> Result<(), Fault> {
        sync(self, selected, Date::of(util::local_now()), &mut transport(login)?)
    }
    fn pending(&self) -> usize {
        Calendar::pending(self)
    }
    fn discard(&mut self) {
        Calendar::discard(self);
    }
    fn append_since(&mut self, from: &Self, n: usize) {
        Calendar::append_since(self, from, n);
    }
}

#[cfg(test)]
mod tests;
