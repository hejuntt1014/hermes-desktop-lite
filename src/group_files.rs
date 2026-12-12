//! Hosted rooms retain bytes first and accept only the five manifest fields on send.
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{Context, Entity, RenderImage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Call, Desktop, agents::AgentCall, attachment_ops::file_name, workspace_files::download_name,
};
use crate::settings::PendingRoomPost;
use crate::{i18n::text as tr, session::string};

const MAX_FILE: usize = 15_000_000;
const MAX_TOTAL: u64 = 25_000_000;
const MAX_FILES: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct RoomFile {
    pub attachment_id: String,
    pub name: String,
    pub kind: String,
    mime: String,
    size: u64,
}

impl RoomFile {
    pub fn parse(value: &Value) -> Option<Self> {
        let file: Self = serde_json::from_value(value.clone()).ok()?;
        (!file.attachment_id.is_empty() && (1..=MAX_FILE as u64).contains(&file.size))
            .then_some(file)
    }
}

pub(super) struct RoomPost {
    pub room: String,
    pub key: String,
    pub text: String,
    pub id: String,
    pub thread: String,
    pub files: Vec<PathBuf>,
    pub manifest: Vec<RoomFile>,
}

impl RoomPost {
    fn prepared(self) -> PendingRoomPost {
        let mut payload = json!({"text":self.text,"thread_id":self.thread});
        if !self.manifest.is_empty() {
            payload["attachments"] = json!(self.manifest)
        }
        PendingRoomPost {
            id: self.id,
            key: self.key,
            files: self.files,
            payload,
        }
    }
}

fn prepare_upload(path: &Path, remaining: u64) -> Result<Value> {
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), tr("无法读取附件"));
    ensure!(
        (1..=MAX_FILE as u64).contains(&meta.len()) && meta.len() <= remaining,
        tr("附件不能为空，每个最多 15 MB，合计最多 25 MB")
    );
    let mut bytes = Vec::new();
    file.take(MAX_FILE as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len(), tr("无法读取附件"));
    let (kind, mime) = match image::guess_format(&bytes) {
        Ok(
            format @ (image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::Gif
            | image::ImageFormat::WebP
            | image::ImageFormat::Bmp),
        ) => ("image", format.to_mime_type()),
        _ if bytes.starts_with(b"%PDF-") => ("pdf", "application/pdf"),
        _ => ("file", "application/octet-stream"),
    };
    Ok(
        json!({"upload_id":uuid::Uuid::new_v4().simple().to_string(), "kind":kind,"mime":mime,
        "name":file_name(path),"data_base64":STANDARD.encode(bytes)}),
    )
}

#[derive(Default)]
pub(super) struct Previews {
    pub images: HashMap<String, (Arc<RenderImage>, Entity<()>)>,
    pub loading: Option<String>,
    failed: std::collections::HashSet<String>,
}

pub(super) struct Download {
    room: String,
    file: RoomFile,
    destination: Option<PathBuf>,
}

impl Desktop {
    pub(super) fn dispatch_room_post(
        &mut self,
        room: String,
        post: PendingRoomPost,
        retry: bool,
        cx: &mut Context<Self>,
    ) {
        let feed = self.agents.feeds.entry(room.clone()).or_default();
        feed.sending = Some(post.id.clone());
        feed.post_error = None;
        if !self.call(
            "groups.send",
            post.request(&room),
            Call::Agents(AgentCall::Send {
                room: room.clone(),
                event: post.id,
                retry,
            }),
        ) {
            self.post_failed(&room, tr("网关未连接").into(), cx);
        }
        cx.notify();
    }

    pub(super) fn continue_post(&mut self, post: RoomPost, cx: &mut Context<Self>) {
        if post.files.len() > MAX_FILES {
            self.post_failed(&post.room, tr("群聊一次最多发送 8 个附件").into(), cx);
            return;
        }
        let Some(path) = post.files.get(post.manifest.len()).cloned() else {
            let room = post.room.clone();
            let post = post.prepared();
            let draft = self
                .workspace_mut()
                .room_drafts
                .entry(room.clone())
                .or_default();
            if draft.pending.is_some() {
                return;
            }
            draft.pending = Some(post.clone());
            // The gateway must never receive an event we cannot retry after restart.
            if !self.persist_checked(cx) {
                self.workspace_mut()
                    .room_drafts
                    .entry(room.clone())
                    .or_default()
                    .pending = None;
                self.post_failed(&room, tr("无法保存群聊草稿").into(), cx);
                return;
            }
            self.dispatch_room_post(room, post, false, cx);
            return;
        };
        let remaining = MAX_TOTAL.saturating_sub(post.manifest.iter().map(|f| f.size).sum());
        let job = self
            .runtime
            .spawn_blocking(move || prepare_upload(&path, remaining));
        let address = self.settings.workspace_key().to_owned();
        cx.spawn(async move |view, cx| {
            let result = job.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update(cx, |this, cx| {
                if this.settings.workspace_key() != address
                    || !this
                        .agents
                        .feeds
                        .get(&post.room)
                        .is_some_and(|f| f.sending.as_ref() == Some(&post.id))
                {
                    return;
                }
                let mut params = match result {
                    Ok(params) => params,
                    Err(error) => return this.post_failed(&post.room, error.to_string(), cx),
                };
                let room = post.room.clone();
                params["room_id"] = json!(room);
                if !this.agents.methods.contains("groups.attachment.upload")
                    || !this.call(
                        "groups.attachment.upload",
                        params,
                        Call::Agents(AgentCall::Upload(Box::new(post))),
                    )
                {
                    this.post_failed(&room, tr("网关未连接").into(), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn post_failed(&mut self, room: &str, error: String, cx: &mut Context<Self>) {
        if let Some(feed) = self.agents.feeds.get_mut(room) {
            feed.sending = None;
            feed.post_error = Some(error.into());
        }
        cx.notify();
    }

    pub(super) fn save_room_file(
        &mut self,
        room: String,
        event: String,
        file: RoomFile,
        cx: &mut Context<Self>,
    ) {
        let Some(directory) = dirs::download_dir()
            .or_else(dirs::document_dir)
            .or_else(|| std::env::current_dir().ok())
        else {
            return;
        };
        let destination = cx.prompt_for_new_path(&directory, Some(&download_name(&file.name)));
        let address = self.settings.workspace_key().to_owned();
        cx.spawn(async move |view, cx| {
            if let Ok(Ok(Some(path))) = destination.await {
                let _ = view.update(cx, |this, cx| {
                    if this.settings.workspace_key() == address
                        && !this.request_room_file(room, event, file, Some(path))
                    {
                        this.banner = Some(tr("网关未连接").into());
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn request_room_file(
        &mut self,
        room: String,
        event: String,
        file: RoomFile,
        destination: Option<PathBuf>,
    ) -> bool {
        self.agents.methods.contains("groups.attachment.download")
            && !event.is_empty()
            && self.call(
                "groups.attachment.download",
                json!({"room_id":room,"event_id":event,"attachment_id":file.attachment_id}),
                Call::Agents(AgentCall::Download(Box::new(Download {
                    room,
                    file,
                    destination,
                }))),
            )
    }

    /// Bound automatic preview traffic and decoded image memory. Older images
    /// can be fetched on demand without downloading an entire room on open.
    pub(super) fn load_room_preview(&mut self, room: &str, requested: Option<(&str, &RoomFile)>) {
        if self.active_room().as_deref() != Some(room)
            || !self.agents.methods.contains("groups.attachment.download")
        {
            return;
        }
        let Some(feed) = self.agents.feeds.get(room) else {
            return;
        };
        let previews = &feed.previews;
        if previews.loading.is_some() {
            return;
        }
        let next = requested.or_else(|| {
            feed.events
                .iter()
                .rev()
                .flat_map(|e| e.files.iter().map(move |f| (e.event_id.as_str(), f)))
                .filter(|(event, f)| !event.is_empty() && f.kind == "image")
                .take(16)
                .find(|(_, f)| {
                    !previews.images.contains_key(&f.attachment_id)
                        && !previews.failed.contains(&f.attachment_id)
                })
        });
        let Some((event, file)) = next else { return };
        let key = file.attachment_id.clone();
        if self.request_room_file(room.to_owned(), event.to_owned(), file.clone(), None) {
            self.agents
                .feeds
                .entry(room.to_owned())
                .or_default()
                .previews
                .loading = Some(key);
        }
    }

    pub(super) fn room_downloaded(
        &mut self,
        download: Download,
        response: &Value,
        error: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let Download {
            room,
            file,
            destination,
        } = download;
        let preview = destination.is_none();
        let encoded = string(response, "data_base64");
        let data = if let Some(error) = error {
            Err(anyhow::anyhow!(super::rpc_error(error)))
        } else if encoded.len() > MAX_FILE.div_ceil(3) * 4
            || string(response, "attachment_id") != file.attachment_id
        {
            Err(anyhow::anyhow!(tr("无法读取附件")))
        } else {
            Ok(encoded.to_owned())
        };
        let job = self
            .runtime
            .spawn_blocking(move || -> Result<Option<Arc<RenderImage>>> {
                let bytes = STANDARD.decode(data?)?;
                ensure!(bytes.len() as u64 == file.size, tr("无法读取附件"));
                if let Some(path) = destination {
                    std::fs::write(path, bytes)?;
                    Ok(None)
                } else {
                    Ok(Some(crate::media::render_encoded_image(&bytes, 480, 320)?))
                }
            });
        let address = self.settings.workspace_key().to_owned();
        cx.spawn(async move |view, cx| {
            let result = job.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update(cx, |this, cx| {
                if this.settings.workspace_key() != address {
                    return;
                }
                if preview {
                    let Some(feed) = this.agents.feeds.get_mut(&room) else {
                        return;
                    };
                    let previews = &mut feed.previews;
                    previews.loading = None;
                    if let Ok(Some(image)) = result {
                        let lifetime = crate::media::image_lifetime(image.clone(), cx);
                        previews
                            .images
                            .insert(file.attachment_id, (image, lifetime));
                    } else {
                        previews.failed.insert(file.attachment_id);
                    }
                    this.load_room_preview(&room, None);
                } else if let Err(error) = result {
                    this.banner = Some(
                        crate::i18n::format_text!(
                            "附件下载失败：{error}",
                            "Download failed: {error}"
                        )
                        .into(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_only_send_strips_storage_metadata() {
        let file = RoomFile::parse(&json!({"attachment_id":"att_a","name":"test","mime":"text/plain","size":3,"kind":"file","blob_id":"private"})).unwrap();
        let post = RoomPost {
            room: "r".into(),
            key: "room:r".into(),
            id: "e".into(),
            text: String::new(),
            thread: "t".into(),
            files: vec!["test".into()],
            manifest: vec![file],
        };
        assert_eq!(
            post.prepared().request("r")["payload"],
            json!({"thread_id":"t","text":"","attachments":[{"attachment_id":"att_a","name":"test","mime":"text/plain","size":3,"kind":"file"}]})
        );
    }

    #[test]
    fn uploads_check_remaining_budget_and_use_bytes_for_kind() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"%PDF-1.7").unwrap();
        assert!(prepare_upload(file.path(), 7).is_err());
        assert_eq!(prepare_upload(file.path(), 8).unwrap()["kind"], "pdf");
    }
}
