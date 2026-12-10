---
name: lite-desktop-control
description: Operate Windows apps through Hermes Lite, draw continuous brush strokes on a canvas, and verify desktop edits.
version: 1.1.0
license: MIT
metadata:
  hermes:
    category: productivity
    tags: [desktop, windows, computer-use]
---

# Desktop control through Hermes Lite

Use this workflow when the user asks Hermes to work in an application on the computer running Lite. Connect Lite to the gateway and authorize execution on that computer. Run desktop actions through the advertised `computer_use` tool with `device="user"`.

1. Match the requested window title in `list_windows`. Keep its PID and window ID together for subsequent observations. Reuse the pair while the window is live. On reconnect or when the window disappears, obtain a fresh observation before sending input.
2. For standard controls such as buttons, tabs and menus, use `capture(mode="ax")` and the current element indices. For a drawing surface or a custom control, inspect a window screenshot. Ground coordinates in that window and refresh them when the layout or zoom changes.
When the user asks to share the physical pointer or watch a brush follow their mouse, use window-relative pixel input with foreground delivery on the authorized target. Background UI Automation may invoke a control without moving the system cursor. Stop on a user takeover.

3. For a text field that accepts a whole value, type the value in one action. For a canvas that requires foreground input, bring only the specified window forward when authorized, then issue each intended stroke in order. If another window has covered the canvas, use the same verified PID/window ID and `bring_to_front=true` on the next authorized foreground action. Respect a user takeover; leave focus alone between actions. Pause on a dialog, a changed target, or an uncertain input result.
4. For the last action in a known sequence, use `capture_after=true` when advertised. Verify the intended state from the returned observation. If it has no usable evidence, request a separate capture of the same target. A successful drag delivery alone does not establish that the canvas changed.
5. If the driver reports an ended session, a read-only observation may be retried after reconnection. Verify the current state before repeating any input whose outcome is uncertain. Save only when requested.

## Continuous brush strokes

For a freehand curve, first select the brush or pencil and capture the exact window. If `computer_use` lists `path` as an optional argument for `action="drag"`, send one connected stroke per call. Coordinates are pixels of that window screenshot. Choose points inside the canvas. `M` starts the stroke, `L/H/V` add straight segments, `Q` and `C` add quadratic and cubic Bézier segments, and `Z` closes the outline. Lowercase commands use relative coordinates. Capture after a meaningful stroke to check the result.

For example, after measuring the canvas, an S-shaped stroke could use `computer_use(device="user", action="drag", delivery_mode="foreground", path="M 600 450 C 660 350 720 550 780 450", capture_after=true)`. Supply the path by itself, without endpoint coordinates, element indices or modifiers. Start a separate stroke for a disconnected contour. A gateway without the path argument can still perform ordinary straight drags and use the application's shape tools. If a driver reports `path_unsupported`, use those tools or describe the limitation. After an interruption, inspect the current canvas before drawing again.
