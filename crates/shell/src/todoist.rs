//! The only endpoint used by the task list. No loopback server and no application secret.
use crate::account::{Login, Manage, Source};
use crate::app::{App, Tick};
use crate::jobs::Msg;
use crate::state::Field;
use crate::views::topic;
use serde_json::Value;
use smooth_core::connected::{Collection, Fault};
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::search::encode;
use smooth_core::todoist::{self, Change, List, Task};
use smooth_platform::secure;
use std::rc::Rc;

const SYNC: &str = "https://api.todoist.com/api/v1/sync";

fn post(login: &Login, body: &str) -> Result<Value, Fault> {
    let auth = format!("Bearer {}", login.secret);
    let headers = [("Authorization", auth.as_str()), ("Content-Type", "application/x-www-form-urlencoded")];
    let reply = secure::request("POST", SYNC, &headers, body.as_bytes()).map_err(|_| Fault::Offline)?;
    if reply.status != 200 {
        return Err(Fault::from_status(reply.status, reply.retry_after));
    }
    serde_json::from_str(&reply.body).map_err(|_| Fault::Invalid)
}

fn pull(list: &mut List, project: &str, send: &mut impl FnMut(String) -> Result<Value, Fault>) -> Result<(), Fault> {
    let read = |token: &str| format!("sync_token={token}&resource_types={}", encode(r#"["items","projects","completed_info"]"#));
    let full = list.token.is_empty();
    let delta = if full {
        send(read("*"))?
    } else {
        match send(read(&encode(&list.token))) {
            Err(Fault::Invalid) => send(read("*"))?,
            result => result?,
        }
    };
    let apply = |to: &mut List, data: &Value| {
        let projects = data["projects"].as_array().ok_or(Fault::Invalid)?;
        let target = projects.iter().find(|p| p["id"] == project);
        if target.is_none() && data["full_sync"] == true || target.is_some_and(|p| !todoist::writable(p)) {
            return Err(Fault::Unavailable);
        }
        to.merge(project, data)?;
        if let Some(name) = target.and_then(|t| t["name"].as_str()) {
            to.project_name = Some(name.to_owned());
        }
        Ok(())
    };
    if delta["full_sync"] == true {
        // A full snapshot can lag behind the phone. Hold *all* user intent until the
        // incremental catch-up, including deletes for IDs missing in the snapshot.
        let mut current = List::default();
        apply(&mut current, &delta)?;
        let latest = send(read(&encode(&current.token)))?;
        if latest["full_sync"] != false {
            return Err(Fault::Invalid);
        }
        apply(&mut current, &latest)?;
        current.append_since(list, 0);
        *list = current;
        Ok(())
    } else {
        apply(list, &delta)
    }
}

/// Read before writing so that an already changed task is never silently overwritten.
/// Only reads advance the cursor. A concurrent phone edit can arrive during a write.
fn sync(list: &mut List, project: &str, mut send: impl FnMut(String) -> Result<Value, Fault>) -> Result<(), Fault> {
    pull(list, project, &mut send)?;
    list.hold_expired(smooth_platform::util::now());
    let commands = list.commands();
    if !commands.is_empty() {
        let body = format!("commands={}", encode(&Value::Array(commands).to_string()));
        let result = list.ack(&send(body)?);
        if matches!(result, Err(Fault::Retry(_) | Fault::SignIn)) {
            return result;
        }
        pull(list, project, &mut send)?;
        if !list.conflict() {
            result?;
        }
    }
    if list.conflict() {
        Err(Fault::Conflict)
    } else {
        Ok(())
    }
}

impl Source for List {
    const NAME: &'static str = "Todoist";
    const FILE: &'static str = "todoist.dpapi";
    const USER: Option<&'static str> = Some("Todoist");
    const PROMPT: &'static str = "Enter your personal Todoist API token in the password field.";
    const UNAVAILABLE: &'static str = "This project is unavailable.";
    const INTERVAL: u64 = 60;
    fn discover(login: &Login) -> Result<(String, Vec<Collection>), Fault> {
        let form = format!("sync_token=*&resource_types={}", encode(r#"["user","projects"]"#));
        todoist::projects(&post(login, &form)?)
    }
    fn transfer(&mut self, login: &Login, selected: &str) -> Result<(), Fault> {
        sync(self, selected, |body| post(login, &body))
    }
    fn pending(&self) -> usize {
        List::pending(self)
    }
    fn current_name(&self) -> Option<&str> {
        self.project_name.as_deref()
    }
    fn discard(&mut self) {
        List::discard(self)
    }
    fn append_since(&mut self, from: &Self, n: usize) {
        List::append_since(self, from, n);
    }
}

impl App {
    pub fn todo_account(&mut self, cmd: Manage) {
        let before = self.st.todoist.selected().to_owned();
        if cmd == Manage::Connect && !self.st.todoist.busy {
            self.close(false);
        }
        if matches!(cmd, Manage::Toggle) {
            self.set_field(None);
        }
        if let Some(ms) = self.st.todoist.manage(cmd, &self.link, Msg::Todoist) {
            self.after(Tick::Todoist, ms);
        }
        if self.st.todoist.selected() != before {
            self.st.drafts.remove(&Field::Todoist);
            self.edit_task(None);
        }
        self.dirty |= topic::VIEW | topic::LISTS;
    }

    pub fn edit_task(&mut self, task: Option<Rc<Task>>) {
        if let Some(t) = &task {
            if self.st.edit_task.is_some() {
                self.set_field(Some(Field::RenameTask));
                return;
            }
            if !self.st.todoist.remote() {
                return;
            }
            self.st.drafts.insert(Field::RenameTask, TextBox::new(&t.text));
            self.set_field(Some(Field::RenameTask));
        } else {
            if self.st.field == Some(Field::RenameTask) {
                self.set_field(None);
            }
            self.st.drafts.remove(&Field::RenameTask);
        }
        self.st.edit_task = task;
        self.dirty |= topic::EDIT | topic::LISTS;
    }

    fn task_result(&mut self, result: Result<(), Fault>) -> bool {
        self.dirty |= topic::LISTS | topic::VIEW;
        if let Err(fault) = result {
            self.say(
                List::NAME,
                match fault {
                    Fault::Conflict => tr("Changes conflict"),
                    Fault::Unavailable => tr(List::UNAVAILABLE),
                    _ => tr("Could not save changes"),
                },
            );
            return false;
        }
        self.after(Tick::Todoist, 200);
        true
    }

    pub fn change_task(&mut self, task: &Task, change: Change) {
        if self.st.edit_task.as_deref().is_some_and(|t| t.id == task.id) && !matches!(change, Change::Rename(_)) {
            self.set_field(Some(Field::RenameTask));
            return;
        }
        let result = self.st.todoist.edit(|list, _| list.change(task, change, &secure::uuid()));
        if self.task_result(result) && self.st.edit_task.as_deref() == Some(task) {
            self.edit_task(None);
        }
    }

    pub fn submit_task(&mut self, f: Field, text: &str) {
        if text.is_empty() || !self.st.todoist.remote() {
            return;
        }
        if f == Field::RenameTask {
            if let Some(t) = self.st.edit_task.clone() {
                if text == t.text {
                    self.edit_task(None);
                } else {
                    self.change_task(&t, Change::Rename(text.into()));
                }
            }
        } else if let Some((title, due)) = todoist::parse(text, self.st.today()) {
            let result = self.st.todoist.edit(|list, project| list.add(project, &title, due, &secure::uuid(), &secure::uuid(), smooth_platform::util::now()));
            if self.task_result(result) {
                self.st.drafts.remove(&Field::Todoist);
                self.dirty |= topic::EDIT;
            }
        }
    }
}

#[cfg(test)]
mod tests;
