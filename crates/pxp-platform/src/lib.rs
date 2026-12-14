// SPDX-License-Identifier: LGPL-2.1-or-later
//! # pxp-platform: OS abstraction
//!
//! The only crate allowed to contain operating-system-specific code
//! (master prompt). Everything else asks this crate.
//!
//! ## Responsibility
//!
//! - [`FileLock`]: an advisory, exclusive lock on a sidecar file, so two
//!   sessions never write the same part. Backed by the OS (`flock` on Unix,
//!   `LockFileEx` on Windows) through `std::fs::File::try_lock`, so the lock
//!   is released automatically if the process dies. Releasing it deletes
//!   the lock file, safely (see [`FileLock`]).
//! - [`recovery_root`]: the per-user folder for recovery data (journals,
//!   autosaves, backups), so the folder a part lives in holds only the part.
//! - [`replace_file`]: durable, atomic replacement of a file by a fully
//!   written temporary file (fsync the data, rename over the target, fsync the
//!   directory on Unix).
//! - Later in Stage 0: locations of layered customer defaults, the per-user
//!   data and crash-report directories, high-DPI and IME hooks.
//!
//! ## Data flow
//!
//! Called by `pxp-format` (locks, saves) and later `pxp-diag` and `pxp-ui`.
//!
//! ## Invariants
//!
//! - After [`replace_file`] returns `Ok`, the target holds the complete new
//!   content even across a power cut; if it returns `Err` or the machine
//!   crashes during the call, the target holds either the old or the new
//!   content, never a mixture.
//! - A [`FileLock`] is held until it is dropped, and its holder has
//!   verified that the file it locked is the one at the lock's path.
//!
//! ## Must never
//!
//! - Contain domain logic.
//! - Panic because a path, permission or environment variable is missing.
#![forbid(unsafe_code)]

use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Stage of the master prompt in which this crate's remaining planned
/// functionality (defaults locations, DPI, IME) is scheduled. Shown by
/// `pxp-cli status`.
pub const PLANNED_STAGE: u8 = 0;

/// Errors from platform operations.
#[derive(Debug)]
pub enum PlatformError {
    /// Another process holds the lock. `holder` is the text the holder wrote
    /// into the lock file (process ID and host), if readable.
    Locked {
        /// The lock file.
        path: PathBuf,
        /// What the holder wrote ("pid N on host"), or empty when it cannot
        /// be read: Windows locks are mandatory, so other processes cannot
        /// read a locked file.
        holder: String,
    },
    /// An I/O error, with the path involved.
    Io {
        /// What was being done.
        action: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked { path, holder } if holder.is_empty() => {
                write!(f, "{} is in use by another session", path.display())
            }
            Self::Locked { path, holder } => {
                write!(
                    f,
                    "{} is in use by another session ({holder})",
                    path.display()
                )
            }
            Self::Io {
                action,
                path,
                source,
            } => {
                write!(f, "could not {action} {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for PlatformError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Locked { .. } => None,
        }
    }
}

fn io_err<'a>(
    action: &'static str,
    path: &'a Path,
) -> impl FnOnce(io::Error) -> PlatformError + 'a {
    move |source| PlatformError::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}

/// An exclusive advisory lock on a sidecar lock file.
///
/// Why a sidecar: parts are saved by writing a new file and renaming it over
/// the old one, which would orphan a lock held on the part file itself. The
/// lock file (`part.pxp.lock`) stays put across saves.
///
/// The OS lock, not the file's existence, is what counts: a crashed
/// session leaves its lock file behind, but never leaves the part locked,
/// and the next [`FileLock::try_acquire`] succeeds and takes the file over.
///
/// # Removing the lock file on release
///
/// Dropping a `FileLock` deletes the lock file, then releases the lock, so
/// a part closed normally leaves no `.lock` beside it (field test
/// 2026-12-05). Deleting a lock file is only safe with a check on the other
/// side, because of this race:
///
/// 1. Session A holds `part.pxp.lock`.
/// 2. Session B opens the same file and tries to lock it.
/// 3. A deletes the file and releases its lock; B's lock now succeeds, on a
///    file that no longer has a name.
/// 4. Session C creates a new `part.pxp.lock` and locks it: B and C both
///    believe they hold the part.
///
/// So after locking, [`FileLock::try_acquire`] checks that the file it
/// locked is still the file at the path (same device and inode on Unix;
/// on Windows, where std offers no stable file id, the same creation time
/// and the same length, which is made unique by a random-length note). If
/// it is not, it lets that lock go and tries again with the new file.
#[derive(Debug)]
pub struct FileLock {
    file: File,
    path: PathBuf,
}

impl FileLock {
    /// Tries to take the lock without waiting.
    ///
    /// # Errors
    /// [`PlatformError::Locked`] if another process holds it;
    /// [`PlatformError::Io`] if the lock file cannot be created or locked.
    pub fn try_acquire(path: &Path) -> Result<Self, PlatformError> {
        for attempt in 0..LOCK_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(LOCK_RETRY_DELAY);
            }
            if let Some(lock) = Self::attempt(path)? {
                return Ok(lock);
            }
        }
        Err(PlatformError::Io {
            action: "lock (the lock file kept being replaced)",
            path: path.to_path_buf(),
            source: io::Error::from(io::ErrorKind::WouldBlock),
        })
    }

    /// One locking attempt. `Ok(None)` means "try again": the file was
    /// being deleted by its previous holder, or the file we locked lost its
    /// name before we could check it (the race in the type's docs).
    fn attempt(path: &Path) -> Result<Option<Self>, PlatformError> {
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path);
        let mut file = match opened {
            Ok(f) => f,
            // Windows refuses to open a file whose deletion is pending
            // (the previous holder is releasing it): wait and retry.
            Err(e) if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied => {
                return Ok(None);
            }
            Err(e) => return Err(io_err("open lock file", path)(e)),
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let holder = std::fs::read_to_string(path)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                return Err(PlatformError::Locked {
                    path: path.to_path_buf(),
                    holder,
                });
            }
            Err(TryLockError::Error(e)) => return Err(io_err("lock", path)(e)),
        }
        // Record who holds it (informational; the OS lock is the truth).
        // The padding gives the file a length unlikely to match any other
        // lock file's, which is what the Windows identity check relies on.
        let note = format!(
            "pid {} on {}\n{}",
            std::process::id(),
            host_name(),
            " ".repeat(random_padding())
        );
        file.set_len(0).map_err(io_err("write lock file", path))?;
        file.write_all(note.as_bytes())
            .map_err(io_err("write lock file", path))?;
        file.flush().map_err(io_err("write lock file", path))?;
        if !locked_file_is_at_path(&file, path) {
            // We locked a file that was deleted under us. Dropping the bare
            // `File` releases that lock; it must not go through
            // `FileLock::drop`, which would delete the real lock file.
            drop(file);
            return Ok(None);
        }
        Ok(Some(Self {
            file,
            path: path.to_path_buf(),
        }))
    }

    /// The lock file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // Delete first, then unlock: while we still hold the lock nobody
        // else can take it, and anyone who opened the file meanwhile finds,
        // after locking, that it is no longer at the path, and retries
        // (`try_acquire`). Deleting can fail (a read-only folder, another
        // program holding the file open on Windows); the stale file is then
        // harmless, because the OS lock is what counts.
        let _ = std::fs::remove_file(&self.path);
        // Unlocking can only fail if the handle is already invalid; closing
        // the handle releases the lock in any case.
        let _ = self.file.unlock();
    }
}

/// Attempts at taking a lock whose file is being replaced, and the pause
/// between them: 20 × 25 ms, half a second at worst, far longer than a
/// release takes.
const LOCK_ATTEMPTS: u32 = 20;
const LOCK_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(25);

/// Whether `file` (open and locked) is the file currently named `path`.
fn locked_file_is_at_path(file: &File, path: &Path) -> bool {
    let (Ok(held), Ok(named)) = (file.metadata(), std::fs::metadata(path)) else {
        // No file at the path any more, or metadata unreadable: not ours.
        return false;
    };
    same_file(&held, &named)
}

/// Same device and inode: exact.
#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

/// Stable std has no file id on Windows (`file_index` is unstable), so
/// compare what is stable: creation time and length. The length includes
/// the holder's random padding, so two different lock files almost never
/// match. (Creation time alone is not enough: NTFS "tunnelling" gives a
/// file re-created under a just-deleted name the old file's creation time.)
#[cfg(not(unix))]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    a.len() == b.len() && a.created().ok() == b.created().ok()
}

/// 0 to 4095 spaces, from the standard library's random hash seed and the
/// clock (no extra dependency; this needs uniqueness, not security).
fn random_padding() -> usize {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    usize::try_from(h.finish() % 4096).unwrap_or(0)
}

/// The per-user folder for recovery data: recovery journals, autosaves and
/// backups of previous saves. Each part gets its own subfolder (chosen by
/// `pxp-format`), so the folder a part lives in holds only the part.
///
/// | OS | Folder |
/// | --- | --- |
/// | Windows | `%LOCALAPPDATA%\PXP\Recovery` |
/// | macOS | `~/Library/Application Support/PXP/Recovery` |
/// | Linux and others | `$XDG_STATE_HOME/pxp/recovery`, else `~/.local/state/pxp/recovery` |
///
/// `PXP_RECOVERY_DIR` overrides all of these (tests, portable installs).
/// With no usable home folder the system temporary folder is used.
#[must_use]
pub fn recovery_root() -> PathBuf {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = env("PXP_RECOVERY_DIR") {
        return dir;
    }
    let base = if cfg!(windows) {
        env("LOCALAPPDATA").map(|d| d.join("PXP").join("Recovery"))
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support/PXP/Recovery"))
    } else {
        env("XDG_STATE_HOME")
            .map(|d| d.join("pxp").join("recovery"))
            .or_else(|| env("HOME").map(|h| h.join(".local/state/pxp/recovery")))
    };
    base.unwrap_or_else(|| std::env::temp_dir().join("pxp-recovery"))
}

fn host_name() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "this computer".to_owned())
}

/// Durably replaces `target` with the already written file `temp`.
///
/// Steps: fsync `temp`'s data, rename it over `target` (atomic on every
/// supported OS; on Windows `std::fs::rename` replaces an existing file), then
/// on Unix fsync the containing directory so the rename itself survives a
/// power cut. `temp` must be on the same file system as `target` (put it in
/// the same directory).
///
/// # Errors
/// [`PlatformError::Io`] naming the failing step.
pub fn replace_file(temp: &Path, target: &Path) -> Result<(), PlatformError> {
    // Write access: Windows' FlushFileBuffers refuses read-only handles
    // ("Access is denied"); Unix accepts either.
    OpenOptions::new()
        .write(true)
        .open(temp)
        .and_then(|f| f.sync_all())
        .map_err(io_err("flush", temp))?;
    std::fs::rename(temp, target).map_err(io_err("replace", target))?;
    // Windows offers no directory-handle fsync; NTFS journals the rename.
    #[cfg(unix)]
    sync_parent_dir(target)?;
    Ok(())
}

#[cfg(unix)]
fn sync_parent_dir(path: &Path) -> Result<(), PlatformError> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(io_err("flush directory", dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pxp-platform-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn second_lock_is_refused_until_first_drops() {
        let dir = temp_dir("lock");
        let path = dir.join("part.pxp.lock");
        let first = FileLock::try_acquire(&path).unwrap();
        match FileLock::try_acquire(&path) {
            // Windows byte-range locks are mandatory: the holder's note is
            // unreadable to anyone else while the lock is held.
            Err(PlatformError::Locked { holder, .. }) => {
                assert!(holder.contains("pid") || (cfg!(windows) && holder.is_empty()));
            }
            other => panic!("expected Locked, got {other:?}"),
        }
        drop(first);
        assert!(!path.exists(), "the lock file is deleted on release");
        assert!(FileLock::try_acquire(&path).is_ok(), "released on drop");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stale_lock_file_from_a_crash_is_taken_over_and_then_removed() {
        let dir = temp_dir("stale");
        let path = dir.join("part.pxp.lock");
        // What a killed session leaves: the file, but no OS lock.
        std::fs::write(&path, "pid 1 on elsewhere\n").unwrap();
        let lock = FileLock::try_acquire(&path).unwrap();
        assert!(path.exists());
        drop(lock);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_identity_check_rejects_a_replaced_lock_file() {
        let dir = temp_dir("identity");
        let path = dir.join("part.pxp.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        assert!(locked_file_is_at_path(&file, &path));
        // Gone: not ours.
        // Windows without POSIX delete semantics keeps the name while a
        // handle is open; then there is nothing further to test.
        let _ = std::fs::remove_file(&path);
        if !path.exists() {
            assert!(!locked_file_is_at_path(&file, &path));
            // Replaced by another file (different length, later creation).
            std::fs::write(&path, "pid 2 on elsewhere, a different length\n").unwrap();
            assert!(!locked_file_is_at_path(&file, &path));
        }
        drop(file);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn many_sessions_racing_end_with_exactly_one_holder_at_a_time() {
        // Threads repeatedly take and release one lock. Each holder checks
        // that nobody else is inside at the same time; deletion on release
        // must never let two in at once.
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        let dir = temp_dir("race");
        let path = Arc::new(dir.join("part.pxp.lock"));
        let inside = Arc::new(AtomicU32::new(0));
        let taken = Arc::new(AtomicU32::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (path, inside, taken) = (path.clone(), inside.clone(), taken.clone());
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        if let Ok(lock) = FileLock::try_acquire(&path) {
                            assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0, "two holders");
                            taken.fetch_add(1, Ordering::SeqCst);
                            std::thread::yield_now();
                            inside.fetch_sub(1, Ordering::SeqCst);
                            drop(lock);
                        }
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert!(taken.load(Ordering::SeqCst) > 0);
        assert!(!path.exists(), "the last holder removed the file");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_recovery_root_is_a_per_user_folder() {
        // The override is an environment variable, which tests must not set
        // (it is process-wide); without it the root is under the user's
        // folders or the temporary folder, and named for PXP.
        if std::env::var_os("PXP_RECOVERY_DIR").is_none() {
            let root = recovery_root().to_string_lossy().to_lowercase();
            assert!(root.contains("pxp"), "{root}");
            assert!(root.ends_with("recovery"), "{root}");
        }
    }

    #[test]
    fn replace_file_swaps_content() {
        let dir = temp_dir("replace");
        let (target, temp) = (dir.join("a.pxp"), dir.join("a.pxp.tmp"));
        std::fs::write(&target, b"old").unwrap();
        std::fs::write(&temp, b"new").unwrap();
        replace_file(&temp, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!temp.exists());
        assert!(matches!(
            replace_file(&temp, &target),
            Err(PlatformError::Io { .. })
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
