//! Each device keeps its own brain and needs. The gateway stores a pet's
//! wardrobe and move drawings, indexed by the original pet's slug.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use anyhow::{Context as _, anyhow, ensure};
use futures_util::{StreamExt, stream};
use gpui::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Desktop;
use crate::{gateway::Gateway, pet::PET_PROFILE, pet_life::SharedPet};

const SHARED_FILE: &str = "lite-shared.json";
/// Every device's brain conversations, by session id, so each Lite can leave
/// the others' brains out of the owner's work whatever their titles say.
const BRAINS_FILE: &str = "lite-brains.json";
const SYNC_EVERY: Duration = Duration::from_secs(90);
const RETRY_EVERY: Duration = Duration::from_secs(12);
const TEACH_FRESHNESS: Duration = Duration::from_secs(15);

struct Identity {
    look: String,
    slug: String,
    base_name: Option<String>,
}

struct Download {
    identity: Identity,
    remote: SharedPet,
    legacy: SharedPet,
}

fn shared_path(root: &str, slug: &str) -> String {
    format!("{root}/{slug}/{SHARED_FILE}")
}

async fn read_shared(gateway: &Gateway, root: &str, slug: &str) -> anyhow::Result<SharedPet> {
    match gateway.read_text(&shared_path(root, slug), PET_PROFILE).await? {
        Some(text) => Ok(serde_json::from_str(&text).context("Invalid shared pet record")?),
        None => Ok(SharedPet::default()),
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct BrainList {
    brains: Vec<BrainEntry>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct BrainEntry {
    session: String,
    pet: String,
    device: String,
}

/// Add this device's brains to the gateway's list; returns every listed id.
async fn sync_brains(gateway: &Gateway, root: &str, mine: Vec<BrainEntry>) -> anyhow::Result<HashSet<String>> {
    let path = format!("{root}/{BRAINS_FILE}");
    let text = gateway.read_text(&path, PET_PROFILE).await?;
    // A broken list is only ever this registry: start it again.
    let mut list: BrainList = text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let missing: Vec<BrainEntry> = mine
        .into_iter()
        .filter(|entry| !list.brains.iter().any(|known| known.session == entry.session))
        .collect();
    if !missing.is_empty() {
        list.brains.extend(missing);
        gateway.write_text(&path, &serde_json::to_string_pretty(&list)?, PET_PROFILE).await?;
    }
    Ok(list.brains.into_iter().map(|entry| entry.session).collect())
}

async fn download(
    gateway: &Gateway,
    root: &str,
    look: String,
    known: Option<(String, Option<String>)>,
    local_base: Option<String>,
) -> anyhow::Result<Download> {
    if let Some((slug, base_name)) = known {
        let remote = read_shared(gateway, root, &slug).await?;
        let legacy = if slug == look { SharedPet::default() } else { read_shared(gateway, root, &look).await? };
        return Ok(Download { identity: Identity { look, slug, base_name }, remote, legacy });
    }

    // The gateway's active pet is a sheet, which can be an outfit. Discover the
    // owner from its wardrobe even on a device with no local pet settings.
    let listing = gateway
        .api(reqwest::Method::GET, "api/fs/list", &[("path", root.to_owned()), ("profile", PET_PROFILE.to_owned())], None)
        .await?;
    ensure!(listing["error"].as_str().is_none_or(str::is_empty), "Could not list pets");
    let entries = listing["entries"].as_array().context("Could not list pets")?;
    let slugs: Vec<_> = entries
        .iter()
        .filter(|entry| entry["isDirectory"] == true)
        .filter_map(|entry| entry["name"].as_str())
        .filter(|slug| !slug.is_empty() && !slug.starts_with('.') && !slug.contains(['/', '\\']))
        .map(str::to_owned)
        .collect();
    // One unreadable folder (another pet's broken record, a stray folder)
    // must not keep this pet from finding its owner. The records this sync
    // goes on to use are still required below.
    let mut records: Vec<(String, SharedPet)> = stream::iter(slugs)
        .map(|slug| async move { read_shared(gateway, root, &slug).await.ok().map(|shared| (slug, shared)) })
        .buffer_unordered(4)
        .filter_map(|record| async move { record })
        .collect()
        .await;
    let owners: Vec<&String> = records
        .iter()
        .filter(|(slug, shared)| {
            slug != &look && !shared.removed.contains(&look) && shared.outfits.iter().any(|outfit| outfit.slug == look)
        })
        .map(|(slug, _)| slug)
        .collect();
    // Two wardrobes claiming one outfit: the pet this device made it for wins.
    let owner = match owners.as_slice() {
        [] => None,
        [only] => Some((*only).clone()),
        many => {
            let mine = local_base.as_ref().filter(|base| many.contains(base)).cloned();
            ensure!(mine.is_some(), "Multiple owners of pet outfit");
            mine
        }
    };
    // A newly hatched outfit can become active before this device has written
    // its wardrobe update. Its creator already has the relationship locally.
    let slug = owner.or(local_base).unwrap_or_else(|| look.clone());
    let mut take = |wanted: &str| {
        records.iter().position(|(id, _)| id == wanted)
            .map(|index| records.swap_remove(index).1)
            .ok_or_else(|| anyhow!("Pet folder is missing"))
    };
    let remote = take(&slug)?;
    let (base_name, legacy) = if slug == look {
        (None, SharedPet::default())
    } else {
        let name = gateway.read_text(&format!("{root}/{slug}/pet.json"), PET_PROFILE).await?
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|manifest| manifest["displayName"].as_str().map(str::to_owned));
        (name, take(&look)?)
    };
    Ok(Download { identity: Identity { look, slug, base_name }, remote, legacy })
}

impl Desktop {
    pub(super) fn pet_pets_root(&self) -> String {
        let root = &self.settings.display.pet.pets_root;
        if root.is_empty() { "~/.hermes/pets".to_owned() } else { root.clone() }
    }

    pub(super) fn pet_note_pets_root(&mut self, image: &str) {
        if let Some((root, _)) = image.rsplit_once("/pets/")
            && root.starts_with('/')
        {
            self.settings.display.pet.pets_root = format!("{root}/pets");
        }
    }

    pub(super) fn pet_share_ready(&self) -> bool {
        self.pet.share.identity.as_ref().is_some_and(|identity| identity.look == self.pet.meta.slug)
    }

    pub(super) fn pet_share_for_teaching(&mut self, cx: &mut Context<Self>) -> bool {
        let share = &self.pet.share;
        if share.busy {
            return false;
        }
        if share.checked.is_some_and(|at| at.elapsed() < TEACH_FRESHNESS) {
            return true;
        }
        if share.at.is_none_or(|at| at.elapsed() >= RETRY_EVERY) {
            self.pet_share_sync(cx);
        }
        false
    }

    pub(super) fn pet_persona_name(&self) -> &str {
        self.pet.share.identity.as_ref()
            .filter(|identity| identity.look == self.pet.meta.slug)
            .and_then(|identity| identity.base_name.as_deref())
            .unwrap_or_else(|| self.pet.meta.name())
    }

    pub(super) fn pet_share_sync(&mut self, cx: &mut Context<Self>) {
        let look = self.pet.meta.slug.clone();
        if look.is_empty() || !self.pet.meta.enabled || !self.pet.share.meta_loaded || self.pet.share.home_pending {
            return;
        }
        if self.pet.share.busy {
            self.pet.share.again = true;
            return;
        }
        let Some(gateway) = self.gateway.clone() else { return };
        self.pet.share.busy = true;
        self.pet.share.at = Some(Instant::now());
        self.pet.share.run += 1;
        let run = self.pet.share.run;
        let epoch = self.pet.connection_epoch;
        let root = self.pet_pets_root();
        let known = self.pet.share.identity.as_ref().filter(|identity| identity.look == look)
            .map(|identity| (identity.slug.clone(), identity.base_name.clone()));
        let prefs = &self.settings.display.pet;
        let local_base = prefs.outfit_of.get(&look).filter(|slug| {
            prefs.souls.get(*slug).is_some_and(|soul| soul.outfits.iter().any(|outfit| outfit.slug == look))
        }).cloned();
        let download_root = root.clone();
        let download_look = look.clone();
        let download_gateway = gateway.clone();
        let job = self.runtime.spawn(async move {
            tokio::time::timeout(SYNC_EVERY, download(&download_gateway, &download_root, download_look, known, local_base)).await
        });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let write = view.update(cx, |this, cx| {
                if this.pet.connection_epoch != epoch || this.pet.share.run != run {
                    return None;
                }
                if this.pet.meta.slug != look || !this.pet.meta.enabled || this.pet_pets_root() != root {
                    this.pet.share.again = true;
                    return None;
                }
                let Ok(Ok(Ok(data))) = result else {
                    return None;
                };
                let (slug, content) = this.pet_apply_shared(data, cx)?;
                let path = shared_path(&root, &slug);
                Some(this.runtime.spawn(async move { gateway.write_text(&path, &content, PET_PROFILE).await }))
            });
            if let Ok(Some(job)) = write {
                let _ = job.await;
            }
            let _ = view.update(cx, |this, cx| {
                if this.pet.connection_epoch == epoch {
                    this.pet_share_done(run, cx);
                }
            });
        }).detach();
    }

    fn pet_apply_shared(&mut self, data: Download, cx: &mut Context<Self>) -> Option<(String, String)> {
        let Download { identity, mut remote, mut legacy } = data;
        let slug = identity.slug.clone();
        let look = &identity.look;
        remote.name_looks(&slug);
        legacy.name_looks(look);
        let first = !self.pet_share_ready();
        if self.pet.share.previous_soul.as_ref().is_some_and(|previous| previous != &slug) {
            self.pet_stop_routine();
            self.pet.brain.switched_pet();
            self.pet.move_rows.clear();
            self.pet.care = Default::default();
        }
        self.pet.share.previous_soul = Some(slug.clone());
        let prefs = &mut self.settings.display.pet;
        // Keep moves saved under an outfit by an older client. The base pet's
        // brain remains the one for this device.
        let mut misplaced = prefs.souls.get(look).filter(|_| *look != slug).map(|soul| soul.shared()).unwrap_or_default();
        misplaced.name_looks(look);
        let soul = prefs.souls.entry(slug.clone()).or_default();
        let mut local = soul.shared();
        local.name_looks(&slug);
        let merged = local.merge(&remote).merge(&legacy).merge(&misplaced);
        let mut changed = soul.absorb(&merged);
        for action in &merged.learned {
            let key = super::pet_brain::move_key(&action.look, &action.name);
            if soul.teach_log.get(&key).is_some_and(|log| log.asked <= action.learned_at) {
                soul.teach_log.remove(&key);
                changed = true;
            }
        }
        for outfit in &merged.outfits {
            if prefs.outfit_of.get(&outfit.slug) != Some(&slug) {
                prefs.outfit_of.insert(outfit.slug.clone(), slug.clone());
                changed = true;
            }
        }
        for gone in &merged.removed {
            changed |= prefs.outfit_of.remove(gone).is_some();
        }
        if *look == slug {
            changed |= prefs.outfit_of.remove(look).is_some();
        }
        self.pet.share.identity = Some(identity);
        self.pet.share.checked = Some(Instant::now());
        if changed {
            self.persist(cx);
        }
        if first || changed {
            if first {
                self.pet_prune_outfits(cx);
                if self.settings.display.pet.souls.get(&slug).is_some_and(|soul| soul.brain_born) {
                    self.pet_want_all_poses();
                }
            }
            self.pet_queue_all_looks();
            cx.notify();
        }
        self.pet_sync_moves(cx);
        if merged != SharedPet::default().merge(&remote) {
            return serde_json::to_string_pretty(&merged).ok().map(|content| (slug, content));
        }
        None
    }

    pub(super) fn pet_share_tick(&mut self, cx: &mut Context<Self>) {
        let interval = if self.pet_share_ready() { SYNC_EVERY } else { RETRY_EVERY };
        if !self.pet.share.busy && self.pet.share.at.is_none_or(|at| at.elapsed() >= interval) {
            self.pet_share_sync(cx);
        }
        let share = &self.pet.share;
        let interval = if share.brains_listed { SYNC_EVERY } else { RETRY_EVERY };
        if !share.brains_busy && share.brains_at.is_none_or(|at| at.elapsed() >= interval) {
            self.pet_brains_sync(cx);
        }
    }

    /// A brain was just made here: list it before the next report goes out.
    pub(super) fn pet_brains_soon(&mut self) {
        self.pet.share.brains_at = None;
    }

    fn pet_brains_sync(&mut self, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else { return };
        if !self.pet.share.meta_loaded {
            return;
        }
        let device = crate::pet_senses::device_name();
        let mine: Vec<BrainEntry> = self.settings.display.pet.souls.iter()
            .filter_map(|(slug, soul)| Some(BrainEntry {
                session: soul.brain_session.clone()?,
                pet: slug.clone(),
                device: device.clone(),
            }))
            .collect();
        self.pet.share.brains_busy = true;
        self.pet.share.brains_at = Some(Instant::now());
        let (root, epoch) = (self.pet_pets_root(), self.pet.connection_epoch);
        let job = self.runtime.spawn(async move {
            tokio::time::timeout(SYNC_EVERY, sync_brains(&gateway, &root, mine)).await
        });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |this, _| {
                if this.pet.connection_epoch != epoch {
                    return;
                }
                this.pet.share.brains_busy = false;
                if let Ok(Ok(Ok(brains))) = result {
                    this.pet.share.brains = brains;
                    this.pet.share.brains_listed = true;
                }
            });
        })
        .detach();
    }

    fn pet_share_done(&mut self, run: u64, cx: &mut Context<Self>) {
        if self.pet.share.run != run || !self.pet.share.busy {
            return;
        }
        self.pet.share.busy = false;
        if std::mem::take(&mut self.pet.share.again) {
            self.pet_share_sync(cx);
        }
    }
}

impl Share {
    pub(super) fn soon(&mut self) {
        self.at = None;
        self.checked = None;
        self.again |= self.busy;
    }

    pub(super) fn offline(&mut self) {
        self.run += 1;
        self.meta_loaded = false;
        self.home_pending = false;
        self.identity = None;
        self.busy = false;
        self.again = false;
        self.at = None;
        self.checked = None;
        self.brains.clear();
        self.brains_listed = false;
        self.brains_busy = false;
        self.brains_at = None;
    }
}

#[derive(Default)]
pub(super) struct Share {
    pub meta_loaded: bool,
    pub home_pending: bool,
    identity: Option<Identity>,
    previous_soul: Option<String>,
    run: u64,
    busy: bool,
    again: bool,
    at: Option<Instant>,
    checked: Option<Instant>,
    /// Brain conversations of every device on this gateway.
    pub brains: HashSet<String>,
    brains_listed: bool,
    brains_busy: bool,
    brains_at: Option<Instant>,
}
