//! The desktop side of 高清 (see `crate::pet_hd`): which of the sheet and
//! learned moves on screen have a redrawn copy, and redrawing the rest in the
//! background, one at a time and the sheet first, while the originals show.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui::{Context, Window};

use super::Desktop;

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
    pub working: bool,
    /// The sheet that could not be redrawn, and why (tried again next launch).
    pub failed: Option<(String, String)>,
}

enum Job {
    Sheet { key: String, sheet: Arc<Vec<u8>>, frame: (u32, u32) },
    Move { address: usize, strip: Arc<Vec<u8>> },
}

fn address(bytes: &Arc<Vec<u8>>) -> usize {
    Arc::as_ptr(bytes) as usize
}

impl Desktop {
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
        if !self.settings.display.pet.hd {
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
        let task = self.runtime.spawn_blocking(move || match job {
            Job::Sheet { key, sheet, frame } => {
                let result = crate::pet_hd::sharpen(&dir, &sheet, frame).map(Arc::new).map_err(|error| format!("{error:#}"));
                Done::Sheet(key, result)
            }
            Job::Move { address, strip } => {
                // A move that can't be redrawn keeps its original.
                let sharp = crate::pet_hd::sharpen_move(&dir, &strip).ok().flatten().map(Arc::new);
                Done::Move(address, strip, sharp)
            }
        });
        cx.spawn_in(window, async move |view, cx| {
            let done = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let hd = &mut this.pet.hd;
                hd.working = false;
                match done {
                    Ok(Done::Sheet(key, Ok(sheet))) => hd.sheet = Some((key, sheet)),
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
    Sheet(String, Result<Arc<Vec<u8>>, String>),
    Move(usize, Arc<Vec<u8>>, Option<Arc<Vec<u8>>>),
}
