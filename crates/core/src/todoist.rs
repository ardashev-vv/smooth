//! Todoist Sync v1. Keep server state and user intent separate. A missing row is never a request to delete.
use crate::connected::{Collection, Fault};
use crate::date::Date;
use crate::quickadd;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub text: String,
    pub done: bool,
    pub due: Option<String>,
    parent: Option<String>,
    completed_children: bool,
    recurring: bool,
    updated: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Rename(String),
    Done(bool),
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Edit {
    Create { project: String, queued: i64 },
    Existing(Change),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    uuid: String,
    before: Task,
    edit: Edit,
    conflict: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    pub token: String,
    pub project_name: Option<String>,
    tasks: BTreeMap<String, Task>,
    pending: Vec<Pending>,
}

pub struct Row {
    pub task: Task,
    pub pending: bool,
    pub deleted: bool,
    pub read_only: bool,
    pub conflict: bool,
}

fn string(v: &Value) -> Result<&str, Fault> {
    v.as_str().filter(|s| !s.is_empty()).ok_or(Fault::Invalid)
}

pub fn projects(value: &Value) -> Result<(String, Vec<Collection>), Fault> {
    let id = string(&value["user"]["id"])?;
    let mut groups = Vec::new();
    for p in value["projects"].as_array().ok_or(Fault::Invalid)? {
        if !writable(p) {
            continue;
        }
        groups.push(Collection { id: string(&p["id"])?.into(), name: string(&p["name"])?.into() });
    }
    Ok((id.into(), groups))
}

pub fn writable(project: &Value) -> bool {
    project["is_deleted"] != true && project["is_archived"] != true && project["is_frozen"] != true && matches!(project["role"].as_str(), None | Some("CREATOR" | "ADMIN" | "READ_WRITE"))
}

/// Convert fixed UTC due dates on the due day, leaving floating times alone.
pub fn due_label(raw: &str, local: impl FnOnce(i64) -> i64) -> String {
    let utc = || {
        let day = Date::parse(raw)?;
        let h: i64 = raw.get(11..13)?.parse().ok()?;
        let m: i64 = raw.get(14..16)?.parse().ok()?;
        (raw.ends_with('Z') && (0..24).contains(&h) && (0..60).contains(&m)).then(|| day.at(60 * h + m))
    };
    if let Some(at) = utc() {
        let at = local(at);
        let min = crate::date::minutes(at);
        return format!("{} {:02}:{:02}", Date::of(at).key(), min / 60, min % 60);
    }
    raw.get(..16).unwrap_or(raw).replace('T', " ")
}

/// Unlike local quick-add, a time here is a due time, never an appointment in another account.
pub fn parse(input: &str, today: Date) -> Option<(String, Option<String>)> {
    let e = quickadd::parse(input, today, today)?;
    let due = match e.minutes {
        Some(m) => Some(format!("{}T{:02}:{:02}:00", e.day.key(), m / 60, m % 60)),
        None if e.explicit_day => Some(e.day.key()),
        None => None,
    };
    Some((e.title, due))
}

impl Pending {
    fn preview(&self) -> Task {
        let mut t = self.before.clone();
        match &self.edit {
            Edit::Existing(Change::Rename(s)) => t.text.clone_from(s),
            Edit::Existing(Change::Done(b)) => t.done = *b,
            _ => {}
        }
        t
    }
    fn command(&self) -> Value {
        let t = &self.before;
        let mut c = json!({"uuid":self.uuid,"args":{"id":t.id}});
        let op = match &self.edit {
            Edit::Create { project, .. } => {
                c["temp_id"] = json!(t.id);
                c["args"] = json!({"content":t.text,"project_id":project});
                if let Some(d) = &t.due {
                    c["args"]["due"] = json!({"date":d});
                }
                "item_add"
            }
            Edit::Existing(Change::Done(true)) => "item_complete",
            Edit::Existing(Change::Done(false)) => "item_uncomplete",
            Edit::Existing(Change::Delete) => "item_delete",
            Edit::Existing(Change::Rename(name)) => {
                c["args"]["content"] = json!(name);
                "item_update"
            }
        };
        c["type"] = json!(op);
        c
    }
}

impl List {
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
    pub fn conflict(&self) -> bool {
        self.pending.iter().any(|e| e.conflict)
    }
    pub fn discard(&mut self) {
        self.pending.clear();
    }
    pub fn append_since(&mut self, current: &Self, skip: usize) {
        self.pending.extend_from_slice(&current.pending[skip..]);
        self.reconcile();
    }
    pub fn find(&self, id: &str) -> Option<&Task> {
        self.tasks.get(id)
    }
    /// Counts for the panel and its tab without cloning every title on each frame.
    pub fn counts(&self) -> (usize, usize) {
        let mut total = self.tasks.len();
        let mut open = self.tasks.values().filter(|t| !t.done).count();
        for p in &self.pending {
            if let Some(t) = self.tasks.get(&p.before.id) {
                open -= usize::from(!t.done);
            } else {
                total += 1;
            }
            if !matches!(p.edit, Edit::Existing(Change::Delete)) && !p.preview().done {
                open += 1;
            }
        }
        (total, open)
    }
    pub fn visible(&self) -> Vec<Row> {
        let parents: HashSet<_> = self.tasks.values().filter_map(|t| t.parent.as_deref()).collect();
        let mut rows: Vec<_> =
            self.pending.iter().map(|p| Row { task: p.preview(), pending: true, deleted: p.edit == Edit::Existing(Change::Delete), read_only: false, conflict: p.conflict }).collect();
        let held: HashSet<_> = self.pending.iter().map(|p| p.before.id.as_str()).collect();
        rows.extend(self.tasks.values().filter(|t| !held.contains(t.id.as_str())).map(|t| Row {
            task: t.clone(),
            pending: false,
            deleted: false,
            read_only: t.recurring || t.completed_children || t.parent.is_some() || parents.contains(t.id.as_str()),
            conflict: false,
        }));
        rows.sort_by_key(|r| r.task.done);
        rows
    }

    pub fn add(&mut self, project: &str, text: &str, due: Option<String>, uuid: &str, temp: &str, queued: i64) -> Result<(), Fault> {
        if project.is_empty() || temp.is_empty() || uuid.is_empty() || text.trim().is_empty() || text.chars().count() > 500 || self.pending.len() >= 100 {
            return Err(Fault::Invalid);
        }
        let before = Task { id: temp.into(), text: text.into(), due, ..Default::default() };
        self.pending.push(Pending { before, uuid: uuid.into(), edit: Edit::Create { project: project.into(), queued }, conflict: false });
        Ok(())
    }
    /// Beyond 14 days the service can forget a successful UUID. Never risk creating a duplicate.
    pub fn hold_expired(&mut self, now: i64) {
        for p in &mut self.pending {
            if matches!(p.edit,Edit::Create {queued,..} if !(0..14*86400).contains(&now.saturating_sub(queued))) {
                p.conflict = true;
            }
        }
    }
    pub fn change(&mut self, task: &Task, change: Change, uuid: &str) -> Result<(), Fault> {
        if uuid.is_empty() || self.pending.len() >= 100 || matches!(&change, Change::Rename(s) if s.trim().is_empty() || s.chars().count()>500) {
            return Err(Fault::Invalid);
        }
        if self.find(&task.id) != Some(task)
            || task.recurring
            || task.completed_children
            || task.parent.is_some()
            || self.tasks.values().any(|v| v.parent.as_ref() == Some(&task.id))
            || self.pending.iter().any(|p| p.before.id == task.id)
        {
            return Err(Fault::Conflict);
        }
        self.pending.push(Pending { uuid: uuid.into(), before: task.clone(), edit: Edit::Existing(change), conflict: false });
        Ok(())
    }
    /// Validate the complete delta before advancing the cursor. Even a full read never emits commands.
    pub fn merge(&mut self, project: &str, v: &Value) -> Result<(), Fault> {
        let token = string(&v["sync_token"])?;
        let full = v["full_sync"].as_bool().ok_or(Fault::Invalid)?;
        if self.token.is_empty() && !full {
            return Err(Fault::Invalid);
        }
        let mut tasks = if full { BTreeMap::new() } else { self.tasks.clone() };
        for item in v["items"].as_array().ok_or(Fault::Invalid)? {
            let id = string(&item["id"])?;
            if item["is_deleted"] == true || string(&item["project_id"])? != project {
                tasks.remove(id);
                continue;
            }
            let t = Task {
                id: id.into(),
                text: string(&item["content"])?.into(),
                done: item["checked"].as_bool().ok_or(Fault::Invalid)?,
                due: item["due"]["date"].as_str().map(Into::into),
                recurring: item["due"]["is_recurring"] == true,
                completed_children: tasks.get(id).is_some_and(|t| t.completed_children),
                updated: item["updated_at"].as_str().unwrap_or_default().into(),
                parent: item["parent_id"].as_str().map(Into::into),
            };
            tasks.insert(id.into(), t);
        }
        if let Some(info) = v.get("completed_info") {
            for entry in info.as_array().ok_or(Fault::Invalid)? {
                let id = ["item_id", "parent_id", "parent_item_id", "task_id"].iter().find_map(|k| entry[*k].as_str());
                if let Some(t) = id.and_then(|id| tasks.get_mut(id)) {
                    t.completed_children = entry["completed_items"].as_u64().ok_or(Fault::Invalid)? > 0;
                }
            }
        }
        self.token = token.into();
        self.tasks = tasks;
        self.reconcile();
        Ok(())
    }

    /// A phone edit may have beaten us to it, including after a lost response.
    fn reconcile(&mut self) {
        let tasks = &self.tasks;
        self.pending.retain_mut(|p| {
            let Edit::Existing(ref change) = p.edit else { return true };
            let Some(t) = tasks.get(&p.before.id) else {
                p.conflict = true;
                return *change != Change::Delete;
            };
            match change {
                Change::Done(done) if t.done == *done => return false,
                Change::Rename(name) if t.text == *name => return false,
                _ => {}
            }
            if t != &p.before || t.completed_children || tasks.values().any(|v| v.parent.as_ref() == Some(&t.id)) {
                p.conflict = true
            }
            true
        });
    }

    pub fn commands(&self) -> Vec<Value> {
        self.pending.iter().filter(|p| !p.conflict).map(Pending::command).collect()
    }
    /// A 200 response can still contain several failed commands. Retain every unconfirmed request.
    pub fn ack(&mut self, v: &Value) -> Result<(), Fault> {
        let status = v["sync_status"].as_object().ok_or(Fault::Invalid)?;
        let mut failed = false;
        let mut retry = None;
        self.pending.retain_mut(|p| {
            if p.conflict {
                return true;
            }
            if status.get(&p.uuid).and_then(Value::as_str) != Some("ok") {
                failed = true;
                if let Some(error) = status.get(&p.uuid).filter(|e| e.is_object()) {
                    let code = error["http_code"].as_u64().unwrap_or_default();
                    let after = error["error_extra"]["retry_after"].as_u64();
                    if matches!(code, 401 | 403) {
                        retry = Some(Fault::SignIn);
                    } else if matches!(code, 408 | 429 | 500..=599) || after.is_some() {
                        let wait = after.unwrap_or(120).clamp(1, 86400);
                        retry = Some(match retry {
                            Some(Fault::Retry(s)) => Fault::Retry(wait.max(s)),
                            Some(Fault::SignIn) => Fault::SignIn,
                            _ => Fault::Retry(wait),
                        });
                    } else {
                        p.conflict = true;
                    }
                }
                return true;
            }
            let t = p.preview();
            match p.edit {
                Edit::Create { .. } => {
                    if v["temp_id_mapping"][&t.id].as_str().is_none_or(str::is_empty) {
                        failed = true;
                        return true;
                    }
                    // The ID may belong to a task already moved elsewhere after a lost reply.
                    // Only a read from the selected project is evidence of membership.
                }
                Edit::Existing(Change::Delete) => {
                    self.tasks.remove(&t.id);
                }
                Edit::Existing(_) => {
                    self.tasks.insert(t.id.clone(), t);
                }
            }
            false
        });
        if let Some(e) = retry {
            Err(e)
        } else if failed {
            Err(Fault::Invalid)
        } else {
            Ok(())
        }
    }
}
#[cfg(test)]
mod tests;
