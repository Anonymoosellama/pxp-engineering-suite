<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
# Applications

PXP is one program with several applications, as in NX. Switching changes
the ribbon and navigators. The part stays open, and nothing is copied or
reloaded.

| Application | Key | Stage |
| --- | --- | --- |
| Modeling | Ctrl+M | 0 (primitives), 1 (full) |
| Drafting | Ctrl+Shift+D | 2 |
| Manufacturing | Ctrl+Alt+M | 3 |
| Post Processor Generation | | 4 |
| Machine Kit Builder | | 4 |
| CAE | | 5 |

The **Application** ribbon tab lists them all. Shortcuts can be changed
in [Customer Defaults](customer-defaults.md).

Shortcuts match the key's label first and its position on the keyboard
second. On Windows, Ctrl+Alt is the same as AltGr, and some keyboard
layouts turn Ctrl+Alt+M into another character (µ on German layouts);
the position fallback still finds Ctrl+Alt+M. If a shortcut still does
nothing, open **Help › Keyboard Log** (see [the window](window.md#help)).

**Roles** (resource bar): Essentials shows the Home tab only, Advanced
every tab.
