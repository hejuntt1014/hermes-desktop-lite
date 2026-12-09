use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use gpui::{Context, SharedString, Window};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Call, Desktop, rpc_error};
use crate::{i18n::text as tr, session::Summary};

#[derive(Clone, Deserialize)]
pub(super) struct InboxItem {
    pub session_id: String,
    pub job_name: String,
    pub delivered_at: f64,
    pub preview: String,
    pub unread: bool,
    pub running: bool,
}

#[derive(Default, Deserialize)]
pub(super) struct InboxItems {
    pub items: Vec<InboxItem>,
    pub unread_count: usize,
}

#[derive(Default)]
pub(super) struct CronInbox {
    pub result: Option<InboxItems>,
    pub open: bool,
    pub error: Option<SharedString>,
    pub writes: HashSet<String>,
    unavailable: bool,
    loading: bool,
    scope: u64,
    revision: u64,
    last_fetch: Option<Instant>,
}

pub(super) enum InboxRequest {
    List { scope: u64, revision: u64 },
    Read { scope: u64, id: String, read: bool },
}

impl CronInbox {
    pub fn reset(&mut self) {
        *self = Self {
            scope: self.scope.wrapping_add(1),
            ..Default::default()
        };
    }

    pub fn visible(&self) -> bool {
        !self.unavailable && (self.result.is_some() || self.error.is_some())
    }

    pub fn can_refresh(&self) -> bool {
        !self.unavailable
    }
}

impl Desktop {
    pub(super) fn fetch_cron_inbox(&mut self, interval: Duration) {
        if self.out.is_none() || self.cron.profile.is_empty() {
            return;
        }
        let inbox = &self.cron.inbox;
        if inbox.unavailable
            || inbox.loading
            || inbox.last_fetch.is_some_and(|at| at.elapsed() < interval)
        {
            return;
        }
        let request = InboxRequest::List {
            scope: inbox.scope,
            revision: inbox.revision,
        };
        if self.call(
            "inbox.list",
            json!({"profile":self.cron.profile, "limit":200}),
            Call::CronInbox(request),
        ) {
            self.cron.inbox.loading = true;
            self.cron.inbox.last_fetch = Some(Instant::now());
        }
    }

    pub(super) fn set_inbox_read(&mut self, id: &str, read: bool) {
        let inbox = &self.cron.inbox;
        if self.out.is_none() || inbox.writes.contains(id) {
            return;
        }
        let request = InboxRequest::Read {
            scope: inbox.scope,
            id: id.to_owned(),
            read,
        };
        if self.call(
            "inbox.read",
            json!({"profile":self.cron.profile,"session_id":id,"read":read}),
            Call::CronInbox(request),
        ) {
            self.cron.inbox.writes.insert(id.to_owned());
        }
    }

    pub(super) fn finish_inbox_request(
        &mut self,
        request: InboxRequest,
        response: &Value,
        error: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let inbox = &mut self.cron.inbox;
        match request {
            InboxRequest::List { scope, revision } if scope == inbox.scope => {
                inbox.loading = false;
                if error.is_some_and(|e| e["code"].as_i64() == Some(-32601)) {
                    inbox.unavailable = true;
                    inbox.result = None;
                    inbox.open = false;
                    inbox.error = None;
                    self.stop_idle_cron_poll();
                } else if let Some(error) = error {
                    inbox.error = Some(rpc_error(error).into());
                } else if revision != inbox.revision {
                    self.fetch_cron_inbox(Duration::ZERO);
                } else {
                    match serde_json::from_value::<InboxItems>(response.clone()) {
                        Ok(rows) => {
                            inbox.result = Some(rows);
                            inbox.error = None;
                        }
                        Err(_) => inbox.error = Some(tr("网关返回了无法读取的收件箱").into()),
                    }
                }
            }
            InboxRequest::Read { scope, id, read } if scope == inbox.scope => {
                inbox.writes.remove(&id);
                if let Some(error) = error {
                    self.banner = Some(rpc_error(error).into());
                } else if response["session_id"].as_str() == Some(id.as_str())
                    && response["unread"].as_bool() == Some(!read)
                {
                    inbox.revision = inbox.revision.wrapping_add(1);
                    if let Some(rows) = &mut inbox.result
                        && let Some(row) = rows.items.iter_mut().find(|row| row.session_id == id)
                        && row.unread == read
                    {
                        row.unread = !read;
                        if read {
                            rows.unread_count = rows.unread_count.saturating_sub(1);
                        } else {
                            rows.unread_count += 1;
                        }
                    }
                } else {
                    self.fetch_cron_inbox(Duration::ZERO);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn lost_inbox_request(&mut self, request: InboxRequest, timeout: bool) {
        let inbox = &mut self.cron.inbox;
        match request {
            InboxRequest::List { scope, .. } if scope == inbox.scope => {
                inbox.loading = false;
                if timeout {
                    inbox.error = Some(tr("读取收件箱超时").into());
                }
            }
            InboxRequest::Read { scope, id, .. } if scope == inbox.scope => {
                inbox.writes.remove(&id);
                self.banner = Some(tr("未收到已读状态确认").into());
            }
            _ => {}
        }
    }

    pub(super) fn open_cron_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_cron(None, window, cx);
        self.cron.inbox.open = true;
        self.fetch_cron_inbox(Duration::ZERO);
        cx.notify();
    }

    pub(super) fn open_inbox_item(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self
            .cron
            .inbox
            .result
            .as_ref()
            .and_then(|rows| rows.items.iter().find(|row| row.session_id == id))
        else {
            return;
        };
        if item.running || self.out.is_none() {
            return;
        }
        let summary = Summary {
            id: item.session_id.clone(),
            title: item.job_name.clone().into(),
            pinned: false,
            archived: false,
            unread: item.unread,
            updated_at: item.delivered_at as i64,
            profile: self.cron.profile.clone(),
            lineage_root: String::new(),
            branch_parent: String::new(),
        };
        if item.unread {
            self.set_inbox_read(id, true);
        }
        self.close_cron(window, cx);
        self.open_session(&summary, true, window, cx);
    }
}
