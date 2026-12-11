//! What a game page loads besides its `index.html`: the other files of its
//! folder (from the local cache of the gateway's `games/<id>/`), and pinned
//! npm libraries under `_lib/<name>@<version>/<path>`. A library comes from
//! this device's cache, then the copy the gateway keeps for every device,
//! then public CDNs (and is cached in both places once fetched).

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{gateway::Gateway, pet::PET_PROFILE};

/// Pages ask for libraries under this folder of their own address.
pub const LIB_PREFIX: &str = "_lib/";
/// A game folder (every file together) is at most this big.
pub const FOLDER_MAX: u64 = 20 * 1024 * 1024;
/// And has at most this many files.
pub const FILES_MAX: usize = 400;
/// Folders deeper than this are left out.
pub const DEPTH_MAX: usize = 6;
/// One library file.
const LIB_FILE_MAX: usize = 32 * 1024 * 1024;
const CDN_TIMEOUT: Duration = Duration::from_secs(60);

/// A relative path inside a game folder, or None when it could leave it.
/// Accepts a URL path (percent-encoded, maybe with a query).
pub fn clean_path(path: &str) -> Option<String> {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let path = percent_encoding::percent_decode_str(path).decode_utf8().ok()?;
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            part if part.starts_with('.') || part.contains(['\\', '\0', ':']) => return None,
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Content type by extension.
pub fn mime(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "txt" | "md" | "csv" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "wasm" => "application/wasm",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        _ => "application/octet-stream",
    }
}

/// `name@version/path` (or `@scope/name@version/path`) with an exact version.
#[derive(Debug, PartialEq)]
pub struct LibFile {
    pub name: String,
    pub version: String,
    pub path: String,
}

impl LibFile {
    pub fn parse(spec: &str) -> Option<Self> {
        let spec = clean_path(spec)?;
        let (name, rest) = match spec.strip_prefix('@') {
            Some(scoped) => {
                let (scope, rest) = scoped.split_once('/')?;
                let (name, rest) = rest.split_once('@')?;
                (format!("@{scope}/{name}"), rest)
            }
            None => {
                let (name, rest) = spec.split_once('@')?;
                (name.to_owned(), rest)
            }
        };
        let (version, path) = rest.split_once('/')?;
        let name_ok = name
            .trim_start_matches('@')
            .split('/')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '_')));
        let (core, pre) = version.split_once('-').unwrap_or((version, ""));
        let core_ok = core.split('.').count() == 3 && core.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
        let pre_ok = pre.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
        (name_ok && core_ok && pre_ok && !path.is_empty()).then(|| Self { name, version: version.to_owned(), path: path.to_owned() })
    }

    /// Where it lives under a cache root (this device's or the gateway's).
    pub fn key(&self) -> String {
        format!("{}@{}/{}", self.name, self.version, self.path)
    }

    fn urls(&self) -> [String; 3] {
        let Self { name, version, path } = self;
        [
            format!("https://cdn.jsdelivr.net/npm/{name}@{version}/{path}"),
            format!("https://registry.npmmirror.com/{name}/{version}/files/{path}"),
            format!("https://unpkg.com/{name}@{version}/{path}"),
        ]
    }
}

/// Fetches pinned libraries: this device's cache, the gateway's, then CDNs.
pub struct Libs {
    local: Option<PathBuf>,
    gateway: Option<(Gateway, tokio::runtime::Handle, String)>,
}

impl Libs {
    /// `local`: this device's cache folder. `gateway`: the gateway, a runtime
    /// to reach it and the folder on its host that keeps the shared copy.
    pub fn new(local: Option<PathBuf>, gateway: Option<(Gateway, tokio::runtime::Handle, String)>) -> Self {
        Self { local, gateway }
    }

    /// Blocking: call off the UI thread.
    pub fn get(&self, file: &LibFile) -> Option<Vec<u8>> {
        let key = file.key();
        let local = self.local.as_ref().map(|dir| dir.join(&key));
        if let Some(bytes) = local.as_ref().and_then(|path| std::fs::read(path).ok()) {
            return Some(bytes);
        }
        let keep_local = |bytes: &[u8]| {
            if let Some(path) = &local
                && let Some(parent) = path.parent()
                && std::fs::create_dir_all(parent).is_ok()
            {
                let partial = path.with_extension(format!("part-{}", uuid::Uuid::new_v4().simple()));
                if std::fs::write(&partial, bytes).is_ok() && std::fs::rename(&partial, path).is_err() {
                    let _ = std::fs::remove_file(&partial);
                }
            }
        };
        if let Some((gateway, runtime, root)) = &self.gateway {
            let path = format!("{root}/{key}");
            let shared = runtime.block_on(gateway.workspace_preview_bytes(&path, "", PET_PROFILE, LIB_FILE_MAX, |_, _| {}));
            if let Ok(bytes) = shared {
                keep_local(&bytes);
                return Some(bytes);
            }
        }
        let bytes = self.from_cdn(file)?;
        keep_local(&bytes);
        if let Some((gateway, runtime, root)) = &self.gateway {
            let gateway = gateway.clone();
            let path = format!("{root}/{key}");
            let shared = bytes.clone();
            runtime.spawn(async move {
                if let Err(error) = gateway.write_file(&path, &shared, PET_PROFILE).await {
                    eprintln!("pet game library not shared to the gateway: {error:#}");
                }
            });
        }
        Some(bytes)
    }

    fn from_cdn(&self, file: &LibFile) -> Option<Vec<u8>> {
        let runtime = match &self.gateway {
            Some((_, runtime, _)) => runtime.clone(),
            None => tokio::runtime::Handle::try_current().ok()?,
        };
        let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(CDN_TIMEOUT).build().ok()?;
        for url in file.urls() {
            let fetched = runtime.block_on(async {
                let mut response = client.get(&url).send().await.ok()?;
                if !response.status().is_success() || response.content_length().is_some_and(|size| size > LIB_FILE_MAX as u64) {
                    return None;
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = response.chunk().await.ok()? {
                    if bytes.len() + chunk.len() > LIB_FILE_MAX {
                        return None;
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Some(bytes)
            });
            if let Some(bytes) = fetched {
                return Some(bytes);
            }
        }
        eprintln!("pet game library unavailable: {}", file.key());
        None
    }
}

/// Everything one open game serves: its page (bridge already in it where
/// needed), its folder and the libraries.
pub struct Assets {
    pub page: Arc<str>,
    pub folder: Option<PathBuf>,
    pub libs: Arc<Libs>,
    /// Files the page asked for that could not be served, for the brain.
    pub missing: Missing,
}

/// Paths a game asked for and didn't get, shared with its session.
pub type Missing = Arc<Mutex<Vec<String>>>;

/// At most this many missing paths are kept per session.
pub const MISSING_MAX: usize = 5;

impl Assets {
    /// The response body and content type for a request path (from the
    /// game's root). Blocking: call off the UI thread.
    pub fn get(&self, path: &str) -> Option<(Cow<'static, [u8]>, &'static str)> {
        let found = self.find(path);
        if found.is_none() {
            self.note_missing(path);
        }
        found
    }

    fn note_missing(&self, path: &str) {
        let raw = path.split(['?', '#']).next().unwrap_or_default().trim_start_matches('/');
        // Browsers ask for an icon on their own.
        if raw.is_empty() || raw == "favicon.ico" {
            return;
        }
        let shown: String = raw.chars().take(120).collect();
        let Ok(mut missing) = self.missing.lock() else { return };
        if missing.len() < MISSING_MAX && !missing.contains(&shown) {
            missing.push(shown);
        }
    }

    fn find(&self, path: &str) -> Option<(Cow<'static, [u8]>, &'static str)> {
        let raw = path.split(['?', '#']).next().unwrap_or_default().trim_start_matches('/');
        if raw.is_empty() || raw == "index.html" {
            return Some((Cow::Owned(self.page.as_bytes().to_vec()), mime("index.html")));
        }
        if let Some(spec) = raw.strip_prefix(LIB_PREFIX) {
            let file = LibFile::parse(spec)?;
            let bytes = self.libs.get(&file)?;
            return Some((Cow::Owned(bytes), mime(&file.path)));
        }
        let relative = clean_path(raw)?;
        let bytes = read_inside(self.folder.as_deref()?, &relative)?;
        Some((Cow::Owned(bytes), mime(&relative)))
    }
}

fn read_inside(folder: &Path, relative: &str) -> Option<Vec<u8>> {
    let path = folder.join(relative);
    let real = path.canonicalize().ok()?;
    real.starts_with(folder.canonicalize().ok()?).then_some(())?;
    std::fs::read(real).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside() {
        assert_eq!(clean_path("/assets/star.png?v=2").as_deref(), Some("assets/star.png"));
        assert_eq!(clean_path("a%20b/c.js").as_deref(), Some("a b/c.js"));
        assert_eq!(clean_path("./main.js").as_deref(), Some("main.js"));
        assert_eq!(clean_path("../secret"), None);
        assert_eq!(clean_path("a/%2e%2e/b"), None);
        assert_eq!(clean_path(".git/config"), None);
        assert_eq!(clean_path("a\\b"), None);
        assert_eq!(clean_path("C:/x"), None);
        assert_eq!(clean_path(""), None);
    }

    #[test]
    fn library_specs() {
        let three = LibFile::parse("three@0.187.0/build/three.module.js").unwrap();
        assert_eq!((three.name.as_str(), three.version.as_str(), three.path.as_str()), ("three", "0.187.0", "build/three.module.js"));
        let scoped = LibFile::parse("@dimforge/rapier2d-compat@0.14.0/rapier.mjs").unwrap();
        assert_eq!(scoped.name, "@dimforge/rapier2d-compat");
        assert_eq!(LibFile::parse("phaser@4.2.1-beta.1/dist/phaser.min.js").unwrap().version, "4.2.1-beta.1");
        assert!(LibFile::parse("three@latest/build/three.module.js").is_none());
        assert!(LibFile::parse("three@^0.187.0/x.js").is_none());
        assert!(LibFile::parse("three@0.187/x.js").is_none());
        assert!(LibFile::parse("three@0.187.0/").is_none());
        assert!(LibFile::parse("three@0.187.0/../../etc/passwd").is_none());
        assert!(LibFile::parse("Three@0.187.0/x.js").is_none());
    }

    #[test]
    fn serves_folder_files_and_page() {
        let dir = std::env::temp_dir().join(format!("pet-game-files-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("assets/a.json"), b"{}").unwrap();
        std::fs::write(dir.join("main.js"), b"1").unwrap();
        let assets = Assets { page: Arc::from("<p>hi</p>"), folder: Some(dir.clone()), libs: Arc::new(Libs::new(None, None)), missing: Missing::default() };
        assert_eq!(assets.get("/").unwrap().1, "text/html; charset=utf-8");
        assert_eq!(&*assets.get("/index.html?x=1").unwrap().0, b"<p>hi</p>");
        let (body, kind) = assets.get("/assets/a.json").unwrap();
        assert_eq!((&*body, kind), (&b"{}"[..], "application/json; charset=utf-8"));
        assert_eq!(assets.get("main.js").unwrap().1, "text/javascript; charset=utf-8");
        assert!(assets.get("/missing.js").is_none());
        assert!(assets.get("/../main.js").is_none());
        assert!(assets.get("/favicon.ico").is_none());
        assert!(assets.get("/missing.js?v=2").is_none());
        assert_eq!(*assets.missing.lock().unwrap(), ["missing.js", "../main.js"]);
        for index in 0..10 {
            let _ = assets.get(&format!("gone{index}.png"));
        }
        assert_eq!(assets.missing.lock().unwrap().len(), MISSING_MAX);
        let _ = std::fs::remove_dir_all(dir);
    }
}
