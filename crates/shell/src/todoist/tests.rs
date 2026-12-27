use super::*;
use serde_json::json;
use smooth_core::todoist::Change;

fn before() -> Value {
    json!({"full_sync":true, "sync_token":"s1", "projects":[{"id":"a"}],
           "items":[{"id":"1","project_id":"a","content":"First","checked":false}]})
}

#[test]
fn post_then_read_from_the_cursor_before_the_write() {
    let mut list = List::default();
    list.add("a", "A&B + X", None, "u", "temp", smooth_platform::util::now()).unwrap();
    let mut requests = Vec::new();
    sync(&mut list, "a", |body| {
        requests.push(body);
        Ok(match requests.len() {
            1 => before(),
            2 => json!({"full_sync":false,"sync_token":"new","projects":[],"items":[]}),
            3 => json!({"sync_token":"late","sync_status":{"u":"ok"},"temp_id_mapping":{"temp":"42"}}),
            4 => json!({"full_sync":false,"sync_token":"s2","projects":[],"items":[
                {"id":"42","project_id":"a","content":"New title on phone","checked":false}]}),
            _ => panic!(),
        })
    })
    .unwrap();
    assert!(requests[0].starts_with("sync_token=*"));
    assert!(requests[1].starts_with("sync_token=s1&"));
    assert!(requests[2].starts_with("commands="));
    assert!(requests[2].contains("A%26B%20%2B%20X"));
    assert!(requests[3].starts_with("sync_token=new&"));
    assert_eq!(list.pending(), 0);
    assert_eq!(list.find("42").unwrap().text, "New title on phone");
}

#[test]
fn no_write_when_read_failed_project_archived_or_phone_modified_the_task() {
    for (out, expected) in [
        (Err(Fault::Retry(45)), Fault::Retry(45)),
        (Ok(json!({"projects":[{"id":"a","is_archived":true}]})), Fault::Unavailable),
        (Ok(json!({"projects":[],"sync_token":"s3","full_sync":false,"items":[{"id":"1","project_id":"a","content":"Phone","checked":false}]})), Fault::Conflict),
    ] {
        let mut list = List::default();
        list.merge("a", &before()).unwrap();
        let task = list.find("1").unwrap().clone();
        list.change(&task, Change::Delete, "del").unwrap();
        assert_eq!(
            sync(&mut list, "a", |body| {
                assert!(body.starts_with("sync_token=s1&"));
                out.clone()
            }),
            Err(expected)
        );
        assert_eq!(list.pending(), 1);
    }
}

#[test]
fn an_expired_cursor_is_replaced_only_by_a_complete_read() {
    let mut list = List::default();
    list.merge("a", &before()).unwrap();
    let mut sent = 0;
    sync(&mut list, "a", |body| {
        sent += 1;
        if sent == 1 {
            return Err(Fault::Invalid);
        }
        if sent == 2 {
            assert!(body.starts_with("sync_token=*"));
            return Ok(before());
        }
        assert!(body.starts_with("sync_token=s1&"));
        Ok(json!({"full_sync":false,"sync_token":"current","projects":[],"items":[]}))
    })
    .unwrap();
    assert_eq!(sent, 3);
    assert_eq!(list.token, "current");
}

#[test]
fn delayed_snapshot_cannot_drop_or_send_a_stale_delete() {
    for missing in [true, false] {
        let mut list = List::default();
        list.merge("a", &before()).unwrap();
        let task = list.find("1").unwrap().clone();
        list.change(&task, Change::Delete, "del").unwrap();
        let mut full = before();
        if missing {
            full["items"] = json!([]);
        }
        let mut responses = [full, json!({"projects":[],"sync_token":"s2","full_sync":false,"items":[{"id":"1","project_id":"a","content":"Phone","checked":false}]})].into_iter();
        assert_eq!(
            sync(&mut list, "a", |body| {
                assert!(!body.starts_with("commands="));
                Ok(responses.next().unwrap())
            }),
            Err(Fault::Conflict)
        );
        assert_eq!(list.pending(), 1);
        assert_eq!(list.find("1").unwrap().text, "Phone");
    }
}
