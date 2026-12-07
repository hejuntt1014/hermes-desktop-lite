use super::*;

pub(super) fn drawing_request(ticket: &str, asset: &str, name: &str, spec: &serde_json::Value) -> String {
    let request = if is_english() {
        format!(
            "Draw {name} using pet-evolution. Run the attached companion_draw.py once with the gateway's Hermes Python and pass the JSON below as standard input. Inspect the saved image."
        )
    } else {
        format!(
            "用 pet-evolution 给{name}画这张图。请用网关的 Hermes Python 运行附件 companion_draw.py，把下面的 JSON 作为标准输入，画好后看一眼成图。"
        )
    };
    format!(
        r#"{request}

{spec}

<pet>{{"companion":{{"ticket":"{ticket}","asset":"{asset}"}}}}</pet>
If the program fails, include its error in companion.error."#
    )
}

impl Household {
    pub(super) fn drawing_program(&mut self) -> std::io::Result<PathBuf> {
        if self.program_dir.is_none() {
            let directory = tempfile::Builder::new().prefix("hermes-companion-").tempdir()?;
            std::fs::write(
                directory.path().join("companion_draw.py"),
                include_bytes!("../../assets/pet/companion_draw.py"),
            )?;
            self.program_dir = Some(directory);
        }
        Ok(self.program_dir.as_ref().unwrap().path().join("companion_draw.py"))
    }
}

pub(super) fn count(asset: &str) -> u32 {
    POSES
        .iter()
        .find(|(id, ..)| asset.ends_with(&format!("-{id}")))
        .map_or(1, |(_, _, n)| *n)
}

pub(in super::super) struct BuddyArt {
    pub(in super::super) sprite: Arc<PetArt>,
    sample: image::RgbaImage,
    pub(super) reverse: bool,
    pub(super) paw: (f32, f32),
}

impl Household {
    fn remember_art(&mut self, asset: &str, art: BuddyArt) {
        self.art.insert(asset.to_owned(), art);
        let Some((stage, _)) = asset.split_once('-') else {
            return;
        };
        let Some(gait) = self.art.get(&format!("{stage}-move")).map(|a| a.sample.clone()) else {
            return;
        };
        // A generator may draw a left-facing rest or trick beside a right-facing
        // gait. Compare the whole first pose once; never turn individual frames.
        for (key, art) in &mut self.art {
            if key.split_once('-').map(|(s, _)| s) != Some(stage) {
                continue;
            }
            let mut direct = 0u32;
            let mut flipped = 0u32;
            for (x, y, pixel) in gait.enumerate_pixels() {
                let difference = |other: &image::Rgba<u8>| -> u32 {
                    pixel.0.iter().zip(other.0).map(|(a, b)| u32::from(a.abs_diff(b))).sum()
                };
                direct += difference(art.sample.get_pixel(x, y));
                flipped += difference(art.sample.get_pixel(gait.width() - 1 - x, y));
            }
            art.reverse = flipped * 100 < direct * 96;
            if key.ends_with("-trick-paw") {
                art.paw = art
                    .sprite
                    .low_reach(usize::from(art.reverse), art.sprite.cols / 2, 0.65);
            }
        }
    }
}

fn load_art(bytes: &[u8], frames: u32, pixels: u32) -> anyhow::Result<BuddyArt> {
    let layout = SheetLayout::parse(
        &serde_json::json!({"frameW":pixels,"frameH":pixels,"framesPerState":frames,"stateRows":["idle","mirrored"]}),
    );
    let strip = crate::pet_moves::fit_companion(bytes, pixels, frames)?;
    let (width, height) = strip.dimensions();
    let mut sheet = image::RgbaImage::new(width, height * 2);
    image::imageops::replace(&mut sheet, &strip, 0, 0);
    for col in 0..frames {
        let cell = image::imageops::crop_imm(&strip, col * pixels, 0, pixels, height).to_image();
        image::imageops::replace(
            &mut sheet,
            &image::imageops::flip_horizontal(&cell),
            (col * pixels) as i64,
            height as i64,
        );
    }
    let mut png = std::io::Cursor::new(Vec::new());
    sheet.write_to(&mut png, image::ImageFormat::Png)?;
    let first = image::imageops::crop_imm(&strip, 0, 0, pixels, pixels);
    let mut sample = image::imageops::resize(&*first, 20, 20, image::imageops::FilterType::Triangle);
    for pixel in sample.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = (u16::from(*channel) * alpha / 255) as u8;
        }
    }
    let sprite = Arc::new(PetArt::decode(png.get_ref(), &layout, 1.)?);
    Ok(BuddyArt {
        paw: sprite.low_reach(0, frames / 2, 0.65),
        sprite,
        sample,
        reverse: false,
    })
}

pub(super) enum Load {
    Restore,
    Resume,
    Receive(Option<String>),
}

impl Desktop {
    pub(super) fn family_pixels(&self, asset: &str) -> u32 {
        let scale = self
            .pet
            .view
            .overlay
            .as_ref()
            .map_or(self.pet.household.display_scale.max(1.), |o| o.scale);
        let (w, h) = self.pet.size();
        let logical = if asset.starts_with("look-") {
            72.
        } else {
            w.min(h) * if asset.starts_with("adult-") { 0.47 } else { 0.34 }
        };
        (logical * scale).round().clamp(24., 1024.) as u32
    }

    fn family_local(&self, id: &str, asset: &str) -> Option<PathBuf> {
        Some(
            self.pet_cache_dir("pet-companions")?
                .join(id)
                .join("originals")
                .join(format!("{asset}.png")),
        )
    }

    pub(super) fn family_remote(&self, id: &str, asset: &str) -> String {
        format!(
            "{}/{}/companions/{id}/{asset}.png",
            self.pet_pets_root(),
            self.pet_slug()
        )
    }

    pub(super) fn pet_family_load(&mut self, asset: &str, purpose: Load, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else { return };
        let Some(f) = self.pet_family() else { return };
        let id = f.id.clone();
        let frames = f.drawing_lesson(asset).map_or(count(asset), |l| l.frames);
        let epoch = self.pet.connection_epoch;
        let pixels = self.family_pixels(asset);
        let Some(local) = self.family_local(&id, asset) else {
            return;
        };
        let remote = self.family_remote(&id, asset);
        let asset = asset.to_owned();
        if !self.pet.household.fetching.insert(asset.clone()) {
            return;
        }
        let job = self.runtime.spawn(async move {
            if local.is_file() {
                let cached = local.clone();
                if let Ok(art) =
                    tokio::task::spawn_blocking(move || load_art(&std::fs::read(cached)?, frames, pixels)).await?
                {
                    return Ok(art);
                }
            }
            std::fs::create_dir_all(local.parent().unwrap())?;
            gateway
                .save_workspace_file(&remote, "", PET_PROFILE, local.clone())
                .await?;
            tokio::task::spawn_blocking(move || load_art(&std::fs::read(local)?, frames, pixels)).await?
        });
        cx.spawn(async move |view, cx| {
            let result = job.await.map_err(anyhow::Error::from).and_then(|art| art);
            let _ = view.update(cx, |this, cx| {
                this.with_member(&id, |this| {
                    if this.pet.connection_epoch != epoch {
                        return;
                    }
                    this.pet.household.fetching.remove(&asset);
                    if !matches!(purpose, Load::Restore)
                        && this.pet_family().and_then(Family::recoverable_drawing).as_deref() != Some(asset.as_str())
                    {
                        return;
                    }
                    let art = match result {
                        Ok(art) => art,
                        Err(error) => {
                            match purpose {
                                Load::Restore
                                    if crate::gateway::is_not_found(&error)
                                        && POSES.iter().any(|(pose, ..)| asset.ends_with(&format!("-{pose}"))) =>
                                {
                                    this.pet_family_mut().drawings.retain(|a| a != &asset);
                                    this.pet.household.next_request = None;
                                    this.persist(cx);
                                    return;
                                }
                                Load::Restore => {
                                    let now = Instant::now();
                                    this.pet
                                        .household
                                        .restore_after
                                        .insert(asset.clone(), now + Duration::from_secs(8));
                                    this.pet_restore_family_art(now, cx);
                                    return;
                                }
                                Load::Resume if crate::gateway::is_not_found(&error) => return,
                                Load::Receive(Some(cause)) => this.pet.household.error = Some(cause),
                                _ => this.pet.household.error = Some(error.to_string()),
                            }
                            this.pet_family_mut().reserved = false;
                            this.pet_resume_trick();
                            this.persist(cx);
                            return;
                        }
                    };
                    this.pet.household.restore_after.remove(&asset);
                    art.sprite.publish(cx);
                    this.pet.household.remember_art(&asset, art);
                    if !matches!(purpose, Load::Restore) {
                        this.pet.household.error = None;
                        let f = this.pet_family_mut();
                        let before = f.stage;
                        if f.received(&asset) {
                            this.pet_soul().evolutions.push(chrono::Utc::now().timestamp());
                        }
                        if this.pet_family().is_some_and(|f| f.stage == Stage::Choosing) {
                            this.pet_say(
                                if is_english() {
                                    "Which look do you like?"
                                } else {
                                    "你喜欢哪一只呀？"
                                }
                                .into(),
                                None,
                                BubbleKind::Info,
                            );
                        }
                        let f = this.pet_family().unwrap();
                        if before != f.stage
                            && f.living()
                            && let Some(wish) = &f.wish
                        {
                            let (species, name, stage, id) = (&wish.species, &wish.name, f.stage, &f.id);
                            let stage_zh = match stage {
                                Stage::Waiting => "等待中",
                                Stage::Wishing => "许愿中",
                                Stage::Sketching => "画草图中",
                                Stage::Choosing => "等主人选样子",
                                Stage::Preparing => "准备出生",
                                Stage::Young => "幼年",
                                Stage::Growing => "成长中",
                                Stage::Adult => "成年",
                                Stage::Deferred => "暂缓",
                            };
                            this.pet_brain_note(
                                crate::i18n::format_text!(
                                    "你的{species}{name}在这里进入了「{stage_zh}」阶段。家庭成员 ID {id}。",
                                    "Your {species} {name} is now {stage:?} here. Household ID {id}."
                                ),
                                true,
                            );
                        }
                        this.pet.household.next_request = None;
                        this.persist(cx);
                    }
                    this.pet_restore_family_art(Instant::now(), cx);
                    this.pet_resume_trick();
                    this.pet_repaint(cx);
                })
            });
        })
        .detach();
    }
}
