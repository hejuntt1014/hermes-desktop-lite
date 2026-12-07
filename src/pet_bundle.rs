//! 小可酱, the pet that comes with Lite: her sheet and the moves she already
//! knows ship inside the app, so a gateway that has never seen a pet can be
//! given one. Installing copies the files into the gateway's pets folder
//! (`<HERMES_HOME>/pets/xiaoke/`), the same layout a hatched pet has, so from
//! then on she is an ordinary pet there: other clients see her, the brain
//! draws on her sheet, and new moves are shared as usual.

use crate::pet_life::{LearnedAction, Persona};

pub const SLUG: &str = "xiaoke";
pub const NAME: &str = "小可酱";

pub const SHEET: &[u8] = include_bytes!("../assets/pet/xiaoke/spritesheet.webp");

/// A move she already knows: (name, zh label, frames, version, drawing).
type Move = (&'static str, &'static str, u32, i64, &'static [u8]);

macro_rules! moves {
    ($(($name:literal, $label:literal, $frames:literal, $at:literal)),* $(,)?) => {
        [$(($name, $label, $frames, $at, include_bytes!(concat!("../assets/pet/xiaoke/", $name, ".webp")) as &[u8])),*]
    };
}

const MOVES: [Move; 15] = moves![
    ("held", "被拎起", 4, 1795957870),
    ("dizzy", "头晕", 6, 1795958167),
    ("fall", "掉落", 4, 1795958208),
    ("eat", "吃东西", 6, 1795958336),
    ("dance", "跳舞", 8, 1795958639),
    ("sit", "坐下", 4, 1795966462),
    ("push", "推东西", 6, 1795970068),
    ("climb", "爬墙", 6, 1795971450),
    ("hang", "挂着", 4, 1795971493),
    ("stretch", "伸懒腰", 6, 1795974741),
    ("spin", "转圈圈", 8, 1795974745),
    ("typing", "打字", 6, 1795974745),
    ("peek", "偷看", 4, 1795975218),
    ("yawn", "打哈欠", 4, 1796008866),
    ("pull", "拉东西", 6, 1796010821),
];

/// Habits she starts with; her brain adjusts them later.
const RULES: [(&str, &str, &str, u32, u32, &str); 5] = [
    // (id, move, on, min, every, say)
    ("stretch-after-work", "stretch", "busy", 60, 0, "起来伸个懒腰吧～"),
    ("spin-task-done", "spin", "task_done", 0, 0, ""),
    ("wave-welcome-back", "wave", "back", 10, 0, "欢迎回来～"),
    ("spin-now-and-then", "spin", "random", 0, 45, ""),
    ("stretch-morning", "stretch", "start", 0, 0, ""),
];

pub fn persona() -> Persona {
    Persona {
        name: NAME.into(),
        personality: "cheerful".into(),
        call_user: "主人".into(),
        catchphrase: "嘿嘿～".into(),
        notes: "Hermes 的小吉祥物，最喜欢陪主人一起工作，最爱吃小鱼干。".into(),
    }
}

pub fn pet_json() -> String {
    serde_json::json!({
        "id": SLUG,
        "displayName": NAME,
        "description": "Hermes Lite 自带的小可酱",
        "spritesheetPath": "spritesheet.webp",
        "createdBy": "generator",
    })
    .to_string()
}

/// Where each shipped file goes inside her folder, with its bytes.
pub fn files() -> impl Iterator<Item = (String, &'static [u8])> {
    std::iter::once(("spritesheet.webp".to_owned(), SHEET))
        .chain(MOVES.iter().map(|(name, _, _, _, bytes)| (format!("actions/{name}.webp"), *bytes)))
}

/// Her moves as learned records, pointing at the copies in `dir` (her folder
/// on the gateway).
pub fn learned(dir: &str) -> Vec<LearnedAction> {
    MOVES
        .iter()
        .map(|(name, label, frames, at, _)| LearnedAction {
            name: (*name).into(),
            label: (*label).into(),
            image: format!("{dir}/actions/{name}.webp"),
            frames: *frames,
            learned_at: *at,
            motion: None,
            needs_companion: false,
            look: SLUG.into(),
        })
        .collect()
}

pub fn rules(now: i64) -> Vec<crate::pet_rules::MoveRule> {
    RULES
        .iter()
        .map(|(id, play, on, min, every, say)| crate::pet_rules::MoveRule {
            id: (*id).into(),
            play: (*play).into(),
            on: (*on).into(),
            min: *min,
            every: *every,
            say: (*say).into(),
            hours: if *on == "start" { "6-11".into() } else { String::new() },
            cooldown: if *on == "start" { 12 * 60 } else { 0 },
            set_at: now,
            ..Default::default()
        })
        .collect()
}

/// The shipped drawing of a move, when the record names exactly that one:
/// no download needed.
pub fn drawing(look: &str, name: &str, at: i64) -> Option<&'static [u8]> {
    (look == SLUG)
        .then(|| MOVES.iter().find(|(known, _, _, version, _)| *known == name && *version == at))
        .flatten()
        .map(|(.., bytes)| *bytes)
}

/// Her first frame as a PNG, for the gallery card.
pub fn thumbnail_png() -> Option<Vec<u8>> {
    let sheet = image::load_from_memory(SHEET).ok()?;
    let cell = sheet.crop_imm(0, 0, sheet.width() / 8, sheet.height() / 9);
    let mut png = Vec::new();
    cell.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}
