use super::*;
use serde_json::json;

fn task(id: &str, title: &str) -> Value {
    json!({"id":id, "project_id":"p", "content":title, "checked":false, "is_deleted":false, "updated_at":"1"})
}
fn changes(items: Value) -> Value {
    json!({"sync_token":"s2","full_sync":false,"items":items})
}
fn inbox() -> List {
    let mut list = List::default();
    list.merge("p", &json!({"full_sync":true,"sync_token":"s","items":[task("a","One"),task("b","One")]})).unwrap();
    list
}

#[test]
fn same_name_is_not_the_same_task() {
    let mut list = inbox();
    let first = list.find("a").unwrap().clone();
    list.change(&first, Change::Done(true), "uuid").unwrap();
    assert!(list.visible().iter().find(|r| r.task.id == "a").unwrap().task.done);
    assert!(!list.find("b").unwrap().done);
    assert_eq!(list.commands()[0]["args"], json!({"id":"a"}));
    assert_eq!(list.commands()[0]["type"], "item_complete");
    list.ack(&json!({"sync_status":{"uuid":"ok"}})).unwrap();
    assert!(list.find("a").unwrap().done);
    list.change(&list.find("a").unwrap().clone(), Change::Done(false), "reopen").unwrap();
    assert_eq!(list.commands()[0]["type"], "item_uncomplete");
}

#[test]
fn create_is_durable_and_an_unacknowledged_retry_keeps_the_same_id() {
    let mut list = inbox();
    list.add("p", "Bread", Some("2026-12-28T15:00:00".into()), "cmd", "temp", 123).unwrap();
    let commands = list.commands();
    assert_eq!(commands[0]["args"], json!({"content":"Bread","project_id":"p","due":{"date":"2026-12-28T15:00:00"}}));
    assert_eq!(commands[0]["temp_id"], "temp");
    let mut restored: List = serde_json::from_slice(&serde_json::to_vec(&list).unwrap()).unwrap();
    assert!(restored.ack(&json!({"sync_status":{}})).is_err());
    assert_eq!(restored.commands(), commands);
    restored.merge("p", &changes(json!([task("c", "Bread")]))).unwrap();
    restored.ack(&json!({"sync_status":{"cmd":"ok"},"temp_id_mapping":{"temp":"c"}})).unwrap();
    assert_eq!(restored.visible().len(), 3);
    assert!(restored.commands().is_empty());
}

#[test]
fn phone_changes_are_applied_by_id_and_only_inside_the_selected_project() {
    let mut list = inbox();
    let mut moved = task("b", "Outside");
    moved["project_id"] = json!("new");
    let mut done = task("a", "Revised");
    done["checked"] = json!(true);
    list.merge("p", &changes(json!([moved, done, task("c", "New")]))).unwrap();
    assert!(list.find("b").is_none());
    assert!(list.find("a").unwrap().done);
    assert_eq!(list.find("a").unwrap().text, "Revised");
    list.merge("p", &changes(json!([{"id":"c","is_deleted":true},task("a","Back")]))).unwrap();
    assert!(list.find("c").is_none());
    assert!(!list.find("a").unwrap().done);
    assert!(list.commands().is_empty());
}

#[test]
fn conflicts_and_incomplete_replies_never_become_deletions() {
    let mut list = inbox();
    list.change(&list.find("a").unwrap().clone(), Change::Delete, "d").unwrap();
    assert!(list.merge("p", &json!({"full_sync":true,"sync_token":"bad"})).is_err());
    assert!(list.find("b").is_some());
    list.merge("p", &changes(json!([task("a", "Updated elsewhere")]))).unwrap();
    assert!(list.conflict());
    assert!(list.commands().is_empty());
    assert_eq!(list.find("a").unwrap().text, "Updated elsewhere");
    list.discard();
    assert_eq!(list.visible().len(), 2);
}

#[test]
fn command_status_is_checked_per_change() {
    let mut list = inbox();
    list.change(&list.find("a").unwrap().clone(), Change::Rename("Revised".into()), "r").unwrap();
    list.change(&list.find("b").unwrap().clone(), Change::Delete, "d").unwrap();
    assert_eq!(list.commands()[0]["args"], json!({"id":"a","content":"Revised"}));
    assert_eq!(list.commands()[1]["type"], "item_delete");
    assert!(list.ack(&json!({"sync_status":{"r":"ok","d":{"error_code":22}}})).is_err());
    assert_eq!(list.find("a").unwrap().text, "Revised");
    assert_eq!(list.pending(), 1);
    assert!(list.find("b").is_some());
}

#[test]
fn hierarchy_and_repeating_tasks_cannot_be_destroyed_as_single_entries() {
    let mut list = inbox();
    let mut child = task("kid", "Child");
    child["parent_id"] = json!("a");
    let mut daily = task("b", "Daily");
    daily["due"] = json!({"is_recurring":true,"date":"2026-12-27"});
    list.merge("p", &changes(json!([child, daily]))).unwrap();
    for id in ["a", "kid", "b"] {
        assert!(list.change(&list.find(id).unwrap().clone(), Change::Delete, "d").is_err());
    }
}

#[test]
fn task_dates_are_optional_and_times_never_create_calendar_entries() {
    let d = Date::new(2026, 12, 31);
    assert_eq!(parse("Milk", d), Some(("Milk".into(), None)));
    assert_eq!(parse("Milk today", d), Some(("Milk".into(), Some("2026-12-31".into()))));
    assert_eq!(parse("Milk tomorrow 13:15", d), Some(("Milk".into(), Some("2027-01-01T13:15:00".into()))));
}

#[test]
fn panel_count_includes_queued_work_but_excludes_pending_deletes() {
    let mut list = inbox();
    assert_eq!(list.counts(), (2, 2));
    list.change(&list.find("a").unwrap().clone(), Change::Delete, "del").unwrap();
    list.change(&list.find("b").unwrap().clone(), Change::Done(true), "done").unwrap();
    list.add("p", "Offline", None, "add", "temp", 123).unwrap();
    assert_eq!(list.counts(), (3, 1));
    list.discard();
    assert_eq!(list.counts(), (2, 2));
}
#[test]
fn replayed_create_cannot_reintroduce_a_task_moved_to_another_project() {
    let mut list = inbox();
    list.add("p", "Transferred", None, "cmd", "temp", 123).unwrap();
    list.merge("p", &changes(json!([{"id":"c","project_id":"elsewhere"}]))).unwrap();
    list.ack(&json!({"sync_status":{"cmd":"ok"},"temp_id_mapping":{"temp":"c"}})).unwrap();
    list.merge("p", &changes(json!([]))).unwrap();
    assert!(list.find("c").is_none());
    assert_eq!(list.pending(), 0);
}

#[test]
fn completed_children_lock_the_parent_including_during_an_offline_delete() {
    let mut list = inbox();
    list.change(&list.find("a").unwrap().clone(), Change::Delete, "del").unwrap();
    let mut update = changes(json!([]));
    update["completed_info"] = json!([{"item_id":"a","completed_items":2}]);
    list.merge("p", &update).unwrap();
    assert!(list.commands().is_empty());
    assert!(list.conflict());
    list.discard();
    assert!(list.visible().iter().find(|r| r.task.id == "a").unwrap().read_only);
    assert!(list.change(&list.find("a").unwrap().clone(), Change::Delete, "d").is_err());
}
#[test]
fn temporary_command_errors_keep_the_same_uuid_for_retry() {
    let mut list = inbox();
    list.change(&list.find("a").unwrap().clone(), Change::Rename("Changed".into()), "cmd").unwrap();
    let sent = list.commands();
    let r = json!({"sync_status":{"cmd":{"http_code":429,"error_extra":{"retry_after":33}}}});
    assert_eq!(list.ack(&r), Err(Fault::Retry(33)));
    assert!(!list.conflict());
    assert_eq!(list.commands(), sent);
}
#[test]
fn only_fixed_times_are_converted_to_windows_time() {
    assert_eq!(due_label("2027-01-01T01:15:00.000000Z", |x| x - 3 * 3600), "2026-12-31 22:15");
    assert_eq!(due_label("2026-12-31T14:00:00", |_| panic!()), "2026-12-31 14:00");
    assert_eq!(due_label("2026-12-31", |_| panic!()), "2026-12-31");
}
#[test]
fn project_picker_only_lists_active_writable_projects() {
    let (_, groups) = projects(&json!({"user":{"id":"U"},"projects":[{"id":"a","name":"Inbox"},{"id":"b","name":"View","role":"COMPLETE_ONLY"},{"id":"c","name":"Old","is_archived":true}]})).unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].id, "a");
}
#[test]
fn an_old_creation_is_held_past_the_uuid_retention_period() {
    let mut list = inbox();
    list.add("p", "Keep for review", None, "cmd", "temp", 100).unwrap();
    list.hold_expired(100 + 14 * 86400);
    assert!(list.commands().is_empty());
    assert!(list.conflict());
    assert_eq!(list.pending(), 1);
}
