use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use futures_util::{StreamExt, stream};
use gpui::{Context, Task, Window};
use serde_json::{Value, json};

use super::Desktop;
use crate::{
    gateway::{Gateway, missing_rest_method},
    i18n::{format_text, text as tr},
    session::Summary,
};

#[derive(Default)]
struct ProfileUnread {
    recent: HashMap<String, bool>,
    request: Option<Task<()>>,
    dirty: bool,
}

#[derive(Default)]
pub(super) struct UnreadSessions {
    profiles: HashMap<String, ProfileUnread>,
    pub marking_all: Option<Task<()>>,
    pub mark_all_unavailable: bool,
}

impl UnreadSessions {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn forget_profile(&mut self, name: &str) {
        self.profiles.remove(name);
    }

    pub(super) fn record(&mut self, profile: &str, id: &str, unread: bool) {
        self.profiles
            .entry(profile.to_owned())
            .or_default()
            .recent
            .insert(id.to_owned(), unread);
    }

    pub(super) fn get(&self, profile: &str, id: &str) -> Option<bool> {
        self.profiles.get(profile)?.recent.get(id).copied()
    }
}

fn collect_unread(ids: &mut HashSet<String>, rows: &[Value], profile: &str) {
    ids.extend(
        rows.iter()
            .filter(|row| row["unread"] == true)
            .filter_map(Summary::from_wire)
            .filter(|row| profile.is_empty() || row.profile.is_empty() || row.profile == profile)
            .map(|row| row.id),
    );
}

#[derive(Default)]
struct ReadResult {
    marked: Vec<String>,
    error: Option<anyhow::Error>,
}

async fn mark_all(gateway: Gateway, profile: String) -> anyhow::Result<ReadResult> {
    // Snapshot every page before writing, independent of the current search and filter.
    let mut ids = HashSet::new();
    let mut next = Some(0);
    while let Some(offset) = next {
        let page = gateway.session_page(offset, &profile, "include").await?;
        collect_unread(&mut ids, &page.rows, &profile);
        next = page.next;
    }
    let mut result = ReadResult::default();
    let mut writes = stream::iter(ids)
        .map(|id| async {
            let response = gateway
                .patch_session(&id, &profile, json!({"unread":false}))
                .await?;
            anyhow::ensure!(response["ok"] == true, tr("未收到网关确认"));
            Ok::<_, anyhow::Error>(id)
        })
        .buffer_unordered(4);
    while let Some(write) = writes.next().await {
        match write {
            Ok(id) => result.marked.push(id),
            Err(error) if missing_rest_method(&error) => {
                result.error = Some(error);
                break;
            }
            Err(error) => result.error = Some(error),
        }
    }
    Ok(result)
}

impl Desktop {
    pub(super) fn mark_all_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone().filter(|_| self.out.is_some()) else {
            return;
        };
        if self.unread_sessions.marking_all.is_some() || self.unread_sessions.mark_all_unavailable {
            return;
        }
        let profile = self.active_profile().to_owned();
        let request = self.runtime.spawn(mark_all(gateway, profile.clone()));
        self.unread_sessions.marking_all = Some(cx.spawn_in(window, async move |view, cx| {
            let result = request.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update_in(cx, |this, window, cx| {
                this.unread_sessions.marking_all = None;
                let error = match result {
                    Ok(result) => {
                        let patch = json!({"unread":false});
                        for id in result.marked {
                            this.patch_profile_rows(&profile, &id, &patch);
                            this.unread_sessions.record(&profile, &id, false);
                        }
                        result.error
                    }
                    Err(error) => Some(error),
                };
                if let Some(error) = error {
                    this.unread_sessions.mark_all_unavailable = missing_rest_method(&error);
                    this.banner = Some(
                        format_text!(
                            "未能将全部会话标记为已读 · {error}",
                            "Couldn’t mark all conversations as read · {error}"
                        )
                        .into(),
                    );
                }
                if this.active_profile() == profile {
                    this.fetch_list(0, false, window, cx);
                }
                this.refresh_unread_sessions(profile, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn refresh_open_profile_unread(&mut self, cx: &mut Context<Self>) {
        let mut owners: HashSet<String> = self
            .workspace()
            .into_iter()
            .flat_map(|workspace| &workspace.tabs)
            .filter(|tab| tab.session.is_some())
            .map(|tab| self.tab_profile(tab).to_owned())
            .collect();
        owners.insert(self.active_profile().to_owned());
        for profile in owners {
            self.refresh_unread_sessions(profile, cx);
        }
    }

    pub(super) fn session_is_unread(&self, profile: &str, id: &str) -> bool {
        self.unread_sessions.get(profile, id).unwrap_or_else(|| {
            self.profile_summary(profile, id)
                .is_some_and(|row| row.unread && !row.archived)
        })
    }

    pub(super) fn unread_recent_count(&self) -> usize {
        let Some(state) = self.unread_sessions.profiles.get(self.active_profile()) else {
            return 0;
        };
        state
            .recent
            .iter()
            .filter(|(id, unread)| {
                **unread
                    && self
                        .sessions
                        .get(*id)
                        .is_none_or(|session| session.prompts.is_empty() && !session.running)
            })
            .count()
    }

    pub(super) fn refresh_unread_sessions(&mut self, profile: String, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone().filter(|_| self.out.is_some()) else {
            return;
        };
        let scope = self
            .unread_sessions
            .profiles
            .entry(profile.clone())
            .or_default();
        if scope.request.is_some() {
            scope.dirty = true;
            return;
        }
        let runtime = self.runtime.clone();
        scope.request = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = view.update(cx, |this, _| {
                if let Some(state) = this.unread_sessions.profiles.get_mut(&profile) {
                    state.dirty = false;
                }
            });
            let owner = profile.clone();
            let result = runtime
                .spawn(async move { gateway.unread_recent_sessions(&owner).await })
                .await;
            let _ = view.update(cx, |this, cx| {
                let Some(state) = this.unread_sessions.profiles.get_mut(&profile) else {
                    return;
                };
                state.request = None;
                if std::mem::take(&mut state.dirty) {
                    this.refresh_unread_sessions(profile, cx);
                } else if let Ok(Ok(recent)) = result
                    && state.recent != recent
                {
                    state.recent = recent;
                    cx.notify();
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulk_read_deduplicates_pages_and_respects_the_selected_profile() {
        let mut ids = HashSet::new();
        collect_unread(
            &mut ids,
            &[
                json!({"id":"a","unread":true,"profile":"work"}),
                json!({"id":"b","unread":true,"profile":"other"}),
                json!({"id":"c","unread":false}),
            ],
            "work",
        );
        collect_unread(
            &mut ids,
            &[
                json!({"id":"a","unread":true}),
                json!({"session_id":"d","unread":true,"archived":true}),
            ],
            "work",
        );
        assert_eq!(ids, HashSet::from(["a".to_owned(), "d".to_owned()]));
    }
}
