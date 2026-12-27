//! Home keeps a separate draft for the selected online calendar.
mod dav;

use crate::account::{Manage, Source};
use crate::app::{App, Tick};
use crate::jobs::Msg;
use crate::state::{Field, State};
use crate::views::topic;
use smooth_core::connected::Fault;
use smooth_core::date::Date;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::icloud::{self, Calendar, Row, Status};
use smooth_core::ics::write::Draft;
use smooth_core::quickadd;
use smooth_platform::{secure, util};
use std::rc::Rc;

impl State {
    pub fn edit_cloud_row(&mut self, row: Option<Rc<Row>>) {
        self.event_error = None;
        if let Some(r) = &row {
            let (start, end) = icloud::form(&r.draft());
            self.drafts.insert(Field::CloudTitle, TextBox::new(&r.event.title));
            self.drafts.insert(Field::CloudStart, TextBox::new(&start));
            self.drafts.insert(Field::CloudEnd, TextBox::new(&end));
        } else {
            for f in [Field::CloudTitle, Field::CloudStart, Field::CloudEnd] {
                self.drafts.remove(&f);
            }
        }
        self.edit_event = row;
    }
}

impl App {
    pub fn refresh_cloud(&mut self) {
        self.st.cloud_rows = self.st.icloud.data().rows();
        self.dirty |= topic::VIEW | topic::AGENDA;
    }
    pub fn cloud_day(&mut self) {
        if self.st.icloud.remote() && !self.st.icloud.data().covers(self.st.day) {
            self.after(Tick::Icloud, 300);
        }
    }
    pub fn cloud_account(&mut self, cmd: Manage) {
        let before = self.st.icloud.selected().to_owned();
        if cmd == Manage::Connect && !self.st.icloud.busy {
            self.close(false);
        }
        if cmd == Manage::Toggle {
            self.st.cloud_page = 0;
            self.set_field(None);
        }
        let day = self.st.day;
        if cmd == Manage::Poll && self.st.icloud.remote() && self.st.icloud.target().is_some() && self.st.icloud.confirm.is_none() && !self.st.icloud.busy && !self.st.icloud.data().covers(day) {
            if let Err(e) = self.st.icloud.edit(|calendar, _| {
                calendar.focus(day);
                Ok(())
            }) {
                self.st.icloud.fault = Some(e);
                self.dirty |= topic::VIEW;
                self.later(Tick::Icloud, Calendar::INTERVAL * 1000);
                return;
            }
        }
        let poll = cmd == Manage::Poll;
        if let Some(ms) = self.st.icloud.manage(cmd, &self.link, Msg::Icloud) {
            self.after(Tick::Icloud, ms);
        }
        if self.st.icloud.selected() != before {
            self.st.drafts.remove(&Field::CloudNew);
            self.start_event(None);
            self.st.cloud_page = 0;
        }
        if !poll {
            self.refresh_cloud();
            self.cloud_day();
        }
        self.dirty |= topic::VIEW | topic::AGENDA;
    }
    pub fn start_event(&mut self, row: Option<Rc<Row>>) {
        if row.is_some() && (!self.st.icloud.remote() || self.st.edit_event.is_some()) {
            return;
        }
        self.set_field(None);
        self.st.edit_cloud_row(row);
        if self.st.edit_event.is_some() {
            self.set_field(Some(Field::CloudTitle));
        }
        self.focus = None;
        self.dirty |= topic::EDIT | topic::VIEW | topic::AGENDA;
    }
    fn event_result(&mut self, result: Result<(), Fault>) -> bool {
        if let Err(e) = result {
            let error = match e {
                Fault::Conflict => tr("Changes conflict"),
                Fault::Unavailable => tr(Calendar::UNAVAILABLE),
                Fault::Invalid => tr("Invalid date or time"),
                _ => tr("Could not save changes"),
            };
            if self.st.edit_event.is_some() {
                self.st.event_error = Some(error);
            } else {
                self.say(Calendar::NAME, error);
            }
            self.dirty |= topic::VIEW;
            return false;
        }
        self.refresh_cloud();
        self.after(Tick::Icloud, 200);
        true
    }
    pub fn save_event(&mut self, row: &Row, draft: Option<Draft>) {
        if row.state != Status::Ready || !self.st.icloud.remote() {
            return;
        }
        let when = draft.as_ref().map(|d| Date::of(d.start));
        let at = util::now();
        if draft.as_ref() == Some(&row.draft()) {
            self.start_event(None);
            return;
        }
        let result = self.st.icloud.edit(|c, _| c.change(row, draft, at, &util::to_local));
        if self.event_result(result) {
            if let Some(day) = when {
                self.st.day = day;
                self.st.cloud_page = 0;
            }
            self.start_event(None);
        }
    }
    pub fn submit_event(&mut self, field: Field, text: &str) {
        if !self.st.icloud.remote() {
            return;
        }
        if field == Field::CloudNew {
            let Some(e) = quickadd::parse(text, self.st.today(), self.st.day) else {
                return;
            };
            let start = e.day.at(e.minutes.unwrap_or(0));
            let all_day = e.minutes.is_none();
            let d = Draft { title: e.title, start, end: start + if all_day { 86400 } else { 3600 }, all_day };
            let (uuid, at) = (secure::uuid(), util::now());
            let result = self.st.icloud.edit(|c, calendar| c.add(calendar, d, &uuid, at, &util::to_local));
            if self.event_result(result) {
                self.st.day = e.day;
                self.st.cloud_page = 0;
                self.st.drafts.remove(&field);
                self.dirty |= topic::EDIT;
            }
            return;
        }
        let Some(row) = self.st.edit_event.clone() else {
            return;
        };
        let st = &self.st;
        let draft = icloud::edited(&row.draft(), st.draft(Field::CloudTitle), st.draft(Field::CloudStart), st.draft(Field::CloudEnd));
        if let Some(d) = draft {
            self.save_event(&row, Some(d));
        } else {
            self.event_result(Err(Fault::Invalid));
        }
    }
}
