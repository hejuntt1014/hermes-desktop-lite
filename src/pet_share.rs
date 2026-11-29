//! Sharing a pet between devices. Each device raises its own pet (needs,
//! affection, reminders, its own brain), but the moves it learned and the
//! looks it owns live on the gateway next to its sheet, in
//! `pets/<slug>/lite-shared.json`: every device merges that file into its own
//! record and writes the union back.

use gpui::Context;

use super::Desktop;
use crate::pet::PET_PROFILE;
use crate::pet_life::SharedPet;

const SHARED_FILE: &str = "lite-shared.json";
const SYNC_EVERY: std::time::Duration = std::time::Duration::from_secs(90);

impl Desktop {
    /// The gateway's pets folder: learned from an image path the brain
    /// reported, else the default profile's.
    pub(super) fn pet_pets_root(&self) -> String {
        let root = &self.settings.display.pet.pets_root;
        if root.is_empty() { "~/.hermes/pets".to_owned() } else { root.clone() }
    }

    /// Remember where the gateway keeps pets, from a path inside one.
    pub(super) fn pet_note_pets_root(&mut self, image: &str) {
        if let Some((root, _)) = image.rsplit_once("/pets/").map(|(head, tail)| (format!("{head}/pets"), tail))
            && root.starts_with('/')
            && self.settings.display.pet.pets_root != root
        {
            self.settings.display.pet.pets_root = root;
        }
    }

    /// Merge this pet's shared record with the gateway's copy, both ways.
    pub(super) fn pet_share_sync(&mut self, cx: &mut Context<Self>) {
        let slug = self.pet_slug();
        if slug.is_empty() {
            return;
        }
        let Some(soul) = self.settings.display.pet.souls.get(&slug) else { return };
        if soul.persona.is_none() {
            return;
        }
        if self.pet.share.busy {
            self.pet.share.again = true;
            return;
        }
        let Some(gateway) = self.gateway.clone() else { return };
        self.pet.share.busy = true;
        self.pet.share.at = Some(std::time::Instant::now());
        let path = format!("{}/{slug}/{SHARED_FILE}", self.pet_pets_root());
        let job = self.runtime.spawn(async move {
            let text = gateway.read_text(&path, PET_PROFILE).await?;
            anyhow::Ok((gateway, path, text))
        });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |this, cx| {
                // A failed read (offline, no access) leaves both sides alone.
                let Ok(Ok((gateway, path, text))) = result else {
                    this.pet_share_done(cx);
                    return;
                };
                let mut remote: SharedPet = text.as_deref().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
                remote.name_looks(&slug);
                let Some(soul) = this.settings.display.pet.souls.get_mut(&slug) else {
                    this.pet_share_done(cx);
                    return;
                };
                let mut local = soul.shared();
                local.name_looks(&slug);
                let merged = local.merge(&remote);
                // A move drawn since it was asked for (maybe while this device was
                // closed, or by another one) is no longer being waited on.
                for action in &merged.learned {
                    let key = super::pet_brain::move_key(&action.look, &action.name);
                    if soul.teach_log.get(&key).is_some_and(|log| log.asked <= action.learned_at) {
                        soul.teach_log.remove(&key);
                    }
                }
                if soul.absorb(&merged) {
                    let pet = &mut this.settings.display.pet;
                    for outfit in &merged.outfits {
                        pet.outfit_of.insert(outfit.slug.clone(), slug.clone());
                    }
                    for gone in &merged.removed {
                        pet.outfit_of.remove(gone);
                    }
                    this.persist(cx);
                    cx.notify();
                }
                if merged != remote {
                    let content = serde_json::to_string_pretty(&merged).unwrap_or_default();
                    let job = this.runtime.spawn(async move { gateway.write_text(&path, &content, PET_PROFILE).await });
                    cx.spawn(async move |view, cx| {
                        let _ = job.await;
                        let _ = view.update(cx, |this, cx| this.pet_share_done(cx));
                    })
                    .detach();
                } else {
                    this.pet_share_done(cx);
                }
            });
        })
        .detach();
    }

    /// Another device may have learned something meanwhile (its own brain,
    /// its own Lite): look at the shared record now and then.
    pub(super) fn pet_share_tick(&mut self, cx: &mut Context<Self>) {
        if self.pet.share.at.is_none_or(|at| at.elapsed() >= SYNC_EVERY) {
            self.pet_share_sync(cx);
        }
    }

    fn pet_share_done(&mut self, cx: &mut Context<Self>) {
        self.pet.share.busy = false;
        // Any drawing still missing here (a download that failed, one learned
        // elsewhere) is fetched now.
        self.pet_sync_moves(cx);
        if std::mem::take(&mut self.pet.share.again) {
            self.pet_share_sync(cx);
        }
    }
}

impl Share {
    /// Something shared changed here: sync on the next beat.
    pub(super) fn soon(&mut self) {
        self.at = None;
    }
}

/// One sync at a time; a change during one asks for another.
#[derive(Default)]
pub(super) struct Share {
    busy: bool,
    again: bool,
    /// When the last sync started.
    at: Option<std::time::Instant>,
}
