//! The games the brain made live on the gateway next to the pet's sheet, in
//! `pets/<slug>/games/<id>/` (`game.json` + `index.html`). Every device lists
//! that folder now and then, fetches what changed into a local cache and
//! drops what was deleted (`"gone": true`, so other devices hear of it).

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::Context;
use serde_json::Value;

use crate::{pet::PET_PROFILE, pet_games::{self, Game}};

use super::Desktop;

const SYNC_EVERY: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct GameSync {
    busy: bool,
    again: bool,
    at: Option<Instant>,
    /// The slug the cache was loaded for.
    loaded: Option<String>,
}

impl GameSync {
    /// Look at the gateway on the next beat.
    pub(super) fn soon(&mut self) {
        self.at = None;
    }
}

fn load_cache(dir: &Path) -> Vec<Game> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut games: Vec<Game> = entries
        .flatten()
        .filter_map(|entry| {
            let folder = entry.file_name().to_string_lossy().into_owned();
            let manifest = std::fs::read_to_string(entry.path().join("game.json")).ok()?;
            let page = std::fs::read_to_string(entry.path().join("index.html")).ok()?;
            Game::parse(&manifest, Arc::from(page), &folder, false)
        })
        .collect();
    games.sort_by(|a, b| a.id.cmp(&b.id));
    games
}

/// What changed on the gateway.
struct Fetched {
    /// Every game folder the gateway has (ids), when it could be listed.
    present: Vec<String>,
    /// New or newer games: (id, manifest, page).
    changed: Vec<(String, String, String)>,
    gone: Vec<String>,
}

impl Desktop {
    fn pet_games_root(&self) -> String {
        format!("{}/{}/games", self.pet_pets_root(), self.pet_slug())
    }

    /// The pet changed (or Lite started): show its cached games right away.
    fn pet_games_load(&mut self) {
        let slug = self.pet_slug();
        if self.pet.games.sync.loaded.as_deref() == Some(slug.as_str()) {
            return;
        }
        self.pet.games.sync.loaded = Some(slug.clone());
        self.pet.games.sync.at = None;
        self.pet.games.remote = self.pet_cache_dir("pet-games")
            .map(|dir| load_cache(&dir.join(&slug)))
            .unwrap_or_default();
        self.pet_games_rebuild();
    }

    pub(super) fn pet_games_sync_tick(&mut self, cx: &mut Context<Self>) {
        if !self.pet_share_ready() {
            return;
        }
        self.pet_games_load();
        if self.pet.games.sync.at.is_none_or(|at| at.elapsed() >= SYNC_EVERY) {
            self.pet_games_sync(cx);
        }
    }

    fn pet_games_sync(&mut self, cx: &mut Context<Self>) {
        if self.pet.games.sync.busy {
            self.pet.games.sync.again = true;
            return;
        }
        let Some(gateway) = self.gateway.clone() else { return };
        if self.settings.display.pet.souls.get(&self.pet_slug()).is_none_or(|soul| soul.persona.is_none()) {
            return;
        }
        self.pet.games.sync.busy = true;
        self.pet.games.sync.at = Some(Instant::now());
        let root = self.pet_games_root();
        let slug = self.pet_slug();
        let epoch = self.pet.connection_epoch;
        let known: Vec<(String, u32)> = self.pet.games.remote.iter().map(|game| (game.id.clone(), game.version)).collect();
        let job = self.runtime.spawn(async move {
            let listing = gateway
                .api(reqwest::Method::GET, "api/fs/list", &[("path", root.clone()), ("profile", PET_PROFILE.to_owned())], None)
                .await;
            // A gateway that can't list the folder (it doesn't exist yet) has no games.
            let folders: Vec<String> = match listing {
                Ok(value) if value["error"].as_str().is_none_or(str::is_empty) => value["entries"]
                    .as_array()
                    .map(|entries| {
                        entries
                            .iter()
                            .filter(|entry| entry["isDirectory"] == true)
                            .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
                Ok(_) => Vec::new(),
                Err(error) if crate::gateway::is_not_found(&error) => Vec::new(),
                Err(error) => return Err(error),
            };
            let mut fetched = Fetched { present: Vec::new(), changed: Vec::new(), gone: Vec::new() };
            for folder in folders {
                let Ok(Some(manifest)) = gateway.read_text(&format!("{root}/{folder}/game.json"), PET_PROFILE).await else { continue };
                let Some(stub) = pet_games::stub(&manifest, &folder) else { continue };
                if stub.gone {
                    fetched.gone.push(stub.id);
                    continue;
                }
                fetched.present.push(stub.id.clone());
                if known.iter().any(|(id, version)| *id == stub.id && *version == stub.version) {
                    continue;
                }
                if let Ok(Some(page)) = gateway.read_text(&format!("{root}/{folder}/index.html"), PET_PROFILE).await {
                    fetched.changed.push((folder, manifest, page));
                }
            }
            anyhow::Ok((slug, fetched))
        });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |this, cx| {
                if this.pet.connection_epoch != epoch {
                    return;
                }
                this.pet.games.sync.busy = false;
                if let Ok(Ok((slug, fetched))) = result
                    && slug == this.pet_slug()
                {
                    this.pet_games_apply(&slug, fetched);
                    cx.notify();
                }
                if std::mem::take(&mut this.pet.games.sync.again) {
                    this.pet_games_sync(cx);
                }
            });
        })
        .detach();
    }

    fn pet_games_apply(&mut self, slug: &str, fetched: Fetched) {
        let dir = self.pet_cache_dir("pet-games").map(|dir| dir.join(slug));
        let mut remote = std::mem::take(&mut self.pet.games.remote);
        remote.retain(|game| fetched.present.contains(&game.id) && !fetched.gone.contains(&game.id));
        for (folder, manifest, page) in fetched.changed {
            let Some(game) = Game::parse(&manifest, Arc::from(page.as_str()), &folder, false) else { continue };
            if let Some(dir) = &dir {
                let dir = dir.join(&game.id);
                if std::fs::create_dir_all(&dir).is_ok() {
                    let _ = std::fs::write(dir.join("game.json"), &manifest);
                    let _ = std::fs::write(dir.join("index.html"), &page);
                }
            }
            remote.retain(|known| known.id != game.id);
            remote.push(game);
        }
        remote.sort_by(|a, b| a.id.cmp(&b.id));
        if let Some(dir) = &dir
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let id = entry.file_name().to_string_lossy().into_owned();
                if !remote.iter().any(|game| game.id == id) {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
        }
        if remote.iter().any(|game| self.pet.games.making.is_some() && !self.pet.games.remote.iter().any(|known| known.id == game.id)) {
            self.pet.games.making = None;
        }
        self.pet.games.remote = remote;
        self.pet_games_rebuild();
    }

    /// Delete a game she made, on every device.
    pub(super) fn pet_game_delete(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(game) = self.pet.games.remote.iter().find(|game| game.id == id).cloned() else { return };
        if self.pet.games.session.as_ref().is_some_and(|session| session.game.id == id) {
            self.pet_game_close(cx);
        }
        let slug = self.pet_slug();
        let path = format!("{}/{}/game.json", self.pet_games_root(), game.id);
        let cached = self.pet_cache_dir("pet-games").map(|dir| dir.join(&slug).join(&game.id));
        let manifest = cached
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join("game.json")).ok())
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or_else(|| serde_json::json!({"id": game.id}));
        let mut manifest = manifest;
        manifest["gone"] = Value::Bool(true);
        manifest["version"] = Value::from(game.version + 1);
        if let Some(dir) = cached {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.pet.games.remote.retain(|known| known.id != id);
        self.pet_games_rebuild();
        if let Some(gateway) = self.gateway.clone() {
            let content = serde_json::to_string_pretty(&manifest).unwrap_or_default();
            self.runtime.spawn(async move { gateway.write_text(&path, &content, PET_PROFILE).await });
        }
        cx.notify();
    }
}
