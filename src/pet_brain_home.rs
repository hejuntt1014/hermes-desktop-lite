//! The brain's own Hermes profile (`lite-pet`). Lite makes it on the gateway
//! the first time the pet needs a brain: a fresh profile (none of the owner's
//! memories, skills or persona copied in) that shares the owner's keys and
//! model, with Hermes' after-turn skill writing and the skill curator off, so
//! perception reports never turn into skills. Brains born in the default
//! profile by older Lite are reborn here once. The pet's files stay in the
//! default profile's home; messages and skills name that folder outright,
//! since the brain's own `$HERMES_HOME` is its profile.

use std::time::{Duration, Instant};

use anyhow::Result;
use gpui::Context;
use reqwest::Method;
use serde_json::{Value, json};

use super::Desktop;
use crate::{gateway::Gateway, pet::BRAIN_PROFILE};

const RETRY: Duration = Duration::from_secs(60);

/// The oldest backend these profile and config calls were checked against.
/// An older one may ignore `profile` on the config write and switch skill
/// writing off in the owner's own profile instead.
const MIN_BACKEND: &str = "0.23.2";

/// What the profile starts from; the setup message of each conversation says
/// who the pet is.
const SOUL: &str = "You are the mind behind a desktop pet in Hermes Desktop Lite. Your name, personality and way of speaking come from the client's setup message in each conversation: follow it.\n";

#[derive(Default)]
pub(super) struct BrainHome {
    ready: bool,
    busy: bool,
    tried: Option<Instant>,
    /// The profile's folder on the gateway host.
    pub path: Option<String>,
}

fn listed_path(listed: &Value) -> Option<String> {
    let profile = listed["profiles"].as_array()?.iter().find(|profile| profile["name"] == BRAIN_PROFILE)?;
    Some(profile["path"].as_str().unwrap_or_default().to_owned())
}

async fn ensure(gateway: &Gateway) -> Result<String> {
    let listed = gateway.api(Method::GET, "api/profiles", &[], None).await?;
    let path = match listed_path(&listed) {
        Some(path) => path,
        None => {
            let made = gateway
                .api(
                    Method::POST,
                    "api/profiles",
                    &[],
                    Some(json!({
                        "name": BRAIN_PROFILE,
                        "description": "Hermes Desktop Lite pet brain",
                        "no_skills": true,
                        "soul": SOUL,
                    })),
                )
                .await?;
            made["path"].as_str().unwrap_or_default().to_owned()
        }
    };
    // On every connect, so an edit elsewhere can't turn them back on. The
    // after-turn reviews read the report stream, not the owner: they grew
    // skills and memories like "stay quiet". She still saves memories herself.
    gateway
        .api(
            Method::PUT,
            "api/config",
            &[("profile", BRAIN_PROFILE.to_owned())],
            Some(json!({
                "config": {
                    "skills": {"creation_nudge_interval": 0},
                    "memory": {"nudge_interval": 0},
                    "curator": {"enabled": false},
                },
                "profile": BRAIN_PROFILE,
            })),
        )
        .await?;
    // A Codex sign-in can draw pictures with no key of its own, but Hermes
    // only picks that when told to: without this the brain's image tool says
    // no backend is set up. An image backend picked by hand stays.
    // The config read gives the model as a bare name, so its provider comes
    // from the profile list.
    let listed = gateway.api(Method::GET, "api/profiles", &[], None).await?;
    let config = gateway.api(Method::GET, "api/config", &[("profile", BRAIN_PROFILE.to_owned())], None).await?;
    if let Some(patch) = codex_images(&listed, &config) {
        gateway.api(Method::PUT, "api/config", &[("profile", BRAIN_PROFILE.to_owned())], Some(patch)).await?;
    }
    Ok(path.replace('\\', "/"))
}

/// The config change that lets a brain on Codex draw with Codex, when it has
/// no image backend yet.
fn codex_images(listed: &Value, config: &Value) -> Option<Value> {
    let brain = listed["profiles"].as_array()?.iter().find(|profile| profile["name"] == BRAIN_PROFILE)?;
    let provider = brain["provider"].as_str().unwrap_or_default();
    let images = config["image_gen"]["provider"].as_str().unwrap_or_default().trim();
    (super::session_status::is_codex(provider) && images.is_empty())
        .then(|| json!({"config": {"image_gen": {"provider": "openai-codex"}}, "profile": BRAIN_PROFILE}))
}

impl Desktop {
    /// The brain's profile is there and set up. Asks the gateway when not
    /// (again a minute after a failure), once the pets' folder is known.
    pub(super) fn pet_brain_home_ready(&mut self, cx: &mut Context<Self>) -> bool {
        let home = &self.pet.brain_home;
        if home.ready {
            return true;
        }
        if home.busy || home.tried.is_some_and(|at| at.elapsed() < RETRY) || self.pet.share.home_pending {
            return false;
        }
        let Some(gateway) = self.gateway.clone() else { return false };
        self.pet.brain_home.tried = Some(Instant::now());
        let version = self.gateway_version.clone().unwrap_or_default();
        if super::pet_adopt::backend_below(&version, MIN_BACKEND) != Some(false) {
            let version = if version.is_empty() { "?".to_owned() } else { version.trim_start_matches('v').to_owned() };
            self.pet.error = Some(
                crate::i18n::format_text!(
                    "宠物大脑需要 Hermes 后端 v{MIN_BACKEND} 或更新（现在是 v{version}），升级后再试",
                    "The pet brain needs Hermes backend v{MIN_BACKEND} or newer (this one is v{version}); upgrade and try again"
                )
                .into(),
            );
            return false;
        }
        self.pet.brain_home.busy = true;
        let epoch = self.pet.connection_epoch;
        let job = self.runtime.spawn(async move { ensure(&gateway).await });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |this, cx| {
                if this.pet.connection_epoch != epoch {
                    return;
                }
                this.pet.brain_home.busy = false;
                match result.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| format!("{e:#}"))) {
                    Ok(path) => {
                        this.pet.brain_home.ready = true;
                        this.pet.brain_home.path = Some(path).filter(|path| !path.is_empty());
                        this.pet_brain_move_home(cx);
                    }
                    Err(error) => {
                        this.pet.error = Some(
                            crate::i18n::format_text!("没能准备宠物大脑的专用 profile：{error}", "Couldn't set up the pet brain's profile: {error}").into(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        false
    }

    /// Brains born in another profile (older Lite used the default one) are
    /// reborn in this one. Persona, needs, habits, diary and moves stay with
    /// the pet; the old conversation stays readable where it was.
    fn pet_brain_move_home(&mut self, cx: &mut Context<Self>) {
        let mut moved = false;
        for soul in self.settings.display.pet.souls.values_mut().filter(|soul| soul.brain_profile != BRAIN_PROFILE) {
            moved |= soul.brain_session.take().is_some();
            soul.brain_born = false;
            soul.brain_profile = BRAIN_PROFILE.to_owned();
        }
        if moved {
            self.pet_reset_brain(cx);
            self.pet_brains_soon();
        }
        self.persist(cx);
    }

    /// Messages and skills name the pet's folder as `$HERMES_HOME/pets`, but
    /// the brain's own `$HERMES_HOME` is its profile: spell the folder out.
    pub(super) fn pet_paths(&self, text: &str) -> String {
        text.replace("$HERMES_HOME/pets", &self.pet_pets_root())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_brain_gets_codex_images_once() {
        let listed = |provider: &str| json!({"profiles": [{"name": "default", "provider": "anthropic"}, {"name": BRAIN_PROFILE, "model": "gpt-6-sol", "provider": provider}]});
        let codex = listed("openai-codex");
        let patch = codex_images(&codex, &json!({"model": "gpt-6-sol"})).unwrap();
        assert_eq!(patch["config"]["image_gen"]["provider"], "openai-codex");
        assert!(codex_images(&codex, &json!({"image_gen": {"provider": ""}})).is_some());
        assert!(codex_images(&codex, &json!({"image_gen": {"provider": "fal"}})).is_none());
        assert!(codex_images(&codex, &json!({"image_gen": {"provider": "openai-codex"}})).is_none());
        assert!(codex_images(&listed("anthropic"), &json!({})).is_none());
        assert!(codex_images(&json!({"profiles": []}), &json!({})).is_none());
    }
}
