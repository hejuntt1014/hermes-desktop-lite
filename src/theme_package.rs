//! `.hermes-theme` packages: a zip holding `theme.json` (the [`Manifest`]),
//! optionally the `background` picture, and the `sprites/…` pictures its
//! scene draws motes from. Installed packages live in the settings folder's
//! `themes/`.

use std::{
    fs::{self, File},
    io::{Cursor, Read, Seek, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{
    i18n::text as tr,
    media::{MAX_BYTES, render_encoded_image},
    seasons::{Scene, spec::{MAX_SPRITES, valid_sprite_name}},
    settings::{BackgroundPreferences, Settings},
    theme::{Appearance, Effect, Fonts, Palette, Preset, SceneId},
};

const VERSION: u32 = 1;
const MANIFEST_LIMIT: usize = 256 * 1024;
/// The largest sprite picture.
pub const SPRITE_LIMIT: usize = 2 * 1024 * 1024;
const PACKAGE_LIMIT: usize = MAX_BYTES + MANIFEST_LIMIT + MAX_SPRITES * SPRITE_LIMIT + 64 * 1024;
const MANIFEST: &str = "theme.json";
const WALLPAPER: &str = "background";

/// A sprite's path in the package (`sprites/…`) and its bytes.
pub type Sprites = Vec<(String, Vec<u8>)>;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub appearance: Appearance,
    pub colors: Palette,
    #[serde(default, skip_serializing_if = "Fonts::is_default")]
    pub fonts: Fonts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Wallpaper>,
    #[serde(default)]
    pub window_transparency: u8,
    /// One of the built-in live effects…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    /// …or a scene of the theme's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<Scene>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wallpaper {
    pub opacity: u8,
}

impl Manifest {
    /// A preset as a package; a seasonal preset's weather comes out as its
    /// scene, so it can be changed.
    pub fn from_preset(preset: Preset) -> Self {
        let scene = preset.effect().and_then(Scene::builtin);
        Self {
            schema_version: VERSION,
            id: format!("{}-custom", preset.id()),
            name: preset.name().to_owned(),
            appearance: preset.appearance(),
            colors: preset.palette(),
            fonts: Fonts::default(),
            author: None,
            background: None,
            window_transparency: 0,
            effect: preset.effect().filter(|_| scene.is_none()),
            scene,
        }
    }

    pub fn preferences(&self) -> BackgroundPreferences {
        BackgroundPreferences {
            image: None,
            builtin_image: None,
            use_theme_image: self.background.is_some(),
            image_opacity: self.background.map_or(18, |image| image.opacity),
            window_transparency: self.window_transparency,
        }
    }

    /// The sprite paths its scene draws from.
    pub fn sprite_names(&self) -> Vec<String> {
        let Some(scene) = &self.scene else {
            return Vec::new();
        };
        let mut names: Vec<String> = scene
            .particles
            .iter()
            .chain(&scene.shower)
            .flat_map(|particle| &particle.layers)
            .chain(&scene.corner)
            .filter_map(|layer| layer.image.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Checks the manifest alone; `sprite` says whether the package carries
    /// a sprite.
    pub fn validate_with(&self, sprite: impl Fn(&str) -> bool) -> Result<()> {
        ensure!(self.schema_version == VERSION, tr("主题格式版本暂不支持"));
        let bytes = self.id.as_bytes();
        ensure!(
            !bytes.is_empty()
                && bytes.len() <= 64
                && bytes[0].is_ascii_alphanumeric()
                && bytes.iter().all(|byte| byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || *byte == b'-')
                && Preset::named(&self.id).is_none(),
            tr("主题 ID 无效或与内置主题冲突")
        );
        ensure!(
            valid_label(&self.name) && self.author.as_deref().is_none_or(valid_label),
            tr("主题名称或作者无效")
        );
        ensure!(
            self.fonts.interface.as_deref().is_none_or(valid_label)
                && self.fonts.code.as_deref().is_none_or(valid_label),
            tr("主题字体名称无效")
        );
        ensure!(
            self.background.is_none_or(|image| image.opacity <= 100)
                && self.window_transparency <= BackgroundPreferences::MAX_WINDOW_TRANSPARENCY,
            tr("主题背景透明度超出范围")
        );
        ensure!(
            self.effect.is_none() || self.scene.is_none(),
            tr("主题只能有 effect 或 scene 之一")
        );
        if let Some(scene) = &self.scene {
            scene.validate(sprite)?;
            ensure!(self.sprite_names().len() <= MAX_SPRITES, tr("主题图片素材过多"));
        }
        Ok(())
    }

    #[cfg(test)]
    fn validate(&self) -> Result<()> {
        self.validate_with(|_| true)
    }
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.chars().count() <= 100 && !label.chars().any(char::is_control)
}

#[derive(Clone)]
pub struct InstalledTheme {
    pub path: PathBuf,
    pub manifest: Manifest,
    /// Its scene, once registered to run.
    pub scene: Option<SceneId>,
}

impl InstalledTheme {
    pub fn create(manifest: &Manifest, image: Option<&[u8]>, sprites: &Sprites) -> Result<Self> {
        let scratch = tempfile::tempdir()?;
        let staged = scratch.path().join("theme.hermes-theme");
        export(&staged, manifest, image, sprites)?;
        Self::install(&staged, false)
    }

    pub fn catalog() -> Vec<Self> {
        let directory = Settings::config_dir().map(|path| path.join("themes"));
        let Ok(entries) = directory.and_then(|directory| Ok(fs::read_dir(directory)?)) else {
            return Vec::new();
        };
        let mut themes = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("hermes-theme") {
                continue;
            }
            if let Ok(theme) = Self::open(&path)
                && path.file_name().and_then(|name| name.to_str())
                    == Some(filename(&theme.manifest.id).as_str())
            {
                themes.push(theme);
            }
        }
        themes.sort_by(|left, right| {
            (&left.manifest.name, &left.manifest.id)
                .cmp(&(&right.manifest.name, &right.manifest.id))
        });
        themes
    }

    /// A package at `path`, its scene registered.
    pub fn open(path: &Path) -> Result<Self> {
        let (mut zip, manifest) = open(path)?;
        let scene = register(&mut zip, &manifest, path)?;
        Ok(Self { path: path.to_owned(), manifest, scene })
    }

    /// Installs the package at `source`; `replace` lets it overwrite an
    /// installed theme with the same id.
    pub fn install(source: &Path, replace: bool) -> Result<Self> {
        Self::install_in(source, &Settings::config_dir()?.join("themes"), replace)
    }

    fn install_in(source: &Path, directory: &Path, replace: bool) -> Result<Self> {
        let payload = read_limited(open_regular_file(source)?, PACKAGE_LIMIT)?;
        let mut zip = ZipArchive::new(Cursor::new(&payload)).context(tr("主题包格式无效"))?;
        let manifest = read_manifest(&mut zip)?;
        if manifest.background.is_some() {
            let bytes = read_member(&mut zip, WALLPAPER, MAX_BYTES)?;
            render_encoded_image(&bytes, 128, 128).context(tr("无法加载背景图"))?;
        }
        fs::create_dir_all(directory)?;
        let path = directory.join(filename(&manifest.id));
        let scene = register(&mut zip, &manifest, &path)?;
        let mut staged = tempfile::NamedTempFile::new_in(directory)?;
        staged.write_all(&payload)?;
        staged.as_file().sync_all()?;
        if replace {
            staged.persist(&path)?;
            return Ok(Self { path, manifest, scene });
        }
        match staged.persist_noclobber(&path) {
            Ok(_) => Ok(Self { path, manifest, scene }),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                bail!(tr("该主题已安装"))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The live effect it runs: its own scene, or a built-in effect.
    pub fn effect(&self) -> Option<Effect> {
        self.scene.map(Effect::Scene).or(self.manifest.effect)
    }

    pub fn wallpaper(&self) -> Result<Vec<u8>> {
        let (mut zip, manifest) = open(&self.path)?;
        ensure!(
            manifest.id == self.manifest.id && manifest.background.is_some(),
            tr("主题包格式无效")
        );
        read_member(&mut zip, WALLPAPER, MAX_BYTES)
    }

    pub fn sprites(&self) -> Result<Sprites> {
        let (mut zip, manifest) = open(&self.path)?;
        read_sprites(&mut zip, &manifest)
    }
}

/// Registers the package's scene, if it has one, so it can run.
fn register<R: Read + Seek>(zip: &mut ZipArchive<R>, manifest: &Manifest, owner: &Path) -> Result<Option<SceneId>> {
    let Some(scene) = &manifest.scene else {
        return Ok(None);
    };
    let sprites = read_sprites(zip, manifest)?;
    crate::seasons::register(&owner.to_string_lossy(), scene, &sprites).map(Some)
}

fn read_sprites<R: Read + Seek>(zip: &mut ZipArchive<R>, manifest: &Manifest) -> Result<Sprites> {
    manifest
        .sprite_names()
        .into_iter()
        .map(|name| {
            let bytes = read_member(zip, &name, SPRITE_LIMIT)?;
            Ok((name, bytes))
        })
        .collect()
}

pub fn export(destination: &Path, manifest: &Manifest, image: Option<&[u8]>, sprites: &Sprites) -> Result<()> {
    manifest.validate_with(|name| sprites.iter().any(|(sprite, _)| sprite == name))?;
    let folder = destination.parent().context(tr("没有可用的保存目录"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    {
        let mut archive = ZipWriter::new(temporary.as_file_mut());
        archive.start_file(MANIFEST, SimpleFileOptions::default())?;
        serde_json::to_writer_pretty(&mut archive, manifest)?;
        if let Some(bytes) = image {
            ensure!(
                bytes.len() <= MAX_BYTES && manifest.background.is_some(),
                tr("主题包格式无效")
            );
            archive.start_file(WALLPAPER, SimpleFileOptions::default())?;
            archive.write_all(bytes)?;
        } else {
            ensure!(manifest.background.is_none(), tr("主题包格式无效"));
        }
        for name in manifest.sprite_names() {
            let (_, bytes) = sprites
                .iter()
                .find(|(sprite, _)| *sprite == name)
                .context(tr("主题包格式无效"))?;
            ensure!(bytes.len() <= SPRITE_LIMIT, tr("主题图片素材过大"));
            archive.start_file(name, SimpleFileOptions::default())?;
            archive.write_all(bytes)?;
        }
        archive.finish()?;
    }
    temporary.as_file().sync_all()?;
    temporary.persist(destination)?;
    Ok(())
}

fn open(path: &Path) -> Result<(ZipArchive<File>, Manifest)> {
    let mut zip = ZipArchive::new(open_regular_file(path)?).context(tr("主题包格式无效"))?;
    let manifest = read_manifest(&mut zip)?;
    Ok((zip, manifest))
}

fn open_regular_file(path: &Path) -> Result<File> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), tr("主题包格式无效"));
    ensure!(metadata.len() <= PACKAGE_LIMIT as u64, tr("主题包过大"));
    Ok(file)
}

fn read_manifest<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<Manifest> {
    ensure!(zip.len() <= 2 + MAX_SPRITES, tr("主题包格式无效"));
    let manifest: Manifest = serde_json::from_slice(&read_member(zip, MANIFEST, MANIFEST_LIMIT)?)
        .context(tr("主题配色文件无效"))?;
    let members: Vec<String> = zip.file_names().filter_map(|name| name.ok().map(|name| name.into_owned())).collect();
    manifest.validate_with(|name| valid_sprite_name(name) && members.iter().any(|member| member == name))?;
    let expected = 1 + usize::from(manifest.background.is_some()) + manifest.sprite_names().len();
    ensure!(
        zip.len() == expected && (manifest.background.is_none() || zip.by_name(WALLPAPER).is_ok()),
        tr("主题包格式无效")
    );
    Ok(manifest)
}

fn read_member<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    name: &str,
    limit: usize,
) -> Result<Vec<u8>> {
    let file = zip.by_name(name).context(tr("主题包格式无效"))?;
    ensure!(
        file.is_file() && file.size() <= limit as u64,
        tr("主题包过大")
    );
    read_limited(file, limit)
}

fn read_limited(reader: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut buffer)?;
    ensure!(buffer.len() <= limit, tr("主题包过大"));
    Ok(buffer)
}

fn filename(id: &str) -> String {
    format!("theme-{id}.hermes-theme")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_package_round_trips_versioned_colors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pink.hermes-theme");
        let theme = Manifest::from_preset(Preset::Pink);
        export(&path, &theme, None, &Vec::new()).unwrap();
        let (_, read) = open(&path).unwrap();
        assert_eq!(read.id, theme.id);
        assert_eq!(read.colors, theme.colors);
        assert_eq!(read.appearance, theme.appearance);
    }

    #[test]
    fn installs_wallpaper_without_replacing_an_existing_theme() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("pink.hermes-theme");
        let folder = root.path().join("themes");
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let mut manifest = Manifest::from_preset(Preset::Pink);
        manifest.background = Some(Wallpaper { opacity: 21 });
        manifest.window_transparency = 11;
        export(&source, &manifest, Some(png.get_ref()), &Vec::new()).unwrap();
        let installed = InstalledTheme::install_in(&source, &folder, false).unwrap();
        assert_eq!(installed.wallpaper().unwrap(), *png.get_ref());
        assert_eq!(installed.manifest.preferences().image_opacity(), 21);
        assert_eq!(installed.manifest.preferences().window_transparency(), 11);

        manifest.name = "Different name".to_owned();
        export(&source, &manifest, Some(png.get_ref()), &Vec::new()).unwrap();
        assert!(InstalledTheme::install_in(&source, &folder, false).is_err());
        assert_eq!(
            open(&installed.path).unwrap().1.name,
            installed.manifest.name
        );
    }

    #[test]
    fn invalid_ids_cannot_be_installed() {
        let mut theme = Manifest::from_preset(Preset::Pink);
        for bad_id in ["../outside", "terminal", "has space"] {
            theme.id = bad_id.into();
            assert!(theme.validate().is_err());
        }
    }
}
