//! The rhythm of the pet's idle wander: when to rest, when to stroll, and
//! where to. Loafing is the norm and rests are exponentially distributed so
//! the pet never paces like a metronome. Geometry-free: callers pass the
//! walkable span (in-window floor or the desktop work area).

use std::time::{SystemTime, UNIX_EPOCH};

/// Mean, floor and ceiling of a rest between beats (ms).
const REST_MEAN_MS: f64 = 4200.;
const REST_MIN_MS: f64 = 1500.;
const REST_MAX_MS: f64 = 13000.;
/// Most beats the pet keeps loafing.
const REST_CHANCE: f64 = 0.62;
const STROLL_MIN_FRACTION: f32 = 0.45;
const STROLL_MIN_PX: f32 = 110.;
const STROLL_TOWARD_ROOM: f64 = 0.85;
/// Walking speed in logical pixels per second.
pub const WALK_SPEED: f32 = 46.;

/// xorshift64*: plenty for idle animation and needs no extra crate.
pub struct Rng(u64);

impl Default for Rng {
    fn default() -> Self {
        Self::seeded()
    }
}

impl Rng {
    pub fn seeded() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x9e37_79b9, |time| time.as_nanos() as u64);
        Self(nanos | 1)
    }

    #[cfg(test)]
    pub fn fixed(seed: u64) -> Self {
        Self(seed | 1)
    }

    /// Uniform in [0, 1).
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }
}

pub fn rest_ms(rng: &mut Rng) -> u64 {
    let u = 1. - rng.next();
    (-u.ln() * REST_MEAN_MS).clamp(REST_MIN_MS, REST_MAX_MS) as u64
}

/// `None` keeps resting; `Some(x)` is the next stroll destination on
/// `[left, right]`, leaning toward the roomier side with a real minimum travel.
pub fn next_stroll(rng: &mut Rng, left: f32, right: f32, from: f32) -> Option<f32> {
    if rng.next() < REST_CHANCE || right - left <= 4. {
        return None;
    }
    let from = from.clamp(left, right);
    let room_left = from - left;
    let room_right = right - from;
    let mut go_right = (rng.next() < STROLL_TOWARD_ROOM) == (room_right >= room_left);
    // A two-step shuffle against an edge reads as a hiccup: turn around
    // instead, or keep resting when neither side has room for a real walk.
    let roomy = |room: f32| room >= STROLL_MIN_PX * 0.6;
    if !roomy(if go_right { room_right } else { room_left }) {
        go_right = !go_right;
    }
    let room = if go_right { room_right } else { room_left }.max(0.);
    if !roomy(room) {
        return None;
    }
    let min = room.min(((right - left) * STROLL_MIN_FRACTION).max(STROLL_MIN_PX));
    let distance = min + rng.next() as f32 * (room - min).max(0.);
    let target = if go_right { from + distance } else { from - distance };
    ((target - from).abs() >= 8.).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rests_stay_in_bounds() {
        let mut rng = Rng::fixed(7);
        for _ in 0..500 {
            let rest = rest_ms(&mut rng);
            assert!((1500..=13000).contains(&rest), "{rest}");
        }
    }

    #[test]
    fn strolls_stay_on_the_floor_and_cover_ground() {
        let mut rng = Rng::fixed(42);
        let mut moved = 0;
        for step in 0..400 {
            let from = (step * 37 % 600) as f32;
            if let Some(target) = next_stroll(&mut rng, 0., 600., from) {
                moved += 1;
                assert!((0.0..=600.).contains(&target), "{target}");
                assert!((target - from).abs() >= 8.);
            }
        }
        // Loafing dominates, but the pet does get around.
        assert!((60..260).contains(&moved), "{moved}");
    }

    #[test]
    fn strolls_near_an_edge_turn_around_instead_of_shuffling() {
        let mut rng = Rng::fixed(11);
        for _ in 0..300 {
            if let Some(target) = next_stroll(&mut rng, 0., 600., 590.) {
                assert!(target < 590. - STROLL_MIN_PX * 0.6, "{target}");
            }
        }
    }

    #[test]
    fn tiny_floors_never_stroll() {
        let mut rng = Rng::fixed(3);
        assert!((0..50).all(|_| next_stroll(&mut rng, 10., 12., 11.).is_none()));
    }
}
