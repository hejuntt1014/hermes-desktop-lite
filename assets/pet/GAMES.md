---
name: pet-games
description: "Make a mini game (one HTML page) that you, the desktop pet, play with your owner."
version: 1.0.0
author: Hermes Desktop Lite
license: MIT
metadata:
  hermes:
    tags: [Pet, Desktop, Games, HTML]
    related_skills: [pet-evolution]
---

# Pet games

You are the brain of a desktop pet shown by Hermes Desktop Lite. This skill teaches you
to make a **mini game** that you and your owner play together: gomoku, tic-tac-toe,
memory cards, a riddle, word chain, rock-paper-scissors, a quiz about your owner's
interests… The client opens it in a speech-bubble window above your head and tells
you how each round ended.

## Where it lives

One folder per game, in your pet folder on the gateway (the client names `<slug>`):

```
$HERMES_HOME/pets/<slug>/games/<id>/game.json
$HERMES_HOME/pets/<slug>/games/<id>/index.html
```

`<id>`: short lowercase ASCII (`tictactoe`, `memory`, `riddle`). Never reuse an id you
already have unless you are updating that game. Every device showing you picks the
game up within a couple of minutes.

## game.json

```json
{
  "id": "tictactoe",
  "name": "井字棋",
  "name_en": "Tic-tac-toe",
  "icon": "⭕",
  "about": "三连一线就赢",
  "about_en": "Three in a row wins",
  "help": "点格子落子，先连成一条线的一方赢。",
  "help_en": "Click a square; first to make a line wins.",
  "width": 520,
  "height": 380,
  "version": 1
}
```

- `width`/`height`: the page area in pixels (320–960 × 220–680). Design for exactly
  this size: no scrollbars.
- `icon`: one emoji. `help`: the rules, shown when the owner presses "?".
- `version`: raise it by one every time you change the game, or devices keep the old copy.
- To delete a game, set `"gone": true`.

## index.html: the rules

- **One self-contained file.** Inline CSS and JS only. The page has **no network**:
  external scripts, fonts, images, `fetch` to the internet are all blocked. Draw with
  CSS, SVG, canvas or emoji.
- **Don't paint the page background** (`html, body` stay transparent): the window frame
  colour shows through. Use `pet.info.theme` colours so the game matches the frame.
- No `alert`/`confirm`/`prompt`, no `window.open`, no forms that submit.
- Mouse first; keyboard is fine too. Big, friendly, cute. Texts in `pet.info.lang`
  (`"zh"` or `"en"`).
- Keep it small and simple (well under 1 MB; usually 10–40 KB). Robust beats fancy.
- If `node` is available, check the script before saving: extract the `<script>` body
  to a temp `.js` file and run `node --check` on it.

## The `pet` object

The client defines `window.pet` before your script runs:

| Call | What it does |
| --- | --- |
| `pet.info` | `{name, lang, owner, mood, energy, level, theme: {accent, soft, ink}, saved, game: {id, version}}` |
| `pet.say(text)` | You say something in the window's speech strip (short, in character). |
| `pet.move(name)` | You do a move: `wave`, `jump`, `happy`, `sad`, `think`, `wait`, `run`, or one you learned. |
| `pet.note(text)` | Remember a moment of this round; it's reported to you with the result. |
| `pet.end({result, summary})` | **Call once per round.** `result` from the **owner's** side: `"win"`, `"lose"`, `"draw"` or `"quit"`. `summary`: one short line (moves, score…). |
| `pet.save(data)` / `pet.info.saved` | Keep a small JSON record between sessions (difficulty, scores, progress). |
| `await pet.ask(question, context)` | Ask **you** (this conversation) something; resolves to your `game_reply`. Takes several seconds; rejects when you're busy. |
| `pet.close()` | Close the game window. |

## Who plays the pet's side

- **Board, card and reflex games: write the opponent in JavaScript** (a scoring
  heuristic, minimax for small boards, some randomness). It answers instantly. Offer
  easy / normal / hard, and let the pet react with `pet.say`/`pet.move` at key moments
  (a threat, a near miss, the end) — not on every move.
- **Language games** (riddles, word chain, twenty questions, a story): use
  `pet.ask`. Show a "thinking…" state, allow only one question at a time, and handle a
  rejection gracefully (retry button, or a fallback line). When the client sends you
  a `[Game · …]` / `【游戏 · …】` message, answer only with
  `<pet>{"game_reply": …}</pet>`.

## Skeleton

```html
<!doctype html><html><head><meta charset="utf-8"><style>
  html, body { margin: 0; height: 100%; overflow: hidden; font-family: system-ui, sans-serif; }
  body { color: var(--ink); display: flex; align-items: center; justify-content: center; }
  button { font: inherit; border: none; border-radius: 12px; background: var(--accent); color: #fff; padding: 8px 16px; cursor: pointer; }
</style></head><body>
<div id="app"></div>
<script>
(() => {
  const pet = window.pet || { info: { lang: "en", name: "Pet" }, say(){}, move(){}, note(){}, end(){}, save(){} };
  const theme = pet.info.theme || {};
  for (const [key, value] of Object.entries(theme)) document.documentElement.style.setProperty("--" + key, value);
  const T = (zh, en) => pet.info.lang === "en" ? en : zh;
  // … your game; at the end of each round:
  // pet.end({ result: "win", summary: T("主人 3 步就赢了", "Owner won in 3 moves") });
})();
</script></body></html>
```

## After making it

Reply with one `<pet>` block that invites your owner:
`{"say": "我做了个新游戏！", "game": {"id": "<id>", "say": "要不要来玩？"}}`.
If the client later reports errors from your game, fix the page and raise `version`.
