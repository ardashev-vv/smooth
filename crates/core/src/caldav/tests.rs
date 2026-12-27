use super::*;

const HOME: &str = "https://p21-caldav.icloud.com/123/calendars/";
const CAL: &str = "https://p21-caldav.icloud.com/123/calendars/work/";

fn multi(responses: &str) -> String {
    format!(r#"<x:multistatus xmlns:x="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:s="http://calendarserver.org/ns/">{responses}</x:multistatus>"#)
}
fn response(path: &str, props: &str) -> String {
    format!("<x:response><x:href>{path}</x:href><x:propstat><x:prop>{props}</x:prop><x:status>HTTP/1.1 200 OK</x:status></x:propstat></x:response>")
}

#[test]
fn discovery_uses_the_returned_apple_shard_and_successful_properties() {
    let v = multi(&response("/", "<x:current-user-principal><x:href>/123/principal/</x:href></x:current-user-principal>"));
    let principal = discover(ROOT, &v, Lookup::Principal).unwrap();
    assert_eq!(principal, "https://caldav.icloud.com/123/principal/");
    let v = multi(&response("/123/principal/", "<c:calendar-home-set><x:href>https://p21-caldav.icloud.com:443/123/calendars</x:href></c:calendar-home-set>"));
    assert_eq!(discover(&principal, &v, Lookup::Home).unwrap(), HOME);
    assert!(discover(&principal, &v.replace("200 OK", "404 Not Found"), Lookup::Home).is_err());
}

#[test]
fn addresses_are_limited_to_https_apple_caldav_and_direct_children() {
    for h in [
        "http://caldav.icloud.com/",
        "//elsewhere.invalid/",
        "https://p20-caldav.icloud.com.example/",
        "https://caldav.icloud.com:444/",
        "/123/../456",
        "/%2e%2E/test",
        "/%2Ftest",
        "https://user@caldav.icloud.com/",
        "/file\\other",
        "/path?query",
        "/path%0d%0a",
        "/%252e%252e/",
    ] {
        assert!(resolve(ROOT, h).is_err(), "{h}");
    }
    assert!(member(CAL, "/123/calendars/other/test.ics").is_err());
    assert!(member(CAL, "folder/event.ics").is_err());
    assert!(member(CAL, "https://p22-caldav.icloud.com/123/calendars/work/test.ics").is_err());
    assert_eq!(member(CAL, "test%20a.ics").unwrap(), format!("{CAL}test%20a.ics"));
}

#[test]
fn only_writable_event_calendars_are_listed() {
    let props = r#"<x:resourcetype><x:collection/><c:calendar/></x:resourcetype>
    <x:displayname>Work &amp; Travel</x:displayname>
    <c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
    <x:current-user-privilege-set><x:privilege><x:write/></x:privilege></x:current-user-privilege-set>"#;
    let v = multi(
        &[
            response("/123/calendars/work/", props),
            response("notes/", &props.replace("VEVENT", "VTODO")),
            response("subscribed/", &props.replace("x:write", "x:read")),
            response("plain/", &props.replace("c:calendar", "x:collection")),
        ]
        .concat(),
    );
    assert_eq!(calendars(HOME, &v).unwrap(), [Collection { id: CAL.into(), name: "Work & Travel".into() }]);
}

#[test]
fn an_incomplete_or_duplicate_report_never_becomes_an_empty_calendar() {
    let props = "<x:getetag>&quot;v1&quot;</x:getetag><c:calendar-data>BEGIN:VCALENDAR&#13;\nSUMMARY:A &amp; B&#13;\nEND:VCALENDAR</c:calendar-data>";
    let r = response("/123/calendars/work/item.ics", props);
    let list = report(CAL, &multi(&r)).unwrap();
    assert_eq!(list[0].etag.as_deref(), Some("\"v1\""));
    assert!(list[0].text.contains("SUMMARY:A & B"));
    for xml in [String::from(""), multi(&r.repeat(2)), multi(&r.replace("200 OK", "403 Forbidden")), multi(&response("not.ics", "<x:getetag>no data</x:getetag>")), "<multistatus/>".to_string()] {
        assert!(report(CAL, &xml).is_err());
    }
    assert!(report(CAL, &multi("")).unwrap().is_empty());
    assert!(report(CAL, &multi(&r.replace("&quot;v1&quot;", "W/&quot;v1&quot;"))).unwrap()[0].etag.is_none());
}

#[test]
fn a_change_tag_is_only_a_hint() {
    assert_eq!(tag(&multi(&response(CAL, "<s:getctag>123-45</s:getctag>"))).as_deref(), Some("123-45"));
    assert_eq!(tag(&multi(&response(CAL, "<x:displayname>X</x:displayname>"))), None);
    assert_eq!(tag("invalid"), None);
}
#[test]
fn a_standard_response_description_and_xml_framing_whitespace_are_accepted() {
    let r = response("one.ics", "<c:calendar-data>\nBEGIN:VCALENDAR\nEND:VCALENDAR\n</c:calendar-data>");
    let body = multi(&format!("{r}<x:responsedescription>OK</x:responsedescription>"));
    let v = report(CAL, &body).unwrap();
    assert!(v[0].text.starts_with("BEGIN:"));
}
