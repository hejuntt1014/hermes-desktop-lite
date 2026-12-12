use crate::theme::{ink, rgb};

use crate::i18n::text as tr;

use super::{
    Desktop,
    attachment_ops::leading_file_refs,
    reading_position::{find_anchor, make_anchor},
    remote_refs::{ReplyPart, gateway_path, reply_files, reply_links, scoped_path},
    view::{icon_button, svg_symbol},
};
use crate::{
    icons,
    media::{ChatImage, ImageSource},
    session::Row,
    settings::ReadingAnchor,
};
use gpui::{Context, Div, Task, Window, div, prelude::*, px, uniform_list};

use std::{collections::HashSet, sync::Arc};

#[derive(Clone)]
struct Entry {
    name: String,
    path: String,
    image: Option<ChatImage>,
    fragment: Option<String>,
    anchor: ReadingAnchor,
}

#[derive(Default)]
pub(super) struct Collection {
    pub open: bool,
    pub initialized: bool,
    entries: Arc<[Entry]>,
    scroll: gpui::UniformListScrollHandle,
    job: Option<Task<()>>,
    renames: Vec<(String, String)>,
}

impl Collection {
    pub(super) fn rename_path(&mut self, old: &str, new: &str) {
        Self::retarget(Arc::make_mut(&mut self.entries), old, new);
        self.renames.push((old.to_owned(), new.to_owned()));
    }

    fn retarget(entries: &mut [Entry], old: &str, new: &str) {
        for entry in entries {
            if let Some(path) = super::workspace_files::renamed_path(&entry.path, old, new) {
                entry.name = super::workspace_files::path_name(&path).to_owned();
                entry.image = ChatImage::from_reference(&path);
                entry.path = path;
            }
        }
    }
}

impl Desktop {
    pub(super) fn show_session_files(&mut self, cx: &mut Context<Self>) {
        if self.files.collection.open {
            self.older_history(cx);
        }
        let Some(session) = self
            .selected
            .as_ref()
            .and_then(|key| self.sessions.get(key))
        else {
            cx.notify();
            return;
        };
        self.files.collection.initialized = true;
        let cwd = session.cwd.to_string();
        let rows = session
            .rows
            .iter()
            .chain(&session.live)
            .enumerate()
            .filter(|(_, r)| {
                matches!(
                    r,
                    Row::User(_)
                        | Row::Answer(_)
                        | Row::Tool(crate::session::Tool { image: Some(_), .. })
                )
            })
            .map(|(i, r)| (make_anchor(session, i), r.clone()))
            .collect::<Vec<_>>();
        let work = cx.background_executor().spawn(async move {
            let mut entries = Vec::new();
            for (anchor, row) in rows.into_iter().rev() {
                let mut seen = HashSet::new();
                let mut add = |name: String,
                               path: String,
                               image: Option<ChatImage>,
                               fragment: Option<String>| {
                    if seen.insert((
                        path.clone(),
                        image.as_ref().map(ChatImage::identity),
                        fragment.clone(),
                    )) {
                        entries.push(Entry {
                            name,
                            path,
                            image,
                            fragment,
                            anchor: anchor.clone(),
                        });
                    }
                };
                let (message, user) = match &row {
                    Row::User(m) => (Some(m), true),
                    Row::Answer(a) => (Some(&a.body), false),
                    _ => (None, false),
                };
                let mut images = Vec::new();
                if let Some(m) = message {
                    images.extend_from_slice(m.images());
                    let mut paths = Vec::new();
                    if user {
                        paths.extend(
                            leading_file_refs(m.display())
                                .0
                                .into_iter()
                                .map(|(p, n)| (p.to_owned(), n.to_owned(), None)),
                        );
                    } else {
                        paths.extend(reply_files(m.display(), true).into_iter().filter_map(|part| {
                            match part {
                                ReplyPart::File { path, label } => {
                                    Some((path.to_owned(), label.to_owned(), None))
                                }
                                _ => None,
                            }
                        }));
                        paths.extend(
                            reply_links(m.display())
                                .1
                                .into_iter()
                                .map(|l| (l.path, l.label, l.fragment)),
                        );
                    }
                    for (path, name, fragment) in paths {
                        if !gateway_path(&path, true) {
                            continue;
                        }
                        let path = scoped_path(&cwd, &path).into_owned();
                        if let Some(img) = ChatImage::from_reference(&path) {
                            images.push(img)
                        } else {
                            add(name, path, None, fragment)
                        }
                    }
                } else if let Row::Tool(t) = row {
                    images.extend(t.image);
                }
                for mut image in images {
                    let path = match &image.source {
                        ImageSource::Gateway(p) => scoped_path(&cwd, p).into_owned(),
                        ImageSource::Inline { .. } => String::new(),
                    };
                    if !path.is_empty() {
                        image.source = ImageSource::Gateway(path.clone().into())
                    }
                    add(image.name.to_string(), path, Some(image), None);
                }
            }
            entries
        });
        self.files.collection.job = Some(cx.spawn(async move |view, cx| {
            let mut entries = work.await;
            let _ = view.update(cx, |this, cx| {
                for (old, new) in &this.files.collection.renames {
                    Collection::retarget(&mut entries, old, new);
                }
                this.files.collection.entries = entries.into();
                this.files.collection.job = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn session_files_element(&self, cx: &mut Context<Self>) -> Div {
        let files = self.files.collection.entries.clone();
        let body = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px_1()
            .py_2();
        if files.is_empty() {
            let loading = self.files.collection.job.is_some()
                || self
                    .selected
                    .as_ref()
                    .is_some_and(|k| self.history_reads.contains_key(k));
            return body
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(ink(0x788393))
                .child(if loading {
                    tr("正在整理会话文件…")
                } else {
                    tr("本次会话暂无文件")
                });
        }
        let weak = cx.entity().downgrade();
        body.child(
            uniform_list("session-files", files.len(), move |range, _, app| {
                range
                    .map(|i| {
                        let entry = &files[i];
                        let active = weak.upgrade().is_some_and(|v| {
                            v.read(app)
                                .selected_file_matches(&entry.path, entry.image.as_ref())
                        });
                        let target = entry.clone();
                        let owner = weak.clone();
                        let mut row = div()
                            .id(("session-file-row", i))
                            .w_full()
                            .rounded(px(5.))
                            .px_2()
                            .cursor_pointer()
                            .when(active, |row| row.bg(rgb(super::view::SELECTED)))
                            .hover(|s| s.bg(rgb(0xeaf0f8)))
                            .on_click(move |_, _, app| {
                                let _ = owner.update(app, |this, cx| {
                                    this.preview_session_entry(
                                        target.name.clone(),
                                        target.path.clone(),
                                        target.fragment.clone(),
                                        target.image.clone(),
                                        cx,
                                    )
                                });
                            })
                            .h(px(44.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(svg_symbol(
                                if entry.image.is_some() {
                                    icons::PHOTO
                                } else {
                                    icons::FILE_TEXT
                                },
                                16.,
                                0x617994,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            .child(entry.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.))
                                            .text_color(ink(0x84909d))
                                            .child(entry.path.clone()),
                                    ),
                            );
                        for (download, glyph, label) in [
                            (false, icons::DISCUSSION, tr("定位消息")),
                            (true, icons::DOWNLOAD, tr("下载")),
                        ] {
                            let entry = entry.clone();
                            let weak = weak.clone();
                            row = row.child(icon_button(label, glyph, label).on_click(
                                move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = weak.update(cx, |this, cx| {
                                        this.activate_file(&entry, download, window, cx)
                                    });
                                },
                            ));
                        }
                        row
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&self.files.collection.scroll)
            .size_full(),
        )
    }

    fn activate_file(
        &mut self,
        entry: &Entry,
        download: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        if !download {
            let row = self
                .sessions
                .get(&key)
                .and_then(|s| find_anchor(s, &entry.anchor));
            if !self.close_files(window, cx) {
                return;
            }
            if let Some(row) = row {
                self.jump_message(row)
            } else {
                self.banner = Some(tr("原消息已不在当前会话记录中").into())
            }
        } else if let Some(image) = &entry.image {
            self.download_chat_image(key, self.active_profile().to_owned(), image.clone(), cx)
        } else {
            self.download_conversation_file(&key, &entry.path, cx)
        }
        cx.notify();
    }
}
