//! Outfits: the brain asks for a new look (`outfit`) and Lite draws it with
//! the same pipeline as "generate a pet" (one draft from the pet's current
//! standing pose as reference, then the full hatch), installs it as its own
//! pet, links it back to the original's soul, and puts it on. `wear`
//! switches between looks. Persona, needs, brain and moves stay with the
//! soul whichever look is on.

use crate::i18n::text as tr;

use std::time::Instant;

use base64::Engine;
use gpui::{Context, Div, div, prelude::*, px};
use serde_json::{Value, json};

use crate::{
    i18n::{format_text, is_english},
    pet::{PET_PROFILE, PetState},
    pet_life::Outfit,
    pet_mind::OutfitRequest,
    session::string,
    theme::{ink, rgb},
};

use super::{
    Desktop, rpc_error,
    pet_controller::{BubbleKind, PetCall},
    pet_generate::chip,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum OutfitStep {
    Draft(u64),
    Hatch(u64),
    Wear,
}

pub(super) struct OutfitJob {
    run: u64,
    label: String,
    prompt: String,
    /// The soul the new look belongs to.
    base: String,
    started: Instant,
    hatching: bool,
}

#[derive(Default)]
pub(super) struct Wardrobe {
    pub job: Option<OutfitJob>,
    run: u64,
    /// A look the brain asked for, started on the next pump.
    pending: Option<OutfitRequest>,
    /// The look being put on, until its picture is ready.
    pub switching: Option<(String, Instant)>,
}

impl Desktop {
    pub(super) fn pet_outfit_request_later(&mut self, request: OutfitRequest) {
        self.pet.wardrobe.pending = Some(request);
    }

    pub(super) fn pet_outfit_pending(&mut self, cx: &mut Context<Self>) {
        if let Some(request) = self.pet.wardrobe.pending.take() {
            self.pet_outfit_request(request, cx);
        }
    }

    /// Looks the outfit pipeline installed that no wardrobe lists any more
    /// (an interrupted redraw) are removed from the gateway on connect.
    pub(super) fn pet_prune_outfits(&mut self, cx: &mut Context<Self>) {
        let pet = &self.settings.display.pet;
        let orphans: Vec<String> = pet
            .outfit_of
            .iter()
            .filter(|(slug, base)| {
                pet.souls
                    .get(*base)
                    .is_none_or(|soul| !soul.outfits.iter().any(|outfit| &outfit.slug == *slug))
            })
            .map(|(slug, _)| slug.clone())
            .filter(|slug| *slug != self.pet.meta.slug)
            .collect();
        if orphans.is_empty() {
            return;
        }
        for slug in orphans {
            self.settings.display.pet.outfit_of.remove(&slug);
            self.pet_call("pet.remove", json!({"slug": slug}), PetCall::Remove);
        }
        self.persist(cx);
    }

    /// The brain asked for a new look.
    pub(super) fn pet_outfit_request(&mut self, request: OutfitRequest, cx: &mut Context<Self>) {
        if self.pet.wardrobe.job.is_some() || self.pet.generate.busy() {
            self.pet_brain_note(tr("上一套新造型还在画，这次换装没有开始").to_owned(), false);
            return;
        }
        let base = self.pet_slug();
        let name = self
            .settings
            .display
            .pet
            .souls
            .get(&base)
            .and_then(|soul| soul.persona.as_ref())
            .map(|persona| persona.name.clone())
            .unwrap_or_else(|| self.pet.meta.name().to_owned());
        let prompt = if is_english() {
            format!(
                "{name}: exactly the same character as the reference image (same face, hair, eye colour, proportions and art style), now wearing: {}",
                request.prompt
            )
        } else {
            format!(
                "{name}：和参考图完全是同一个角色（同样的脸、发型、瞳色、比例和画风），现在换上：{}",
                request.prompt
            )
        };
        self.pet.wardrobe.run += 1;
        let run = self.pet.wardrobe.run;
        self.pet.wardrobe.job = Some(OutfitJob {
            run,
            label: request.label.clone(),
            prompt,
            base,
            started: Instant::now(),
            hatching: false,
        });
        self.pet_say(
            if is_english() { format!("Changing into “{}”~", request.label) } else { format!("我去换「{}」啦～", request.label) },
            None,
            BubbleKind::Info,
        );
        // Reference: the picture the brain named, else her own standing pose.
        let gateway = self.gateway.clone();
        let image = request.image.clone();
        let sheet = self.pet_sheet();
        let layout = self.pet.layout.clone();
        let job = self.runtime.spawn(async move {
            if let (Some(path), Some(gateway)) = (image, gateway)
                && let Ok(url) = gateway.image_data_url(&path, "", PET_PROFILE).await
            {
                return Some(url.to_string());
            }
            let sheet = sheet?;
            let image = image::load_from_memory(&sheet).ok()?.into_rgba8();
            let row = layout.state_row(PetState::Idle) as u32;
            let cell = image::imageops::crop_imm(&image, 0, row * layout.frame_h, layout.frame_w, layout.frame_h).to_image();
            let mut png = std::io::Cursor::new(Vec::new());
            cell.write_to(&mut png, image::ImageFormat::Png).ok()?;
            Some(format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(png.into_inner())
            ))
        });
        let owner = self.settings.workspace_key().to_owned();
        cx.spawn(async move |view, cx| {
            let reference = job.await.ok().flatten();
            let _ = view.update(cx, |this, cx| {
                if this.settings.workspace_key() == owner {
                    this.pet_outfit_draft(run, reference, cx);
                }
            });
        })
        .detach();
    }

    fn pet_outfit_draft(&mut self, run: u64, reference: Option<String>, cx: &mut Context<Self>) {
        let Some(job) = self.pet.wardrobe.job.as_ref().filter(|job| job.run == run) else { return };
        let mut params = json!({"prompt": job.prompt, "count": 1, "style": "auto"});
        if let Some(reference) = reference {
            params["referenceImage"] = json!(reference);
        }
        if !self.pet_call("pet.generate", params, PetCall::Outfit(OutfitStep::Draft(run))) {
            self.pet_outfit_failed(tr("还没有连接网关").into());
        }
        cx.notify();
    }

    pub(super) fn pet_outfit_response(&mut self, step: OutfitStep, response: &Value, error: Option<&Value>, cx: &mut Context<Self>) {
        match step {
            OutfitStep::Draft(run) | OutfitStep::Hatch(run) if self.pet.wardrobe.job.as_ref().is_none_or(|job| job.run != run) => {}
            OutfitStep::Draft(run) => {
                if let Some(error) = error {
                    let error = rpc_error(error);
                    self.pet_offer_backend_fix(&error, cx);
                    self.pet_outfit_failed(error);
                    return;
                }
                let token = string(response, "token").to_owned();
                let index = response["drafts"]
                    .as_array()
                    .and_then(|drafts| drafts.first())
                    .and_then(|draft| draft["index"].as_u64())
                    .unwrap_or(0);
                let Some(job) = self.pet.wardrobe.job.as_mut() else { return };
                job.hatching = true;
                let name = self
                    .settings
                    .display
                    .pet
                    .souls
                    .get(&job.base)
                    .and_then(|soul| soul.persona.as_ref())
                    .map_or_else(|| job.base.clone(), |persona| persona.name.clone());
                let params = json!({
                    "token": token,
                    "index": index,
                    "name": format!("{name}·{}", job.label),
                    "cancelToken": uuid::Uuid::new_v4().simple().to_string(),
                    "prompt": job.prompt,
                    "style": "auto",
                });
                if !self.pet_call("pet.hatch", params, PetCall::Outfit(OutfitStep::Hatch(run))) {
                    self.pet_outfit_failed(tr("还没有连接网关").into());
                }
            }
            OutfitStep::Hatch(_) => {
                if let Some(error) = error {
                    let error = rpc_error(error);
                    self.pet_offer_backend_fix(&error, cx);
                    self.pet_outfit_failed(error);
                    return;
                }
                let Some(job) = self.pet.wardrobe.job.take() else { return };
                let slug = string(response, "slug").to_owned();
                if slug.is_empty() {
                    self.pet_outfit_failed(tr("网关没有返回新造型").into());
                    return;
                }
                let now = chrono::Utc::now().timestamp();
                let pet = &mut self.settings.display.pet;
                pet.outfit_of.insert(slug.clone(), job.base.clone());
                let soul = pet.souls.entry(job.base.clone()).or_default();
                // A redraw of the same look replaces the old one.
                let replaced: Vec<String> = soul
                    .outfits
                    .iter()
                    .filter(|outfit| outfit.label == job.label && outfit.slug != slug)
                    .map(|outfit| outfit.slug.clone())
                    .collect();
                soul.outfits.retain(|outfit| outfit.label != job.label);
                soul.outfits.push(Outfit {
                    slug: slug.clone(),
                    label: job.label.clone(),
                    created: now,
                });
                soul.evolutions.push(now);
                soul.removed_outfits.extend(replaced.iter().cloned());
                for old in &replaced {
                    self.settings.display.pet.outfit_of.remove(old);
                }
                self.persist(cx);
                self.pet_share_sync(cx);
                self.pet_put_on(slug);
                for old in replaced {
                    self.pet_call("pet.remove", json!({"slug": old}), PetCall::Remove);
                }
                let minutes = job.started.elapsed().as_secs() / 60;
                self.pet_say(
                    if is_english() { format!("All changed into “{}”!", job.label) } else { format!("换好「{}」啦！", job.label) },
                    None,
                    BubbleKind::Info,
                );
                self.pet_brain_note(
                    if is_english() {
                        format!("Your new look “{}” is ready and you're wearing it now (took about {minutes} min)", job.label)
                    } else {
                        format!("新造型「{}」画好了，你现在穿着它（用了约 {minutes} 分钟）", job.label)
                    },
                    true,
                );
                self.pet_refresh_gallery(cx);
            }
            OutfitStep::Wear => {
                if let Some(error) = error {
                    self.pet.error = Some(rpc_error(error).into());
                } else if let Some((slug, _)) = &self.pet.wardrobe.switching {
                    self.settings.display.pet.mine = slug.clone();
                    self.persist(cx);
                }
                self.pet_refresh_meta();
            }
        }
        cx.notify();
    }

    pub(super) fn pet_outfit_lost(&mut self, step: OutfitStep) {
        if !matches!(step, OutfitStep::Wear) {
            self.pet_outfit_failed(tr("网关没有及时响应").into());
        }
    }

    fn pet_outfit_failed(&mut self, error: String) {
        let Some(job) = self.pet.wardrobe.job.take() else { return };
        self.pet_say(
            if is_english() { format!("Couldn't change into “{}”…", job.label) } else { format!("「{}」没换成……", job.label) },
            None,
            BubbleKind::Info,
        );
        self.pet_brain_note(
            if is_english() { format!("Drawing the look “{}” failed: {error}", job.label) } else { format!("画新造型「{}」失败了：{error}", job.label) },
            true,
        );
    }

    fn pet_put_on(&mut self, slug: String) {
        self.pet.wardrobe.switching = Some((slug.clone(), Instant::now()));
        let line = if is_english() { "Changing clothes~" } else { "换衣服中～" };
        self.pet_say(line.to_owned(), None, BubbleKind::Info);
        self.pet_call("pet.select", json!({"slug": slug}), PetCall::Outfit(OutfitStep::Wear));
    }

    /// Put on a look by label ("默认"/"default"/the pet's own name for the
    /// original).
    pub(super) fn pet_wear(&mut self, wanted: &str) -> bool {
        let base = self.pet_slug();
        let Some(soul) = self.settings.display.pet.souls.get(&base) else { return false };
        let wanted = wanted.trim();
        let original = matches!(wanted.to_lowercase().as_str(), "默认" | "default" | "original" | "原来" | "原样")
            || soul.persona.as_ref().is_some_and(|persona| persona.name == wanted);
        let slug = if original { Some(base.clone()) } else { soul.find_outfit(wanted).map(|outfit| outfit.slug.clone()) };
        match slug {
            Some(slug) if slug != self.pet.meta.slug => {
                self.pet_put_on(slug);
                true
            }
            Some(_) => true,
            None => false,
        }
    }

    fn pet_remove_outfit(&mut self, slug: String, cx: &mut Context<Self>) {
        let base = self.pet_slug();
        if self.pet.meta.slug == slug {
            self.pet_put_on(base.clone());
        }
        let pet = &mut self.settings.display.pet;
        pet.outfit_of.remove(&slug);
        if let Some(soul) = pet.souls.get_mut(&base) {
            soul.outfits.retain(|outfit| outfit.slug != slug);
            soul.removed_outfits.push(slug.clone());
        }
        self.persist(cx);
        self.pet_call("pet.remove", json!({"slug": slug}), PetCall::Remove);
        self.pet_share_sync(cx);
    }

    /// Settings → companion: the looks this pet owns.
    pub(super) fn pet_wardrobe_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let base = self.pet_slug();
        let soul = self.settings.display.pet.souls.get(&base)?;
        soul.persona.as_ref()?;
        // While a look is being put on, show it as chosen already.
        let switching = self
            .pet
            .wardrobe
            .switching
            .as_ref()
            .filter(|(_, since)| since.elapsed().as_secs() < 30)
            .map(|(slug, _)| slug.clone());
        let current = switching.clone().unwrap_or_else(|| self.pet.meta.slug.clone());
        let mut looks = div().flex().flex_wrap().gap_2().child(
            chip("pet-look-default", tr("默认造型"), current == base).on_click(cx.listener(|this, _, _, cx| {
                this.pet_wear("default");
                cx.notify();
            })),
        );
        for (index, outfit) in soul.outfits.iter().enumerate() {
            let (slug, remove) = (outfit.label.clone(), outfit.slug.clone());
            looks = looks.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(chip(("pet-look", index), outfit.label.clone(), current == outfit.slug).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.pet_wear(&slug);
                            cx.notify();
                        },
                    )))
                    .child(
                        div()
                            .id(("pet-look-remove", index))
                            .px_1()
                            .rounded(px(4.))
                            .text_size(px(11.))
                            .text_color(ink(0x94a3b8))
                            .cursor_pointer()
                            .hover(|style| style.text_color(ink(0xdc2626)))
                            .child("✕")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pet_remove_outfit(remove.clone(), cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        let wearing = switching.as_ref().map(|slug| {
            soul.outfits
                .iter()
                .find(|outfit| &outfit.slug == slug)
                .map_or_else(|| tr("默认造型").to_owned(), |outfit| outfit.label.clone())
        });
        let status: gpui::SharedString = match (&self.pet.wardrobe.job, wearing) {
            (_, Some(label)) => format_text!("正在换上「{}」……", "Putting on “{}”…", label).into(),
            (Some(job), None) => format_text!(
                "正在画「{}」……（{} 分钟）",
                "Drawing “{}”… ({} min)",
                job.label,
                job.started.elapsed().as_secs() / 60
            )
            .into(),
            (None, None) => tr("想换装就直接跟它说，比如「换一套夏装」，它会自己画好换上。").into(),
        };
        Some(
            div()
                .mt_3()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(0xe8edf4))
                .bg(rgb(0xffffff))
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(ink(0x29374a))
                        .child(tr("衣柜")),
                )
                .child(looks)
                .child(div().text_size(px(11.)).text_color(ink(0x68768b)).child(status)),
        )
    }
}
