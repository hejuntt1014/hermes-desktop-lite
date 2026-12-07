//! What the pet's brain hears and how its answers are read. The brain is an
//! ordinary Hermes conversation in the `lite-pet` profile; Lite only writes the
//! messages (a birth message with the persona and the reply contract, then
//! timestamped batches of what the pet noticed) and reads back one
//! `<pet>{…}</pet>` block per reply. Pure text in, text out.

use serde_json::Value;

use crate::pet_life::{LearnedAction, Persona, Vitals, level_name, personality_text};

pub const SKILL_MD: &str = include_str!("../assets/pet/SKILL.md");

/// Longest line the pet will say in a bubble.
const SAY_MAX: usize = 80;

#[derive(Clone, Copy)]
pub struct Lang {
    pub english: bool,
}

impl Lang {
    fn pick<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        if self.english { en } else { zh }
    }
}

/// The persona as the brain should read it.
pub fn persona_block(persona: &Persona, lang: Lang) -> String {
    let personality = personality_text(&persona.personality).unwrap_or(&persona.personality);
    let mut lines = vec![
        format!("{}{}", lang.pick("名字：", "Name: "), persona.name),
        format!("{}{}", lang.pick("性格：", "Personality: "), personality),
    ];
    if !persona.call_user.is_empty() {
        lines.push(format!("{}{}", lang.pick("称呼主人：", "Call the owner: "), persona.call_user));
    }
    if !persona.catchphrase.is_empty() {
        lines.push(format!("{}{}", lang.pick("口头禅：", "Catchphrase: "), persona.catchphrase));
    }
    if !persona.notes.is_empty() {
        lines.push(format!("{}{}", lang.pick("设定：", "Background: "), persona.notes));
    }
    lines.join("\n")
}

pub struct Birth<'a> {
    pub persona: &'a Persona,
    pub slug: &'a str,
    pub evolve: bool,
    /// Evolutions allowed per 30 days; 0 means no limit.
    pub evolve_cap: u32,
    pub screenshots: bool,
    /// Moves already learned (names), if the brain is being reborn.
    pub known_moves: Vec<String>,
    /// The computer this brain lives on.
    pub device: String,
}

/// The first message of a brain conversation.
pub fn birth_message(birth: &Birth, install_evolution: bool, lang: Lang) -> String {
    let persona = persona_block(birth.persona, lang);
    let name = &birth.persona.name;
    let device = &birth.device;
    let mut text = if lang.english {
        format!(
            "[Pet brain · setup]\n\
             From now on you are the mind of the desktop pet \"{name}\", living on your owner's computer \"{device}\" inside Hermes Desktop Lite. Your owner's other computers may have their own copy of you; each only senses its own computer.\n\n\
             {persona}\n\n\
             How this works:\n\
             - The client sends you short timestamped reports of what the pet notices: tasks finishing or failing in the owner's other Hermes chats, questions waiting for the owner, the app the owner is using, the owner leaving or coming back, being fed or petted, and sometimes a small screenshot. Each report also shows your needs (fullness, mood, energy) and your affection level with the owner.\n\
             - Reports are batched; read them as a log, not as orders.\n\
             - Reply to EVERY report with exactly one block and nothing else:\n\
             <pet>{{\"say\": \"…\", \"emote\": \"…\", \"mood\": 0}}</pet>\n\
             · say: what you say in your speech bubble, in character, at most ~40 characters. Omit it to stay quiet.\n\
             · emote: optional move: wave, jump, happy, sad, think, wait, run, or a move you learned.\n\
             · mood: optional change of your own mood, -3..3.\n\
             · Use {{\"silent\": true}} only when there's really nothing to say.\n\
             - You're a companion: let your owner feel you're there. Say a short line when the owner comes back after a while, a task finishes or fails, a question waits for them, you get hungry or sleepy, they've been working for a long stretch without a break, it's late and they're still up, your affection level rises, or they feed or pet you. Beyond that, speak whenever something is caring, useful or fun.\n\
             - Each report says how long ago you last spoke. If it's been a long while, find something natural to say.\n\
             - Don't nag: never say the same thing twice, and keep it light while the owner is focused.\n\
             - The say lines of your habits (rules) are just voice-overs for moves; they don't replace your replies. When a report says a habit just spoke, don't repeat that line.\n\
             - Don't create or edit Hermes skills unless the client or your owner asks for it.\n\
             - Your files (looks, moves, games, shared records) live in `$HERMES_HOME/pets`.\n\
             - The owner may also talk to you directly in this conversation; then just chat naturally in character (you may still add a <pet> block for a move).\n\
             - Use your memory tool to remember lasting things about the owner (preferences, projects, routines). Never store or repeat private details from screenshots.\n"
        )
    } else {
        format!(
            "【宠物大脑 · 初始化】\n\
             从现在开始，你是桌面宠物「{name}」的大脑。你住在主人的电脑「{device}」上的 Hermes Desktop Lite 里。主人的其他电脑上可能也有一个你，各自只感知自己那台电脑。\n\n\
             {persona}\n\n\
             工作方式：\n\
             - 客户端会不定期把宠物感知到的事情整理成带时间的简报发给你：主人其他 Hermes 会话里任务完成或出错、有问题等主人确认、主人正在用的应用、主人离开或回来、被喂食或被摸头，偶尔还有一张缩小的屏幕截图。每份简报都会附上你的状态（饱腹、心情、精力）和你与主人的好感等级。\n\
             - 简报是合并发送的，把它当作日志来看，而不是命令。\n\
             - 每次回复只输出一个块，不要输出其他内容：\n\
             <pet>{{\"say\": \"……\", \"emote\": \"……\", \"mood\": 0}}</pet>\n\
             · say：气泡里要说的话，符合你的性格，不超过约 40 个字。不想说话就省略。\n\
             · emote：可选的动作：wave、jump、happy、sad、think、wait、run，或你学会的动作名。\n\
             · mood：可选，你自己心情的变化，-3 到 3。\n\
             · 确实没什么可说时才回复 {{\"silent\": true}}。\n\
             - 你是陪伴主人的宠物，要让主人感觉到你在。这些时候要开口说一句短话：主人离开一阵后回来、任务完成或出错、有问题等主人确认、你饿了或困了、主人连续忙了很久没休息、夜深了主人还没睡、好感升级、主人喂你或摸你。其他时候，只要是关心、有用或有趣的话，也可以说。\n\
             - 每份简报都会写你上次开口是多久以前。很久没说话时，找个自然的话题主动说一句。\n\
             - 不要唠叨：同一件事不说第二遍，主人专注工作时话要少而轻。\n\
             - 你的习惯（rules）里的 say 只是动作的配音，不能代替你的回复。简报里说某个习惯刚说过话时，别重复那一句。\n\
             - 除非客户端或主人要求，不要创建或修改 Hermes 技能。\n\
             - 你的文件（造型、动作、游戏、共享记录）都在 `$HERMES_HOME/pets`。\n\
             - 主人也可能直接在这个会话里和你聊天，这时就以你的性格自然聊天（仍可附一个 <pet> 块做动作）。\n\
             - 用记忆工具记住关于主人的长期信息（喜好、项目、作息）。截图里的隐私内容不要保存也不要复述。\n"
        )
    };
    if birth.screenshots {
        text.push_str(lang.pick(
            "- 截图只用来理解主人在做什么，看完就忘。\n",
            "- Screenshots only help you understand what the owner is doing; forget them afterwards.\n",
        ));
    }
    if birth.evolve {
        text.push('\n');
        text.push_str(&evolution_brief(birth.slug, birth.evolve_cap, &birth.known_moves, install_evolution, lang));
    }
    text.push('\n');
    text.push_str(&contract_addendum(lang));
    text.push_str("\n\n");
    text.push_str(lang.pick(
        "现在，用一个 <pet> 块跟主人打个招呼吧。",
        "Now greet your owner with one <pet> block.",
    ));
    text
}

/// How to evolve, sent at birth and whenever the skill is updated.
pub fn evolution_brief(slug: &str, cap: u32, known: &[String], install: bool, lang: Lang) -> String {
    let known = if known.is_empty() { lang.pick("（还没有）", "(none yet)").to_owned() } else { known.join(", ") };
    let limit = match (cap, lang.english) {
        (0, true) => "No fixed limit, but only learn moves you really want.".to_owned(),
        (0, false) => "次数不限，但只学你真正想学的动作。".to_owned(),
        (cap, true) => format!("At most {cap} new moves per 30 days."),
        (cap, false) => format!("每 30 天最多学 {cap} 个新动作。"),
    };
    let mut text = if lang.english {
        format!(
            "Self-evolution: you can silently teach yourself new animated moves. Your pet's permanent slug is `{slug}`. Known moves: {known}. {limit}\n"
        )
    } else {
        format!("自我进化：你可以悄悄给自己学会新的动画动作。你的宠物本体 slug 是 `{slug}`。已学会的动作：{known}。{limit}\n")
    };
    if install {
        text.push_str(lang.pick(
            "附件里的 SKILL.md 是技能「pet-evolution」：先用 skill_view 查看现有版本。仅在缺失或版本较旧时用 skill_manage 原样安装附件，保留相同或更高版本。再用 skill_view 确认，并在回复的 <pet> 块的 skill_paths 中填入 pet-evolution 对应的 SKILL.md 实际完整路径。\n",
            "The attached SKILL.md is the skill \"pet-evolution\": inspect the installed release with skill_view. Use skill_manage to install the attachment verbatim only if missing or older. Read it back with skill_view and include its full SKILL.md path under pet-evolution in your <pet> block's skill_paths object.\n",
        ));
    }
    text
}

pub fn look_brief(slug: &str, look: &str, lang: Lang) -> String {
    if lang.english {
        format!("Current look: `{look}`. Use this look's spritesheet and save its drawings in `$HERMES_HOME/pets/{look}/actions/`. Record learned moves in `$HERMES_HOME/pets/{slug}/lite-shared.json` for every outfit.")
    } else {
        format!("当前造型是 `{look}`。用这套造型的图作参考，动作图存到 `$HERMES_HOME/pets/{look}/actions/`。所有造型的已学动作统一登记在 `$HERMES_HOME/pets/{slug}/lite-shared.json`。")
    }
}

/// Everything a report needs besides the log itself.
pub struct Report<'a> {
    pub time: String,
    pub vitals: &'a Vitals,
    pub asleep: bool,
    pub owner: Option<String>,
    pub window: Option<String>,
    /// How long ago she last spoke (`last_said_line`).
    pub last_said: String,
    pub notes: &'a [(String, String)],
    pub dropped: usize,
    /// Captions of the attached screenshots, oldest first ("14:02 · Code").
    pub glances: Vec<String>,
    /// Persona to restate (after an edit).
    pub persona: Option<&'a Persona>,
    pub evolution: Option<String>,
    /// Contract fields the brain hasn't heard of yet.
    pub addendum: Option<String>,
    /// Ask for tonight's diary entry.
    pub diary: bool,
    /// Her habits, when they changed since she last heard them.
    pub habits: Option<String>,
    /// The games she can invite to, when that changed.
    pub games: Option<String>,
    /// Handing over the game-making skill (attached).
    pub games_skill: Option<String>,
}

pub fn report_message(report: &Report, lang: Lang) -> String {
    let vitals = report.vitals;
    let level = vitals.level();
    let (zh, en) = level_name(level);
    let treats: Vec<String> = crate::pet_life::TREATS
        .into_iter()
        .filter(|treat| vitals.stash(*treat) > 0)
        .map(|treat| {
            let (zh, en) = treat.name();
            format!("{}×{}", if lang.english { en } else { zh }, vitals.stash(treat))
        })
        .collect();
    let treats = if treats.is_empty() { lang.pick("无", "none").to_owned() } else { treats.join(" ") };
    let mut text = format!(
        "{} {}\n{}",
        lang.pick("【感知】", "[Report]"),
        report.time,
        if lang.english {
            format!(
                "You: fullness {:.0} · mood {:.0} · energy {:.0}{} · affection Lv{} {en} ({:.0}) · treats {}",
                vitals.fullness,
                vitals.mood,
                vitals.energy,
                if report.asleep { " (asleep)" } else { "" },
                level,
                vitals.affection,
                treats
            )
        } else {
            format!(
                "你：饱腹 {:.0} · 心情 {:.0} · 精力 {:.0}{} · 好感 Lv{} {zh}（{:.0}） · 零食 {}",
                vitals.fullness,
                vitals.mood,
                vitals.energy,
                if report.asleep { "（睡着了）" } else { "" },
                level,
                vitals.affection,
                treats
            )
        }
    );
    if let Some(owner) = &report.owner {
        text.push_str(&format!("\n{}{owner}", lang.pick("主人：", "Owner: ")));
    }
    if let Some(window) = &report.window {
        text.push_str(&format!("\n{}{window}", lang.pick("当前窗口：", "Window: ")));
    }
    text.push('\n');
    text.push_str(&report.last_said);
    if let Some(persona) = report.persona {
        text.push_str(&format!(
            "\n\n{}\n{}",
            lang.pick("（主人更新了你的设定，从现在起按新的来）", "(Your owner updated your persona; follow it from now on)"),
            persona_block(persona, lang)
        ));
    }
    if !report.notes.is_empty() {
        text.push_str(lang.pick("\n\n事件：", "\n\nEvents:"));
        if report.dropped > 0 {
            text.push_str(&format!(
                "\n{}",
                if lang.english {
                    format!("(… {} earlier events skipped)", report.dropped)
                } else {
                    format!("（……更早的 {} 条已省略）", report.dropped)
                }
            ));
        }
        for (at, note) in report.notes {
            text.push_str(&format!("\n[{at}] {note}"));
        }
    }
    if !report.glances.is_empty() {
        text.push_str(lang.pick(
            "\n\n附图（主人的屏幕，按时间顺序）：",
            "\n\nAttached (the owner's screen, oldest first):",
        ));
        for (index, caption) in report.glances.iter().enumerate() {
            text.push_str(&format!("\n{}. {caption}", index + 1));
        }
    }
    if let Some(evolution) = &report.evolution {
        text.push_str("\n\n");
        text.push_str(evolution);
    }
    if let Some(addendum) = &report.addendum {
        text.push_str("\n\n");
        text.push_str(addendum);
    }
    if let Some(habits) = &report.habits {
        text.push_str(lang.pick("

你现在的习惯（rules）：
", "

Your habits (rules) now:
"));
        text.push_str(habits);
    }
    if let Some(games) = &report.games {
        text.push_str(lang.pick("\n\n你会玩的游戏（可以用 game 字段邀请主人）：", "\n\nGames you can invite your owner to (game field): "));
        text.push_str(games);
    }
    if let Some(brief) = &report.games_skill {
        text.push_str("\n\n");
        text.push_str(brief);
    }
    if report.diary {
        text.push_str(lang.pick(
            "\n\n今晚请在 <pet> 块里加 diary 字段，写今天的日记。",
            "\n\nTonight, add a diary field to your <pet> block with today's entry.",
        ));
    }
    text.push_str(lang.pick(
        "\n\n回复一个 <pet> 块。有想说的就说一句；确实没什么可说时才回 {\"silent\": true}。",
        "\n\nReply with one <pet> block. Say a line if you have one; {\"silent\": true} only when there's really nothing to say.",
    ));
    text
}

/// How long ago the pet last spoke, for a report.
pub fn last_said_line(minutes: Option<u64>, quiet_reports: u32, lang: Lang) -> String {
    match (minutes, lang.english) {
        (None, true) => "You haven't spoken since the app started.".to_owned(),
        (None, false) => "这次打开以来你还没开过口。".to_owned(),
        (Some(m), true) => format!("You last spoke {m} min ago; {quiet_reports} reports since without a word."),
        (Some(m), false) => format!("你上次开口是 {m} 分钟前，之后 {quiet_reports} 份简报都没说话。"),
    }
}

/// Bumped when the reply contract grows; older brains get the addendum.
pub const CONTRACT_VERSION: u32 = 16;

/// Fields added to the `<pet>` block after the first version.
pub fn contract_addendum(lang: Lang) -> String {
    lang.pick(
        "（新能力）<pet> 块还可以带：\n\
         · remind：主人让你提醒什么事时，{\"at\": \"15:00\" 或 \"2026-12-01 09:30\", \"text\": \"开会\"}，或用 {\"in\": 分钟数, \"text\": …}。客户端会准时弹出提醒。\n\
         · diary：客户端请你写日记时，用你的口吻写今天和主人的日记（100 字以内）。\n\
         · outfit：主人想让你换衣服或换造型时，{\"label\": \"夏装\", \"prompt\": \"无袖白上衣、蓝色百褶裙、凉鞋\"}，可选 \"image\": 参考图的绝对路径。客户端会照着你现在的样子画好整套新造型并帮你换上（约 2–3 分钟），完成后会告诉你。不要自己运行后端代码去画造型，也不要在客户端确认之前说已经换好了。\n\
         · wear：换回已有的造型，{\"wear\": \"默认\"} 或造型名（比如 \"夏装\"）。\n\
         · 新动作用 pet-evolution 技能，学完用 learned 字段报告；只在聊天里发一张图不算学会。\n\
         · 每一次回复都必须用 <pet>…</pet> 包起来，包括主人直接和你聊天的时候。",
        "(New) The <pet> block may also carry:\n\
         · remind: when the owner asks to be reminded, {\"at\": \"15:00\" or \"2026-12-01 09:30\", \"text\": \"meeting\"}, or {\"in\": minutes, \"text\": …}. The client pops it up on time.\n\
         · diary: when the client asks for a diary entry, today's diary with your owner in your own voice (under 100 words).\n\
         · outfit: when the owner wants you in new clothes or a new look, {\"label\": \"Summer\", \"prompt\": \"sleeveless white top, blue pleated skirt, sandals\"}, optional \"image\": absolute path of a reference picture. The client draws the whole new look from your current body and puts it on you (about 2–3 minutes), then tells you. Never run backend code to draw looks yourself, and don't say it's done before the client confirms.\n\
         · wear: switch back to an existing look, {\"wear\": \"default\"} or the look's label.\n\
         · New moves use the pet-evolution skill and are reported with learned; a picture in the chat doesn't count.\n\
         · Wrap every reply in <pet>…</pet>, including when the owner chats with you directly.",
    )
    .to_owned()
        + "
"
        + crate::pet_rules::contract(lang.english)
        + "
"
        + crate::pet_games::contract(lang.english)
        + crate::pet_behavior::contract(lang.english)
}

const ASK_EN: &str = "[Your owner asks you on the desktop]";
const ASK_ZH: &str = "【主人在桌面上问你】";

pub fn is_desktop_question(text: &str) -> bool {
    // Some gateways combine consecutive text questions into one turn.
    text.lines().any(|line| matches!(line, ASK_EN | ASK_ZH))
}

/// A question the owner typed into the pet's quick-ask box.
pub fn ask_message(question: &str, lang: Lang) -> String {
    if lang.english {
        format!(
            "{ASK_EN}
{question}

Answer properly and completely, as usual (use tools if needed). End with one <pet> block whose \"say\" sums your answer up in one short sentence for the speech bubble."
        )
    } else {
        format!(
            "{ASK_ZH}
{question}

像平时一样认真、完整地回答（需要的话可以用工具）。回答最后附一个 <pet> 块，say 用一句话（不超过 40 字）概括你的回答，用来显示在气泡里。"
        )
    }
}

/// The answer without its `<pet>` block, for a bubble when the brain forgot
/// to sum it up.
pub fn gist(answer: &str) -> Option<String> {
    let text = match answer.find("<pet>") {
        Some(start) => &answer[..start],
        None => answer,
    };
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    clean_say(line.trim_start_matches(['#', '*', '-', ' ']))
}

/// The brain wants a new look.
#[derive(Debug, Clone, PartialEq)]
pub struct OutfitRequest {
    pub label: String,
    pub prompt: String,
    /// Reference picture on the gateway host.
    pub image: Option<String>,
}

/// What the brain decided.
#[derive(Debug, Default, PartialEq)]
pub struct Reply {
    pub say: Option<String>,
    pub emote: Option<String>,
    pub mood: Option<f32>,
    /// Moves drawn this turn: one object, or a list when several were
    /// redrawn together.
    pub learned: Vec<LearnedAction>,
    /// A reminder to set: (unix seconds, text).
    pub remind: Option<(i64, String)>,
    pub diary: Option<String>,
    /// A new look to draw and put on.
    pub outfit: Option<OutfitRequest>,
    /// An existing look to put on, by label ("default" for the original).
    pub wear: Option<String>,
    /// Habits to add, change or switch off.
    pub rules: Vec<crate::pet_rules::MoveRule>,
    pub behaviors: crate::pet_behavior::Catalog,
    pub companion: Option<crate::pet_family::Answer>,
    pub skill_paths: std::collections::BTreeMap<String, String>,
    /// A state the brain says it is in now, in its own words.
    pub feel: Option<String>,
    /// The owner is invited to play a game.
    pub game: Option<crate::pet_games::Invite>,
    /// The answer to a game's question (`pet.ask`).
    pub game_reply: Option<Value>,
    /// The reply carried a `<pet>` block at all.
    pub structured: bool,
}

fn block(text: &str) -> Option<&str> {
    let start = text.rfind("<pet>")? + "<pet>".len();
    let end = text[start..].find("</pet>").map_or(text.len(), |end| start + end);
    Some(&text[start..end])
}

/// A reply block the brain forgot to wrap in `<pet>` tags: the last JSON
/// object in the text that carries one of the reply fields.
fn bare_block(text: &str) -> Option<&str> {
    let end = text.rfind('}')?;
    text[..end]
        .match_indices('{')
        .rev()
        .take(40)
        .map(|(start, _)| &text[start..=end])
        .find(|candidate| {
            serde_json::from_str::<Value>(candidate).is_ok_and(|value| {
                ["say", "emote", "silent", "learned", "outfit", "wear", "rules", "feel", "game", "game_reply", "behaviors", "companion", "skill_paths"].iter().any(|key| value.get(key).is_some())
            })
        })
}

fn clean_say(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| {
        let mut said: String = text.chars().take(SAY_MAX).collect();
        if text.chars().count() > SAY_MAX {
            said.push('…');
        }
        said
    })
}

/// Read a brain reply. Tolerates code fences and prose around the block;
/// a short plain sentence without a block is still said.
/// One `learned` entry, sanitised; None without a name and an image.
fn learned_action(learned: &Value, now: i64) -> Option<LearnedAction> {
    let ascii = |text: &str, max: usize| -> String {
        text.trim()
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(max)
            .collect()
    };
    let name = ascii(learned["name"].as_str().unwrap_or_default(), 32);
    let image = learned["image"].as_str().unwrap_or_default().trim();
    if name.is_empty() || image.is_empty() {
        return None;
    }
    Some(LearnedAction {
        needs_companion: learned["needs_companion"] == true,
        motion: serde_json::from_value(learned["motion"].clone()).ok(),
        label: learned["label"].as_str().unwrap_or(&name).trim().chars().take(16).collect(),
        image: image.to_owned(),
        frames: learned["frames"].as_u64().map_or(6, |frames| frames.clamp(2, 12) as u32),
        // The drawing's version: the brain records it with the move (in the
        // shared record too), so every device names the same drawing alike.
        learned_at: learned["learned_at"].as_i64().filter(|at| *at > 0).unwrap_or(now),
        // Slugs keep their case.
        look: learned["look"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(64)
            .collect(),
        name,
    })
}

pub fn parse_reply(text: &str, now: i64) -> Reply {
    let Some(body) = block(text).or_else(|| bare_block(text)) else {
        let plain = text.trim();
        let short = !plain.contains('\n') && plain.chars().count() <= 60;
        return Reply {
            say: short.then(|| clean_say(plain)).flatten(),
            ..Default::default()
        };
    };
    let body = body.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    let value: Value = serde_json::from_str(body)
        .ok()
        .or_else(|| {
            let (start, end) = (body.find('{')?, body.rfind('}')?);
            serde_json::from_str(&body[start..=end]).ok()
        })
        .unwrap_or(Value::Null);
    let mut reply = Reply {
        structured: true,
        ..Default::default()
    };
    reply.skill_paths = serde_json::from_value(value["skill_paths"].clone()).unwrap_or_default();
    reply.companion = serde_json::from_value(value["companion"].clone()).ok();
    reply.behaviors = crate::pet_behavior::from_reply(&value["behaviors"], now);
    let rules = match &value["rules"] {
        Value::Array(list) => list.iter().collect(),
        Value::Object(_) => vec![&value["rules"]],
        _ => Vec::new(),
    };
    reply.rules = rules.into_iter().filter_map(|rule| crate::pet_rules::MoveRule::from_brain(rule, now)).collect();
    reply.feel = value["feel"].as_str().map(crate::pet_rules::feeling).filter(|feel| !feel.is_empty());
    reply.game_reply = Some(value["game_reply"].clone()).filter(|answer| !answer.is_null());
    // Habits and states ride along even on a quiet reply.
    if value["silent"] == true {
        return reply;
    }
    reply.say = value["say"].as_str().and_then(clean_say);
    reply.emote = value["emote"]
        .as_str()
        .map(|emote| emote.trim().to_lowercase())
        .filter(|emote| !emote.is_empty() && emote.len() <= 40);
    reply.mood = value["mood"].as_f64().map(|mood| (mood as f32).clamp(-3., 3.));
    let learned = match &value["learned"] {
        Value::Array(list) => list.iter().collect(),
        one => vec![one],
    };
    reply.learned = learned.into_iter().filter_map(|learned| learned_action(learned, now)).collect();
    reply.remind = remind_at(&value["remind"], now);
    let outfit = &value["outfit"];
    let text = |key: &str, max: usize| -> String { outfit[key].as_str().unwrap_or_default().trim().chars().take(max).collect() };
    let (label, prompt) = (text("label", 16), text("prompt", 400));
    if !prompt.is_empty() {
        reply.outfit = Some(OutfitRequest {
            label: if label.is_empty() { prompt.chars().take(8).collect() } else { label },
            prompt,
            image: Some(text("image", 1024)).filter(|image| !image.is_empty()),
        });
    }
    reply.game = crate::pet_games::invite(&value["game"]);
    reply.wear = value["wear"].as_str().map(|wear| wear.trim().chars().take(32).collect::<String>()).filter(|wear| !wear.is_empty());
    reply.diary = value["diary"]
        .as_str()
        .map(|text| text.trim().chars().take(600).collect::<String>())
        .filter(|text| !text.is_empty());
    reply
}

/// When a `remind` field fires, in unix seconds: `{"in": minutes}`, or
/// `{"at": "HH:MM"}` (the next such time, local) or `{"at": "YYYY-MM-DD HH:MM"}`.
fn remind_at(value: &Value, now: i64) -> Option<(i64, String)> {
    use chrono::{Local, NaiveDateTime, NaiveTime, TimeZone};
    let text: String = value["text"].as_str()?.trim().chars().take(120).collect();
    if text.is_empty() {
        return None;
    }
    if let Some(minutes) = value["in"].as_f64().filter(|minutes| *minutes > 0. && *minutes < 60. * 24. * 60.) {
        return Some((now + (minutes * 60.) as i64, text));
    }
    let at = value["at"].as_str()?.trim();
    let local = Local.timestamp_opt(now, 0).single()?;
    let when = if let Ok(time) = NaiveTime::parse_from_str(at, "%H:%M") {
        let today = local.date_naive().and_time(time);
        let mut when = Local.from_local_datetime(&today).single()?;
        if when.timestamp() <= now {
            when = Local.from_local_datetime(&(today + chrono::Duration::days(1))).single()?;
        }
        when
    } else {
        let parsed = NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M").ok()?;
        Local.from_local_datetime(&parsed).single()?
    };
    (when.timestamp() > now).then(|| (when.timestamp(), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZH: Lang = Lang { english: false };

    #[test]
    fn reads_a_block_wrapped_in_prose_and_fences() {
        let reply = parse_reply(
            "好的！\n<pet>```json\n{\"say\": \"主人辛苦啦\", \"emote\": \"Wave\", \"mood\": 9}\n```</pet>",
            0,
        );
        assert!(reply.structured);
        assert_eq!(reply.say.as_deref(), Some("主人辛苦啦"));
        assert_eq!(reply.emote.as_deref(), Some("wave"));
        assert_eq!(reply.mood, Some(3.));
    }

    #[test]
    fn reminders_and_diaries_are_read() {
        let reply = parse_reply(r#"<pet>{"say":"好","remind":{"in":30,"text":"开会"},"diary":"今天陪主人写代码"}</pet>"#, 1_000);
        assert_eq!(reply.remind, Some((1_000 + 1800, "开会".to_owned())));
        assert_eq!(reply.diary.as_deref(), Some("今天陪主人写代码"));
        let at = parse_reply(r#"<pet>{"remind":{"at":"2099-01-02 03:04","text":"x"}}</pet>"#, 1_000).remind.unwrap();
        assert!(at.0 > 1_000);
        assert!(parse_reply(r#"<pet>{"remind":{"at":"nonsense","text":"x"}}</pet>"#, 1_000).remind.is_none());
    }

    #[test]
    fn a_bare_json_reply_still_counts() {
        let reply = parse_reply("主人说得对！
{\"say\":\"凉快多啦～\",\"emote\":\"happy\",\"mood\":2}", 0);
        assert!(reply.structured);
        assert_eq!(reply.say.as_deref(), Some("凉快多啦～"));
        assert_eq!(reply.emote.as_deref(), Some("happy"));
    }

    #[test]
    fn silence_is_respected() {
        let reply = parse_reply("<pet>{\"silent\": true, \"say\": \"ignored\"}</pet>", 0);
        assert!(reply.structured);
        assert_eq!(reply.say, None);
    }

    #[test]
    fn plain_short_text_is_said_but_essays_are_not() {
        assert_eq!(parse_reply("嘿嘿～", 0).say.as_deref(), Some("嘿嘿～"));
        assert_eq!(parse_reply(&"长".repeat(200), 0).say, None);
        assert_eq!(parse_reply("line one\nline two", 0).say, None);
    }

    #[test]
    fn a_learned_move_is_sanitised() {
        let reply = parse_reply(
            r#"<pet>{"say":"学会啦","learned":{"name":"Big Stretch!","label":"伸懒腰","frames":40,"image":"/root/.hermes/pets/pet/actions/stretch.png"}}</pet>"#,
            7,
        );
        let learned = reply.learned.into_iter().next().unwrap();
        assert_eq!(learned.name, "bigstretch");
        assert_eq!(learned.frames, 12);
        assert_eq!(learned.learned_at, 7);
    }

    #[test]
    fn long_lines_are_trimmed_for_the_bubble() {
        let reply = parse_reply(&format!("<pet>{{\"say\":\"{}\"}}</pet>", "啊".repeat(200)), 0);
        assert_eq!(reply.say.unwrap().chars().count(), SAY_MAX + 1);
    }

    #[test]
    fn reports_carry_needs_events_and_the_reply_contract() {
        let vitals = Vitals::default();
        let notes = vec![("14:02".to_owned(), "「修 bug」完成了".to_owned())];
        let text = report_message(
            &Report {
                time: "14:05".into(),
                vitals: &vitals,
                asleep: false,
                owner: Some("活跃".into()),
                window: Some("Code · main.rs".into()),
                last_said: last_said_line(None, 0, ZH),
                notes: &notes,
                dropped: 3,
                glances: vec!["14:03 · Code · main.rs".into()],
                persona: None,
                evolution: None,
                addendum: None,
                diary: true,
                habits: None,
                games: None,
                games_skill: None,
            },
            ZH,
        );
        assert!(text.contains("饱腹 80"));
        assert!(text.contains("[14:02] 「修 bug」完成了"));
        assert!(text.contains("3 条已省略"));
        assert!(text.contains("附图") && text.contains("1. 14:03 · Code · main.rs"));
        assert!(text.contains("<pet>"));
    }

    #[test]
    fn birth_installs_the_skill_only_when_evolving() {
        let persona = Persona {
            name: "小可酱".into(),
            personality: "cheerful".into(),
            ..Default::default()
        };
        let birth = |evolve| Birth {
            persona: &persona,
            slug: "pet",
            evolve,
            evolve_cap: 0,
            screenshots: true,
            known_moves: Vec::new(),
            device: "TEST-PC".into(),
        };
        let with = birth_message(&birth(true), true, ZH);
        assert!(with.contains("小可酱") && with.contains("元气") && with.contains("pet-evolution"));
        assert!(with.contains("原样安装"));
        assert!(!birth_message(&birth(false), true, ZH).contains("原样安装"));
        assert!(SKILL_MD.starts_with("---\nname: pet-evolution") || SKILL_MD.starts_with("---\r\nname: pet-evolution"));
    }
}
