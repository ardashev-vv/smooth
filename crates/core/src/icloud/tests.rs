use super::*;

const URL: &str = "https://p11-caldav.icloud.com/10/calendars/family/";
fn today() -> Date {
    Date::new(2026, 12, 31)
}
fn fixture() -> Row {
    Row {
        key: Key { href: format!("{URL}one.ics"), uid: "one".into(), etag: "\"1\"".into() },
        event: Event { title: "Trip".into(), place: "Milan".into(), start: today().at(600), end: today().at(660), all_day: false },
        state: Status::Ready,
    }
}
fn calendar() -> Calendar {
    let mut c = Calendar::default();
    c.replace(c.window(today()), Some("tag".into()), vec![fixture()]);
    c
}

#[test]
fn date_fields_round_trip_all_day_inclusive_ends_and_timed_midnight() {
    let d = fields("Two days", "2026-12-31", "2027-01-01").unwrap();
    assert_eq!((d.start, d.end, d.all_day), (today().at(0), today().add(2).at(0), true));
    assert_eq!(form(&d), ("2026-12-31".into(), "2027-01-01".into()));
    let mid = fields("Midnight", "2026-12-31 00:00", "2026-12-31 00:30").unwrap();
    assert!(!mid.all_day);
    assert_eq!(form(&mid).0, "2026-12-31 00:00");
    for bad in ["2026-11-31", "2027-02-29", "2027-01-01xxx", "2026-00-15", "2027-01-01 10:60", "2026-12-30", "2027-01-01 12:00"] {
        assert!(fields("Title", "2026-12-31", bad).is_none());
    }
    assert!(fields("Title", "2027-01-01 16:00", "2027-01-01 15:59").is_none());
}
#[test]
fn renaming_a_meeting_keeps_the_seconds_outside_the_visible_time_field() {
    let mut before = fixture().draft();
    before.start += 23;
    before.end += 41;
    let (a, b) = form(&before);
    let after = edited(&before, "New name", &a, &b).unwrap();
    assert_eq!((after.start, after.end), (before.start, before.end));
    assert_eq!(after.title, "New name");
}

#[test]
fn ordinary_edits_are_bound_to_the_exact_server_version() {
    let mut c = calendar();
    let mut old = fixture();
    old.key.etag = "\"stale\"".into();
    assert_eq!(c.change(&old, None, 100, &|t| t), Err(Fault::Conflict));
    let mut d = fixture().draft();
    d.title = "New".into();
    c.change(&fixture(), Some(d), 100, &|t| t).unwrap();
    assert_eq!(c.rows()[0].event.title, "New");
    assert_eq!(c.rows()[0].event.place, "Milan");
    assert_eq!(c.change(&fixture(), None, 101, &|t| t), Err(Fault::Conflict));
    c.reject(&fixture().key);
    assert_eq!(c.rows()[0].state, Status::Conflict);
    assert!(c.to_send().is_empty());
    c.discard();
    assert_eq!(c.rows()[0].event.title, "Trip");
}

#[test]
fn a_deleted_event_or_recurring_instance_is_never_an_edit_target() {
    let mut c = calendar();
    let mut row = fixture();
    row.state = Status::ReadOnly;
    c.replace(c.window(today()), None, vec![row.clone()]);
    assert_eq!(c.change(&row, None, 100, &|t| t), Err(Fault::Conflict));
    c.replace(c.window(today()), None, vec![]);
    assert_eq!(c.change(&row, None, 101, &|t| t), Err(Fault::Conflict));
    assert_eq!(c.pending(), 0);
}

#[test]
fn retry_uses_one_resource_and_discard_does_not_remove_server_items() {
    let mut c = calendar();
    let d = fields("Birthday", "2026-12-31", "2026-12-31").unwrap();
    c.add(URL, d, "A434FA77-2738-4D0D-8382-23816BE57BAC", 100, &|t| t).unwrap();
    let mut saved: Calendar = serde_json::from_slice(&serde_json::to_vec(&c).unwrap()).unwrap();
    assert_eq!(saved.to_send(), c.to_send());
    assert_eq!(saved.to_send()[0].row.key.href, format!("{URL}A434FA77-2738-4D0D-8382-23816BE57BAC.ics"));
    saved.discard();
    assert_eq!(saved.rows(), vec![fixture()]);
}

#[test]
fn a_write_invalidates_the_fast_path_and_a_new_month_gets_a_fresh_report() {
    let mut c = calendar();
    let span = c.window(today());
    assert!(c.unchanged(span, Some("tag")));
    assert!(!c.unchanged(span, None));
    c.change(&fixture(), None, 100, &|t| t).unwrap();
    assert!(!c.unchanged(span, Some("tag")));
    assert_eq!(c.rows()[0].state, Status::Removing);
    c.accept(&fixture().key);
    assert!(c.rows().is_empty());
    assert!(!c.unchanged(span, Some("tag")));
    let next = today().add(750);
    c.focus(next);
    assert!(c.window(today()).contains(next));
    assert_ne!(c.window(today()), span);
}

#[test]
fn pending_changes_survive_an_in_flight_server_read() {
    let mut old = calendar();
    let mut current = old.clone();
    current.change(&fixture(), None, 100, &|t| t).unwrap();
    let mut updated = fixture();
    updated.key.etag = "\"v2\"".into();
    old.replace(old.window(today()), Some("tag2".into()), vec![updated]);
    old.append_since(&current, 0);
    assert_eq!(old.to_send()[0].row.key.etag, "\"1\"");
    assert_eq!(old.pending(), 1);
}
#[test]
fn offline_dates_are_fixed_at_entry_and_a_rename_does_not_change_the_clock() {
    let mut c = calendar();
    let mut d = fixture().draft();
    d.title = "New".into();
    c.change(&fixture(), Some(d.clone()), 100, &|t| t + 3 * 3600).unwrap();
    assert_eq!(c.to_send()[0].when, None);
    c.discard();
    d.start += 3600;
    d.end += 3600;
    c.change(&fixture(), Some(d.clone()), 101, &|t| t + 3 * 3600).unwrap();
    let restored: Calendar = serde_json::from_slice(&serde_json::to_vec(&c).unwrap()).unwrap();
    let pending = restored.to_send();
    assert_eq!(pending[0].when, Some((d.start - 3 * 3600, d.end - 3 * 3600)));
    c.discard();
    let mut stale = fixture();
    stale.event.start += 3600;
    assert_eq!(c.change(&stale, Some(d), 101, &|t| t + 3600), Err(Fault::Conflict));
}
