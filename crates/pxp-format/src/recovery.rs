// SPDX-License-Identifier: LGPL-2.1-or-later
//! Where a part's recovery data lives: one subfolder per part in the
//! per-user recovery folder.
//!
//! **Why (field test 2026-12-05).** Saving used to leave up to six files
//! beside a part: `.pxp`, `.lock`, `.journal`, `.bak1`, `.bak2`, `.bak3`
//! (and `.autosave`). The user asked for the part's folder to hold only the
//! part. The journal, the autosave and the backups now live in
//! [`recovery_root`] (`%LOCALAPPDATA%\PXP\Recovery` on Windows); only the
//! lock stays beside the part, because only a file next to the part warns
//! a second user opening it from a shared drive, and it is deleted when
//! the part is closed (`pxp_platform::FileLock`).
//!
//! **Layout.**
//!
//! ```text
//! <recovery root>/
//!   bracket-3f9c0a1b2c3d4e5f/     <file stem>-<hash of the part's full path>
//!     part-path.txt               the part's full path, for people and tools
//!     bracket.pxp.journal         unsaved committed transactions
//!     bracket.pxp.autosave        the last autosave of unsaved work
//!     bracket.pxp.bak1..3         previous saves, newest first
//! ```
//!
//! **The key.** The subfolder is named by the part's absolute path, with
//! its folder resolved through symbolic links, lower-cased on Windows and
//! macOS (whose file systems ignore case by default), and hashed with the
//! stable FNV-1a hash. So `C:\Parts\Bracket.pxp` and `c:\parts\bracket.pxp`
//! share one subfolder, and two parts with the same name in different
//! folders never do. A mistaken match (two files differing only in case on
//! a case-sensitive Mac volume) cannot apply the wrong work: a journal or
//! autosave is used only on the exact save it extends (save token).
//!
//! **Moving or renaming a part** outside PXP leaves its backups under the
//! old path's subfolder; Save As starts a new subfolder. Cleaning up
//! orphaned subfolders is a later task.
//!
//! **Older files.** Parts saved before this change have their side files
//! beside them. Opening such a part for editing moves them into the
//! recovery subfolder ([`RecoveryDir::adopt_legacy`]), so unsaved work is
//! still offered back.
//!
//! **Must never.** Lose a journal or an autosave while moving it: a file
//! is copied before the old one is removed, a SQLite hot journal travels
//! with its database, and a file is never moved over an existing one.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::FormatError;

/// Set once by [`set_recovery_root`].
static ROOT_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Uses `root` instead of the per-user recovery folder for the rest of
/// this process (tests, portable installs). Only the first call counts;
/// returns whether this one did.
pub fn set_recovery_root(root: PathBuf) -> bool {
    ROOT_OVERRIDE.set(root).is_ok()
}

/// The recovery folder in use: [`set_recovery_root`]'s, else
/// [`pxp_platform::recovery_root`] (which honours `PXP_RECOVERY_DIR`).
#[must_use]
pub fn recovery_root() -> PathBuf {
    ROOT_OVERRIDE
        .get()
        .cloned()
        .unwrap_or_else(pxp_platform::recovery_root)
}

/// Side files that used to sit beside the part, in the order they are
/// adopted. A SQLite rollback journal (`-journal`) must move with its
/// database, so it comes right after it.
const LEGACY_SUFFIXES: [&str; 6] = [
    ".journal",
    ".journal-journal",
    ".autosave",
    ".bak1",
    ".bak2",
    ".bak3",
];

/// One part's recovery subfolder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryDir {
    dir: PathBuf,
    part: PathBuf,
    file_name: OsString,
}

impl RecoveryDir {
    /// The subfolder for the part at `part` under [`recovery_root`]. Pure
    /// apart from resolving the part's folder; creates nothing.
    #[must_use]
    pub fn for_part(part: &Path) -> Self {
        Self::under(&recovery_root(), part)
    }

    /// As [`RecoveryDir::for_part`], under an explicit root.
    #[must_use]
    pub fn under(root: &Path, part: &Path) -> Self {
        let full = absolute_part_path(part);
        let mut key = full.to_string_lossy().into_owned();
        if cfg!(any(windows, target_os = "macos")) {
            key = key.to_lowercase();
        }
        let mut hasher = pxp_math::StableHasher::new();
        hasher.write_bytes(key.as_bytes());
        let file_name: OsString = part.file_name().map(OsString::from).unwrap_or_default();
        let stem = readable_stem(part);
        Self {
            dir: root.join(format!("{stem}-{:016x}", hasher.finish())),
            part: full,
            file_name,
        }
    }

    /// The subfolder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `<subfolder>/<part file name><suffix>`, e.g. `…/bracket.pxp.bak1`.
    #[must_use]
    pub fn file(&self, suffix: &str) -> PathBuf {
        let mut name = self.file_name.clone();
        name.push(suffix);
        self.dir.join(name)
    }

    /// The recovery journal.
    #[must_use]
    pub fn journal(&self) -> PathBuf {
        self.file(".journal")
    }

    /// The autosave copy.
    #[must_use]
    pub fn autosave(&self) -> PathBuf {
        self.file(".autosave")
    }

    /// Backup `n` (1 is the newest).
    #[must_use]
    pub fn backup(&self, n: usize) -> PathBuf {
        self.file(&format!(".bak{n}"))
    }

    /// Creates the subfolder and its `part-path.txt` if missing.
    ///
    /// # Errors
    /// [`FormatError::Io`] if the folder cannot be created.
    pub fn ensure(&self) -> Result<(), FormatError> {
        std::fs::create_dir_all(&self.dir)
            .map_err(crate::io("create recovery folder", &self.dir))?;
        let note = self.dir.join("part-path.txt");
        if !note.exists() {
            let text = format!("{}\n", self.part.display());
            std::fs::write(&note, text).map_err(crate::io("write", &note))?;
        }
        Ok(())
    }

    /// Removes the subfolder if nothing but `part-path.txt` is left in it.
    /// Best effort: a folder that cannot be listed or removed stays.
    pub fn remove_if_empty(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let only_note = entries
            .filter_map(Result::ok)
            .all(|e| e.file_name() == "part-path.txt");
        if only_note {
            let _ = std::fs::remove_file(self.dir.join("part-path.txt"));
            let _ = std::fs::remove_dir(&self.dir);
        }
    }

    /// Moves side files left beside `part` by earlier versions into this
    /// subfolder. A file whose new place is already taken is left where it
    /// is (nothing is overwritten). Returns the files moved.
    ///
    /// # Errors
    /// [`FormatError::Io`] if a file cannot be copied; the old file is then
    /// still in place.
    pub fn adopt_legacy(&self, part: &Path) -> Result<Vec<PathBuf>, FormatError> {
        let mut moved = Vec::new();
        for suffix in LEGACY_SUFFIXES {
            let old = crate::sidecar(part, suffix);
            let new = self.file(suffix);
            if !old.is_file() || new.exists() {
                continue;
            }
            self.ensure()?;
            move_file(&old, &new)?;
            moved.push(new);
        }
        Ok(moved)
    }
}

/// `part` as an absolute path with its folder resolved through symbolic
/// links. The part itself may not exist yet (a new part), so only the
/// folder is resolved; if even that fails, the plain absolute path is used.
fn absolute_part_path(part: &Path) -> PathBuf {
    let absolute = std::path::absolute(part).unwrap_or_else(|_| part.to_path_buf());
    match (absolute.parent(), absolute.file_name()) {
        (Some(folder), Some(name)) => {
            std::fs::canonicalize(folder).map_or_else(|_| absolute.clone(), |f| f.join(name))
        }
        _ => absolute,
    }
}

/// The part's file stem, cut to 40 characters of letters, digits, `-` and
/// `_`, so a person browsing the recovery folder can tell parts apart.
fn readable_stem(part: &Path) -> String {
    let stem: String = part
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if stem.is_empty() {
        "part".to_owned()
    } else {
        stem
    }
}

/// Moves `from` to `to`: a rename where possible, else (another drive) a
/// copy, flushed, then removal of the original.
fn move_file(from: &Path, to: &Path) -> Result<(), FormatError> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map_err(crate::io("copy", from))?;
    std::fs::File::open(to)
        .and_then(|f| f.sync_all())
        .map_err(crate::io("flush", to))?;
    std::fs::remove_file(from).map_err(crate::io("remove", from))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pxp-recovery-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn one_subfolder_per_part_path_named_for_people() {
        let root = temp("names");
        let parts = root.join("parts");
        std::fs::create_dir_all(parts.join("a")).unwrap();
        std::fs::create_dir_all(parts.join("b")).unwrap();
        let a = RecoveryDir::under(&root, &parts.join("a").join("Bracket v2.pxp"));
        let b = RecoveryDir::under(&root, &parts.join("b").join("Bracket v2.pxp"));
        assert_ne!(a.dir(), b.dir(), "same name, different folders");
        let name = a.dir().file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("Bracket_v2-"), "{name}");
        assert_eq!(name.len(), "Bracket_v2-".len() + 16);
        // Stable: the same path always gives the same subfolder.
        assert_eq!(
            a,
            RecoveryDir::under(&root, &parts.join("a").join("Bracket v2.pxp"))
        );
        assert_eq!(
            a.backup(1).file_name().unwrap().to_string_lossy(),
            "Bracket v2.pxp.bak1"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_relative_path_and_its_absolute_form_agree() {
        let root = temp("relative");
        let cwd = std::env::current_dir().unwrap();
        let rel = Path::new("some-part.pxp");
        assert_eq!(
            RecoveryDir::under(&root, rel),
            RecoveryDir::under(&root, &cwd.join(rel))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn letter_case_is_ignored_where_the_file_system_ignores_it() {
        let root = temp("case");
        let parts = root.join("parts");
        std::fs::create_dir_all(&parts).unwrap();
        let lower = RecoveryDir::under(&root, &parts.join("bracket.pxp"));
        let upper = RecoveryDir::under(&root, &parts.join("BRACKET.pxp"));
        assert_eq!(
            lower.dir() == upper.dir(),
            cfg!(any(windows, target_os = "macos"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_side_files_are_adopted_without_overwriting() {
        let root = temp("legacy");
        let part = root.join("old.pxp");
        std::fs::write(&part, b"part").unwrap();
        std::fs::write(crate::sidecar(&part, ".journal"), b"journal").unwrap();
        std::fs::write(crate::sidecar(&part, ".journal-journal"), b"hot").unwrap();
        std::fs::write(crate::sidecar(&part, ".bak1"), b"old bak1").unwrap();
        std::fs::write(crate::sidecar(&part, ".bak2"), b"old bak2").unwrap();
        let rec = RecoveryDir::under(&root.join("recovery"), &part);
        // A newer bak1 already in the recovery folder: kept, legacy left.
        rec.ensure().unwrap();
        std::fs::write(rec.backup(1), b"new bak1").unwrap();
        let moved = rec.adopt_legacy(&part).unwrap();
        assert_eq!(moved.len(), 3);
        assert_eq!(std::fs::read(rec.journal()).unwrap(), b"journal");
        assert_eq!(std::fs::read(rec.file(".journal-journal")).unwrap(), b"hot");
        assert_eq!(std::fs::read(rec.backup(2)).unwrap(), b"old bak2");
        assert_eq!(std::fs::read(rec.backup(1)).unwrap(), b"new bak1");
        assert!(!crate::sidecar(&part, ".journal").exists());
        assert!(
            crate::sidecar(&part, ".bak1").exists(),
            "not overwritten, not lost"
        );
        let note = std::fs::read_to_string(rec.dir().join("part-path.txt")).unwrap();
        assert!(note.trim_end().ends_with("old.pxp"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_emptied_subfolder_is_removed() {
        let root = temp("empty");
        let rec = RecoveryDir::under(&root, &root.join("p.pxp"));
        rec.ensure().unwrap();
        std::fs::write(rec.backup(1), b"x").unwrap();
        rec.remove_if_empty();
        assert!(rec.dir().exists(), "a backup is still there");
        std::fs::remove_file(rec.backup(1)).unwrap();
        rec.remove_if_empty();
        assert!(!rec.dir().exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
