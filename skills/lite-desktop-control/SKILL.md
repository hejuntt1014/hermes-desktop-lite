---
name: lite-desktop-control
description: Operate the user's Windows desktop from a remote Hermes gateway, target the right window, and verify desktop edits with fewer round trips.
version: 1.0.0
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
