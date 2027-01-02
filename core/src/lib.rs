#[cfg(target_os = "linux")]
pub mod appearance;
pub mod apps;
pub mod bangs;
pub mod calc;
pub mod clipboard;
pub mod config;
pub mod emoji;
pub mod files;
pub mod frecency;
#[cfg(test)]
mod fuzz_tests;
pub mod fuzzy;
pub mod ipc;
#[cfg(target_os = "linux")]
pub mod notify;
pub mod scripts;
pub mod system;
pub mod updates;
pub mod windows;

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
#[cfg(not(target_os = "windows"))]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "windows")]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(target_os = "windows")]
pub(crate) const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// Current wall-clock timestamp in whole Unix seconds.
pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Rename an unparseable user data file out of the way so a future save does
/// not silently destroy the original contents.
pub(crate) fn backup_corrupt_file(path: &Path) {
    if !path.is_file() {
        return;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".to_string());
    let ts = now_unix_secs();
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let backup = path.with_file_name(format!("{file_name}.corrupt.{ts}.{seq}"));
    let _ = fs::rename(path, backup);
}

/// Load a JSON data file, or start empty. A file that exists but cannot be read
/// or parsed is moved aside first.
pub(crate) fn load_json_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let parsed = match fs::read(path) {
        Ok(raw) => serde_json::from_slice(&raw).ok(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(_) => None,
    };
    parsed.unwrap_or_else(|| {
        backup_corrupt_file(path);
        T::default()
    })
}

/// Write bytes to `path` atomically via a unique sibling temporary file. When
/// `path` is a symlink, the file it points to is replaced and the link stays.
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_file_atomic_with(path, bytes, |_| {})
}

/// Like [`write_file_atomic`], but `configure` may adjust the [`OpenOptions`]
/// used to create the sibling temporary file. Callers that persist data worth
/// hiding from other local users (file names, clipboard contents) use this to
/// request owner-only permissions on Unix.
pub(crate) fn write_file_atomic_with(
    path: &Path,
    bytes: &[u8],
    configure: impl FnOnce(&mut OpenOptions),
) -> io::Result<()> {
    let resolved = if path.is_symlink() {
        fs::canonicalize(path).ok()
    } else {
        None
    };
    let path = resolved.as_deref().unwrap_or(path);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let pid = std::process::id();

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    configure(&mut options);

    let (tmp_path, mut file) = loop {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.{pid}.{nanos}.{seq}.tmp"));
        match options.open(&candidate) {
            Ok(f) => break (candidate, f),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };

    let write_result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(windows)]
    {
        use ::windows::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        use ::windows::core::PCWSTR;
        use std::os::windows::ffi::OsStrExt;

        let src: Vec<u16> = tmp_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let res = unsafe {
            MoveFileExW(
                PCWSTR(src.as_ptr()),
                PCWSTR(dst.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if let Err(err) = res {
            let _ = fs::remove_file(&tmp_path);
            return Err(io::Error::other(err.to_string()));
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(unix)]
const NIX_LD_LIBRARY_PATH_ENV: &str = "FLETCH_NIX_LD_LIBRARY_PATH";

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum LdLibraryPathAction {
    Unchanged,
    Remove,
    Set(std::ffi::OsString),
}

#[cfg(unix)]
fn clean_ld_library_path(
    current: Option<&std::ffi::OsStr>,
    nix_prefix: Option<&std::ffi::OsStr>,
) -> LdLibraryPathAction {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let Some(nix) = nix_prefix.filter(|v| !v.is_empty()) else {
        return LdLibraryPathAction::Unchanged;
    };
    let Some(cur) = current.filter(|v| !v.is_empty()) else {
        return LdLibraryPathAction::Remove;
    };

    let cur_bytes = cur.as_bytes();
    let nix_bytes = nix.as_bytes();

    if cur_bytes == nix_bytes {
        return LdLibraryPathAction::Remove;
    }
    if let Some(rest) = cur_bytes
        .strip_prefix(nix_bytes)
        .and_then(|tail| tail.strip_prefix(b":"))
    {
        return if rest.is_empty() {
            LdLibraryPathAction::Remove
        } else {
            LdLibraryPathAction::Set(std::ffi::OsString::from_vec(rest.to_vec()))
        };
    }

    // Fallback when another wrapper prepended to LD_LIBRARY_PATH after the Nix wrapper.
    let nix_parts: Vec<&[u8]> = nix_bytes
        .split(|&b| b == b':')
        .filter(|p| !p.is_empty())
        .collect();
    let mut kept = Vec::with_capacity(cur_bytes.len());
    for part in cur_bytes.split(|&b| b == b':') {
        if !part.is_empty() && !nix_parts.contains(&part) {
            if !kept.is_empty() {
                kept.push(b':');
            }
            kept.extend_from_slice(part);
        }
    }
    if kept.is_empty() {
        LdLibraryPathAction::Remove
    } else {
        LdLibraryPathAction::Set(std::ffi::OsString::from_vec(kept))
    }
}

/// Strip Fletch's Nix runtime `LD_LIBRARY_PATH` entries before spawning a child
/// process so system apps and user scripts keep their own library search path.
pub fn sanitize_child_env(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        let Some(nix) = std::env::var_os(NIX_LD_LIBRARY_PATH_ENV) else {
            return;
        };
        let cur = std::env::var_os("LD_LIBRARY_PATH");
        cmd.env_remove(NIX_LD_LIBRARY_PATH_ENV);
        match clean_ld_library_path(cur.as_deref(), Some(nix.as_os_str())) {
            LdLibraryPathAction::Unchanged => {}
            LdLibraryPathAction::Remove => {
                cmd.env_remove("LD_LIBRARY_PATH");
            }
            LdLibraryPathAction::Set(val) => {
                cmd.env("LD_LIBRARY_PATH", val);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

/// Async equivalent of [`sanitize_child_env`] for `tokio::process::Command`.
pub fn sanitize_tokio_child_env(cmd: &mut tokio::process::Command) {
    #[cfg(unix)]
    {
        let Some(nix) = std::env::var_os(NIX_LD_LIBRARY_PATH_ENV) else {
            return;
        };
        let cur = std::env::var_os("LD_LIBRARY_PATH");
        cmd.env_remove(NIX_LD_LIBRARY_PATH_ENV);
        match clean_ld_library_path(cur.as_deref(), Some(nix.as_os_str())) {
            LdLibraryPathAction::Unchanged => {}
            LdLibraryPathAction::Remove => {
                cmd.env_remove("LD_LIBRARY_PATH");
            }
            LdLibraryPathAction::Set(val) => {
                cmd.env("LD_LIBRARY_PATH", val);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

/// Spawn a command detached from Fletch with null stdio and reap it in a
/// lightweight background thread on Unix so it never turns into a zombie.
#[cfg(not(target_os = "windows"))]
pub(crate) fn spawn_detached(mut cmd: Command) -> io::Result<()> {
    sanitize_child_env(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        reap_child(child);
        Ok(())
    }

    #[cfg(not(unix))]
    {
        let _child = cmd.spawn()?;
        Ok(())
    }
}

#[cfg(unix)]
fn reap_child(child: std::process::Child) {
    use std::process::Child;
    use std::sync::{OnceLock, mpsc};
    use std::time::Duration;

    static REAPER: OnceLock<mpsc::Sender<Child>> = OnceLock::new();
    let tx = REAPER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Child>();
        let _ = std::thread::Builder::new()
            .name("fletch-reaper".to_string())
            .spawn(move || {
                let mut children: Vec<Child> = Vec::new();
                loop {
                    let incoming = if children.is_empty() {
                        match rx.recv() {
                            Ok(c) => Some(c),
                            Err(_) => break,
                        }
                    } else {
                        match rx.recv_timeout(Duration::from_secs(2)) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => None,
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                if children.is_empty() {
                                    break;
                                }
                                None
                            }
                        }
                    };
                    if let Some(c) = incoming {
                        children.push(c);
                    }
                    children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
                }
            });
        tx
    });
    let _ = tx.send(child);
}

/// Open a URL, file, directory, or shortcut on Windows without going through `cmd.exe`.
#[cfg(target_os = "windows")]
pub(crate) fn shell_execute_open(target: &std::ffi::OsStr) -> io::Result<()> {
    use ::windows::Win32::UI::Shell::ShellExecuteW;
    use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use ::windows::core::PCWSTR;
    use std::os::windows::ffi::OsStrExt;

    let wide: Vec<u16> = target.encode_wide().chain(std::iter::once(0)).collect();
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = res.0 as isize;
    if code <= 32 {
        return Err(io::Error::other(format!(
            "ShellExecuteW failed with code {code}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_file_with_invalid_utf8_is_moved_aside() {
        let dir = std::env::temp_dir().join(format!("fletch-bad-utf8-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        let broken = b"{\"items\":[\"\xff\"],\"entries\":{\"\xff\":0}}";
        let clips = dir.join("clipboard.json");
        let frecency = dir.join("frecency.json");
        for path in [&clips, &frecency] {
            fs::write(path, broken).expect("write");
        }
        assert!(
            clipboard::ClipboardHistory::load_from(&clips)
                .items
                .is_empty()
        );
        assert!(frecency::FrecencyStore::load_from(&frecency).is_empty());
        let kept: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .map(|e| e.expect("entry").path())
            .collect();
        let contents: Vec<_> = kept.iter().map(|p| fs::read(p).expect("read")).collect();
        let _ = fs::remove_dir_all(&dir);
        assert!(!kept.contains(&clips) && !kept.contains(&frecency));
        assert_eq!(contents, [broken, broken]);
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_symlink_updates_its_target() {
        let dir = std::env::temp_dir().join(format!("fletch-symlink-{}", std::process::id()));
        fs::create_dir_all(dir.join("dotfiles")).expect("create dir");
        let target = dir.join("dotfiles/config.json");
        let link = dir.join("config.json");
        fs::write(&target, "old").expect("write");
        std::os::unix::fs::symlink("dotfiles/config.json", &link).expect("link");
        write_file_atomic(&link, b"new").expect("save");
        let is_link = link.is_symlink();
        let saved = fs::read_to_string(&target).expect("read");
        let _ = fs::remove_dir_all(&dir);
        assert!(is_link);
        assert_eq!(saved, "new");
    }

    #[cfg(unix)]
    #[test]
    fn clean_ld_library_path_strips_only_nix_entries() {
        use std::ffi::{OsStr, OsString};

        let nix = OsStr::new("/nix/store/a/lib:/nix/store/b/lib");
        assert_eq!(
            clean_ld_library_path(Some(OsStr::new("/opt/lib")), None),
            LdLibraryPathAction::Unchanged
        );
        assert_eq!(
            clean_ld_library_path(Some(nix), Some(nix)),
            LdLibraryPathAction::Remove
        );
        assert_eq!(
            clean_ld_library_path(
                Some(OsStr::new(
                    "/nix/store/a/lib:/nix/store/b/lib:/opt/lib:/usr/local/lib"
                )),
                Some(nix),
            ),
            LdLibraryPathAction::Set(OsString::from("/opt/lib:/usr/local/lib"))
        );
        assert_eq!(
            clean_ld_library_path(
                Some(OsStr::new("/custom/lib:/nix/store/a/lib:/nix/store/b/lib")),
                Some(nix),
            ),
            LdLibraryPathAction::Set(OsString::from("/custom/lib"))
        );
        assert_eq!(
            clean_ld_library_path(None, Some(nix)),
            LdLibraryPathAction::Remove
        );
    }
}
