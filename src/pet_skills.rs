use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use gpui::Context;
use reqwest::Method;
use serde_json::json;

use super::Desktop;
use crate::{gateway::{Gateway, is_not_found, missing_api_endpoint}, pet::PET_PROFILE, pet_games, pet_mind};

const RETRY: Duration = Duration::from_secs(60);
const CONTENT_API: &str = "api/skills/content";

#[derive(Clone, Copy)]
pub(super) enum PetSkill {
    Evolution,
    Games,
}

impl PetSkill {
    fn definition(self) -> (&'static str, &'static str, u32) {
        match self {
            Self::Evolution => ("pet-evolution", pet_mind::SKILL_MD, pet_mind::SKILL_VERSION),
            Self::Games => ("pet-games", pet_games::SKILL_MD, pet_games::SKILL_VERSION),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Installed,
    UseAttachment,
}

#[derive(Default)]
struct Check {
    started: Option<Instant>,
    status: Option<Status>,
}

#[derive(Default)]
pub(super) struct SkillSync {
    evolution: Check,
    games: Check,
}

impl SkillSync {
    fn check(&mut self, skill: PetSkill) -> &mut Check {
        match skill {
            PetSkill::Evolution => &mut self.evolution,
            PetSkill::Games => &mut self.games,
        }
    }

    pub(super) fn use_attachment(&self, skill: PetSkill) -> bool {
        (match skill {
            PetSkill::Evolution => self.evolution.status,
            PetSkill::Games => self.games.status,
        }) == Some(Status::UseAttachment)
    }

    pub(super) fn evolution_installed(&self) -> bool {
        self.evolution.status == Some(Status::Installed)
    }
}

fn major_version(content: &str) -> Option<u32> {
    let mut lines = content.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    lines.take_while(|line| line.trim() != "---")
        .find_map(|line| line.strip_prefix("version:"))?
        .trim().trim_matches(['"', '\'']).split('.').next()?.parse().ok()
}

async fn ensure_installed(gateway: &Gateway, skill: PetSkill) -> Result<Status> {
    let (name, bundled, version) = skill.definition();
    let query = [("name", name.to_owned()), ("profile", PET_PROFILE.to_owned())];
    let installed = gateway.api(Method::GET, CONTENT_API, &query, None).await;
    let (method, path) = match installed {
        Ok(value) => {
            let content = value["content"].as_str().context("Missing skill content")?;
            if major_version(content).is_none_or(|installed| installed >= version) {
                return Ok(Status::Installed);
            }
            (Method::PUT, CONTENT_API)
        }
        Err(error) if missing_api_endpoint(&error) => return Ok(Status::UseAttachment),
        Err(error) if is_not_found(&error) => (Method::POST, "api/skills"),
        Err(error) => return Err(error),
    };
    let written = gateway.api(method, path, &[("profile", PET_PROFILE.to_owned())], Some(json!({
        "name": name,
        "content": bundled,
        "profile": PET_PROFILE,
    }))).await;
    if written.as_ref().is_err_and(missing_api_endpoint) {
        return Ok(Status::UseAttachment);
    }
    // Another Lite can create the skill between our read and write.
    let confirmed = gateway.api(Method::GET, CONTENT_API, &query, None).await?;
    ensure!(confirmed["content"].as_str().and_then(major_version).is_some_and(|installed| installed >= version), "Pet skill installation not confirmed");
    Ok(Status::Installed)
}

impl Desktop {
    pub(super) fn pet_check_skill(&mut self, skill: PetSkill, cx: &mut Context<Self>) {
        let check = self.pet.skills.check(skill);
        if check.status.is_some() || check.started.is_some_and(|at| at.elapsed() < RETRY) {
            return;
        }
        let Some(gateway) = self.gateway.clone() else { return };
        check.started = Some(Instant::now());
        let epoch = self.pet.connection_epoch;
        let job = self.runtime.spawn(async move { ensure_installed(&gateway, skill).await });
        cx.spawn(async move |view, cx| {
            let status = job.await.ok().and_then(Result::ok);
            let _ = view.update(cx, |this, _| {
                if this.pet.connection_epoch == epoch {
                    this.pet.skills.check(skill).status = status;
                }
            });
        }).detach();
    }
}
