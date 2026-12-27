//! Opt-in sync for one collection. The worker gets a snapshot, never a path it could write
//! after a disconnect. Store the cursor, pending changes and credentials in one encrypted file.
use crate::jobs::{Link, Msg};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use smooth_core::connected::{Collection, Fault};
use smooth_core::i18n::tr;
use smooth_core::store;
use smooth_platform::{secure, util};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static ASKING: AtomicBool = AtomicBool::new(false);

/// Do not add a token copied while the credential dialog is open to Smooth's history.
pub fn asking() -> bool {
    ASKING.load(Ordering::Acquire)
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub user: String,
    pub secret: String,
}

pub trait Source: Clone + Default + PartialEq + Serialize + DeserializeOwned + Send + 'static {
    const NAME: &'static str;
    const FILE: &'static str;
    const USER: Option<&'static str>;
    const PROMPT: &'static str;
    const UNAVAILABLE: &'static str;
    const INTERVAL: u64;
    fn discover(login: &Login) -> Result<(String, Vec<Collection>), Fault>;
    fn transfer(&mut self, login: &Login, selected: &str) -> Result<(), Fault>;
    fn pending(&self) -> usize;
    fn current_name(&self) -> Option<&str> {
        None
    }
    fn discard(&mut self);
    /// During a request the only changes allowed are new entries at the back of the queue.
    fn append_since(&mut self, from: &Self, n: usize);
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Saved<T> {
    login: Login,
    owner: String,
    groups: Vec<Collection>,
    selected: String,
    remote: bool,
    data: T,
}

impl<T: Source> Saved<T> {
    fn path() -> PathBuf {
        util::data_dir().join(T::FILE)
    }
    fn read(path: &Path) -> Result<Self, Fault> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(Fault::Locked),
        };
        let plain = secure::unseal(&bytes).map_err(|_| Fault::Locked)?;
        let (kind, saved): (String, Self) = serde_json::from_slice(&plain).map_err(|_| Fault::Locked)?;
        if kind != T::FILE {
            return Err(Fault::Locked);
        }
        Ok(saved)
    }
    fn write(&self, path: &Path) -> Result<(), Fault> {
        let bytes = serde_json::to_vec(&(T::FILE, self)).map_err(|_| Fault::Save)?;
        let sealed = secure::seal(&bytes).map_err(|_| Fault::Save)?;
        store::write_atomic(path, &sealed).map_err(|_| Fault::Save)
    }
    fn select(&mut self, id: &str) -> Result<(), Fault> {
        if self.selected != id && self.data.pending() != 0 {
            return Err(Fault::Conflict);
        }
        if !self.groups.iter().any(|g| g.id == id) {
            return Err(Fault::Unavailable);
        }
        if self.selected != id {
            self.data = T::default();
        }
        self.selected = id.to_owned();
        self.remote = true;
        Ok(())
    }
    fn install(&mut self, login: Login, owner: String, groups: Vec<Collection>) -> Result<(), Fault> {
        if owner.is_empty() || (!self.owner.is_empty() && self.owner != owner) {
            return Err(Fault::AccountChanged);
        }
        self.login = login;
        self.owner = owner;
        self.groups = groups;
        Ok(())
    }
    fn merge_local(&mut self, now: &Self, skip: usize) {
        self.data.append_since(&now.data, skip);
        self.remote = now.remote;
    }
}

#[derive(Clone, PartialEq)]
pub enum Manage {
    Connect,
    Refresh,
    Poll,
    Choose,
    Select(String),
    Toggle,
    Disconnect,
    Discard,
    Confirm,
    Cancel,
}

pub struct Reply<T> {
    saved: Saved<T>,
    pending: usize,
    result: Result<(), Fault>,
    cancelled: bool,
}

#[derive(Default)]
pub struct Account<T> {
    saved: Saved<T>,
    pub busy: bool,
    pub prompting: bool,
    pub choosing: bool,
    pub confirm: Option<Manage>,
    pub fault: Option<Fault>,
    last: Option<i64>,
    retry: Option<Instant>,
}

impl<T: Source> Account<T> {
    pub fn load() -> Self {
        match Saved::read(&Saved::<T>::path()) {
            Ok(saved) => Self { saved, ..Default::default() },
            Err(e) => Self { fault: Some(e), ..Default::default() },
        }
    }
    pub fn demo(data: T, name: &str) -> Self {
        let id = "demo".to_owned();
        let group = Collection { id: id.clone(), name: name.into() };
        let saved = Saved { groups: vec![group], selected: id.clone(), owner: id, data, remote: true, ..Default::default() };
        Self { saved, last: Some(12 * 3600 + 5 * 60), ..Default::default() }
    }
    pub fn data(&self) -> &T {
        &self.saved.data
    }
    pub fn connected(&self) -> bool {
        !self.saved.owner.is_empty()
    }
    pub fn groups(&self) -> &[Collection] {
        &self.saved.groups
    }
    pub fn selected(&self) -> &str {
        &self.saved.selected
    }
    pub fn target(&self) -> Option<&str> {
        self.groups().iter().find(|g| g.id == self.selected()).map(|g| g.name.as_str())
    }
    pub fn remote(&self) -> bool {
        self.saved.remote && !self.selected().is_empty()
    }
    pub fn status(&self, clock: impl FnOnce(i64) -> String) -> String {
        let msg = match self.fault {
            Some(Fault::SignIn) => tr("Sign in again"),
            Some(Fault::AccountChanged) => tr("Use a different account only after disconnecting."),
            Some(Fault::Offline) => tr("Could not connect"),
            Some(Fault::Retry(_)) => tr("Please try again later"),
            Some(Fault::Unavailable) => tr(T::UNAVAILABLE),
            Some(Fault::Conflict) => tr("Changes conflict"),
            Some(Fault::Invalid) => tr("Check the server response"),
            Some(Fault::Save) => tr("Could not save changes"),
            Some(Fault::Locked) => tr("Could not open saved data"),
            None if self.busy => tr("Refreshing…"),
            None if !self.connected() => tr("Sync changes on this PC and your phone"),
            None if self.selected().is_empty() => tr("Sync is off until you choose a destination."),
            None if self.data().pending() != 0 => tr("Pending changes"),
            None => return self.last.map_or_else(|| tr("Connected").into(), |at| tr("Synced at {}").replace("{}", &clock(at))),
        };
        msg.to_owned()
    }
    /// Persist before publishing an edit to the view or letting a worker send it.
    fn commit(&mut self, next: Saved<T>) -> Result<(), Fault> {
        if next != self.saved {
            next.write(&Saved::<T>::path())?;
            self.saved = next;
        }
        Ok(())
    }
    pub fn edit(&mut self, f: impl FnOnce(&mut T, &str) -> Result<(), Fault>) -> Result<(), Fault> {
        self.confirm = None;
        if !self.remote() || self.target().is_none() || matches!(self.fault, Some(Fault::Unavailable | Fault::AccountChanged | Fault::Locked)) {
            return Err(Fault::Unavailable);
        }
        let mut next = self.saved.clone();
        f(&mut next.data, &next.selected)?;
        self.commit(next)
    }
    pub fn manage(&mut self, action: Manage, link: &Link, wrap: fn(Box<Reply<T>>) -> Msg) -> Option<u64> {
        if let Err(e) = self.do_manage(action, link, wrap) {
            self.fault = Some(e);
        }
        if self.busy || self.selected().is_empty() {
            return None;
        }
        let wait = self.retry.and_then(|at| at.checked_duration_since(Instant::now())).map(|delay| delay.as_millis() as u64 + 1);
        wait.or(Some(T::INTERVAL * 1000))
    }
    fn do_manage(&mut self, action: Manage, link: &Link, wrap: fn(Box<Reply<T>>) -> Msg) -> Result<(), Fault> {
        use Manage::*;
        if !matches!(action, Confirm | Poll) {
            self.confirm = None;
        }
        match action {
            Toggle if !self.selected().is_empty() => {
                let mut next = self.saved.clone();
                next.remote = !next.remote;
                return self.commit(next);
            }
            Cancel => {
                self.confirm = None;
                self.choosing = false;
                return Ok(());
            }
            _ if self.busy => return Ok(()),
            Choose => {
                self.choosing = !self.choosing;
                return Ok(());
            }
            Disconnect if self.data().pending() != 0 => return Err(Fault::Conflict),
            Disconnect | Discard => {
                self.confirm = Some(action);
                return Ok(());
            }
            Confirm => match self.confirm.take() {
                Some(Disconnect) if self.data().pending() == 0 => {
                    let path = Saved::<T>::path();
                    for file in [path.with_extension("tmp"), path] {
                        if let Err(e) = std::fs::remove_file(file) {
                            if e.kind() != std::io::ErrorKind::NotFound {
                                return Err(Fault::Save);
                            }
                        }
                    }
                    *self = Self::default();
                    return Ok(());
                }
                Some(Discard) => {
                    let mut next = self.saved.clone();
                    next.data.discard();
                    self.commit(next)?;
                    self.fault = None;
                }
                _ => return Ok(()),
            },
            Select(ref id) => {
                let mut next = self.saved.clone();
                next.select(id)?;
                self.commit(next)?;
                self.choosing = false;
                self.last = None;
                self.fault = None;
            }
            Poll if self.selected().is_empty() || self.confirm.is_some() || matches!(self.fault, Some(Fault::SignIn | Fault::AccountChanged | Fault::Locked)) => return Ok(()),
            Connect | Refresh | Poll => {}
            Toggle => return Ok(()),
        }
        if !self.connected() && action != Connect || self.retry.is_some_and(|at| Instant::now() < at) {
            return Ok(());
        }
        let mut saved = self.saved.clone();
        let pending = saved.data.pending();
        let connect = action == Connect;
        let discover = connect || action == Refresh || saved.selected.is_empty();
        if connect && ASKING.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.busy = true;
        self.prompting = connect;
        let link = link.clone();
        if util::try_thread(T::NAME, move || {
            let mut cancelled = false;
            let mut work = || {
                if discover {
                    let login = if connect {
                        let input = secure::prompt(T::NAME, tr(T::PROMPT), T::USER);
                        ASKING.store(false, Ordering::Release);
                        let Some((user, secret)) = input.map_err(|_| Fault::SignIn)? else {
                            cancelled = true;
                            return Ok(());
                        };
                        if secret.trim().is_empty() {
                            return Err(Fault::SignIn);
                        }
                        Login { user: user.trim().into(), secret: secret.trim().into() }
                    } else {
                        saved.login.clone()
                    };
                    let (owner, groups) = T::discover(&login)?;
                    saved.install(login, owner, groups)?;
                }
                if !saved.selected.is_empty() {
                    if !saved.groups.iter().any(|g| g.id == saved.selected) {
                        return Err(Fault::Unavailable);
                    }
                    let result = saved.data.transfer(&saved.login, &saved.selected);
                    if result == Err(Fault::Unavailable) {
                        saved.groups.retain(|g| g.id != saved.selected);
                    } else if let Some(name) = saved.data.current_name() {
                        if let Some(group) = saved.groups.iter_mut().find(|g| g.id == saved.selected) {
                            name.clone_into(&mut group.name);
                        }
                    }
                    result?;
                }
                Ok(())
            };
            let result = work();
            link.send(wrap(Box::new(Reply { saved, pending, result, cancelled })));
        })
        .is_err()
        {
            if connect {
                ASKING.store(false, Ordering::Release);
            }
            self.busy = false;
            self.prompting = false;
            return Err(Fault::Offline);
        }
        Ok(())
    }

    /// The caller sets one timer after completion, never a timer per pending item.
    pub fn finish(&mut self, mut reply: Reply<T>) -> Option<u64> {
        self.busy = false;
        self.prompting = false;
        let appended = self.data().pending() > reply.pending;
        if !reply.cancelled {
            reply.saved.merge_local(&self.saved, reply.pending);
            self.fault = self.commit(reply.saved).and(reply.result).err();
            if self.fault.is_none() {
                self.last = Some(util::local_now())
            }
        }
        self.retry = None;
        if !self.connected() || self.selected().is_empty() {
            return None;
        }
        let delay = match self.fault {
            Some(Fault::Retry(seconds)) => {
                self.retry = Some(Instant::now() + Duration::from_secs(seconds));
                seconds
            }
            Some(Fault::SignIn | Fault::AccountChanged | Fault::Locked) => return None,
            None if appended => return Some(100),
            _ => T::INTERVAL,
        };
        Some(delay * 1000)
    }
}

#[cfg(test)]
mod tests;
