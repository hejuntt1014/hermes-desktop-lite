//! Giving a gateway the pet that ships with Lite. Nothing installs on its
//! own: when the gateway hasn't got 小可酱, the pet settings page offers her
//! (until the owner says no), and she waits as a card in the gallery. Her
//! files go into the gateway's pets folder like any hatched pet's, her soul
//! (persona, the moves she knows, her first habits) is seeded on this device,
//! and the shared record carries the moves to every other device.

use gpui::Context;
use gpui::{Div, div, prelude::*, px};
use serde_json::{Value, json};

use super::{
    Desktop,
    pet_controller::PetCall,
    view::{control, primary},
};
use crate::{
    i18n::text as tr,
    pet::PET_PROFILE,
    pet_bundle::{self, SLUG},
    theme::{ink, rgb},
};

/// The backend version this pet system is built and tested against; older
/// ones may lack parts of it (installing, file sync, games).
pub(super) const TESTED_BACKEND: &str = "0.23.2";

/// Whether a backend version ("v0.21.4", "0.23.2-dev") is older than the
/// tested one; None when it can't be read.
pub(super) fn backend_older(version: &str) -> Option<bool> {
    backend_below(version, TESTED_BACKEND)
}

pub(super) fn backend_below(version: &str, wanted: &str) -> Option<bool> {
    let parse = |text: &str| -> Option<Vec<u64>> {
        let core = text.trim().trim_start_matches(['v', 'V']).split(['-', '+', ' ']).next()?;
        core.split('.').map(|part| part.parse().ok()).collect()
    };
    let (have, want) = (parse(version)?, parse(wanted)?);
    let at = |list: &[u64], index: usize| list.get(index).copied().unwrap_or(0);
    let order = (0..have.len().max(want.len())).map(|index| at(&have, index).cmp(&at(&want, index))).find(|order| order.is_ne());
    Some(order == Some(std::cmp::Ordering::Less))
}

#[derive(Default)]
pub(super) struct Adopt {
    /// Copying her files now.
    pub busy: bool,
    /// Pick her once she's installed.
    select: bool,
}

impl Desktop {
    /// Connected: learn where the gateway keeps pets (its profile home), so
    /// shared records and installs land in the right folder.
    pub(super) fn pet_adopt_online(&mut self) {
        self.pet.share.home_pending = self.pet_call("config.get", json!({"key": "profile"}), PetCall::Home);
    }

    pub(super) fn pet_home_known(&mut self, response: &Value, cx: &mut Context<Self>) {
        let home = response["home"].as_str().unwrap_or_default().trim_end_matches(['/', '\\']);
        if !home.is_empty() {
            let root = format!("{}/pets", home.replace('\\', "/"));
            if self.settings.display.pet.pets_root != root {
                self.settings.display.pet.pets_root = root;
                self.pet.share.soon();
                self.persist(cx);
            }
        }
    }

    /// Install 小可酱 on the gateway (and put her on when `select`).
    pub(super) fn pet_adopt(&mut self, select: bool, cx: &mut Context<Self>) {
        if self.pet.adopt.busy {
            return;
        }
        let Some(gateway) = self.gateway.clone() else { return };
        self.pet.adopt.busy = true;
        self.pet.adopt.select = select;
        self.pet.gallery.busy = Some(SLUG.to_owned());
        self.settings.display.pet.bundle_removed = false;
        let dir = format!("{}/{SLUG}", self.pet_pets_root());
        let epoch = self.pet.connection_epoch;
        let job = self.runtime.spawn({
            let dir = dir.clone();
            async move {
                // Already there (another device brought her): leave her be.
                if gateway.read_text(&format!("{dir}/pet.json"), PET_PROFILE).await?.is_none() {
                    for (path, bytes) in pet_bundle::files() {
                        gateway.write_file(&format!("{dir}/{path}"), bytes, PET_PROFILE).await?;
                    }
                    // Last: only a complete folder counts as a pet.
                    gateway.write_text(&format!("{dir}/pet.json"), &pet_bundle::pet_json(), PET_PROFILE).await?;
                }
                anyhow::Ok(())
            }
        });
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |this, cx| {
                if this.pet.connection_epoch == epoch {
                    this.pet_adopted(&dir, result.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| format!("{e:#}"))), cx);
                }
            });
        })
        .detach();
    }

    fn pet_adopted(&mut self, dir: &str, result: Result<(), String>, cx: &mut Context<Self>) {
        self.pet.adopt.busy = false;
        self.pet.gallery.busy = None;
        if let Err(error) = result {
            let hint = match self.gateway_version.as_deref().and_then(backend_older) {
                Some(true) => crate::i18n::format_text!(
                    "（后端是 v{}，比 v{} 旧，升级 Hermes 后再试）",
                    " (the backend is v{}, older than v{}; upgrade Hermes and try again)",
                    self.gateway_version.as_deref().unwrap_or_default().trim_start_matches('v'),
                    TESTED_BACKEND
                ),
                _ => String::new(),
            };
            self.pet.error = Some(format!("{}{error}{hint}", tr("没能把小可酱装到网关上：")).into());
            cx.notify();
            return;
        }
        let soul = self.settings.display.pet.souls.entry(SLUG.to_owned()).or_default();
        if soul.persona.is_none() {
            soul.persona = Some(pet_bundle::persona());
        }
        if soul.vitals.updated_at == 0 {
            soul.vitals.updated_at = chrono::Utc::now().timestamp();
        }
        for action in pet_bundle::learned(dir) {
            if !soul.learned.iter().any(|known| known.name == action.name && known.look == action.look) {
                soul.learned.push(action);
            }
        }
        if soul.rules.is_empty() {
            soul.rules = pet_bundle::rules(chrono::Utc::now().timestamp());
        }
        self.persist(cx);
        if std::mem::take(&mut self.pet.adopt.select) {
            self.pet.gallery.busy = Some(SLUG.to_owned());
            if !self.settings.display.pet.show {
                self.pet_set_shown(true, cx);
            }
            self.pet_call("pet.select", json!({"slug": SLUG}), PetCall::Select(SLUG.to_owned()));
        }
        self.pet_refresh_gallery(cx);
        cx.notify();
    }

    /// The pet page, when the gateway hasn't got her: offer to install her.
    pub(super) fn pet_adopt_offer(&self, cx: &mut Context<Self>) -> Option<Div> {
        let gallery = &self.pet.gallery;
        let version = self.gateway_version.as_deref().map(|version| version.trim_start_matches('v').to_owned());
        if gallery.unsupported {
            return Some(
                div()
                    .mt_3()
                    .px_3()
                    .py_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(0xfecaca))
                    .bg(rgb(0xfef2f2))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(px(13.)).text_color(ink(0x991b1b)).child(tr("这个网关还不支持桌面宠物")))
                    .child(div().text_size(px(11.5)).text_color(ink(0x68768b)).child(crate::i18n::format_text!(
                        "它的后端（{}）还没有宠物功能。把 Hermes 升级到 v{} 或更新，再回到这里就能装上小可酱。",
                        "Its backend ({}) has no pet features yet. Upgrade Hermes to v{} or newer, then come back here to install Xiaoke.",
                        version.clone().map_or_else(|| tr("版本未知").to_owned(), |version| format!("v{version}")),
                        TESTED_BACKEND
                    ))),
            );
        }
        let missing = gallery.loaded && gallery.pets.iter().any(|entry| entry.bundled);
        if !missing || self.settings.display.pet.bundle_removed {
            return None;
        }
        let busy = self.pet.adopt.busy;
        Some(
            div()
                .mt_3()
                .px_3()
                .py_3()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(0xfed7aa))
                .bg(rgb(0xfff7ed))
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_size(px(13.)).text_color(ink(0x9a3412)).child(tr("这个网关上还没有小可酱")))
                        .child(div().text_size(px(11.5)).text_color(ink(0x68768b)).child(tr("她随 Lite 自带，连同已经学会的动作。装上后其他设备和客户端也能看到她。")))
                        .children(version.filter(|version| backend_older(version) == Some(true)).map(|version| {
                            div().text_size(px(11.5)).text_color(ink(0xb45309)).child(crate::i18n::format_text!(
                                "注意：这个网关的后端是 v{}，比 v{} 旧，有些功能（安装、动作同步、小游戏）可能用不了。可以先试着装上。",
                                "Note: this gateway's backend is v{}, older than v{}; some parts (installing, syncing moves, games) may not work. You can still try.",
                                version,
                                TESTED_BACKEND
                            ))
                        })),
                )
                .child(
                    primary("pet-adopt-install", if busy { tr("正在安装…") } else { tr("装上她") }, !busy)
                        .on_click(cx.listener(|this, _, _, cx| this.pet_adopt(true, cx))),
                )
                .children((!busy).then(|| {
                    control("pet-adopt-skip", tr("不用了")).on_click(cx.listener(|this, _, _, cx| {
                        this.settings.display.pet.bundle_removed = true;
                        this.persist(cx);
                        cx.notify();
                    }))
                })),
        )
    }
}
