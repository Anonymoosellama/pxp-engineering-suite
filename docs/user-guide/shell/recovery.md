<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
# Recovery, autosave and crash reports

- **Only the part in your folder**: a part you have closed leaves just
  `part.pxp` in its folder. While it is open, a small `part.pxp.lock`
  sits beside it, so a second PXP (yours, or a colleague's on a shared
  drive) opens it read-only instead of writing over your work. It is
  deleted when you close the part or exit PXP. After a crash it stays
  until you next open and close the part; it never keeps the part locked.
- **Recovery folder**: the journal, the autosave and the backups live in a
  per-user folder, one subfolder per part (named after the part, plus a
  code for its full path, with a `part-path.txt` inside):

  | OS | Recovery folder |
  | --- | --- |
  | Windows | `%LOCALAPPDATA%\PXP\Recovery` |
  | macOS | `~/Library/Application Support/PXP/Recovery` |
  | Linux | `~/.local/state/pxp/recovery` |

  `PXP_RECOVERY_DIR` moves it (for example for a portable install). Parts
  saved by earlier versions have their old side files moved in the first
  time you open them.
- **Recovery journal**: every committed action is written to
  `part.pxp.journal` (recovery folder) before the command returns. If PXP stops before you
  save (a crash, a power cut, a killed process), the next open offers
  **Restore unsaved work**, which brings back everything up to the last
  committed action.
- **Autosave**: every 5 minutes (the `autosave_minutes` customer default),
  a modified part is copied to `part.pxp.autosave` (recovery folder). This
  copy is used only if the journal is lost or damaged. Saving removes it.
- **Backups**: each save keeps the previous save as `part.pxp.bak1`, up to
  three (`bak1` newest), in the recovery folder. To go back to one, copy
  it out, rename it to end in `.pxp`, and open it. Moving or renaming a
  part outside PXP leaves its old backups under the old name's subfolder.
- **Crash reports**: if PXP panics, a text report is written to your own
  computer. Nothing is sent anywhere. **Help** shows the folder, and
  `pxp-cli crashes` lists the reports (`--clear` deletes them). Reports
  contain the error, where it happened and the program version, but no
  part contents. Read a report before you share it.
