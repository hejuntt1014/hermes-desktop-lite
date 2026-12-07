---
name: pet-evolution
description: "Teach your own desktop pet body a new animated move."
version: 23.0.0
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

1. **Find your body.** Your sprite sheet is in the pets folder:
   `$HERMES_HOME/pets/<look>/spritesheet.webp`. Use the target look named by the client,
   or the current look from its latest report. Each cell is 192×208 px; the first row is the idle pose.
2. **Make a clean reference.** Crop the first cell (0,0)-(192,208) to a PNG next to the
   sheet, e.g. with Python:
   `python3 -c "from PIL import Image; Image.open('SHEET').crop((0,0,192,208)).save('REF')"`
   (`REF` = `$HERMES_HOME/pets/<look>/actions/_reference.png`; create `actions/` first).
   If cropping is impossible, use the whole sheet as the reference.
3. **Draw the move with Hermes's configured sprite provider.** Run this in the
   gateway's installed Hermes Python environment, using the reference from step 2:

   ```python
   from pathlib import Path
   from agent.pet.generate import imagegen

   provider = imagegen.resolve_provider(require_references=True)
   strip = imagegen.generate(prompt, provider=provider, reference_images=[Path(reference_path)],
                             aspect_ratio="landscape", prefix="pet-action")[0]
   ```

   Use the returned file. On older installations without this module, Hermes's
   `image_generate` tool can do the same operation if it accepts a reference image.
   Report provider errors. Do not delegate to a separate CLI or image skill.
   A suitable prompt is:

   > A horizontal sprite strip of exactly 6 frames of THE SAME character as the
   > reference image, performing: <the move, described concretely, start → end pose>.
   > Identical character design, proportions, colours, outline and art style as the
   > reference. Full body in every frame, same size, facing the viewer, evenly spaced
   > in one row with clear empty space between frames. Transparent background. No
   > text, no grid, no frame borders, no ground, no shadows.

   If the move asks for magenta guide lines (sitting, hanging, climbing, pushing, pulling),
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

## Moving and combining poses

Draw ground travel (crawling, skating, tiptoeing) as a right-facing seamless stride, staying in place across the strip. The desktop mirrors it for travel to the left. In the same reply as `learned`, include a named behavior. Use its ID as the drawing's name to make the normal action travel. For example:

```json
{"behaviors":{"crawl":{"label":"匍匐前进","steps":[{"move":"crawl","to":"cursor","stride":0.45},{"pose":"think","ms":900}]}},"emote":"crawl"}
```

On a traveling drawing, include `"motion":{"kind":"along_surface","surfaces":["ground","window_top"],"stride_per_cycle":0.45}` in its learned entry in both the shared record and the reply. A travel step can omit `stride` to use that gait. A traveling drawing with no named routine advances on its current surface. Stride is painted body widths per animation cycle. Behaviors belong to the pet across outfits. To teach a new routine with existing poses, send just the behavior. To change where an existing move goes, keep its ID and replace its steps. The client stores and syncs these definitions. For a resting-cursor habit use `{"id":"creep-over","play":"crawl","on":"cursor_rest","cooldown":10}`. On a redraw, keep the move ID and drawing direction.

For a new routine choose a fitting trigger yourself and return a `rules` entry with the complete routine ID as `play`. Respect manual-only requests and disabled or deleted rules. A quiet upright greeting uses a tiptoe gait. Use `crawl` for hands-and-knees travel. For simultaneous gestures put the owner’s `owner_pose` in the same step as the companion’s `trick`. Draw each missing pose on its own actor.

## Your own companion animal

### Choreograph two actors

Return a reusable behavior with a `physics` step to teach a new contact, climb, carry or dismount. `owner` is the main pet and `companion` is the selected local household member. Put the member ticket only in the playback command. Each beat chooses the moving actor, a duration in milliseconds, and one motion. Both poses can change on the same beat. For example:

```json
{"behaviors":{"ride_along":{"label":"搭个便车","needs_companion":true,"steps":[{"physics":{"beats":[{"actor":"companion","ms":500,"motion":{"op":"touch","at":"hand"},"owner_pose":"offer_paw","owner_frame":2,"companion_pose":"move"},{"actor":"companion","ms":650,"motion":{"op":"attach","at":"shoulder"}},{"actor":"owner","ms":900,"motion":{"op":"place","offset":[0.4,0]},"owner_pose":"run","companion_pose":"idle"},{"actor":"companion","ms":600,"motion":{"op":"release"},"arc":0.35}]}}]}},"emote":"ride_along"}
```

- `touch` ends at a point on the other actor. `attach` keeps that contact while the other actor moves. Both take `at` on the partner and optional `contact` on the mover (default feet). Choose feet, belly, back, hand, elbow, shoulder, head, or an authored pair [x,y] for a specific drawing. x is in half painted widths toward the partner's starting side and y in painted heights above the feet. Each coordinate ranges from -1.5 to 1.5. Hold a gesture frame for a steady grip. Use successive touches for a path via intermediate points.
- `place` takes an offset [forward,up] from that actor's start in its own painted heights (each -2 to 2). `hold` preserves position and any link. `release` travels back to that actor's start. Place, touch or release on the attached actor ends its previous link. Either actor may lead. Release the first link before reversing roles. An optional `arc` of 0 to 1.5 adds lift in moving actor heights during travel.
- Poses persist until changed. `owner_pose` selects idle, run, or a learned drawing for the active outfit. Optional zero-based `owner_frame` holds a frame. `companion_pose` selects idle, move, eat, rest, or a lesson such as {"trick":"perch","drawing":"settle onto the shoulder, paws tucked","frames":4} for that member's current age. Match pose, body contact and travel direction. A clip accepts 1–32 beats, 1–30000 ms each, 120 s total. It settles both actors back at their starting positions after the final beat if needed. Use `rules.play` with the behavior ID for autonomous performance.

Your own household can have several members. Read the local household list in the desktop report. Each member has its own ticket, art, age and presence. When you want another animal, use the current adoption ticket: `companion: {ticket, care:"adopt", wish:{name,species,reason,looks:[...,...],preferred:0,temperament:"curious"}}`. You choose whether and whom to adopt. Use a member's ticket for feeding, recall, shelter, rename or lessons. For a routine emote directed at one member, include `companion: {ticket:"<member ID>"}`. To set the entire cast use `care:"show", members:["<id>", ...]` with a known member ticket; list both to have both outside. For group play use `care:"play", members:[all participating IDs]`. Shared behavior definitions and habit rules describe actions; keep personal member IDs in device commands only. Draw only the member, stage and asset from the matching drawing ticket.

You can choose an animal to raise. The desktop keeps your household on this device. It will ask for your wish and then for ONE drawing at a time, with a ticket, output path, pose, and reference. When asked for a wish, choose the species, name, two looks and your preferred look yourself, using your memories. Answer in the owner's language. Do not draw until the desktop sends the drawing request.

For a drawing request with `companion_draw.py` attached, run that file using the Hermes Python environment and pass the request JSON as standard input. When authoring a shared trick, describe a movement that another device’s animal could also perform. Keep the animal’s name, markings and reference image in its local drawing job.

For a drawing request, first check the requested path. Reuse the finished file if it exists. For companion art the desktop supplies a single Python drawing command using Hermes' own agent.pet.generate.imagegen provider. Run that command with the Hermes Python environment. Its postprocessor uses the pet atlas background remover and checks the transparent margins, opaque subject and frame separation before publishing a new PNG. Return its error if generation is unavailable; do not substitute a second CLI, image skill, or procedural drawing. For portraits draw an isolated full-body juvenile animal on a plain transparent background. For an adult portrait use the chosen juvenile portrait as reference, keeping markings, colours and eyes. For animation draw a single horizontal strip of the requested number of distinct whole-body poses, facing right, feet on one baseline, with empty gutters and transparent background. Use the specified life stage's portrait as reference. Draw only the companion. Save the result as a real RGBA PNG at the exact requested path and inspect it before reporting completion. Return the ticket and requested asset in the companion field as instructed. Keep household images out of the main pet gallery, wardrobe and learned-move list. Wait for the desktop before drawing the next asset.

If you want to catch and hold your animal, learn a seated or standing pose named `hold_companion`, with your cupped palms centered horizontally, about three-fifths of the way down your standing body. Keep this support point steady as you hold. Draw the owner alone so the local animal can occupy the space between the arms. A pose that physically needs your animal (holding it, feeding it from your hand) has `"needs_companion":true` on its learned record, shared record and redraws. An ordinary solo wave, jump or sit stays usable alone. Routines can include `{"together":"feed"}` (or play, rest, nuzzle, hug). A hug lets the selected animal hop into your cupped hands, stay, and hop back; use the same member ticket for `care:"hug"`. These steps automatically wait for contact and require the local animal. Mark an otherwise ambiguous two-actor routine with `"needs_companion":true`. For a new interactive pose that needs the other animal to respond, return a behavior with the same ID as the learned pose. Specify the companion’s response in a together or trick step, using owner_pose for a simultaneous named owner gesture. The presence flag alone only controls availability. Direct playback of the built-in offer_paw and hold_companion moves already coordinates both actors. Sync what the owner pet knows, never who lives on another device.

## Notes

- This skill is only for new *moves*. New clothes or a new look are a different thing: reply with the
  `outfit` field and the client draws and installs the whole look. Never run backend pet code for it.
- The image service is the same one the owner uses for "generate pet"; it supports
  transparent backgrounds and reference images.
- Never put the owner's private information (from screenshots or messages) into an
  image prompt.
