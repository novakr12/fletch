use super::{MAX_OUTPUT_BYTES, ScriptCommand, ScriptEvent, ScriptMode, ScriptOutput};
#[cfg(unix)]
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

const STREAM_CHANNEL_CAPACITY: usize = 256;
const OUTPUT_GRACE: Duration = Duration::from_secs(1);
#[cfg(unix)]
const STOP_GRACE: Duration = Duration::from_secs(3);
#[cfg(unix)]
const STOP_POLL: Duration = Duration::from_millis(20);
#[cfg(unix)]
const PTY_POLL_MS: libc::c_int = 100;

#[cfg(unix)]
static RUNNING_GROUPS: Mutex<Vec<i32>> = Mutex::new(Vec::new());

#[cfg(unix)]
fn track_group(pgid: i32) {
    RUNNING_GROUPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(pgid);
}

#[cfg(unix)]
fn forget_group(pgid: i32) {
    RUNNING_GROUPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&running| running != pgid);
}

#[cfg(unix)]
fn signal_group(pgid: i32, signal: libc::c_int) -> bool {
    unsafe { libc::kill(-pgid, signal) == 0 }
}

#[cfg(unix)]
async fn stop_group(pgid: i32, leader_exit: impl Future) {
    signal_group(pgid, libc::SIGTERM);
    let ended = tokio::time::timeout(STOP_GRACE, async {
        leader_exit.await;
        while signal_group(pgid, 0) {
            tokio::time::sleep(STOP_POLL).await;
        }
    })
    .await;
    if ended.is_err() {
        signal_group(pgid, libc::SIGKILL);
    }
}

#[cfg(unix)]
pub fn stop_running_scripts() {
    let groups = RUNNING_GROUPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    stop_groups(&groups);
}

#[cfg(unix)]
fn stop_groups(groups: &[i32]) {
    for &pgid in groups {
        signal_group(pgid, libc::SIGTERM);
    }
    let deadline = std::time::Instant::now() + STOP_GRACE;
    while groups.iter().any(|&pgid| signal_group(pgid, 0)) {
        if std::time::Instant::now() >= deadline {
            for &pgid in groups {
                signal_group(pgid, libc::SIGKILL);
            }
            break;
        }
        std::thread::sleep(STOP_POLL);
    }
}

async fn time_limit(timeout_secs: u64) {
    if timeout_secs == 0 {
        std::future::pending::<()>().await;
    }
    tokio::time::sleep(Duration::from_secs(timeout_secs)).await;
}

#[cfg(unix)]
fn is_input_hidden(pty: libc::c_int) -> bool {
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    let read = unsafe { libc::tcgetattr(pty, &mut term) };
    read == 0 && term.c_lflag & libc::ECHO == 0 && term.c_lflag & libc::ICANON != 0
}

pub struct StreamingScript {
    pub events: mpsc::Receiver<ScriptEvent>,
    pub stdin: Option<mpsc::UnboundedSender<Vec<u8>>>,
    pub cancel: oneshot::Sender<()>,
}

/// Decode complete UTF-8 prefixes from `carry`, retaining up to 3 trailing
/// incomplete multi-byte bytes for the next chunk.
fn decode_utf8_streaming(carry: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut start = 0usize;
    while start < carry.len() {
        match std::str::from_utf8(&carry[start..]) {
            Ok(valid) => {
                out.push_str(valid);
                start = carry.len();
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    // Safety: guaranteed valid UTF-8 up to `valid_len`.
                    let slice =
                        unsafe { std::str::from_utf8_unchecked(&carry[start..start + valid_len]) };
                    out.push_str(slice);
                    start += valid_len;
                }
                match err.error_len() {
                    Some(invalid_len) => {
                        out.push('\u{FFFD}');
                        start += invalid_len;
                    }
                    None => {
                        // Incomplete multi-byte sequence at end of buffer; keep it.
                        break;
                    }
                }
            }
        }
    }
    carry.drain(..start);
    out
}

/// Run a script command to completion with timeout and 64 KB output cap per stream.
/// Drains remaining output after the cap so healthy scripts never hit `SIGPIPE`.
pub async fn run_script(script: &ScriptCommand, arg: Option<&str>) -> io::Result<ScriptOutput> {
    let path = script.path.clone();
    let interp = tokio::task::spawn_blocking(move || script_interpreter(&path))
        .await
        .ok()
        .flatten();

    let mut cmd = build_tokio_command(&script.path, interp);
    if let Some(value) = arg {
        cmd.arg(value);
        cmd.env("FLETCH_ARG", value);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd.spawn()?;
    #[cfg(unix)]
    let group = child.id().map(|pid| pid as i32);
    #[cfg(unix)]
    group.into_iter().for_each(track_group);
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let out_task = stdout_pipe.map(|pipe| {
        tokio::spawn(read_capped_drain(
            pipe,
            MAX_OUTPUT_BYTES,
            Arc::clone(&stdout),
        ))
    });
    let err_task = stderr_pipe.map(|pipe| {
        tokio::spawn(read_capped_drain(
            pipe,
            MAX_OUTPUT_BYTES,
            Arc::clone(&stderr),
        ))
    });
    let readers = [out_task, err_task];
    let aborts: Vec<_> = readers.iter().flatten().map(|t| t.abort_handle()).collect();

    let wait_future = async {
        let status = child.wait().await?;
        wait_for_readers(readers).await;
        Ok::<ScriptOutput, io::Error>(ScriptOutput {
            success: status.success(),
            stdout: captured_text(&stdout),
            stderr: captured_text(&stderr),
        })
    };

    let result = tokio::select! {
        res = wait_future => res,
        () = time_limit(script.timeout_secs) => {
            kill_tree(&mut child).await;
            for reader in aborts {
                reader.abort();
            }
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "script execution timed out",
            ))
        }
    };
    #[cfg(unix)]
    group.into_iter().for_each(forget_group);
    result
}

/// Spawn a script and stream stdout/stderr chunks in real time.
/// On Unix, `ScriptMode::Interactive` allocates a real PTY so interactive prompts
/// (like `sudo` passwords or `topgrade` confirmations) work directly inside Fletch.
pub fn spawn_script_stream(
    script: &ScriptCommand,
    arg: Option<&str>,
) -> io::Result<StreamingScript> {
    #[cfg(unix)]
    if script.mode == ScriptMode::Interactive {
        return spawn_pty_stream(script, arg);
    }

    spawn_pipe_stream(script, arg)
}

#[cfg(unix)]
fn spawn_pty_stream(script: &ScriptCommand, arg: Option<&str>) -> io::Result<StreamingScript> {
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;

    let master_raw = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if master_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let master_fd = unsafe { OwnedFd::from_raw_fd(master_raw) };

    if unsafe { libc::grantpt(master_fd.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::unlockpt(master_fd.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }

    let slave_path = pty_slave_path(master_fd.as_raw_fd())?;
    let slave_c = std::ffi::CString::new(slave_path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid pty path"))?;
    let slave_raw = unsafe {
        libc::open(
            slave_c.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    };
    if slave_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave_fd = unsafe { OwnedFd::from_raw_fd(slave_raw) };

    let ws = libc::winsize {
        ws_row: 24,
        ws_col: 90,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let _ = unsafe { libc::ioctl(slave_fd.as_raw_fd(), libc::TIOCSWINSZ, &ws) };

    let interp = script_interpreter(&script.path);
    let mut cmd = build_std_command(&script.path, interp);
    if let Some(value) = arg {
        cmd.arg(value);
        cmd.env("FLETCH_ARG", value);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("NO_COLOR", "1");

    let slave_for_child = slave_fd.as_raw_fd();
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(slave_for_child, libc::TIOCSCTTY, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            for target in [0, 1, 2] {
                if libc::dup2(slave_for_child, target) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if slave_for_child > 2 {
                libc::close(slave_for_child);
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn()?;
    let group = child.id() as i32;
    track_group(group);
    drop(slave_fd);

    let reader_fd = master_fd.try_clone()?;
    let writer_fd = master_fd;
    let mut reader_file = fs::File::from(reader_fd);
    let mut writer_file = fs::File::from(writer_fd);

    let (ev_tx, ev_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let timeout_secs = script.timeout_secs;

    // Blocking reader thread with carry buffer so multi-byte UTF-8 never splits.
    let reader_tx = ev_tx.clone();
    let (reader_done_tx, reader_done_rx) = oneshot::channel::<()>();
    std::thread::spawn(move || {
        let _done = reader_done_tx;
        let mut buf = [0u8; 4096];
        let mut carry = Vec::with_capacity(4100);
        let pty = reader_file.as_raw_fd();
        let mut input_hidden = false;
        loop {
            let hidden = is_input_hidden(pty);
            if hidden != input_hidden {
                input_hidden = hidden;
                let _ = reader_tx.blocking_send(ScriptEvent::InputHidden(hidden));
            }
            let mut ready = libc::pollfd {
                fd: pty,
                events: libc::POLLIN,
                revents: 0,
            };
            let wait_ms = if reader_tx.is_closed() {
                -1
            } else {
                PTY_POLL_MS
            };
            if unsafe { libc::poll(&mut ready, 1, wait_ms) } == 0 {
                continue;
            }
            match reader_file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    carry.extend_from_slice(&buf[..n]);
                    let text = decode_utf8_streaming(&mut carry);
                    if !text.is_empty() {
                        let _ = reader_tx.blocking_send(ScriptEvent::Output(text));
                    }
                }
                Err(err) => {
                    if err.raw_os_error() == Some(libc::EIO) {
                        break;
                    }
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
            }
        }
        if !carry.is_empty() {
            let tail = String::from_utf8_lossy(&carry).into_owned();
            let _ = reader_tx.blocking_send(ScriptEvent::Output(tail));
        }
    });

    // Forward stdin writes on a helper thread that exits promptly when `write_ctrl_tx` drops.
    let (write_ctrl_tx, write_ctrl_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Ok(bytes) = write_ctrl_rx.recv() {
            if writer_file.write_all(&bytes).is_err() {
                break;
            }
            let _ = writer_file.flush();
        }
    });
    let write_ctrl_for_stdin = write_ctrl_tx.clone();
    let stdin_task = tokio::spawn(async move {
        while let Some(bytes) = stdin_rx.recv().await {
            if write_ctrl_for_stdin.send(bytes).is_err() {
                break;
            }
        }
    });

    tokio::spawn(async move {
        let limit = time_limit(timeout_secs);
        tokio::pin!(limit);
        let (exit_tx, mut exit_rx) = oneshot::channel();

        std::thread::spawn(move || {
            let res = child.wait();
            forget_group(group);
            let _ = exit_tx.send(res);
        });

        let mut cancelled = false;
        let (success, error) = loop {
            tokio::select! {
                res = &mut exit_rx => {
                    break match res {
                        Ok(Ok(status)) => (status.success(), None),
                        Ok(Err(err)) => (false, Some(err.to_string())),
                        Err(_) => (false, Some("Script wait failed".to_string())),
                    };
                }
                res = &mut cancel_rx, if !cancelled => {
                    if res.is_err() {
                        // Sender was dropped without requesting stop; keep running.
                        cancelled = true;
                        continue;
                    }
                    let _ = write_ctrl_tx.send(vec![0x03]);
                    stop_group(group, &mut exit_rx).await;
                    break (false, Some("Stopped".to_string()));
                }
                () = &mut limit => {
                    let _ = write_ctrl_tx.send(vec![0x03]);
                    stop_group(group, &mut exit_rx).await;
                    break (false, Some(format!("Timed out after {timeout_secs}s")));
                }
            }
        };

        // Abort stdin forwarder and drop `write_ctrl_tx` so writer thread & master FD close now.
        stdin_task.abort();
        drop(write_ctrl_tx);

        let _ = tokio::time::timeout(OUTPUT_GRACE, reader_done_rx).await;
        let _ = ev_tx.send(ScriptEvent::Finished { success, error }).await;
    });

    Ok(StreamingScript {
        events: ev_rx,
        stdin: Some(stdin_tx),
        cancel: cancel_tx,
    })
}

#[cfg(unix)]
fn pty_slave_path(master_fd: libc::c_int) -> io::Result<String> {
    #[cfg(target_os = "linux")]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::ptsname_r(master_fd, buf.as_mut_ptr().cast(), buf.len()) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let cstr = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr().cast()) };
        Ok(cstr.to_string_lossy().into_owned())
    }
    #[cfg(not(target_os = "linux"))]
    {
        static PTSNAME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PTSNAME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ptr = unsafe { libc::ptsname(master_fd) };
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let cstr = unsafe { std::ffi::CStr::from_ptr(ptr) };
        Ok(cstr.to_string_lossy().into_owned())
    }
}

fn spawn_pipe_stream(script: &ScriptCommand, arg: Option<&str>) -> io::Result<StreamingScript> {
    let interp = script_interpreter(&script.path);
    let mut cmd = build_tokio_command(&script.path, interp);
    if let Some(value) = arg {
        cmd.arg(value);
        cmd.env("FLETCH_ARG", value);
    }
    let interactive = script.mode == ScriptMode::Interactive;
    cmd.stdin(if interactive {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd.spawn()?;
    #[cfg(unix)]
    let group = child.id().map(|pid| pid as i32);
    #[cfg(unix)]
    group.into_iter().for_each(track_group);
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdin_pipe = child.stdin.take();
    let timeout_secs = script.timeout_secs;

    let (ev_tx, ev_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let (stdin_tx, stdin_task) = match stdin_pipe {
        Some(mut pipe) => {
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
            let task = tokio::spawn(async move {
                while let Some(bytes) = rx.recv().await {
                    if pipe.write_all(&bytes).await.is_err() {
                        break;
                    }
                    let _ = pipe.flush().await;
                }
            });
            (Some(tx), Some(task))
        }
        None => (None, None),
    };

    tokio::spawn(async move {
        let out_task = stdout_pipe.map(|pipe| {
            let tx = ev_tx.clone();
            tokio::spawn(stream_reader_chunks(pipe, tx))
        });
        let err_task = stderr_pipe.map(|pipe| {
            let tx = ev_tx.clone();
            tokio::spawn(stream_reader_chunks(pipe, tx))
        });

        let limit = time_limit(timeout_secs);
        tokio::pin!(limit);

        let mut cancel_dropped = false;
        let (success, error) = loop {
            tokio::select! {
                status_res = child.wait() => break match status_res {
                    Ok(status) => (status.success(), None),
                    Err(err) => (false, Some(err.to_string())),
                },
                res = &mut cancel_rx, if !cancel_dropped => {
                    if res.is_err() {
                        cancel_dropped = true;
                        continue;
                    }
                    kill_tree(&mut child).await;
                    break (false, Some("Stopped".to_string()));
                }
                () = &mut limit => {
                    kill_tree(&mut child).await;
                    break (false, Some(format!("Timed out after {timeout_secs}s")));
                }
            }
        };

        #[cfg(unix)]
        group.into_iter().for_each(forget_group);
        if let Some(t) = stdin_task {
            t.abort();
        }
        wait_for_readers([out_task, err_task]).await;
        let _ = ev_tx.send(ScriptEvent::Finished { success, error }).await;
    });

    Ok(StreamingScript {
        events: ev_rx,
        stdin: stdin_tx,
        cancel: cancel_tx,
    })
}

async fn kill_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        stop_group(pid as i32, child.wait()).await;
    }
    #[cfg(target_os = "windows")]
    if let Some(pid) = child.id() {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .creation_flags(crate::CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = child.kill().await;
}

async fn stream_reader_chunks<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    tx: mpsc::Sender<ScriptEvent>,
) {
    let mut buf = [0u8; 4096];
    let mut carry = Vec::with_capacity(4100);
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                carry.extend_from_slice(&buf[..n]);
                let text = decode_utf8_streaming(&mut carry);
                if !text.is_empty() {
                    let _ = tx.send(ScriptEvent::Output(text)).await;
                }
            }
        }
    }
    if !carry.is_empty() {
        let tail = String::from_utf8_lossy(&carry).into_owned();
        let _ = tx.send(ScriptEvent::Output(tail)).await;
    }
}

fn read_first_line(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    Some(line)
}

#[cfg(unix)]
const TERMINAL_WRAPPER: &str = r#"trap : INT
"$@"
code=$?
if [ "$code" = 0 ]; then
  printf '\nDone. Press Enter to close.'
else
  printf '\nStopped with code %s. Press Enter to close.' "$code"
fi
read -r _"#;

#[cfg(unix)]
fn terminal_argv(script: &ScriptCommand, arg: Option<&str>) -> Vec<OsString> {
    let mut argv: Vec<OsString> = ["sh", "-c", TERMINAL_WRAPPER, "fletch"]
        .map(OsString::from)
        .to_vec();
    if let Some(value) = arg {
        argv.push("env".into());
        argv.push(format!("FLETCH_ARG={value}").into());
    }
    argv.extend(script_interpreter(&script.path).map(OsString::from));
    argv.push(script.path.clone().into());
    argv.extend(arg.map(OsString::from));
    argv
}

/// Run a script in the user's own terminal and keep the window open afterwards.
#[cfg(unix)]
pub fn open_script_in_terminal(script: &ScriptCommand, arg: Option<&str>) -> io::Result<()> {
    crate::apps::open_in_terminal(&terminal_argv(script, arg))
}

/// Run a script in a new console and keep the window open afterwards.
#[cfg(target_os = "windows")]
pub fn open_script_in_terminal(script: &ScriptCommand, arg: Option<&str>) -> io::Result<()> {
    use super::store::ps_single_quote;
    use std::os::windows::process::CommandExt;

    let mut call = String::from("&");
    let path = script.path.to_string_lossy();
    let interp = script_interpreter(&script.path).filter(|i| *i != "powershell");
    for part in interp.into_iter().chain([path.as_ref()]).chain(arg) {
        call.push(' ');
        call.push_str(&ps_single_quote(part));
    }
    let mut cmd = std::process::Command::new("powershell");
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-NoExit"])
        .args(["-Command", &call])
        .creation_flags(crate::CREATE_NEW_CONSOLE);
    if let Some(value) = arg {
        cmd.env("FLETCH_ARG", value);
    }
    cmd.spawn().map(drop)
}

fn script_interpreter(path: &Path) -> Option<&'static str> {
    // On Unix, respect explicit `#!` shebangs on executable scripts directly.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let is_exec = fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0);
        if is_exec && read_first_line(path).is_some_and(|l| l.starts_with("#!")) {
            return None;
        }
    }

    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("sh") => {
            let is_bash = read_first_line(path).is_some_and(|l| l.contains("bash"));
            Some(if is_bash { "bash" } else { "sh" })
        }
        Some("py") => Some("python3"),
        Some("js") => Some("node"),
        #[cfg(target_os = "windows")]
        Some("ps1") => Some("powershell"),
        _ => None,
    }
}

fn build_tokio_command(path: &Path, interp: Option<&'static str>) -> Command {
    let cmd = match interp {
        #[cfg(target_os = "windows")]
        Some("powershell") => {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]);
            c.arg(path);
            c
        }
        Some(interp) => {
            let mut c = Command::new(interp);
            c.arg(path);
            c
        }
        None => Command::new(path),
    };
    #[cfg(target_os = "windows")]
    let cmd = {
        let mut cmd = cmd;
        cmd.creation_flags(crate::CREATE_NO_WINDOW);
        cmd
    };
    cmd
}

#[cfg(unix)]
fn build_std_command(path: &Path, interp: Option<&'static str>) -> std::process::Command {
    match interp {
        Some(interp) => {
            let mut c = std::process::Command::new(interp);
            c.arg(path);
            c
        }
        None => std::process::Command::new(path),
    }
}

/// Capture up to `limit` bytes and keep draining remaining output until EOF so
/// the child process never receives `SIGPIPE` on large outputs.
async fn read_capped_drain<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    limit: usize,
    captured: Arc<Mutex<Vec<u8>>>,
) {
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let mut captured = captured.lock().unwrap_or_else(PoisonError::into_inner);
                if captured.len() < limit {
                    let keep = (limit - captured.len()).min(n);
                    captured.extend_from_slice(&buf[..keep]);
                }
            }
        }
    }
}

fn captured_text(captured: &Mutex<Vec<u8>>) -> String {
    let captured = captured.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8_lossy(&captured).into_owned()
}

async fn wait_for_readers(readers: [Option<tokio::task::JoinHandle<()>>; 2]) {
    let _ = tokio::time::timeout(OUTPUT_GRACE, async {
        for reader in readers.into_iter().flatten() {
            let _ = reader.await;
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::scripts::{apply_terminal_output, discover_scripts_in};
    #[cfg(unix)]
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn decode_utf8_streaming_preserves_split_multibyte_chars() {
        let full = "Spinner ⣾ done";
        let bytes = full.as_bytes();
        let split_at = bytes.iter().position(|&b| b >= 0x80).expect("utf8 byte") + 1;

        let mut carry = bytes[..split_at].to_vec();
        let part1 = decode_utf8_streaming(&mut carry);
        carry.extend_from_slice(&bytes[split_at..]);
        let part2 = decode_utf8_streaming(&mut carry);
        assert_eq!(format!("{part1}{part2}"), full);
        assert!(carry.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn terminal_window_runs_the_script_and_waits_for_enter() {
        let dir = std::env::temp_dir().join(format!("fletch-terminal-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("my script.sh");
        fs::write(
            &path,
            "# @fletch.mode terminal-window\necho \"$1|$FLETCH_ARG|$#\"\nexit $#\n",
        )
        .expect("write script");
        let script = discover_scripts_in(&dir).remove(0);
        assert_eq!(script.mode, ScriptMode::TerminalWindow);
        assert_eq!(script.timeout_secs, 0);

        let run = |arg| {
            let argv = terminal_argv(&script, arg);
            let output = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .env_remove("FLETCH_ARG")
                .stdin(Stdio::null())
                .output()
                .expect("run wrapper");
            String::from_utf8(output.stdout).expect("utf8")
        };
        assert_eq!(run(None), "||0\n\nDone. Press Enter to close.");
        assert_eq!(
            run(Some("it's $HOME; a b")),
            "it's $HOME; a b|it's $HOME; a b|1\n\nStopped with code 1. Press Enter to close."
        );
        fs::remove_dir_all(&dir).expect("clean up");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discovers_and_runs_shell_script_with_arg() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("fletch-scripts-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("echo.sh");
        fs::write(
            &path,
            "#!/bin/sh\n# @fletch.title Echo\n# @fletch.arg true\nprintf '%s|%s' \"$1\" \"$FLETCH_ARG\"\n",
        )
        .expect("write script");

        let scripts = discover_scripts_in(&dir);
        assert_eq!(scripts.len(), 1);
        let out = run_script(&scripts[0], Some("world"))
            .await
            .expect("run script");
        let _ = fs::remove_dir_all(&dir);

        assert!(out.success);
        assert_eq!(out.stdout, "world|world");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streams_script_lines_live() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "fletch-scripts-stream-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("stream.sh");
        fs::write(
            &path,
            "#!/bin/sh\n# @fletch.title Stream Test\n# @fletch.mode full\necho line-one\necho line-two >&2\n",
        )
        .expect("write script");

        let scripts = discover_scripts_in(&dir);
        let mut stream = spawn_script_stream(&scripts[0], None).expect("spawn stream");
        let mut lines = Vec::new();
        let mut finished = None;
        while let Some(ev) = stream.events.recv().await {
            match ev {
                ScriptEvent::Output(chunk) => apply_terminal_output(&mut lines, &chunk, 50),
                ScriptEvent::InputHidden(_) => {}
                ScriptEvent::Finished { success, error } => {
                    finished = Some((success, error));
                    break;
                }
            }
        }
        let _ = fs::remove_dir_all(&dir);

        let joined = lines.join("\n");
        assert!(joined.contains("line-one"), "got: {joined}");
        assert!(joined.contains("line-two"), "got: {joined}");
        assert_eq!(finished, Some((true, None)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interactive_pty_receives_stdin_and_streams_prompt() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("fletch-scripts-pty-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("ask.sh");
        fs::write(
            &path,
            "#!/bin/sh\n# @fletch.title Ask\n# @fletch.mode interactive\nprintf 'Name: '\nread -r name\necho \"Hello $name\"\n",
        )
        .expect("write script");

        let scripts = discover_scripts_in(&dir);
        let mut stream = spawn_script_stream(&scripts[0], None).expect("spawn pty");
        let stdin_tx = stream.stdin.take().expect("pty stdin");

        let mut lines = Vec::new();
        let mut sent = false;
        let mut finished = None;
        let deadline = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = stream.events.recv().await {
                match ev {
                    ScriptEvent::Output(chunk) => {
                        apply_terminal_output(&mut lines, &chunk, 50);
                        if !sent && lines.join("\n").contains("Name:") {
                            stdin_tx.send(b"world\n".to_vec()).expect("send stdin");
                            sent = true;
                        }
                    }
                    ScriptEvent::InputHidden(_) => {}
                    ScriptEvent::Finished { success, error } => {
                        finished = Some((success, error));
                        break;
                    }
                }
            }
        })
        .await;

        let _ = fs::remove_dir_all(&dir);
        assert!(deadline.is_ok(), "interactive pty timed out: {lines:?}");
        assert!(sent, "prompt was never seen: {lines:?}");
        assert!(lines.join("\n").contains("Hello world"), "got: {lines:?}");
        assert_eq!(finished, Some((true, None)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_left_in_the_background_does_not_hold_up_the_script() {
        let dir = std::env::temp_dir().join(format!("fletch-scripts-bg-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        fs::write(
            dir.join("bg.sh"),
            "#!/bin/sh\n# @fletch.timeout 60\ntrap '' HUP\nsleep 6 &\necho $!\n",
        )
        .expect("write script");
        let mut script = discover_scripts_in(&dir).remove(0);
        let mut pids = Vec::new();

        let started = std::time::Instant::now();
        let done = run_script(&script, None).await.expect("run");
        assert!(done.success);
        pids.push(done.stdout);

        for mode in [ScriptMode::Full, ScriptMode::Interactive] {
            script.mode = mode;
            let mut stream = spawn_script_stream(&script, None).expect("spawn stream");
            let mut out = String::new();
            loop {
                match stream.events.recv().await.expect("event") {
                    ScriptEvent::Output(text) => out.push_str(&text),
                    ScriptEvent::InputHidden(_) => {}
                    ScriptEvent::Finished { success, .. } => {
                        assert!(success);
                        break;
                    }
                }
            }
            pids.push(out);
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        for pid in pids {
            let pid: i32 = pid.trim().parse().expect("pid");
            assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "{pid} was stopped");
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stop_and_timeout_kill_child_processes() {
        let dir = std::env::temp_dir().join(format!("fletch-scripts-tree-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        fs::write(
            dir.join("slow.sh"),
            "#!/bin/sh\n# @fletch.mode full\n# @fletch.timeout 1\nsleep 30 &\necho $!\nwait\n",
        )
        .expect("write script");
        let mut script = discover_scripts_in(&dir).remove(0);

        let started = std::time::Instant::now();
        assert!(run_script(&script, None).await.is_err(), "must time out");

        script.timeout_secs = 60;
        let mut stream = spawn_script_stream(&script, None).expect("spawn stream");
        let Some(ScriptEvent::Output(pid)) = stream.events.recv().await else {
            panic!("no output");
        };
        stream.cancel.send(()).expect("cancel");
        while !matches!(
            stream.events.recv().await,
            Some(ScriptEvent::Finished { .. }) | None
        ) {}
        assert!(started.elapsed() < Duration::from_secs(10));
        let _ = fs::remove_dir_all(&dir);

        let pid: i32 = pid.trim().parse().expect("pid");
        for _ in 0..100 {
            if unsafe { libc::kill(pid, 0) } != 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("child {pid} survived Stop");
    }

    #[cfg(unix)]
    fn script_from(dir: &Path, body: &str) -> ScriptCommand {
        fs::create_dir_all(dir).expect("create dir");
        fs::write(dir.join("test.sh"), body).expect("write script");
        discover_scripts_in(dir).remove(0)
    }

    #[cfg(unix)]
    async fn next_event(stream: &mut StreamingScript) -> ScriptEvent {
        tokio::time::timeout(Duration::from_secs(10), stream.events.recv())
            .await
            .expect("event in time")
            .expect("event")
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn zero_timeout_never_ends_a_script() {
        let dir = std::env::temp_dir().join(format!("fletch-scripts-zero-{}", std::process::id()));
        let mut script = script_from(&dir, "#!/bin/sh\n# @fletch.timeout 0\nsleep 0.5\n");
        assert!(run_script(&script, None).await.expect("run").success);

        for mode in [ScriptMode::Full, ScriptMode::Interactive] {
            script.mode = mode;
            let mut stream = spawn_script_stream(&script, None).expect("spawn stream");
            loop {
                if let ScriptEvent::Finished { success, error } = next_event(&mut stream).await {
                    assert_eq!((success, error), (true, None));
                    break;
                }
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_timed_out_script_gets_time_to_clean_up() {
        let dir = std::env::temp_dir().join(format!("fletch-scripts-term-{}", std::process::id()));
        let mut script = script_from(
            &dir,
            "#!/bin/sh\n# @fletch.timeout 1\ntrap 'trap \"\" INT TERM; sleep 0.5; echo cleaned; exit' INT TERM\nsleep 30 &\nwait\n",
        );
        for mode in [ScriptMode::Full, ScriptMode::Interactive] {
            script.mode = mode;
            let mut stream = spawn_script_stream(&script, None).expect("spawn stream");
            let mut out = String::new();
            let error = loop {
                match next_event(&mut stream).await {
                    ScriptEvent::Output(text) => out.push_str(&text),
                    ScriptEvent::InputHidden(_) => {}
                    ScriptEvent::Finished { error, .. } => break error,
                }
            };
            assert!(out.contains("cleaned"), "{mode:?}: {out}");
            assert_eq!(error.as_deref(), Some("Timed out after 1s"));
        }

        script = script_from(
            &dir,
            "#!/bin/sh\n# @fletch.timeout 1\ntrap 'trap \"\" TERM; sleep 0.2; echo cleaning; touch \"$0.cleaned\"; exit' TERM\nsleep 30 &\nwait\n",
        );
        let err = run_script(&script, None).await.expect_err("timeout");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(dir.join("test.sh.cleaned").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn quitting_ends_running_scripts_and_their_children() {
        let dir = std::env::temp_dir().join(format!("fletch-scripts-quit-{}", std::process::id()));
        let mut script = script_from(
            &dir,
            "#!/bin/sh\n# @fletch.timeout 60\nsh -c 'trap \"\" TERM HUP; sleep 30; sleep 30' &\nsleep 0.2\necho $$\nwait\n",
        );
        for mode in [ScriptMode::Full, ScriptMode::Interactive] {
            script.mode = mode;
            let mut stream = spawn_script_stream(&script, None).expect("spawn stream");
            let ScriptEvent::Output(pid) = next_event(&mut stream).await else {
                panic!("no output");
            };
            let group: i32 = pid.trim().parse().expect("pid");
            assert!(RUNNING_GROUPS.lock().expect("lock").contains(&group));
            tokio::task::spawn_blocking(move || stop_groups(&[group]))
                .await
                .expect("stop");
            while !matches!(next_event(&mut stream).await, ScriptEvent::Finished { .. }) {}
            assert!(!RUNNING_GROUPS.lock().expect("lock").contains(&group));
            for _ in 0..100 {
                if !signal_group(group, 0) {
                    break;
                }
                tokio::time::sleep(STOP_POLL).await;
            }
            assert!(!signal_group(group, 0), "{mode:?} left a child running");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reports_when_a_program_hides_input() {
        let dir = std::env::temp_dir().join(format!("fletch-scripts-echo-{}", std::process::id()));
        let script = script_from(
            &dir,
            "#!/bin/sh\n# @fletch.mode interactive\nprintf 'Lozinka: '\nstty -echo\nread -r x\nstty echo\nread -r y\nstty -echo -icanon\nsleep 0.5\n",
        );
        let mut stream = spawn_script_stream(&script, None).expect("spawn stream");
        let stdin = stream.stdin.take().expect("stdin");
        let mut changes = Vec::new();
        loop {
            match next_event(&mut stream).await {
                ScriptEvent::Output(_) => {}
                ScriptEvent::InputHidden(hidden) => {
                    changes.push(hidden);
                    stdin.send(b"secret\n".to_vec()).expect("send");
                }
                ScriptEvent::Finished { .. } => break,
            }
        }
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(changes, [true, false]);
    }
}
