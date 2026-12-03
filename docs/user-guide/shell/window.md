<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
# Starting PXP and the window layout

Run `pxp`, or `pxp part.pxp` to open a part straight away.

| Area | Where | What it does |
| --- | --- | --- |
| Ribbon | top | **File** menu, the active application's tabs, and command buttons grouped as in NX. Greyed buttons are planned; hover for "Planned for Stage N." |
| Top border bar | under the ribbon | Selection filter, Undo and Redo, the View menu, Dark theme, and the Command Finder (right) |
| Resource bar | left | Part Navigator, Assembly Navigator (Stage 1C) and Roles. Drag the tabs to re-dock or float them |
| Graphics window | centre | The model, the view triad (bottom-left), the WCS (XC/YC/ZC) and datum axes |
| Cue line | bottom | What to do next |
| Status line | bottom | What just happened. Warnings are amber and errors red |

The graphics window's tab shows the part's file name, with **(Modified)**
when there are unsaved changes. Without a usable GPU, PXP draws with the
operating system's software rasteriser and says so on the status line.
Large models are then slow.

## Getting a pane back

Panes can be dragged into other tab groups or out into floating windows,
so one can end up hidden behind another tab. **View › Panes** lists the
Graphics Window, Part Navigator, Assembly Navigator and Roles, ticked when
open:

- Click a ticked pane to bring it to the front of its group.
- Click an unticked pane to put it back where the default layout keeps it
  (navigators on the left, graphics on the right).
- Untick a navigator, or click the ✕ on its tab, to close it. The
  graphics window has no ✕ and cannot be closed: if it ever leaves the
  layout, PXP puts it back and says so on the status line.

**View › Reset Layout** restores the default layout in one step. Layouts
are not yet remembered between sessions.

## Help

**Help › About PXP** shows the version, the geometry kernel, the graphics
adapter and where crash reports are kept.

**Help › Keyboard Log** records every key press PXP receives while it is
open, with the modifiers, the physical key and the command that ran (or
"no command"). Use it when a shortcut does nothing: if pressing the
shortcut adds no line at all, another program took the key first (a
global hotkey); free it there, or give the command another shortcut in
[Customer Defaults](customer-defaults.md). **Copy** puts the log on the
clipboard for a bug report.
