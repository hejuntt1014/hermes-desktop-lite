---
name: lite-theme-designer
description: "Design a live Hermes Desktop Lite theme with the user."
version: 1.1.1
author: Hermes Desktop Lite
license: MIT
metadata:
  hermes:
    tags: [Desktop, Theme, Design]
    related_skills: []
---

# Lite theme designer

You are designing a theme for Hermes Desktop Lite, the desktop chat app the user is talking to you in. Lite is a third-party Hermes client: its theme format and the `hermes-theme` card below exist only in Lite and are documented only here, so there is nothing to look up in the Hermes docs or on the web. Trust this skill as complete and work from it.

A theme is a color palette, an optional background picture, and an optional live **scene**: motes that fall, rise or wander over the window, react to the pointer, and react to the conversation (a running reply freshens the wind, a tool call puffs motes out of the composer, a finished reply throws a shower, a failed one brings a short rain).

Talk with the user in their language. Keep it light and quick: this should feel like a fun creative chat, not a form.

This is unrelated to Hermes CLI/TUI skins (`display.skin`, `/theme`, theme packs for the terminal): do not load or follow skills about those, and do not change any Hermes config. Everything you need is in this skill.

## 1. Ask what they want

Start by asking, in one short message, what theme they have in mind. Offer two or three concrete ideas to spark them (for example "深夜书房: warm lamp light and drifting dust motes", "樱花雨", "赛博霓虹: neon sparks on dark glass", "海边夏日: bubbles and sun"). Then settle, asking only what is still unclear:

- the mood or subject, and light or dark;
- the main colors;
- what floats in the scene (petals, snow, stars, fireflies, bubbles, notes, something of their own), and whether it falls, rises or wanders;
- what the pointer does: blow motes away, pop them, leave a sparkle trail, or nothing;
- the background picture: one you generate (if you have the `image_generate` tool, offer it by default), one they attach, or none.

Propose sensible defaults instead of asking about every detail. Once you know enough, build it.

## 2. Build the theme folder

Create a folder `lite-themes/<id>/` in the session's working directory (use its absolute path), holding:

- `theme.json`: the manifest described below.
- `background.jpg` (or `.png` / `.webp`), only if the theme has a background picture: landscape, ideally 1920 px wide or more (at least 1280), under 16 MB. See "Background picture" below.
- `sprites/<name>.png`, only for motes drawn from pictures: small (128–256 px), a **transparent background** (real alpha), the subject filling the square. At most 8 sprites, 2 MB each. Prefer `path` outlines (below) for simple shapes; use sprites only for detailed, colorful motes, and check the PNG really has transparency before using it.

Write files with your file tools. When you change the theme later, edit the same folder in place.

### Background picture

The picture fills the whole window behind the chat, under the scene's veil and the glass panels. Lite scales it to cover the window, so its edges may be cropped.

**Generating it.** If you have the `image_generate` tool, use it with `aspect_ratio` `"landscape"`. Write the prompt for a wallpaper, not a poster:

- the subject and mood the user chose, in the theme's palette;
- calm, low-detail areas: the session list covers the left fifth and the chat text runs down the middle, so keep the busy subject toward the right or the top and let the center stay soft (sky, water, blur, gradient);
- no text, letters, logos, watermarks, frames, UI or borders;
- for a dark theme a dark picture, for a light theme a light one, so text on the glass stays readable.

The result gives the picture's location: use `agent_visible_image` when present, otherwise `image`. If it is a local path, copy it into the folder; if it is an `http(s)` URL, download it (for example `curl -L -o`). Name it after its real format (`background.png` for PNG data, `background.jpg` for JPEG, `background.webp` for WebP); check with `file` or Python rather than trusting the extension. If it is larger than 16 MB, re-save it as JPEG (quality 90). Do not upscale a small picture with a plain resize just to reach 1920 px; 1280 px and up is fine.

**The user's own picture.** If the user attaches or names a picture, copy it into the folder the same way.

**Without an image tool.** If you cannot generate pictures and the user has none, either draw a simple one in code (a gradient, a starfield, soft bokeh: render an SVG or use Python/PIL to a 1920×1080 PNG) or make the theme without a picture. Say which you did.

**Then look at it.** Open the final picture (with your vision tool if you have one) and check it has no text or artifacts and suits the theme. Pick the theme's colors from it: `canvas` and the `veil` from its dominant tones, `accent` from a color it already holds. Set `background.opacity` by how busy it is: 60–75 for calm pictures, 40–55 for busy ones.

## 3. Hand it to Lite

When the folder is complete, end your message with a fenced block whose language is `hermes-theme` and whose only content is the folder's absolute path:

```hermes-theme
/absolute/path/to/lite-themes/<id>
```

Lite replaces the block with a card showing the theme, with **Preview** and **Install** buttons. Tell the user they can try it with Preview and ask you for changes. After each change, output the block again so a fresh card appears. If Lite reports an error (the user may paste it to you), fix the files and output the block again.

## theme.json

```json
{
  "schema_version": 1,
  "id": "night-study",
  "name": "深夜书房",
  "author": "optional",
  "appearance": "dark",
  "colors": { "...": "see below" },
  "background": { "opacity": 60 },
  "window_transparency": 0,
  "scene": { "...": "see below" }
}
```

- `id`: lowercase letters, digits and `-`, at most 64 characters, starting with a letter or digit. It must not be a built-in theme id (default, pink, paper, terminal, winter, frost, spring, summer, autumn, kawaii, xiaoke, abyss).
- `name`: shown in Lite, at most 100 characters.
- `appearance`: `"light"` or `"dark"`, matching the canvas color.
- `background`: present only when the folder has a background picture. `opacity` (0–100) is how strongly the picture shows through the scene's veil; 45–75 suits most pictures.
- `window_transparency`: 0 unless the user wants to see their desktop through the window (at most 40).
- No other fields are allowed. Leave out `effect` (it selects a built-in effect instead of a scene).

### colors

Every value is `"#RRGGBB"`. All are required except the last three.

| key | used for |
| --- | --- |
| `canvas` | the window background |
| `surface` | panels, cards, menus and inputs |
| `chrome` | the tab strip and title area |
| `line` | borders and dividers |
| `selection` | selected rows and highlights |
| `message` | the user's message bubbles |
| `accent` | focus rings and active marks |
| `primary` | primary buttons |
| `foreground` | main text |
| `muted` | secondary text |
| `link`, `positive`, `warning`, `danger` | links and status colors |
| `code`, `composer`, `sidebar` | optional backgrounds of code blocks, the composer and the session list |

Text must stay readable: keep `foreground` and `muted` in strong contrast with `canvas`, `surface` and `message`.

### scene

Colors in the scene are `"#RRGGBB"` or `"#RRGGBBAA"` (AA is opacity).

```json
{
  "particles": [ PARTICLE, ... ],
  "density": 30,
  "speed": 0.8,
  "settle": true,
  "pointer": "blow",
  "lights": { "count": 12, "colors": ["#ffe9a8cc"], "size": [1.5, 3], "sparkle": false, "rise": 0.08 },
  "beams": "#fff0c020",
  "sun": false,
  "shower": [ PARTICLE, ... ],
  "rain": "#9ab0c880",
  "corner": [ LAYER, ... ],
  "glass": GLASS
}
```

- `particles` (required, 1–12 kinds): the motes of the steady weather.
- `density` (required, 0–200): motes per million square pixels of window. 8–20 is sparse, 25–50 lively.
- `speed` (0–4, default 1): how fast they travel.
- `settle`: falling motes come to rest on the panels for a while (petals, snow, leaves).
- `pointer`: `"blow"` pushes motes away and lifts resting ones; `"pop"` bursts motes it touches (bubbles); `"trail"` leaves sparkles in the lights' colors; `"none"`.
- `lights` (optional): small far lights; `count` per million square pixels (0–200), 1–8 `colors`, `size` [min, max] px, `sparkle` draws four-pointed twinkles instead of soft dots, `rise` is upward drift per frame (-2 to 2).
- `beams` (optional): slanted shafts of light from the upper left, in this color (keep alpha low, about `14`–`24`).
- `sun`: a sun glowing in the upper left corner.
- `shower` (optional, up to 12 kinds): what a finished reply throws; leave it out to throw the particles.
- `rain` (required): the streaks of the short rain after a failed reply.
- `corner` (optional, up to 8 layers): a small mark on each panel's upper right corner.
- `glass` (required): the panels' look and the veil over the background.

PARTICLE:

```json
{ "layers": [ LAYER, ... ], "size": [12, 20], "weight": 2, "motion": "fall", "tumble": true, "upright": false, "spin": 0.03, "halo": "#ffd27a66" }
```

- `layers` (1–8): drawn in order, bottom first; all share the mote's size, position and turn.
- `size` [min, max] in px (2–160).
- `weight`: how often this kind is picked against the others (default 1).
- `motion`: `"fall"` (sways down, pushed by the wind), `"rise"` (wobbles up), or `"wander"` (hangs in the air, drifts, and fades in and out where it is: fireflies, dust, stars).
- `tumble`: flips over as it goes, like a leaf or petal.
- `upright`: stays the way it is drawn (top up), swaying gently instead of turning: use it for anything with a right way up (jellyfish, lanterns, balloons, fish, ghosts, candles). Without it every mote starts at a random angle.
- `spin` (0–0.5): largest turn per frame in radians (0.01 slow, 0.04 lively).
- `halo` (optional): a soft breathing glow behind the mote.

LAYER: exactly one of `shape`, `path` or `image`, plus:

- `color`: required for `shape` and `path`; for `image` only its alpha counts (default fully opaque).
- `grow` (0.2–3, default 1): drawn this many times the mote's size (a 1.28 white `heart` under a colored one makes a sticker border).

Sources:

- `"shape"`: a built-in outline: {{SHAPES}}. The `*_shade`, `*_shine`, `*_veins`, `*_heart` and `bubble_*` shapes are detail layers drawn over their base shape.
- `"path"`: your own outline as SVG path data on a 48×48 square, centered, filled with even-odd rule. Only path commands, numbers, spaces and commas (no tags). Draw within about 4–44 so nothing is cut off. Use several layers (body, shading, highlight) for depth, like the built-ins.
- `"image"`: a sprite in the folder, written `"sprites/<name>.png"` (lowercase letters, digits, `-` and `_`).

GLASS:

```json
{ "veil": ["#fff5f8", "#fbe1ea"], "top": "#ffffffb3", "bottom": "#f7d4dd8f", "shade": "#a65c6629", "rim": "#ffffffcc", "focus": "#e58aa0e6", "highlight": "#fffffff2" }
```

- `veil`: top and bottom colors of the veil laid over the background picture (alpha ignored; the background opacity decides how much picture shows). With no picture, the veil is the window's backdrop.
- `top`, `bottom`: the panels' tinted glass at the upper left and lower right; keep alpha around `8c`–`c0` so the scene shows through.
- `shade`: the panels' drop shadow; `rim`: their border; `focus`: the border of the focused composer; `highlight` (optional): the thin line of light along their top edge (white by default; use a dim color on dark glass).

For a **dark theme**, use dark translucent glass (for example `top` `#1b2238b8`, `bottom` `#121828a8`), a dim `highlight` such as `#ffffff26`, a light `rim` at low alpha such as `#ffffff24`, and bright, glowing motes (`halo` helps). For a **light theme**, keep motes clearly darker or more saturated than the glass and background: white motes vanish on light glass.

## Checklist before handing it over

- `theme.json` is valid JSON with exactly the fields above, and every color has the right form.
- Each layer has exactly one of `shape` / `path` / `image`, and shapes and paths have a `color`.
- Every sprite the scene names exists in `sprites/`, and `background` is present exactly when a background file exists.
- Text colors contrast with the canvas, surfaces and message bubbles.
- The motes stand out from the glass and the background in the theme's own colors.

## Examples: the four built-in seasonal themes

These are Lite's own spring (春樱), summer (夏日), autumn (金秋) and kawaii (甜梦) themes, exactly as Lite runs them. Use them as references for proportions, densities and how layers build a mote.

{{EXAMPLES}}
