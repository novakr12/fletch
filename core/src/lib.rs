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

/// Write bytes to `path` atomically via a unique sibling temporary file.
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

/// Spawn a command detached from Fletch with null stdio and reap it in a
/// lightweight background thread on Unix so it never turns into a zombie.
#[cfg(not(target_os = "windows"))]
pub(crate) fn spawn_detached(mut cmd: Command) -> io::Result<()> {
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
