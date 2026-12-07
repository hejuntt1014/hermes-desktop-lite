use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use gpui::Context;
use reqwest::Method;
use serde_json::json;

use super::Desktop;
use crate::{
    gateway::{Gateway, is_not_found, missing_skill_api},
    pet::BRAIN_PROFILE,
    pet_games, pet_mind,
};

const RETRY: Duration = Duration::from_secs(60);
const CONTENT_API: &str = "api/skills/content";

#[derive(Clone, Copy)]
pub(super) enum PetSkill {
    Evolution,
    Games,
}

impl PetSkill {
    fn definition(self) -> (&'static str, &'static str) {
        match self {
            Self::Evolution => ("pet-evolution", pet_mind::SKILL_MD),
            Self::Games => ("pet-games", pet_games::SKILL_MD),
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
    checking: bool,
    attachment_sent: Option<Instant>,
    installed_path: Option<String>,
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

    pub(super) fn needs_attachment(&self, skill: PetSkill) -> bool {
        let check = match skill {
            PetSkill::Evolution => &self.evolution,
            PetSkill::Games => &self.games,
        };
        check.status == Some(Status::UseAttachment)
            && check
                .attachment_sent
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(5 * 60))
    }

    pub(super) fn sent_attachment(&mut self, skill: PetSkill) {
        self.check(skill).attachment_sent = Some(Instant::now());
    }

    pub(super) fn confirm_attachments(
        &mut self,
        session: &crate::session::Session,
        paths: &std::collections::BTreeMap<String, String>,
    ) {
        use crate::session::Row;
        if self.evolution.status != Some(Status::UseAttachment) && self.games.status != Some(Status::UseAttachment) {
            return;
        }
        // A skill_view receipt can confirm a release even on a gateway whose
        // workspace file reader cannot access the profile's skills directory.
        for row in session
            .rows
            .iter()
            .chain(&session.live)
            .rev()
            .take_while(|r| !matches!(r, Row::User(_) | Row::Background(_)))
        {
            let Row::Tool(tool) = row else { continue };
            if !tool.done || tool.failed || tool.name.as_ref() != "skill_view" {
                continue;
            }
            let Ok(view) = serde_json::from_str::<serde_json::Value>(&tool.output) else {
                continue;
            };
            let skill = match view["name"].as_str() {
                Some("pet-games") => PetSkill::Games,
                Some("pet-evolution") => PetSkill::Evolution,
                _ => continue,
            };
            let check = self.check(skill);
            if check.status == Some(Status::UseAttachment)
                && check.attachment_sent.is_some()
                && let Some((installed, required)) = view["content"]
                    .as_str()
                    .and_then(version)
                    .zip(version(skill.definition().1))
                && installed >= required
            {
                check.status = Some(Status::Installed);
            }
        }
        for skill in [PetSkill::Evolution, PetSkill::Games] {
            let check = self.check(skill);
            let (name, _) = skill.definition();
            if check.status == Some(Status::UseAttachment)
                && check.attachment_sent.is_some()
                && let Some(path) = paths.get(name)
            {
                let path = path.replace('\\', "/");
                if path.ends_with(&format!("/{name}/SKILL.md")) {
                    check.installed_path = Some(path);
                    check.started = None;
                }
            }
        }
    }

    pub(super) fn evolution_installed(&self) -> bool {
        self.evolution.status == Some(Status::Installed)
    }
}

fn version(content: &str) -> Option<(u32, u32, u32)> {
    let mut lines = content.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let raw = lines
        .take_while(|line| line.trim() != "---")
        .find_map(|line| line.strip_prefix("version:"))?;
    let mut parts = raw.trim().trim_matches(['"', '\'']).split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ))
}

/// `content` is the bundled skill with the pets' folder spelled out.
async fn ensure_installed(gateway: &Gateway, skill: PetSkill, content: &str) -> Result<Status> {
    let (name, bundled) = skill.definition();
    let release = version(bundled).context("Bundled skill is missing its release version")?;
    let query = [("name", name.to_owned()), ("profile", BRAIN_PROFILE.to_owned())];
    let installed = gateway.api(Method::GET, CONTENT_API, &query, None).await;
    let (method, path) = match installed {
        Ok(value) => {
            let content = value["content"].as_str().context("Missing skill content")?;
            if version(content).is_some_and(|installed| installed >= release) {
                return Ok(Status::Installed);
            }
            (Method::PUT, CONTENT_API)
        }
        Err(error) if missing_skill_api(&error) => return Ok(Status::UseAttachment),
        Err(error) if is_not_found(&error) => (Method::POST, "api/skills"),
        Err(error) => return Err(error),
    };
    let written = gateway
        .api(
            method,
            path,
            &[("profile", BRAIN_PROFILE.to_owned())],
            Some(json!({
                "name": name,
                "content": content,
                "profile": BRAIN_PROFILE,
            })),
        )
        .await;
    if written.as_ref().is_err_and(missing_skill_api) {
        return Ok(Status::UseAttachment);
    }
    // A concurrent create may have won. On an update, preserve the write error.
    if path == CONTENT_API {
        written?;
    }
    // Another Lite can create the skill between our read and write.
    let confirmed = gateway.api(Method::GET, CONTENT_API, &query, None).await?;
    ensure!(
        confirmed["content"]
            .as_str()
            .and_then(version)
            .is_some_and(|installed| installed >= release),
        "Pet skill installation not confirmed"
    );
    Ok(Status::Installed)
}

impl Desktop {
    pub(super) fn pet_check_skill(&mut self, skill: PetSkill, cx: &mut Context<Self>) {
        let brain_home = self.pet.brain_home.path.clone();
        let content = self.pet_paths(skill.definition().1);
        let check = self.pet.skills.check(skill);
        if check.status == Some(Status::Installed)
            || check.checking
            || check.started.is_some_and(|at| at.elapsed() < RETRY)
        {
            return;
        }
        let Some(gateway) = self.gateway.clone() else { return };
        check.started = Some(Instant::now());
        check.checking = true;
        let legacy = check.status == Some(Status::UseAttachment);
        let (name, bundled) = skill.definition();
        let path = check
            .installed_path
            .clone()
            .or_else(|| Some(format!("{}/skills/{name}/SKILL.md", brain_home?)));
        let epoch = self.pet.connection_epoch;
        let job = self.runtime.spawn(async move {
            if !legacy && ensure_installed(&gateway, skill, &content).await? == Status::Installed {
                return Ok(Status::Installed);
            }
            if let Some(path) = path
                && let Ok(Some(content)) = gateway.read_text(&path, BRAIN_PROFILE).await
                && let Some((installed, required)) = version(&content).zip(version(bundled))
                && installed >= required
            {
                return Ok(Status::Installed);
            }
            anyhow::Ok(Status::UseAttachment)
        });
        cx.spawn(async move |view, cx| {
            let status = job.await.ok().and_then(Result::ok);
            let _ = view.update(cx, |this, _| {
                if this.pet.connection_epoch == epoch {
                    let check = this.pet.skills.check(skill);
                    check.checking = false;
                    if check.status != Some(Status::Installed) && status.is_some() {
                        check.status = status;
                    }
                }
            });
        })
        .detach();
    }
}
