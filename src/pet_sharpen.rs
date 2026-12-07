//! The desktop side of 高清 (see `crate::pet_hd`): which of the sheet and
//! learned moves on screen have a redrawn copy, and redrawing the rest in the
//! background, one at a time and the sheet first, while the originals show.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui::{Context, Window};

use super::{Desktop, pet_controller::BubbleKind};

/// How often the settings page redraws its progress while a redraw runs.
const PROGRESS_TICK: Duration = Duration::from_millis(500);

/// What 高清 is doing for the pet on screen (Settings → pet shows it).
pub(super) enum Status {
    Off,
    /// Redrawing, with how far along (once counted).
    Working(Option<f32>),
    /// The sheet on screen is the redrawn one.
    Showing,
    Failed(String),
    /// Not started yet (or the pet isn't drawn).
    Waiting,
}

/// `(name, strip, frames)` of each learned move, as `PetArt` takes them.
pub(super) type Moves = Vec<(String, Arc<Vec<u8>>, u32)>;

#[derive(Default)]
pub(super) struct Sharpened {
    /// `slug@revision` of the sheet on screen and its redrawn copy.
    sheet: Option<(String, Arc<Vec<u8>>)>,
    /// Learned moves' strips by address: the original (held, so the address
    /// stays its own) and its redrawn copy, or `None` when it is drawn large
    /// enough already (or couldn't be redrawn).
    moves: HashMap<usize, (Arc<Vec<u8>>, Option<Arc<Vec<u8>>>)>,
    /// Whether something is being redrawn now.
    working: bool,
    progress: Arc<crate::pet_hd::Progress>,
    /// The sheet that could not be redrawn, and why (tried again next launch).
    failed: Option<(String, String)>,
}

impl Sharpened {
    pub(super) fn forget_sheet(&mut self) {
        self.cancel();
        self.sheet = None;
        self.failed = None;
    }

    pub(super) fn cancel(&self) { self.progress.cancel(); }
}

enum Job {
    Sheet { key: String, sheet: Arc<Vec<u8>>, frame: (u32, u32) },
    Move { address: usize, strip: Arc<Vec<u8>> },
}

fn address(bytes: &Arc<Vec<u8>>) -> usize {
    Arc::as_ptr(bytes) as usize
}

impl Desktop {
    pub(super) fn pet_sharp_status(&self) -> Status {
        let hd = &self.pet.hd;
        let key = format!("{}@{}", self.pet.meta.slug, self.pet.meta.revision);
        if !self.settings.display.pet.hd {
            Status::Off
        } else if hd.working {
            Status::Working(hd.progress.fraction())
        } else if hd.sheet.as_ref().is_some_and(|(ready, _)| *ready == key) {
            Status::Showing
        } else if let Some((_, error)) = hd.failed.as_ref().filter(|(failed, _)| *failed == key) {
            Status::Failed(error.clone())
        } else {
            Status::Waiting
        }
    }

    /// The sheet and moves to draw: redrawn copies where they're ready (with
    /// 高清 on), the originals otherwise. Starts redrawing the next one that
    /// needs it; the art is rebuilt when it's done.
    pub(super) fn pet_sharpened(
        &mut self,
        sheet: &Arc<Vec<u8>>,
        moves: Moves,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<Arc<Vec<u8>>>, Moves) {
        if !self.settings.display.pet.hd || !self.settings.display.pet.show {
            self.pet.hd.cancel();
            return (None, moves);
        }
        let key = format!("{}@{}", self.pet.meta.slug, self.pet.meta.revision);
        let frame = (self.pet.layout.frame_w, self.pet.layout.frame_h);
        let hd = &mut self.pet.hd;
        let sharp = hd.sheet.as_ref().filter(|(ready, _)| *ready == key).map(|(_, bytes)| bytes.clone());
        let failed = hd.failed.as_ref().is_some_and(|(failed, _)| *failed == key);
        let mut next = (sharp.is_none() && !failed).then(|| Job::Sheet { key, sheet: sheet.clone(), frame });
        // Only the moves on screen are kept.
        let shown: HashSet<usize> = moves.iter().map(|(_, strip, _)| address(strip)).collect();
        hd.moves.retain(|address, _| shown.contains(address));
        let moves = moves
            .into_iter()
            .map(|(name, strip, frames)| match hd.moves.get(&address(&strip)) {
                Some((_, Some(sharp))) => (name, sharp.clone(), frames),
                Some((_, None)) => (name, strip, frames),
                None => {
                    next.get_or_insert_with(|| Job::Move { address: address(&strip), strip: strip.clone() });
                    (name, strip, frames)
                }
            })
            .collect();
        if !hd.working
            && let Some(job) = next
        {
            self.pet_sharpen(job, window, cx);
        }
        (sharp, moves)
    }

    fn pet_sharpen(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(dir) = crate::settings::Settings::config_dir().map(|dir| dir.join("pet-hd")) else { return };
        self.pet.hd.working = true;
        let progress = Arc::new(crate::pet_hd::Progress::default());
        self.pet.hd.progress = progress.clone();
        // A fresh redraw (not one read from the cache) is worth a word.
        let token = progress.clone();
        let task = self.runtime.spawn_blocking(move || match job {
            Job::Sheet { key, sheet, frame } => {
                let result = crate::pet_hd::sharpen(&dir, &sheet, frame, &progress)
                    .map(|(bytes, fresh)| (Arc::new(bytes), fresh)).map_err(|error| format!("{error:#}"));
                Done::Sheet(key, result)
            }
            Job::Move { address, strip } => {
                // A move that can't be redrawn keeps its original.
                let sharp = crate::pet_hd::sharpen_move(&dir, &strip, &progress).ok().flatten().map(Arc::new);
                Done::Move(address, strip, sharp)
            }
        });
        if self.settings_open {
            let current = token.clone();
            cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor().timer(PROGRESS_TICK).await;
                    let working = view.update(cx, |this, cx| {
                        let active = this.pet.hd.working && Arc::ptr_eq(&this.pet.hd.progress, &current);
                        if active { cx.notify(); }
                        active
                    });
                    if !matches!(working, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.spawn_in(window, async move |view, cx| {
            let done = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let hd = &mut this.pet.hd;
                if !Arc::ptr_eq(&hd.progress, &token) { return; }
                hd.working = false;
                if token.cancelled() {
                    this.pet_decode(window, cx);
                    return;
                }
                match done {
                    Ok(Done::Sheet(key, Ok((sheet, fresh)))) => {
                        hd.sheet = Some((key, sheet));
                        if fresh {
                            let line = if crate::i18n::is_english() { "I'm sharper now~" } else { "我变清楚啦～" };
                            this.pet_say(line.to_owned(), None, BubbleKind::Info);
                        }
                    }
                    Ok(Done::Sheet(key, Err(error))) => hd.failed = Some((key, error)),
                    Ok(Done::Move(address, strip, sharp)) => {
                        hd.moves.insert(address, (strip, sharp));
                    }
                    // The worker died: stop here rather than retry forever.
                    Err(error) => {
                        hd.failed = Some((format!("{}@{}", this.pet.meta.slug, this.pet.meta.revision), error.to_string()));
                        return;
                    }
                }
                // Shows it, and starts on whatever needs redrawing next.
                this.pet_decode(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

enum Done {
    Sheet(String, Result<(Arc<Vec<u8>>, bool), String>),
    Move(usize, Arc<Vec<u8>>, Option<Arc<Vec<u8>>>),
}
