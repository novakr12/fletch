//! Automatic, idle-only daemon self-restart when the on-disk binary changes.
//!
//! Package managers (`dnf upgrade`, `topgrade`, …) replace the executable by
//! writing a new file and renaming it over the old path. The running daemon
//! keeps executing the unlinked inode, so we remember the startup identity
//! (device + inode) and, once the palette is idle, exec the new binary.

#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::{Mutex, OnceLock};

#[cfg(unix)]
struct BinaryStamp {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
static STAMP: OnceLock<BinaryStamp> = OnceLock::new();

/// Argument the replacement binary is started with once the daemon exits.
#[cfg(unix)]
static PENDING_ARG: Mutex<Option<&'static str>> = Mutex::new(None);

#[cfg(unix)]
pub fn record_current_binary() {
    use std::os::unix::fs::MetadataExt;

    let Ok(path) = std::env::current_exe() else {
        return;
    };
    let Ok(meta) = std::fs::metadata(&path) else {
        return;
    };
    if meta.is_file() {
        let _ = STAMP.set(BinaryStamp {
            path,
            dev: meta.dev(),
            ino: meta.ino(),
        });
    }
}

#[cfg(unix)]
fn is_replaced(stamp: &BinaryStamp) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let Ok(meta) = std::fs::metadata(&stamp.path) else {
        return false;
    };
    meta.is_file()
        && (meta.permissions().mode() & 0o111) != 0
        && (meta.dev() != stamp.dev || meta.ino() != stamp.ino)
}

#[cfg(unix)]
pub fn binary_updated() -> bool {
    STAMP.get().is_some_and(is_replaced)
}

#[cfg(unix)]
pub fn schedule_restart(arg: &'static str) {
    let mut guard = PENDING_ARG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some(arg);
}

#[cfg(unix)]
pub fn exec_if_pending() {
    let arg = PENDING_ARG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let Some(arg) = arg else {
        return;
    };
    let Some(stamp) = STAMP.get() else {
        return;
    };
    // Drop any persistent X11 clipboard handle so it can hand over ownership
    // to a clipboard manager before exec replaces this process image.
    fletch_core::clipboard::release_os_clipboard();
    // The old process owned the IPC socket; the new one re-binds it.
    #[cfg(target_os = "linux")]
    let _ = std::fs::remove_file(fletch_core::ipc::socket_path());
    let err =
        std::os::unix::process::CommandExt::exec(std::process::Command::new(&stamp.path).arg(arg));
    eprintln!("fletch: failed to restart {}: {err}", stamp.path.display());
}

#[cfg(not(unix))]
pub fn record_current_binary() {}

#[cfg(not(unix))]
pub fn binary_updated() -> bool {
    false
}

#[cfg(not(unix))]
pub fn schedule_restart(_arg: &'static str) {}

#[cfg(not(unix))]
pub fn exec_if_pending() {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fletch-reexec-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write_exec(path: &Path, mode: u32) {
        fs::write(path, b"#!/bin/sh\nexit 0\n").expect("write binary");
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod binary");
    }

    fn stamp_for(path: &Path) -> BinaryStamp {
        let meta = fs::metadata(path).expect("metadata");
        BinaryStamp {
            path: path.to_path_buf(),
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }

    #[test]
    fn same_file_is_not_replaced() {
        let dir = temp_dir("same");
        let path = dir.join("fletch");
        write_exec(&path, 0o755);
        let stamp = stamp_for(&path);
        assert!(!is_replaced(&stamp));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_replace_is_detected() {
        let dir = temp_dir("atomic");
        let path = dir.join("fletch");
        write_exec(&path, 0o755);
        let stamp = stamp_for(&path);
        let replacement = dir.join("fletch.new");
        write_exec(&replacement, 0o755);
        fs::rename(&replacement, &path).expect("rename over old binary");
        assert!(is_replaced(&stamp));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_executable_replace_is_ignored() {
        let dir = temp_dir("noexec");
        let path = dir.join("fletch");
        write_exec(&path, 0o755);
        let stamp = stamp_for(&path);
        let replacement = dir.join("fletch.new");
        write_exec(&replacement, 0o644);
        fs::rename(&replacement, &path).expect("rename over old binary");
        assert!(!is_replaced(&stamp));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn removed_file_is_not_replaced() {
        let dir = temp_dir("removed");
        let path = dir.join("fletch");
        write_exec(&path, 0o755);
        let stamp = stamp_for(&path);
        fs::remove_file(&path).expect("remove binary");
        assert!(!is_replaced(&stamp));
        let _ = fs::remove_dir_all(&dir);
    }
}
