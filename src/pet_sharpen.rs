//! The desktop side of 高清 and 补帧 (see `crate::pet_hd` and
//! `crate::pet_smooth`): which of the sheet and learned moves on screen have
//! a redrawn copy, and the sheet its in-between frames, and drawing the rest
//! in the background, one at a time, while what is there already shows. The
//! redrawn sheet comes first (with 高清 on, the in-betweens are drawn from
//! it), then the in-betweens, then learned moves.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui::{Context, Window};

use super::{Desktop, pet_controller::BubbleKind};

/// How often the settings page redraws its progress while a redraw runs.
const PROGRESS_TICK: Duration = Duration::from_millis(500);

/// What 高清 or 补帧 is doing for the pet on screen (Settings → pet shows it).
pub(super) enum Status {
    Off,
    /// Drawing, with how far along (once counted).
    Working(Option<f32>),
    /// What's on screen has it.
    Showing,
    Failed(String),
    /// Not started yet (or the pet isn't drawn).
    Waiting,
}

/// `(name, strip, frames)` of each learned move, as `PetArt` takes them.
pub(super) type Moves = Vec<(String, Arc<Vec<u8>>, u32)>;

#[derive(Clone, Copy, PartialEq)]
enum Work {
    Sharpen,
    Smooth,
}

#[derive(Default)]
pub(super) struct Sharpened {
    /// `slug@revision` of the sheet on screen and its redrawn copy.
    sheet: Option<(String, Arc<Vec<u8>>)>,
    /// Learned moves' strips by address: the original (held, so the address
    /// stays its own) and its redrawn copy, or `None` when it is drawn large
    /// enough already (or couldn't be redrawn).
    moves: HashMap<usize, (Arc<Vec<u8>>, Option<Arc<Vec<u8>>>)>,
    /// `slug@revision#hd` (or `#sd`) of the sheet the in-betweens are for, and them.
    tweens: Option<(String, Arc<Vec<u8>>)>,
    /// What is being drawn now.
    working: Option<Work>,
    progress: Arc<crate::pet_hd::Progress>,
    /// What could not be drawn (by its key), and why; tried again next launch.
    failed: HashMap<String, String>,
}

enum Job {
    Sheet { key: String, sheet: Arc<Vec<u8>>, frame: (u32, u32) },
    Tweens { key: String, sheet: Arc<Vec<u8>>, frame: (u32, u32) },
    Move { address: usize, strip: Arc<Vec<u8>> },
}

enum Done {
    Sheet(String, Result<Arc<Vec<u8>>, String>),
    Tweens(String, Result<Arc<Vec<u8>>, String>),
    Move(usize, Arc<Vec<u8>>, Option<Arc<Vec<u8>>>),
}

fn address(bytes: &Arc<Vec<u8>>) -> usize {
    Arc::as_ptr(bytes) as usize
}

impl Desktop {
    fn pet_sheet_key(&self) -> String {
        format!("{}@{}", self.pet.meta.slug, self.pet.meta.revision)
    }

    /// The redrawn sheet on screen, when 高清 is on and it's ready.
    fn pet_sharp_ready(&self) -> Option<Arc<Vec<u8>>> {
        let key = self.pet_sheet_key();
        self.settings.display.pet.hd.then_some(())?;
        self.pet.hd.sheet.as_ref().filter(|(ready, _)| *ready == key).map(|(_, bytes)| bytes.clone())
    }

    /// The in-betweens' key for the sheet on screen.
    fn pet_tweens_key(&self, sharp: bool) -> String {
        format!("{}#{}", self.pet_sheet_key(), if sharp { "hd" } else { "sd" })
    }

    pub(super) fn pet_sharp_status(&self) -> Status {
        let hd = &self.pet.hd;
        let key = self.pet_sheet_key();
        if !self.settings.display.pet.hd {
            Status::Off
        } else if hd.working == Some(Work::Sharpen) {
            Status::Working(hd.progress.fraction())
        } else if self.pet_sharp_ready().is_some() {
            Status::Showing
        } else if let Some(error) = hd.failed.get(&key) {
            Status::Failed(error.clone())
        } else {
            Status::Waiting
        }
    }

    pub(super) fn pet_smooth_status(&self) -> Status {
        let hd = &self.pet.hd;
        let key = self.pet_tweens_key(self.pet_sharp_ready().is_some());
        if !self.settings.display.pet.smooth {
            Status::Off
        } else if hd.working == Some(Work::Smooth) {
            Status::Working(hd.progress.fraction())
        } else if hd.tweens.as_ref().is_some_and(|(ready, _)| *ready == key) && self.pet.art.as_ref().is_some_and(|art| art.tweens.is_some()) {
            Status::Showing
        } else if let Some(error) = hd.failed.get(&key) {
            Status::Failed(error.clone())
        } else {
            Status::Waiting
        }
    }

    /// The sheet, its in-betweens and the moves to draw: redrawn copies where
    /// they're ready (with 高清 on), in-betweens when they are (with 补帧
    /// on), the originals otherwise. Starts drawing the next thing that needs
    /// it; the art is rebuilt when it's done.
    pub(super) fn pet_sharpened(
        &mut self,
        sheet: &Arc<Vec<u8>>,
        moves: Moves,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<Arc<Vec<u8>>>, Option<Arc<Vec<u8>>>, Moves) {
        let (hd_on, smooth_on) = (self.settings.display.pet.hd, self.settings.display.pet.smooth);
        let key = self.pet_sheet_key();
        let frame = (self.pet.layout.frame_w, self.pet.layout.frame_h);
        let sharp = self.pet_sharp_ready();
        let tweens_key = self.pet_tweens_key(sharp.is_some());
        let hd = &mut self.pet.hd;
        // With 高清 on, the in-betweens wait for the redrawn sheet.
        let sharp_due = hd_on && sharp.is_none() && !hd.failed.contains_key(&key);
        let mut next = sharp_due.then(|| Job::Sheet { key, sheet: sheet.clone(), frame });
        let tweens = if smooth_on {
            let ready = hd.tweens.as_ref().filter(|(ready, _)| *ready == tweens_key).map(|(_, bytes)| bytes.clone());
            if ready.is_none() && !sharp_due && !hd.failed.contains_key(&tweens_key) {
                let (source, frame) = match &sharp {
                    Some(sharp) => (sharp.clone(), (frame.0 * crate::pet_hd::FACTOR, frame.1 * crate::pet_hd::FACTOR)),
                    None => (sheet.clone(), frame),
                };
                next.get_or_insert(Job::Tweens { key: tweens_key, sheet: source, frame });
            }
            ready
        } else {
            None
        };
        if !hd_on {
            if hd.working.is_none()
                && let Some(job) = next
            {
                self.pet_sharpen(job, window, cx);
            }
            return (None, tweens, moves);
        }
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
        if hd.working.is_none()
            && let Some(job) = next
        {
            self.pet_sharpen(job, window, cx);
        }
        (sharp, tweens, moves)
    }

    fn pet_sharpen(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(config) = crate::settings::Settings::config_dir() else { return };
        let (hd_dir, smooth_dir) = (config.join("pet-hd"), config.join("pet-smooth"));
        // What a dead worker counts as failed.
        let (work, key) = match &job {
            Job::Sheet { key, .. } => (Work::Sharpen, key.clone()),
            Job::Tweens { key, .. } => (Work::Smooth, key.clone()),
            Job::Move { .. } => (Work::Sharpen, self.pet_sheet_key()),
        };
        self.pet.hd.working = Some(work);
        let progress = Arc::new(crate::pet_hd::Progress::default());
        self.pet.hd.progress = progress.clone();
        // A fresh drawing (not one read from the cache) is worth a word.
        let fresh = match &job {
            Job::Sheet { sheet, .. } => !crate::pet_hd::cache_path(&hd_dir, sheet).exists(),
            Job::Tweens { sheet, .. } => !crate::pet_smooth::is_cached(&smooth_dir, sheet),
            Job::Move { .. } => false,
        };
        let task = self.runtime.spawn_blocking(move || match job {
            Job::Sheet { key, sheet, frame } => {
                let result = crate::pet_hd::sharpen(&hd_dir, &sheet, frame, &progress).map(Arc::new).map_err(|error| format!("{error:#}"));
                Done::Sheet(key, result)
            }
            Job::Tweens { key, sheet, frame } => {
                let result = crate::pet_smooth::tween(&smooth_dir, &sheet, frame, &progress).map(Arc::new).map_err(|error| format!("{error:#}"));
                Done::Tweens(key, result)
            }
            Job::Move { address, strip } => {
                // A move that can't be redrawn keeps its original.
                let sharp = crate::pet_hd::sharpen_move(&hd_dir, &strip, &progress).ok().flatten().map(Arc::new);
                Done::Move(address, strip, sharp)
            }
        });
        if self.settings_open {
            cx.spawn(async move |view, cx| {
                loop {
                    cx.background_executor().timer(PROGRESS_TICK).await;
                    let working = view.update(cx, |this, cx| {
                        cx.notify();
                        this.pet.hd.working.is_some()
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
                hd.working = None;
                let english = crate::i18n::is_english();
                match done {
                    Ok(Done::Sheet(key, Ok(sheet))) => {
                        hd.sheet = Some((key, sheet));
                        if fresh {
                            this.pet_say((if english { "I'm sharper now~" } else { "我变清楚啦～" }).to_owned(), None, BubbleKind::Info);
                        }
                    }
                    Ok(Done::Tweens(key, Ok(tweens))) => {
                        hd.tweens = Some((key, tweens));
                        if fresh {
                            this.pet_say((if english { "I move more smoothly now~" } else { "我动起来更顺啦～" }).to_owned(), None, BubbleKind::Info);
                        }
                    }
                    Ok(Done::Sheet(key, Err(error)) | Done::Tweens(key, Err(error))) => {
                        hd.failed.insert(key, error);
                    }
                    Ok(Done::Move(address, strip, sharp)) => {
                        hd.moves.insert(address, (strip, sharp));
                    }
                    // The worker died: stop here rather than retry forever.
                    Err(error) => {
                        hd.failed.insert(key, error.to_string());
                        return;
                    }
                }
                // Shows it, and starts on whatever needs drawing next.
                this.pet_decode(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
