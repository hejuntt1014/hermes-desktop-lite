use anyhow::ensure;
use gpui::{Anchor, Context, Div, Task, div, prelude::*, px};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenuItem},
    switch::Switch,
};
use reqwest::Method;
use serde_json::{Value, json};

use super::{
    Desktop,
    settings_view::{SettingsPage, setting_row},
    view::svg_symbol,
};
use crate::{
    gateway::missing_rest_method,
    i18n::{format_text, text as tr},
    icons,
    style::MUTED,
    theme::{ink, rgb},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Policy {
    enabled: bool,
    days: u64,
}

impl Policy {
    fn from_config(config: &Value) -> Option<Self> {
        // GET includes defaults. Older gateways without retention support
        // do not advertise the toggle, even when the sessions section exists.
        let sessions = &config["sessions"];
        let enabled = sessions["auto_archive"].as_bool()?;
        let days = &sessions["auto_archive_days"];
        let days = days
            .as_u64()
            .or_else(|| days.as_str()?.trim().parse().ok())
            .filter(|days| *days > 0)
            .unwrap_or(3);
        Some(Self { enabled, days })
    }

    fn patch(self) -> Value {
        json!({"config":{"sessions":{"auto_archive":self.enabled,"auto_archive_days":self.days}}})
    }
}

#[derive(Default)]
pub(super) struct AutoArchive {
    profile: String,
    policy: Option<Policy>,
    job: Option<Task<()>>,
    error: Option<String>,
    unavailable: bool,
}

impl Desktop {
    pub(super) fn refresh_auto_archive(&mut self, cx: &mut Context<Self>) {
        if self.settings_open && self.settings_view.page == SettingsPage::Chat {
            self.change_auto_archive(None, cx);
        }
    }

    fn change_auto_archive(&mut self, change: Option<Policy>, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone().filter(|_| self.out.is_some()) else {
            return;
        };
        let profile = self.settings_profile().to_owned();
        if self.auto_archive.profile != profile {
            self.auto_archive = AutoArchive {
                profile: profile.clone(),
                ..Default::default()
            };
            if change.is_some() {
                return;
            }
        }
        if self.auto_archive.unavailable
            || self.auto_archive.job.is_some()
            || change.is_some() && change == self.auto_archive.policy
        {
            return;
        }
        self.auto_archive.error = None;
        let request = self.runtime.spawn(async move {
            let query = (!profile.is_empty()).then_some([("profile", profile)]);
            let params = query.as_ref().map_or(&[][..], |q| q.as_slice());
            if let Some(policy) = change {
                let response = gateway
                    .api(Method::PUT, "api/config", params, Some(policy.patch()))
                    .await?;
                ensure!(response["ok"] == true, tr("未收到网关确认"));
                Ok::<_, anyhow::Error>(Some(policy))
            } else {
                let config = gateway.api(Method::GET, "api/config", params, None).await?;
                Ok(Policy::from_config(&config))
            }
        });
        self.auto_archive.job = Some(cx.spawn(async move |view, cx| {
            let result = request.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update(cx, |this, cx| {
                let state = &mut this.auto_archive;
                state.job = None;
                match result {
                    Ok(policy) => state.policy = policy,
                    Err(error) if change.is_none() || missing_rest_method(&error) => {
                        state.unavailable = missing_rest_method(&error);
                        if !state.unavailable {
                            state.error = Some(tr("未收到网关响应，请刷新").to_owned());
                        }
                        state.policy = None;
                    }
                    Err(error) => state.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn auto_archive_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.auto_archive;
        if self.out.is_none() || self.settings_profile() != state.profile {
            return None;
        }
        let busy = state.job.is_some();
        let header = div().flex().items_center().pt_3()
            .child(self.settings_profile_tabs(&state.profile, busy, cx));
        let Some(policy) = state.policy else {
            if busy {
                return Some(header.child(super::settings_view::panel_progress(tr("正在处理…"))));
            }
            return state.error.as_ref().map(|error| {
                header.child(div().text_size(px(12.)).text_color(ink(0xb42318)).child(error.clone()))
            });
        };
        let desktop = cx.weak_entity();
        let profile = state.profile.clone();
        let toggle_profile = profile.clone();
        let periods = Button::new("auto-archive-days")
            .ghost()
            .compact()
            .disabled(busy)
            .border_1()
            .border_color(rgb(0xe2e9f5))
            .px_2()
            .child(day_label(policy.days))
            .child(svg_symbol(icons::CHEVRON_DOWN, 12., MUTED))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                let mut choices = vec![1, 3, 7, 14, 30, 90];
                if !choices.contains(&policy.days) {
                    choices.push(policy.days);
                    choices.sort_unstable();
                }
                for days in choices {
                    let desktop = desktop.clone();
                    let profile = profile.clone();
                    menu = menu.item(
                        PopupMenuItem::new(day_label(days))
                            .checked(days == policy.days)
                            .on_click(move |_, _, cx| {
                                let _ = desktop.update(cx, |this, cx| {
                                    if this.settings_profile() == profile
                                        && this.auto_archive.policy == Some(policy)
                                    {
                                        this.change_auto_archive(
                                            Some(Policy { days, ..policy }),
                                            cx,
                                        );
                                    }
                                });
                            }),
                    );
                }
                menu
            });
        let toggle = Switch::new("auto-archive")
            .small()
            .disabled(busy)
            .checked(policy.enabled)
            .on_click(cx.listener(move |this, enabled: &bool, _, cx| {
                if this.settings_profile() != toggle_profile || this.auto_archive.policy != Some(policy) {
                    return;
                }
                this.change_auto_archive(
                    Some(Policy {
                        enabled: *enabled,
                        ..policy
                    }),
                    cx,
                );
            }));
        Some(
            div()
                .child(header)
                .child(setting_row(
                    tr("自动归档会话"),
                    Some(tr(
                        "当前配置档案中，超过所选天数没有新消息的会话将自动归档，置顶会话除外。",
                    )),
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(periods)
                        .child(toggle),
                ))
                .children(state.error.as_ref().map(|error| {
                    div()
                        .pt_1()
                        .text_size(px(12.))
                        .text_color(ink(0xb42318))
                        .child(error.clone())
                })),
        )
    }
}

fn day_label(days: u64) -> String {
    if days == 1 {
        tr("1 天").to_owned()
    } else {
        format_text!("{days} 天", "{days} days")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retention_requires_gateway_support_and_saves_only_the_two_settings() {
        assert_eq!(Policy::from_config(&json!({"sessions":{}})), None);
        let config = json!({"sessions":{"auto_archive":true,"auto_archive_days":"21","other":1}});
        let policy = Policy::from_config(&config).unwrap();
        assert_eq!(
            policy.patch(),
            json!({"config":{"sessions":{"auto_archive":true,"auto_archive_days":21}}})
        );
        let disabled = json!({"sessions":{"auto_archive":false,"auto_archive_days":0}});
        assert_eq!(
            Policy::from_config(&disabled),
            Some(Policy {
                enabled: false,
                days: 3
            })
        );
    }
}
