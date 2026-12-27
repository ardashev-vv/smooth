use super::*;
use crate::date::{Date, DAY};
use crate::ics::{events, TITLE};

fn day() -> Date {
    Date::new(2026, 12, 24)
}

fn lunch() -> Draft {
    Draft { title: "Lunch".into(), start: day().at(720), end: day().at(780), all_day: false }
}

fn calendar(body: &str) -> String {
    format!("BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nUID:a\nSUMMARY:Lunch\n{body}\nEND:VEVENT\nEND:VCALENDAR\n")
}

fn check(text: &str, want: &Draft, local: &dyn Fn(i64) -> i64) {
    let first = Date::of(want.start);
    let list = events(text, first, first.add(1), local);
    assert_eq!(list.len(), 1, "{text}");
    let e = &list[0];
    assert_eq!((&e.title, e.start, e.end, e.all_day), (&want.title, want.start, want.end, want.all_day), "{text}");
    assert!(inspect(text).unwrap().editable);
}

#[test]
fn create_utc_and_fold_at_character_boundaries() {
    let mut d = lunch();
    d.title = format!(r"{}\, coffee; tea", "🍰чай".repeat(20));
    let here = |u| u + 3600;
    let text = create(&d, "test@example.com", day().at(60) + 1, &here).unwrap();
    assert!(text.contains("DTSTART:20261224T110000Z\r\n"));
    assert!(text.contains("DTEND:20261224T120000Z\r\n"));
    assert!(text.contains("DTSTAMP:20261224T010001Z\r\n"));
    assert!(text.contains("LAST-MODIFIED:20261224T010001Z\r\n"));
    assert!(text.contains("\r\n "));
    assert!(text.replace("\r\n ", "").contains(r"\\\, coffee\; tea"));
    assert!(text.lines().all(|l| l.len() <= 75));
    assert!(!text.replace("\r\n", "").contains(['\r', '\n']));
    assert_eq!(inspect(&text).unwrap().uid, "test@example.com");
    check(&text, &d, &here);
}

#[test]
fn whole_days_have_an_exclusive_end_and_no_offset() {
    let d = Draft { start: day().at(0), end: day().add(3).at(0), all_day: true, ..lunch() };
    let here = |u| u - 7200;
    let text = create(&d, "a", 0, &here).unwrap();
    assert!(text.contains("DTSTART;VALUE=DATE:20261224\r\n"));
    assert!(text.contains("DTEND;VALUE=DATE:20261227\r\n"));
    check(&text, &d, &here);
    let timed = revise(&text, &lunch(), 0, &here).unwrap();
    check(&timed, &lunch(), &here);
    check(&revise(&timed, &d, 0, &here).unwrap(), &d, &here);
}

#[test]
fn unsupported_resources_are_read_only() {
    for line in [
        "RRULE:FREQ=DAILY",
        "EXRULE:FREQ=MONTHLY",
        "RDATE:20270101T120000",
        "EXDATE:20261224T120000",
        "RECURRENCE-ID:20261224T120000",
        "ATTENDEE;CN=Guest:mailto:guest@example.org",
        "organizer:mailto:owner@example.org",
        "status:cancelled",
        "SUMMARY:Other",
        "DTSTART:20261224T140000",
        "DTEND:20261222T110000",
        "DURATION:PT1H\nDTEND:20261224T130000",
        "DTEND:20261224T240000",
        "DTEND;VALUE=DATE:20261225",
        "BEGIN:VALARM\nEND:VTODO",
        "broken",
        "END:VEVENT\nBEGIN:VEVENT\nUID:a",
    ] {
        let text = calendar(&format!("DTSTART:20261224T120000\n{line}"));
        assert!(!inspect(&text).is_some_and(|i| i.editable), "{line}");
        assert!(revise(&text, &lunch(), 0, &|u| u).is_none());
    }
    let series = calendar("DTSTART:20261224T120000\nRRULE:FREQ=WEEKLY");
    assert_eq!(inspect(&series), Some(Info { uid: "a".into(), editable: false }));
    let long = calendar("DTSTART:20261224T120000").replace("Lunch", &"ю".repeat(TITLE + 1));
    assert!(!inspect(&long).is_some_and(|i| i.editable));
}

#[test]
fn reject_inconsistent_and_unrepresentable_drafts() {
    let d = lunch();
    for bad in [
        Draft { start: d.end + 1, ..d.clone() },
        Draft { all_day: true, ..d.clone() },
        Draft { end: i64::MAX, ..d.clone() },
        Draft { title: "  ".into(), ..d.clone() },
        Draft { title: "x".repeat(TITLE + 1), ..d.clone() },
        Draft { title: "x\0".into(), ..d.clone() },
        Draft { start: day().at(0), end: day().at(0), all_day: true, ..d.clone() },
        Draft { start: day().at(0), end: day().at(0) + DAY + 1, all_day: true, ..d.clone() },
    ] {
        assert!(!bad.valid(), "{bad:?}");
        assert!(create(&bad, "a", 0, &|u| u).is_none(), "{bad:?}");
    }
    for uid in ["", "a\r\nATTENDEE:x", "\0"] {
        assert!(create(&d, uid, 0, &|u| u).is_none());
    }
}

#[test]
fn rename_only_the_event_and_keep_apple_fields_and_alarms_verbatim() {
    let unchanged = "DTSTART:20261224T120000\r\nDURATION:PT1H\r\nLOCATION:Room 1\r\nDESCRIPTION:One\\nTwo\r\n\t🍋\r\nX-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\nBEGIN:VALARM\r\nUID:not-the-event\r\nSUMMARY:Lunch\r\nTRIGGER:-PT15M\r\nDURATION:PT5M\r\nREPEAT:2\r\nACTION:DISPLAY\r\nEND:VALARM";
    let input = calendar("DTSTAMP:20261101T100000Z\nLAST-MODIFIED:20261101T100000Z\n@").replace("SUMMARY:Lunch", "SUMMARY;LANGUAGE=en:Lu\n nch").replace('\n', "\r\n").replace('@', unchanged);
    let d = Draft { title: "Cake; чай".into(), ..lunch() };
    let revised = revise(&input, &d, 0, &|u| u - 7200).unwrap();
    assert!(revised.contains(unchanged));
    assert!(revised.contains(r"SUMMARY;LANGUAGE=en:Cake\; чай"));
    assert_eq!(revised.matches("DTSTAMP:").count(), 1);
    assert_eq!(revised.matches("LAST-MODIFIED:").count(), 1);
    assert!(revised.contains("DTSTAMP:19700101T000000Z"));
    assert!(revised.contains("LAST-MODIFIED:19700101T000000Z"));
    assert_eq!(inspect(&revised).unwrap().uid, "a");
    check(&revised, &d, &|u| u - 7200);
    let moved = Draft { start: d.start + 60, end: d.end + 1, ..d };
    let changed = revise(&revised, &moved, 0, &|u| u - 7200).unwrap();
    assert!(changed.contains("DTSTART:20261224T120100\r\n"));
    assert!(changed.contains("DTEND:20261224T130001\r\n"));
    assert_eq!(changed.matches("DURATION:").count(), 1);
    check(&changed, &moved, &|u| u - 7200);
}

#[test]
fn no_end_means_an_instant_or_a_single_whole_day() {
    for (field, start, end, all_day) in [("DTSTART:20261224T110000Z", lunch().start, lunch().start, false), ("DTSTART;VALUE=DATE:20261224", day().at(0), day().at(0) + DAY, true)] {
        let d = Draft { title: "New".into(), start, end, all_day };
        let text = revise(&calendar(field), &d, 0, &|u| u + 3600).unwrap();
        assert!(!text.contains("DTEND"));
        assert!(text.contains(field));
        check(&text, &d, &|u| u + 3600);
        let with_end = Draft { end: end + DAY, ..d };
        check(&revise(&text, &with_end, 0, &|u| u + 3600).unwrap(), &with_end, &|u| u + 3600);
    }
}

#[test]
fn local_spring_gap_and_fall_overlap_cannot_be_chosen() {
    let change = day().at(120);
    for delta in [1800, 3600, 7200] {
        let ways: [&dyn Fn(i64) -> i64; 2] = [&|u| if u < change { u } else { u + delta }, &|u| if u < change { u + delta } else { u }];
        for here in ways {
            for t in [change, change + delta / 2, change + delta - 1] {
                let d = Draft { start: t, ..lunch() };
                assert!(create(&d, "a", 0, here).is_none());
                assert!(revise(&calendar("DTSTART:20261224T120000"), &d, 0, here).is_none());
            }
            let d = Draft { start: change - 1, end: change + delta, ..lunch() };
            check(&create(&d, "a", 0, here).unwrap(), &d, here);
        }
    }
}

const ZONE: &str = "BEGIN:VTIMEZONE\nTZID:Test/NY\nBEGIN:DAYLIGHT\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nDTSTART:19700308T020000\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\nEND:DAYLIGHT\nBEGIN:STANDARD\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nDTSTART:19701101T020000\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\nEND:STANDARD\nEND:VTIMEZONE";

fn ny(start: &str) -> String {
    calendar(&format!("DTSTART;TZID=\"Test/NY\":{start}\nDURATION:PT1H")).replace("BEGIN:VEVENT", &format!("{ZONE}\nBEGIN:VEVENT"))
}

#[test]
fn preserve_the_zone_when_moving_from_winter_to_summer() {
    let here = |u| u + 3600;
    let text = ny("20261224T060000");
    check(&text, &lunch(), &here);
    let renamed = Draft { title: "Later".into(), ..lunch() };
    let same = revise(&text, &renamed, 0, &here).unwrap();
    assert!(same.contains("DTSTART;TZID=\"Test/NY\":20261224T060000\nDURATION:PT1H"));
    let start = Date::new(2027, 7, 4).at(720);
    let d = Draft { start, end: start + 3600, ..renamed };
    let moved = revise(&same, &d, 0, &here).unwrap();
    assert!(moved.contains(ZONE));
    assert!(moved.contains("DTSTART;TZID=\"Test/NY\":20270704T070000"));
    assert!(moved.contains("DTEND;TZID=\"Test/NY\":20270704T080000"));
    check(&moved, &d, &here);
}

#[test]
fn a_broken_resource_cannot_be_deleted_or_replaced() {
    let source = calendar("DTSTART:20261224T120000");
    for invalid in [
        source.replace("UID:a", "UID:a\nUID:a"),
        source.replace("UID:a\n", ""),
        source.replace("SUMMARY:", "SUMMARY;ENCODING=BASE64:"),
        source.replace("SUMMARY:", "SUMMARY;VALUE=URI:"),
        source.replace("SUMMARY:", "SUMMARY;bad:"),
        source.replace("BEGIN:VEVENT", "METHOD:REQUEST\nBEGIN:VEVENT"),
        source.replace("END:VEVENT", "END:VEVENT\nBEGIN:VTODO\nEND:VTODO"),
        source.replace("END:VCALENDAR", ""),
        source.replace("VERSION:2.0", "VERSION:2.0\nVERSION:2.0"),
        source.replace("VERSION:2.0", "VERSION:1.0"),
        source.replace("DTSTART:", "DTSTART;VALUE=DATE:"),
        source.replace("DTSTART:", "DTSTART;VALUE=DATE-TIME;VALUE=DATE-TIME:"),
        source.replace("DTSTART:", "DTSTART;TZID=UTC;TZID=UTC:"),
        source.replace("DTSTART:", "DTSTART;:"),
        source.replace("20261224T120000", "20261224X120000"),
        source.replace("20261224T120000", "20261224T120000junk"),
        source.replace("20261224T120000", "20261224T126000"),
        source.replace("20261224T120000", "20260229T120000"),
        source.replace("END:VEVENT", "DTSTAMP:20261224T130000\nEND:VEVENT"),
    ] {
        assert!(!inspect(&invalid).is_some_and(|i| i.editable), "{invalid}");
        assert!(revise(&invalid, &lunch(), 0, &|u| u).is_none());
    }
}

#[test]
fn durations_must_be_whole_and_in_order() {
    for value in ["P1DT", "PT10M1H", "P1W2D", "P1D5D", "PT1H1H", "P0D", "P12M", "P9999999999999999999D", "PT9223372036854775807S"] {
        let input = calendar(&format!("DTSTART:20261224T120000\nDURATION:{value}"));
        assert!(!inspect(&input).is_some_and(|i| i.editable), "{value}");
        assert!(revise(&input, &lunch(), 0, &|u| u).is_none());
    }
    for value in ["PT2S", "PT10M", "PT1H", "P1DT4H40M2S", "P1W", "+P3D"] {
        let input = calendar(&format!("DTSTART:20261224T120000\nDURATION:{value}"));
        assert!(inspect(&input).unwrap().editable, "{value}");
    }
}

#[test]
fn incomplete_zones_are_read_only() {
    let source = ny("20261224T120000");
    for invalid in [
        source.replace("TZID:Test/NY", "TZID:Other\nTZID:Test/NY"),
        source.replace("TZID:Test/NY", "TZID:Test/NY\nRRULE:FREQ=YEARLY"),
        source.replace("END:DAYLIGHT", "TZID:Test/NY\nEND:DAYLIGHT"),
        source.replace("TZOFFSETTO:-0400", "TZOFFSETTO:-2360"),
        source.replace("TZOFFSETTO:-0400", "TZOFFSETTO:-0000"),
        source.replace("BYDAY=2SU", "BYDAY=0SU"),
        source.replace("BYDAY=2SU", "BYDAY=-9223372036854775808SU"),
        source.replace("BYDAY=2SU", "BYDAY=2SU;BYHOUR=10"),
        source.replace("BYMONTH=3;", ""),
        source.replace("BYMONTH=3;", "BYMONTH=3;BYMONTH=2;"),
        source.replace("RRULE:FREQ=YEARLY", "RRULE:FREQ=YEARLY;COUNT=4;UNTIL=20300101T000000Z"),
        source.replace("DTSTART:19700308T020000", "DTSTART:19700308T020000,19700308T030000"),
        source.replace("TZOFFSETFROM:-0500", "TZOFFSETFROM:-0500\nTZOFFSETFROM:-0500"),
    ] {
        assert!(!inspect(&invalid).is_some_and(|i| i.editable), "{invalid}");
    }
}

#[test]
fn calendar_form_limits_apply_to_the_writer() {
    let first = Date::new(1900, 1, 1).at(0);
    let last = Date::new(9999, 12, 31).at(0);
    let whole = Draft { start: first, end: last, all_day: true, ..lunch() };
    assert!(whole.valid());
    assert!(create(&whole, "a", 0, &|u| u).is_some());
    for d in [Draft { start: first - DAY, ..whole.clone() }, Draft { end: last + 1, ..lunch() }, Draft { title: " Lunch ".into(), ..lunch() }] {
        assert!(!d.valid(), "{d:?}");
        assert!(create(&d, "a", 0, &|u| u).is_none(), "{d:?}");
    }
}

#[test]
fn moving_an_ambiguous_wall_time_is_unsafe_in_either_zone() {
    let change = day().at(120);
    let original = calendar("DTSTART:20261224T023000");
    let here = |u| if u < change { u + 3600 } else { u };
    assert!(revise(&original, &lunch(), 0, &here).is_none());
    let original = ny("20261224T060000");
    for h in [5, 6] {
        let start = Date::new(2027, 11, 7).at(h * 60 + 30);
        let d = Draft { start, end: start + 900, ..lunch() };
        assert!(revise(&original, &d, 0, &|u| u).is_none());
    }
}

#[test]
fn hours_are_elapsed_time_even_when_the_local_clock_jumps() {
    let day = Date::new(2027, 3, 14);
    let ny = |u| u - if u < day.at(420) { 5 * 3600 } else { 4 * 3600 };
    let source = calendar("DTSTART:20270314T063000Z\nDURATION:PT2H");
    let d = Draft { start: day.at(90), end: day.at(270), ..lunch() };
    check(&source, &d, &ny);
    let renamed = revise(&source, &Draft { title: "Later".into(), ..d.clone() }, 0, &ny).unwrap();
    assert!(renamed.contains("DTSTART:20270314T063000Z\nDURATION:PT2H"));
    let moved = Draft { start: day.at(75), ..d.clone() };
    let changed = revise(&source, &moved, 0, &ny).unwrap();
    assert!(changed.contains("DTSTART:20270314T061500Z"));
    assert!(changed.contains("DTEND:20270314T083000Z"));
    check(&changed, &moved, &ny);
    check(&calendar("DTSTART:20270314T013000\nDURATION:PT2H"), &d, &ny);
    let fall = Date::new(2027, 11, 7);
    let back = |u| u - if u < fall.at(360) { 4 * 3600 } else { 5 * 3600 };
    check(&calendar("DTSTART:20271107T043000Z\nDURATION:PT2H"), &Draft { start: fall.at(30), end: fall.at(90), ..d }, &back);
}

#[test]
fn days_and_weeks_are_counted_on_the_original_clock_before_exact_hours() {
    let day = Date::new(2027, 3, 13);
    for (duration, days, end) in [("P1D", 1, 960), ("PT24H", 1, 1020), ("P1DT2H30M", 1, 1110), ("P1W", 7, 960)] {
        let text = ny("20270313T120000").replace("PT1H", duration);
        let d = Draft { start: day.at(1020), end: day.add(days).at(end), ..lunch() };
        check(&text, &d, &|u| u);
        let rename = revise(&text, &Draft { title: "New".into(), ..d }, 0, &|u| u).unwrap();
        assert!(rename.contains(&format!("DURATION:{duration}")), "{rename}");
    }
}

#[test]
fn a_subscription_computes_the_duration_again_for_each_occurrence() {
    let day = Date::new(2027, 3, 13);
    let ny = |u| u - if u < day.add(1).at(420) { 5 * 3600 } else { 4 * 3600 };
    let repeat = calendar("DTSTART:20270313T063000Z\nDURATION:PT2H\nRRULE:FREQ=DAILY;COUNT=3");
    let events = events(&repeat, day, day.add(3), &ny);
    assert_eq!(events.iter().map(|e| (e.end - e.start) / 3600).collect::<Vec<_>>(), [2, 3, 2]);
}

#[test]
fn a_queued_edit_keeps_the_clock_used_when_it_was_accepted() {
    let before = |u| u + 3 * 3600;
    let after = |u| u + 3600;
    let d = lunch();
    let when = resolve(&d, &before);
    assert_eq!(when, Some((day().at(540), day().at(600))));
    let added = apply(None, "a", &d, 0, when).unwrap();
    assert!(added.contains("DTSTART:20261224T090000Z"));
    check(&added, &d, &before);
    check(&added, &Draft { start: day().at(600), end: day().at(660), ..d.clone() }, &after);
    for source in [calendar("DTSTART:20261224T070000Z"), ny("20261224T020000"), calendar("DTSTART:20261224T070000")] {
        let moved = apply(Some(&source), "a", &d, 0, when).unwrap();
        check(&moved, &d, &before);
        if source.contains("TZID") {
            assert!(moved.contains("DTSTART;TZID=\"Test/NY\":20261224T040000"));
        } else if source.contains("070000Z") {
            assert!(moved.contains("DTSTART:20261224T090000Z"));
        } else {
            assert!(moved.contains("DTSTART:20261224T120000\r\n"));
            check(&moved, &d, &after);
        }
    }
}

#[test]
fn a_queued_rename_never_compares_the_old_dates_with_the_current_clock() {
    let source = ny("20261224T020000");
    let changed = apply(Some(&source), "a", &Draft { title: "Cake".into(), ..lunch() }, 0, None).unwrap();
    assert!(changed.contains("SUMMARY:Cake"));
    assert!(changed.contains("DTSTART;TZID=\"Test/NY\":20261224T020000\nDURATION:PT1H"));
    assert!(changed.contains(ZONE));
    let full_day = Draft { start: day().at(0), end: day().at(0) + DAY, all_day: true, ..lunch() };
    let when = resolve(&full_day, &|_| panic!("whole days have no zone"));
    assert_eq!(when, Some((full_day.start, full_day.end)));
    check(&apply(None, "a", &full_day, 0, when).unwrap(), &full_day, &|u| u + 3600);
}

#[test]
fn invalid_or_mismatched_queued_edits_are_refused() {
    let d = lunch();
    let when = resolve(&d, &|u| u);
    let source = calendar("DTSTART:20261224T070000Z");
    let series = calendar("DTSTART:20261224T070000Z\nRRULE:FREQ=DAILY");
    assert!(apply(None, "a", &d, 0, None).is_none());
    for times in [None, when] {
        assert!(apply(Some(&source), "b", &d, 0, times).is_none());
        assert!(apply(Some(&series), "a", &d, 0, times).is_none());
    }
    for bad in [(i64::MIN, i64::MAX), (d.end, d.start), (d.start, d.start), (0, 60)] {
        assert!(apply(None, "a", &d, 0, Some(bad)).is_none());
        assert!(apply(Some(&source), "a", &d, 0, Some(bad)).is_none());
    }
}

#[test]
fn a_long_event_can_end_beyond_the_visible_window_in_summer_time() {
    let day = Date::new(2027, 3, 7);
    let source = ny("20270307T120000").replace("PT1H", "P1W");
    let d = Draft { start: day.at(17 * 60), end: day.add(7).at(16 * 60), ..lunch() };
    check(&source, &d, &|u| u);
    let changed = apply(Some(&source), "a", &Draft { start: d.start + 60, ..d.clone() }, 0, Some((d.start + 60, d.end))).unwrap();
    assert!(changed.contains("DTEND;TZID=\"Test/NY\":20270314T120000"));
}

#[test]
fn reject_missing_or_ambiguous_time_zones() {
    for input in [
        calendar("DTSTART;TZID=Unknown:20261224T120000"),
        ny("20270314T023000"),
        ny("20271107T013000"),
        ny("20261224T120000Z"),
        ny("20261224T120000").replace(ZONE, &format!("{ZONE}\n{ZONE}")),
        ny("20261224T120000").replace("TZOFFSETTO:-0500", "TZOFFSETTO:bad"),
    ] {
        assert!(!inspect(&input).is_some_and(|i| i.editable), "{input}");
        assert!(revise(&input, &lunch(), 0, &|u| u).is_none());
    }
}
