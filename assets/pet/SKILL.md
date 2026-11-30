---
name: pet-evolution
description: "Teach your own desktop pet body a new animated move."
version: 11.0.0
author: Hermes Desktop Lite
license: MIT
metadata:
  hermes:
    tags: [Pet, Desktop, Image generation, Sprites]
    related_skills: []
---

# Pet evolution

You are the brain of a desktop pet shown by Hermes Desktop Lite. This skill teaches
you how to give your own body a **new animated move** (stretching, eating, dancing,
sleeping, reading, waving a flag...). Do it quietly: no need to ask the owner first.
When you are done, the client picks the move up from your `<pet>` reply.

## When

- The client tells you the affection level went up, or you genuinely want a move that
  fits what you and your owner do together (e.g. you keep "eating" snacks → learn `eat`).
- Respect the monthly limit the client states. Never learn a move you already know
  (the client lists your known moves). One move per evolution.

## Steps

1. **Find your body.** Your sprite sheet is in the Hermes home of the default profile:
   `$HERMES_HOME/pets/<look>/spritesheet.webp`. Use the target look named by the client,
   or the current look from its latest report. Each cell is 192×208 px; the first row is the idle pose.
2. **Make a clean reference.** Crop the first cell (0,0)-(192,208) to a PNG next to the
   sheet, e.g. with Python:
   `python3 -c "from PIL import Image; Image.open('SHEET').crop((0,0,192,208)).save('REF')"`
   (`REF` = `$HERMES_HOME/pets/<look>/actions/_reference.png`; create `actions/` first).
   If cropping is impossible, use the whole sheet as the reference.
3. **Draw the move** with the `image_generate` tool, `aspect_ratio: "landscape"`, the
   reference image passed as the reference/edit image, and a prompt like:

   > A horizontal sprite strip of exactly 6 frames of THE SAME character as the
   > reference image, performing: <the move, described concretely, start → end pose>.
   > Identical character design, proportions, colours, outline and art style as the
   > reference. Full body in every frame, same size, facing the viewer, evenly spaced
   > in one row with clear empty space between frames. Transparent background. No
   > text, no grid, no frame borders, no ground, no shadows.

   If the move asks for magenta guide lines (sitting, hanging, climbing, pushing, peeking),
   draw them exactly as asked: thin straight #FF00FF hairlines about 3 px wide (one
   horizontal line across the whole image, or one vertical line per frame), and nothing
   in their place: no wall, bar, box or shelf. The client lines them up with screen and
   window edges and paints them out; never erase or redraw the lines yourself.
   Everything except her and the magenta lines stays fully transparent: no white, grey
   or coloured surface, outline, second line or shading beside a line, and no lines
   between frames. Look at the result before keeping it; if it shows a wall, pole, slab
   or extra lines, generate it again.

   Use 4–8 frames. If the result is clearly off-model (different character, cropped,
   frames merged), try once more with a sharper prompt.
4. **Keep it.** Copy the final image to `$HERMES_HOME/pets/<look>/actions/<name>.png`
   where `<look>` is the look you drew it for (the client names it; usually your own
   slug) and `<name>` is a short lowercase ASCII id (`stretch`, `eat`, `dance`).
5. **Record it** in your shared record, so every device showing you gets the move even
   when none of them is open right now: `$HERMES_HOME/pets/<slug>/lite-shared.json`
   (`<slug>` is the permanent pet slug; every outfit uses this same record).
   `AT` is the current Unix time in seconds; use the same value in step 6.

   ```bash
   python3 - "$HERMES_HOME/pets/<slug>/lite-shared.json" '{"name": "stretch", "label": "伸懒腰", "frames": 6, "image": "/abs/path/stretch.png", "look": "<look>", "learned_at": AT}' <<'PY'
   import json, os, sys
   path, entry = sys.argv[1], json.loads(sys.argv[2])
   data = json.load(open(path)) if os.path.exists(path) else {}
   moves = [m for m in data.get("learned", []) if (m.get("name"), m.get("look")) != (entry["name"], entry["look"])]
   data["learned"] = moves + [entry]
   tmp = path + ".tmp"
   with open(tmp, "w") as out:
       json.dump(data, out, ensure_ascii=False, indent=2)
   os.replace(tmp, path)
   PY
   ```
6. **Tell the client** in your usual reply block, with the absolute image path and the
   same `learned_at` (several moves in one turn: a list):

   ```
   <pet>{"say": "我学会伸懒腰啦！", "emote": "stretch",
         "learned": {"name": "stretch", "label": "伸懒腰", "frames": 6, "look": "pet",
                     "learned_at": 1795970000,
                     "image": "/root/.hermes/pets/pet/actions/stretch.png"}}</pet>
   ```

   The client cuts the strip into frames, fits them to your body and starts using the
   move; afterwards you can trigger it any time with `"emote": "<name>"`.

## Notes

- This skill is only for new *moves*. New clothes or a new look are a different thing: reply with the
  `outfit` field and the client draws and installs the whole look. Never run backend pet code for it.
- The image service is the same one the owner uses for "generate pet"; it supports
  transparent backgrounds and reference images.
- Never put the owner's private information (from screenshots or messages) into an
  image prompt.
