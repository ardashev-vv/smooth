use super::*;
use smooth_core::icloud::fields;

const CAL: &str = "https://p21-caldav.icloud.com/123/calendars/family/";
const ID: &str = "BE8923B1-214D-492E-B38A-3EC8B486B407";
fn day() -> Date {
    Date::new(2026, 12, 31)
}
fn response(status: u16, text: &str) -> Response {
    Response { status, body: text.into(), location: None, etag: None, retry_after: None }
}
fn page(props: &str) -> Response {
    response(
        207,
        &format!(
            r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:s="http://calendarserver.org/ns/">
    <d:response><d:href>{CAL}{ID}.ics</d:href><d:propstat><d:prop>{props}</d:prop>
    <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#
        ),
    )
}
fn tag(value: &str) -> Response {
    page(&format!("<s:getctag>{value}</s:getctag>"))
}
fn event(name: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Test//EN\r\nBEGIN:VEVENT\r\nUID:{ID}\r\nDTSTAMP:20251226T110000Z\r\nDTSTART;VALUE=DATE:20261231\r\nDTEND;VALUE=DATE:20270101\r\nSUMMARY:{name}\r\nDESCRIPTION:keep me private\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
}
fn snapshot(name: &str, etag: &str) -> Response {
    page(&format!("<d:getetag>&quot;{etag}&quot;</d:getetag><c:calendar-data>{}</c:calendar-data>", event(name)))
}
fn draft(name: &str) -> Draft {
    fields(name, "2026-12-31", "2026-12-31").unwrap()
}
fn read() -> Calendar {
    let mut c = Calendar::default();
    let mut replies = [tag("1"), snapshot("Old", "v1")].into_iter();
    sync(&mut c, CAL, day(), &mut |_| Ok(replies.next().unwrap())).unwrap();
    c
}

#[test]
fn normal_password_is_not_a_valid_connection_and_a_redirect_stays_at_apple() {
    let bad = Login { user: "test@example.invalid".into(), secret: "normal password".into() };
    assert!(authorization(&bad).is_err());
    let login = Login { secret: "aaaa-bbbb-cccc-dddd".into(), ..bad };
    assert!(authorization(&login).unwrap().starts_with("Basic "));
    let mut calls = 0;
    let r = discover(&mut |q| {
        calls += 1;
        assert_eq!(q.url, caldav::ROOT);
        Ok(Response { location: Some("https://elsewhere.invalid/".into()), ..response(307, "") })
    });
    assert!(r.is_err());
    assert_eq!(calls, 1);
}

#[test]
fn discovery_uses_the_same_principal_for_calendar_listing() {
    let mut stage = 0;
    let (owner,groups)=discover(&mut |q| {
        assert_eq!(q.method,"PROPFIND");
        stage+=1;
        Ok(match stage {
            1=>page("<d:current-user-principal><d:href>/123/principal/</d:href></d:current-user-principal>"),
            2=>{
                assert_eq!(q.url,"https://caldav.icloud.com/123/principal/");
                page("<c:calendar-home-set><d:href>https://p21-caldav.icloud.com:443/123/calendars/</d:href></c:calendar-home-set>")
            }
            3=>{
                assert_eq!(q.depth,Some("1"));
                let mut p=page("<d:displayname>Family</d:displayname><d:resourcetype><c:calendar/></d:resourcetype><d:current-user-privilege-set><d:privilege><d:write/></d:privilege></d:current-user-privilege-set>");
                p.body=p.body.replace(&format!("{ID}.ics"),"");
                p
            }
            _=>panic!()
        })
    }).unwrap();
    assert!(owner.contains("123"));
    assert_eq!(groups[0].id, CAL);
}

#[test]
fn unchanged_collections_skip_reports_and_remote_changes_replace_the_snapshot() {
    let mut c = read();
    assert_eq!(c.rows()[0].event.title, "Old");
    assert!(!String::from_utf8_lossy(&serde_json::to_vec(&c).unwrap()).contains("keep me private"));
    sync(&mut c, CAL, day(), &mut |q| {
        assert_eq!(q.method, "PROPFIND");
        Ok(tag("1"))
    })
    .unwrap();
    let mut changed = [tag("2"), snapshot("Changed on phone", "v2")].into_iter();
    sync(&mut c, CAL, day(), &mut |_| Ok(changed.next().unwrap())).unwrap();
    assert_eq!(c.rows()[0].event.title, "Changed on phone");
    let mut deleted = [tag("3"), response(207, r#"<multistatus xmlns="DAV:"/>"#)].into_iter();
    sync(&mut c, CAL, day(), &mut |_| Ok(deleted.next().unwrap())).unwrap();
    assert!(c.rows().is_empty());
}

#[test]
fn first_put_uses_a_stable_uid_and_recovery_does_not_overwrite_the_phone() {
    let mut c = Calendar::default();
    c.add(CAL, draft("Birthday"), ID, day().at(600), &|t| t).unwrap();
    let mut urls = Vec::new();
    for attempt in 0..2 {
        let r = sync(&mut c, CAL, day(), &mut |q| match q.method {
            "PROPFIND" => Ok(tag("2")),
            "PUT" => {
                urls.push(q.url.clone());
                assert!(q.body.contains(&format!("UID:{ID}")));
                assert_eq!(q.condition, Some(("If-None-Match", "*".into())));
                if attempt == 0 {
                    Err(Fault::Offline)
                } else {
                    Ok(response(412, ""))
                }
            }
            "GET" => Ok(response(200, &event("Changed on phone"))),
            "REPORT" => Ok(snapshot("Changed on phone", "v2")),
            _ => panic!(),
        });
        if attempt == 0 {
            assert_eq!(r, Err(Fault::Offline));
            assert_eq!(c.pending(), 1);
        } else {
            r.unwrap();
        }
    }
    assert_eq!(urls, [format!("{CAL}{ID}.ics")]);
    assert_eq!(c.pending(), 0);
    assert_eq!(c.rows()[0].event.title, "Changed on phone");
}

#[test]
fn changed_etag_prevents_delete_and_update() {
    for change in [None, Some(draft("My text"))] {
        let mut c = read();
        c.change(&c.rows()[0], change, day().at(600), &|t| t).unwrap();
        let r = sync(&mut c, CAL, day(), &mut |q| {
            Ok(match q.method {
                "PROPFIND" => tag("2"),
                "GET" => Response { etag: Some("\"v2\"".into()), ..response(200, &event("Phone")) },
                "REPORT" => snapshot("Phone", "v2"),
                _ => panic!("must not write"),
            })
        });
        assert_eq!(r, Err(Fault::Conflict));
        c.discard();
        assert_eq!(c.rows()[0].event.title, "Phone");
    }
}
#[test]
fn existing_writes_check_the_original_strong_tag_and_preserve_unedited_fields() {
    for delete in [false, true] {
        let mut c = read();
        c.change(&c.rows()[0], (!delete).then(|| draft("New")), day().at(600), &|t| t).unwrap();
        let mut writes = 0;
        sync(&mut c, CAL, day(), &mut |q| {
            Ok(match q.method {
                "PROPFIND" => tag("1"),
                "GET" => Response { etag: Some("\"v1\"".into()), ..response(200, &event("Old")) },
                "DELETE" | "PUT" => {
                    assert_eq!(q.method, if delete { "DELETE" } else { "PUT" });
                    assert_eq!(q.condition, Some(("If-Match", "\"v1\"".into())));
                    if !delete {
                        assert!(q.body.contains("DESCRIPTION:keep me private"));
                        assert!(q.body.contains("SUMMARY:New"));
                    }
                    writes += 1;
                    response(204, "")
                }
                "REPORT" if delete => response(207, r#"<multistatus xmlns="DAV:"/>"#),
                "REPORT" => snapshot("New", "v2"),
                _ => panic!(),
            })
        })
        .unwrap();
        assert_eq!(writes, 1);
        assert_eq!(c.pending(), 0);
        assert_eq!(c.rows().len(), usize::from(!delete));
    }
}
#[test]
fn a_lost_reply_and_a_subsequent_phone_deletion_do_not_recreate_the_appointment() {
    let mut c = Calendar::default();
    c.add(CAL, draft("Birthday"), ID, day().at(600), &|t| t).unwrap();
    assert_eq!(
        sync(&mut c, CAL, day(), &mut |q| match q.method {
            "PROPFIND" => Ok(tag("a")),
            "PUT" => Err(Fault::Offline),
            _ => panic!(),
        }),
        Err(Fault::Offline)
    );
    let mut c: Calendar = serde_json::from_slice(&serde_json::to_vec(&c).unwrap()).unwrap();
    assert_eq!(
        sync(&mut c, CAL, day(), &mut |q| match q.method {
            "PROPFIND" => Ok(tag("b")),
            "GET" => Ok(response(404, "")),
            "REPORT" => Ok(response(207, r#"<multistatus xmlns="DAV:"/>"#)),
            _ => panic!("cannot replay an ambiguous PUT"),
        }),
        Err(Fault::Conflict)
    );
    assert!(c.conflict());
    c.discard();
    assert!(c.rows().is_empty());
}

#[test]
fn a_precondition_race_cannot_have_an_unconditional_retry() {
    let mut c = read();
    c.change(&c.rows()[0], Some(draft("Local")), day().at(600), &|t| t).unwrap();
    let mut writes = 0;
    let r = sync(&mut c, CAL, day(), &mut |q| {
        Ok(match q.method {
            "PROPFIND" => tag("a"),
            "GET" => Response { etag: Some("\"v1\"".into()), ..response(200, &event("Old")) },
            "PUT" => {
                writes += 1;
                assert_eq!(q.condition, Some(("If-Match", "\"v1\"".into())));
                response(412, "")
            }
            "REPORT" => snapshot("Phone", "v2"),
            _ => panic!(),
        })
    });
    assert_eq!(writes, 1);
    assert_eq!(r, Err(Fault::Conflict));
    c.discard();
    assert_eq!(c.rows()[0].event.title, "Phone");
}
