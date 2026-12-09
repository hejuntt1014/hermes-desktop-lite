use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use gpui::{Context, SharedString};
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, watch};

use super::{
    Desktop,
    attachment_ops::leading_file_refs,
    remote_refs::{ReplyPart, reply_files, reply_links, scoped_path},
    workspace_files::download_name,
    workspace_scope::WorkspaceScope,
};
use crate::{
    gateway::Gateway,
    i18n::text as tr,
    media::{ChatImage, ImageIdentity, ImageSource, save_image},
    session::Row,
};

#[derive(Clone)]
pub(super) enum Source {
    File(SharedString),
    Image(ChatImage),
}

impl Source {
    fn scoped(self, scope: &WorkspaceScope) -> Self {
        match self {
            Self::File(path) => Self::File(scoped_path(&scope.cwd, &path).into_owned().into()),
            Self::Image(mut image) => {
                if let ImageSource::Gateway(path) = &image.source {
                    image.source =
                        ImageSource::Gateway(scoped_path(&scope.cwd, path).into_owned().into());
                }
                Self::Image(image)
            }
        }
    }

    fn identity(&self) -> ImageIdentity {
        match self {
            Self::File(path) => ImageIdentity::Gateway(path.clone()),
            Self::Image(image) => image.identity(),
        }
    }

    fn cache_path(&self, gateway: &Gateway, scope: &WorkspaceScope) -> Option<PathBuf> {
        static CACHE_ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
        let root = CACHE_ROOT
            .get_or_init(|| {
                dirs::cache_dir().map(|dir| dir.join("HermesDesktopLite").join("attachments-v1"))
            })
            .as_ref()?;
        let mut key = Sha256::new();
        key.update(gateway.attachment_cache_origin);
        for part in [&scope.profile, &scope.session] {
            key.update((part.len() as u64).to_le_bytes());
            key.update(part);
        }
        match self.identity() {
            ImageIdentity::Gateway(path) => {
                key.update([0]);
                key.update(path.as_bytes());
            }
            ImageIdentity::Inline(digest) => {
                key.update([1]);
                key.update(digest);
            }
        }
        let directory = root.join(URL_SAFE_NO_PAD.encode(key.finalize()));
        Some(directory.join(self.name()))
    }

    pub(super) fn name(&self) -> String {
        let name = match self {
            Self::File(path) => &**path,
            Self::Image(image) => &*image.name,
        };
        let name = download_name(name);
        let stem = name
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_uppercase();
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix)
            })
        }) {
            return format!("_{name}");
        }
        name
    }
}

pub(super) struct Prepared {
    pub path: PathBuf,
    pub size: u64,
}

fn disk_attachment(path: PathBuf) -> Option<watch::Receiver<Stage>> {
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    metadata.is_file().then(|| {
        let file = Prepared {
            path,
            size: metadata.len(),
        };
        watch::channel(Stage::Ready(Arc::new(file))).1
    })
}

#[derive(Clone)]
pub(super) enum Stage {
    Preparing {
        percent: Option<f32>,
        total: Option<u64>,
    },
    Ready(Arc<Prepared>),
    Failed(SharedString),
}

struct Transfer {
    scope: WorkspaceScope,
    key: ImageIdentity,
    status: watch::Receiver<Stage>,
    worker: tokio::task::JoinHandle<()>,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

#[derive(Default)]
pub(super) struct AttachmentCache {
    transfers: VecDeque<Transfer>,
    sizes: HashMap<(String, String, String), Option<u64>>,
    automatic_slots: Option<Arc<Semaphore>>,
    metadata_slots: Option<Arc<Semaphore>>,
}

impl AttachmentCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Agents rewrite files in place (a regenerated `background.png`), so a new reply naming a path
    /// must not be served the bytes an earlier reply cached under that path.
    fn forget(&mut self, gateway: &Gateway, scope: &WorkspaceScope, source: Source) -> ImageIdentity {
        let source = source.scoped(scope);
        let key = source.identity();
        self.transfers.retain(|t| t.scope != *scope || t.key != key);
        if let ImageIdentity::Gateway(path) = &key {
            self.sizes.remove(&(scope.session.clone(), scope.profile.clone(), path.to_string()));
        }
        // A copy still held open by a reader stays until the next reply names it.
        if let Some(path) = source.cache_path(gateway, scope) {
            let _ = std::fs::remove_file(path);
        }
        key
    }

    fn find(&self, scope: &WorkspaceScope, key: &ImageIdentity) -> Option<&Transfer> {
        self.transfers
            .iter()
            .rev()
            .find(|t| t.scope == *scope && t.key == *key)
    }

    pub(super) fn status(
        &self,
        gateway: &Gateway,
        scope: &WorkspaceScope,
        source: Source,
    ) -> Option<watch::Receiver<Stage>> {
        let source = source.scoped(scope);
        let key = source.identity();
        let cached = self.find(scope, &key);
        if let Some(entry) = cached
            && matches!(*entry.status.borrow(), Stage::Preparing { .. })
        {
            return Some(entry.status.clone());
        }
        source
            .cache_path(gateway, scope)
            .and_then(disk_attachment)
            .or_else(|| {
                let entry = cached?;
                matches!(*entry.status.borrow(), Stage::Failed(_)).then(|| entry.status.clone())
            })
    }

    pub(super) fn prepare(
        &mut self,
        gateway: Gateway,
        scope: WorkspaceScope,
        source: Source,
        runtime: &tokio::runtime::Handle,
        automatic: bool,
    ) -> watch::Receiver<Stage> {
        let source = source.scoped(&scope);
        let key = source.identity();
        self.transfers
            .retain(|transfer| match &*transfer.status.borrow() {
                Stage::Preparing { .. } => true,
                Stage::Ready(_) => false,
                Stage::Failed(_) => transfer.scope != scope || transfer.key != key,
            });
        if let Some(transfer) = self.find(&scope, &key) {
            return transfer.status.clone();
        }
        let dest = source.cache_path(&gateway, &scope);
        if let Some(status) = dest.clone().and_then(disk_attachment) {
            return status;
        }
        if self.transfers.len() >= 48
            && let Some(index) = self
                .transfers
                .iter()
                .position(|item| !matches!(*item.status.borrow(), Stage::Preparing { .. }))
        {
            self.transfers.remove(index);
        }
        let (tx, status) = watch::channel(Stage::Preparing {
            percent: None,
            total: None,
        });
        let owner = scope.clone();
        let slots = automatic.then(|| {
            self.automatic_slots
                .get_or_insert_with(|| Arc::new(Semaphore::new(2)))
                .clone()
        });
        let worker = runtime.spawn(async move {
            let _permit = match slots {
                Some(ref slots) => slots.acquire().await.ok(),
                None => None,
            };
            let result = async {
                let dest = dest.context(tr("无法定位本地缓存目录"))?;
                prepare_file(gateway, owner, source, dest, &tx).await
            }
            .await;
            tx.send_replace(match result {
                Ok(p) => Stage::Ready(Arc::new(p)),
                Err(e) => Stage::Failed(e.to_string().into()),
            });
        });
        self.transfers.push_back(Transfer {
            scope,
            key,
            status: status.clone(),
            worker,
        });
        status
    }
}

async fn prepare_file(
    gateway: Gateway,
    scope: WorkspaceScope,
    source: Source,
    dest: PathBuf,
    tx: &watch::Sender<Stage>,
) -> Result<Prepared> {
    let directory = dest.parent().context(tr("无法定位本地缓存目录"))?;
    tokio::fs::create_dir_all(directory).await?;
    let remote = match source {
        Source::File(path) => Some(path),
        Source::Image(ChatImage {
            source: ImageSource::Gateway(path),
            ..
        }) => Some(path),
        Source::Image(image) => {
            save_image(
                gateway.clone(),
                scope.session.clone(),
                scope.profile.clone(),
                image,
                dest.clone(),
            )
            .await?;
            None
        }
    };
    if let Some(path) = remote {
        let path = scope.file_path(&gateway, &path).await?;
        let mut last = Instant::now();
        gateway
            .save_workspace_file_progress(
                &path,
                &scope.session,
                &scope.profile,
                dest.clone(),
                |bytes, total| {
                    if bytes != 0 && last.elapsed() < Duration::from_millis(120) {
                        return;
                    }
                    last = Instant::now();
                    let percent = crate::gateway::download_percentage(bytes, total);
                    tx.send_replace(Stage::Preparing { percent, total });
                },
            )
            .await?;
    }
    Ok(Prepared {
        size: tokio::fs::metadata(&dest).await?.len(),
        path: dest,
    })
}

pub(super) fn received_sources(
    kind: &str,
    payload: &serde_json::Value,
    rows: &[Row],
) -> Vec<Source> {
    let mut sources = Vec::new();
    if kind == "tool.complete" {
        if matches!(
            payload["name"]
                .as_str()
                .or_else(|| payload["tool_name"].as_str()),
            Some("image_generate")
        ) && let Some(image) = crate::session::Tool::from_payload(payload, true).image
            && matches!(image.source, ImageSource::Gateway(_))
        {
            sources.push(Source::Image(image));
        }
        return sources;
    }
    let message = match (kind, rows.last()) {
        ("message.complete", Some(Row::Answer(answer))) => &answer.body,
        ("message.start", Some(Row::User(message))) => message,
        _ => return sources,
    };
    sources.extend(message_sources(message, kind == "message.start"));
    sources
}

fn message_sources(message: &crate::media::Message, user: bool) -> Vec<Source> {
    let mut sources: Vec<_> = message
        .images()
        .iter()
        .filter(|image| matches!(&image.source, ImageSource::Gateway(_)))
        .cloned()
        .map(Source::Image)
        .collect();
    let visible = message.display();
    if user {
        sources.extend(
            leading_file_refs(visible)
                .0
                .into_iter()
                .map(|(path, _)| Source::File(path.to_owned().into())),
        );
    } else {
        sources.extend(
            reply_files(visible, false)
                .into_iter()
                .filter_map(|part| match part {
                    ReplyPart::File { path, .. } => Some(Source::File(path.to_owned().into())),
                    ReplyPart::Text(_) => None,
                }),
        );
        sources.extend(
            reply_links(visible)
                .1
                .into_iter()
                .map(|link| Source::File(link.path.into())),
        );
    }
    sources
}

pub(super) fn history_sources(rows: &[serde_json::Value]) -> Vec<Source> {
    rows.iter()
        .flat_map(|row| {
            let user = row["role"] == "user";
            if !user && row["role"] != "assistant" {
                return Vec::new();
            }
            let message =
                crate::media::Message::new(crate::session::text(&row["content"]).into(), user);
            message_sources(&message, user)
        })
        .collect()
}

impl Desktop {
    pub(super) fn refresh_received_attachments(&mut self, session: &str, sources: &[Source]) {
        let (Some(scope), Some(gateway)) =
            (self.workspace_scope_for(session), self.gateway.clone())
        else {
            return;
        };
        for source in sources {
            let image = self.attachment_cache.forget(&gateway, &scope, source.clone());
            self.media.forget(session, &image);
        }
    }

    pub(super) fn cache_received_attachments(
        &mut self,
        session: &str,
        sources: Vec<Source>,
        cx: &mut Context<Self>,
    ) {
        if sources.is_empty() {
            return;
        }
        let (Some(scope), Some(gateway)) =
            (self.workspace_scope_for(session), self.gateway.clone())
        else {
            return;
        };
        for source in sources {
            let existing = self
                .attachment_cache
                .status(&gateway, &scope, source.clone());
            if existing.is_some() {
                continue;
            }
            let mut status = self.attachment_cache.prepare(
                gateway.clone(),
                scope.clone(),
                source,
                &self.runtime,
                true,
            );
            cx.spawn(async move |view, cx| {
                while status.changed().await.is_ok() {
                    status.borrow_and_update();
                    if view.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn cached_attachment(
        &self,
        scope: &WorkspaceScope,
        source: Source,
    ) -> Option<watch::Receiver<Stage>> {
        self.attachment_cache
            .status(self.gateway.as_ref()?, scope, source)
    }

    pub(super) fn attachment_file_metadata(
        &self,
        scope: &WorkspaceScope,
        path: &str,
    ) -> (Option<u64>, bool) {
        let path = scoped_path(&scope.cwd, path);
        let source = Source::File(path.as_ref().to_owned().into());
        if let Some(status) = self.cached_attachment(scope, source) {
            match &*status.borrow() {
                Stage::Ready(file) => return (Some(file.size), false),
                Stage::Preparing {
                    total: Some(total), ..
                } => return (Some(*total), false),
                Stage::Preparing { .. } => return (None, false),
                Stage::Failed(_) => {}
            }
        }
        self.attachment_cache
            .sizes
            .get(&(
                scope.session.clone(),
                scope.profile.clone(),
                path.into_owned(),
            ))
            .map_or((None, true), |size| (*size, false))
    }

    pub(super) fn read_attachment_size(
        &mut self,
        scope: WorkspaceScope,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(gateway) = self.gateway.clone().filter(|_| self.out.is_some()) else {
            return;
        };
        let key = (
            scope.session.clone(),
            scope.profile.clone(),
            scoped_path(&scope.cwd, &path).into_owned(),
        );
        if self.attachment_cache.sizes.contains_key(&key) {
            return;
        }
        if self.attachment_cache.sizes.len() >= 512 {
            // Unknown entries also suppress repeated HEAD requests against older gateways.
            self.attachment_cache.sizes.retain(|_, size| size.is_some());
            if self.attachment_cache.sizes.len() >= 512 {
                self.attachment_cache.sizes.clear();
            }
        }
        self.attachment_cache.sizes.insert(key.clone(), None);
        let slots = self
            .attachment_cache
            .metadata_slots
            .get_or_insert_with(|| Arc::new(Semaphore::new(4)))
            .clone();
        let request_slots = slots.clone();
        let request = self.runtime.spawn(async move {
            let _permit = request_slots.acquire().await.ok()?;
            let path = scope.file_path(&gateway, &path).await.ok()?;
            gateway
                .workspace_file_size(&path, &scope.session, &scope.profile)
                .await
        });
        cx.spawn(async move |view, cx| {
            if let Ok(Some(size)) = request.await {
                let _ = view.update(cx, |this, cx| {
                    if this
                        .attachment_cache
                        .metadata_slots
                        .as_ref()
                        .is_some_and(|active| Arc::ptr_eq(active, &slots))
                    {
                        this.attachment_cache.sizes.insert(key, Some(size));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}

pub(super) async fn ready_attachment(
    mut status: watch::Receiver<Stage>,
    mut on_progress: impl FnMut(Option<f32>),
) -> Option<Arc<Prepared>> {
    loop {
        let stage = status.borrow_and_update().clone();
        match stage {
            Stage::Ready(file) => {
                return tokio::fs::metadata(&file.path)
                    .await
                    .ok()
                    .filter(|metadata| metadata.is_file())
                    .map(|_| file);
            }
            Stage::Failed(_) => return None,
            Stage::Preparing { percent, .. } => on_progress(percent),
        }
        status.changed().await.ok()?;
    }
}

pub(super) async fn copy_attachment(source: &Path, destination: PathBuf) -> Result<()> {
    let directory = destination
        .parent()
        .context(tr("没有可用的保存目录"))?
        .to_owned();
    let temporary =
        tokio::task::spawn_blocking(move || tempfile::NamedTempFile::new_in(directory)).await??;
    tokio::fs::copy(source, temporary.path()).await?;
    tokio::task::spawn_blocking(move || {
        temporary
            .persist(destination)
            .map(drop)
            .context(tr("无法保存下载文件"))
    })
    .await?
}
