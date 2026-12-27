//! Apple CalDAV discovery and multistatus parsing. Only successful properties belong
//! to a response. An unreadable report must leave the previous snapshot in place.
use crate::connected::{Collection, Fault};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::BTreeSet;

pub const ROOT: &str = "https://caldav.icloud.com/";
const DAV: &str = "DAV:";
const CAL: &str = "urn:ietf:params:xml:ns:caldav";
const SERVER: &str = "http://calendarserver.org/ns/";

pub enum Lookup {
    Principal,
    Home,
}
pub struct Resource {
    pub href: String,
    pub etag: Option<String>,
    pub text: String,
}

fn apple(host: &str) -> bool {
    host == "caldav.icloud.com" || host.strip_prefix('p').and_then(|s| s.strip_suffix("-caldav.icloud.com")).is_some_and(|s| (1..=4).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
}

/// Absolute Apple URLs, absolute paths and relative resource names only. Never forward a
/// credential to a different service, a different port or a network-path reference.
pub fn resolve(base: &str, href: &str) -> Result<String, Fault> {
    if href.is_empty() || href.len() > 4096 || href.starts_with("//") {
        return Err(Fault::Invalid);
    }
    let raw = if href.starts_with("https://") {
        href.to_owned()
    } else if href.starts_with('/') {
        let host = base.strip_prefix("https://").and_then(|s| s.split_once('/')).ok_or(Fault::Invalid)?.0;
        format!("https://{host}{href}")
    } else if !href.contains(':') && base.ends_with('/') {
        format!("{base}{href}")
    } else {
        return Err(Fault::Invalid);
    };
    let (host, path) = raw.strip_prefix("https://").and_then(|s| s.split_once('/')).ok_or(Fault::Invalid)?;
    let host = host.strip_suffix(":443").unwrap_or(host).to_ascii_lowercase();
    if !apple(&host)
        || path.starts_with('/')
        || path.contains("//")
        || path.split('/').any(|p| matches!(p, "." | ".."))
        || path.bytes().any(|b| !b.is_ascii_graphic() || matches!(b, b'?' | b'#' | b'\\' | b'<' | b'>' | b'"'))
    {
        return Err(Fault::Invalid);
    }
    for escape in path.split('%').skip(1) {
        let hex = escape.get(..2).ok_or(Fault::Invalid)?;
        if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Fault::Invalid);
        }
        let b = u8::from_str_radix(hex, 16).map_err(|_| Fault::Invalid)?;
        if b.is_ascii_control() || matches!(b, b'/' | b'\\' | b'%' | b'.' | b'?' | b'#') {
            return Err(Fault::Invalid);
        }
    }
    Ok(format!("https://{host}/{path}"))
}

/// A resource must be immediately inside the selected calendar.
pub fn member(calendar: &str, href: &str) -> Result<String, Fault> {
    let url = resolve(calendar, href)?;
    let name = url.strip_prefix(calendar).ok_or(Fault::Invalid)?;
    if !calendar.ends_with('/') || name.is_empty() || name.contains('/') {
        return Err(Fault::Invalid);
    }
    Ok(url)
}

fn parse(body: &str) -> Result<Document<'_>, Fault> {
    let options = ParsingOptions { allow_dtd: false, nodes_limit: 250_000, ..Default::default() };
    let doc = Document::parse_with_options(body, options).map_err(|_| Fault::Invalid)?;
    let root = doc.root_element();
    if !root.has_tag_name((DAV, "multistatus"))
        || root.children().any(|n| n.is_element() && !n.has_tag_name((DAV, "response")) && !n.has_tag_name((DAV, "sync-token")) && !n.has_tag_name((DAV, "responsedescription")))
    {
        return Err(Fault::Invalid);
    }
    Ok(doc)
}

type Element<'a> = Node<'a, 'a>;
fn child<'a>(node: Element<'a>, ns: &str, name: &str) -> Option<Element<'a>> {
    node.children().find(|n| n.has_tag_name((ns, name)))
}
fn value<'a>(n: Element<'a>) -> Option<&'a str> {
    n.text().map(str::trim).filter(|s| !s.is_empty())
}
fn prop<'a>(response: Element<'a>, ns: &str, name: &str) -> Option<Element<'a>> {
    response.children().filter(|n| n.has_tag_name((DAV, "propstat"))).find_map(|s| {
        let code = child(s, DAV, "status").and_then(value)?.split_whitespace().nth(1)?;
        if code != "200" {
            return None;
        }
        child(child(s, DAV, "prop")?, ns, name)
    })
}
fn directory(base: &str, href: &str) -> Result<String, Fault> {
    let mut url = resolve(base, href)?;
    if !url.ends_with('/') {
        url.push('/');
    }
    Ok(url)
}
pub fn discover(base: &str, body: &str, lookup: Lookup) -> Result<String, Fault> {
    let doc = parse(body)?;
    let (ns, name) = match lookup {
        Lookup::Principal => (DAV, "current-user-principal"),
        Lookup::Home => (CAL, "calendar-home-set"),
    };
    let mut links = doc.root_element().children().filter(|n| n.has_tag_name((DAV, "response"))).filter_map(|r| child(prop(r, ns, name)?, DAV, "href").and_then(value));
    let target = links.next().ok_or(Fault::Unavailable)?;
    if links.next().is_some() {
        return Err(Fault::Invalid);
    }
    directory(base, target)
}

fn writable(r: Element<'_>) -> bool {
    let Some(kind) = prop(r, DAV, "resourcetype") else {
        return false;
    };
    if child(kind, CAL, "calendar").is_none() || child(kind, SERVER, "subscribed").is_some() {
        return false;
    }
    if prop(r, CAL, "supported-calendar-component-set").is_some_and(|set| !set.children().any(|n| n.has_tag_name((CAL, "comp")) && n.attribute("name") == Some("VEVENT"))) {
        return false;
    }
    let Some(privileges) = prop(r, DAV, "current-user-privilege-set") else {
        return false;
    };
    let has = |name| privileges.children().filter(|n| n.has_tag_name((DAV, "privilege"))).any(|p| child(p, DAV, name).is_some());
    has("all") || has("write") || (has("write-content") && has("bind") && has("unbind"))
}

pub fn calendars(home: &str, body: &str) -> Result<Vec<Collection>, Fault> {
    let doc = parse(body)?;
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for r in doc.root_element().children().filter(|n| n.has_tag_name((DAV, "response")) && writable(*n)) {
        let href = child(r, DAV, "href").and_then(value).ok_or(Fault::Invalid)?;
        let id = directory(home, href)?;
        let name = prop(r, DAV, "displayname").and_then(value).ok_or(Fault::Invalid)?;
        if !id.strip_prefix(home).is_some_and(|part| !part.is_empty() && !part.trim_end_matches('/').contains('/')) || !ids.insert(id.clone()) {
            return Err(Fault::Invalid);
        }
        out.push(Collection { id, name: name.to_string() });
    }
    Ok(out)
}

pub fn tag(body: &str) -> Option<String> {
    let doc = parse(body).ok()?;
    let response = child(doc.root_element(), DAV, "response")?;
    prop(response, SERVER, "getctag").or_else(|| prop(response, DAV, "sync-token")).and_then(value).map(str::to_owned)
}

pub fn strong(etag: &str) -> bool {
    etag.len() >= 2 && etag.len() <= 1024 && etag.starts_with('"') && etag.ends_with('"') && etag.as_bytes()[1..etag.len() - 1].iter().all(|b| b.is_ascii_graphic() && *b != b'"')
}

pub fn report(calendar: &str, body: &str) -> Result<Vec<Resource>, Fault> {
    let doc = parse(body)?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for r in doc.root_element().children().filter(|n| n.has_tag_name((DAV, "response"))) {
        let href = member(calendar, child(r, DAV, "href").and_then(value).ok_or(Fault::Invalid)?)?;
        let text = prop(r, CAL, "calendar-data").ok_or(Fault::Invalid)?.children().filter(Node::is_text).filter_map(|n| n.text()).collect::<String>();
        if !seen.insert(href.clone()) || text.len() > 1024 * 1024 || !text.trim().starts_with("BEGIN:VCALENDAR") || !text.trim().ends_with("END:VCALENDAR") {
            return Err(Fault::Invalid);
        }
        let etag = prop(r, DAV, "getetag").and_then(value).filter(|s| strong(s)).map(str::to_owned);
        out.push(Resource { href, etag, text: text.trim().to_owned() });
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
