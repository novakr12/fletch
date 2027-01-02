use super::*;
#[cfg(unix)]
use crate::scripts::{apply_terminal_output, discover_scripts_in};
#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};

/// First trimmed line of `output` that is a positive PID, if any. Shells on
/// systems with `environment-modules` (`BASH_FUNC_*` env vars) print startup
/// warnings before our own output, so lines must be inspected individually.
#[cfg(unix)]
fn find_pid(output: &str) -> Option<i32> {
    output
        .lines()
        .map(str::trim)
        .find_map(|line| line.parse::<i32>().ok().filter(|pid| *pid > 0))
}

/// Positive PID on a newline-terminated line of `output`, if any.
#[cfg(unix)]
fn complete_pid(output: &str) -> Option<i32> {
    let end = output.rfind('\n')?;
    find_pid(&output[..end])
}

/// Parse a PID out of `output`, ignoring unrelated shell startup noise.
#[cfg(unix)]
fn parse_pid(output: &str) -> i32 {
    find_pid(output).unwrap_or_else(|| panic!("no pid in output: {output:?}"))
}

/// Read stream output until a complete line carries a positive PID. Only
/// newline-terminated lines are considered so a chunk boundary can never split
/// the digits of the PID itself.
#[cfg(unix)]
async fn read_pid(stream: &mut StreamingScript) -> i32 {
    let mut output = String::new();
    loop {
        match next_event(stream).await {
            ScriptEvent::Output(text) => {
                output.push_str(&text);
                if let Some(pid) = complete_pid(&output) {
                    return pid;
                }
            }
            ScriptEvent::InputHidden(_) => {}
            ScriptEvent::Finished { .. } => {
                panic!("script finished before printing a pid: {output:?}")
            }
        }
    }
}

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
    let dir = std::env::temp_dir().join(format!("fletch-scripts-{}-{nanos}", std::process::id()));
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
async fn executable_text_without_a_shebang_runs_with_sh() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("fletch-noshebang-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create dir");
    let path = dir.join("noshebang");
    fs::write(&path, "echo \"ok $1\"\n").expect("write script");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");

    let scripts = discover_scripts_in(&dir);
    let out = run_script(&scripts[0], Some("arg")).await;
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(out.expect("run script").stdout, "ok arg\n");
    let binary = std::env::current_exe().expect("test binary");
    assert_eq!(script_interpreter(&binary), None);
}

#[cfg(unix)]
#[tokio::test]
async fn silent_script_is_tracked_while_running() {
    let dir = std::env::temp_dir().join(format!("fletch-silent-track-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create dir");
    let marker = dir.join("started");
    let path = dir.join("slow.sh");
    fs::write(
        &path,
        format!("#!/bin/sh\ntouch '{}'\nsleep 0.25\n", marker.display()),
    )
    .expect("write script");
    let script = ScriptCommand {
        id: "script:slow".to_string(),
        title: "Slow".to_string(),
        description: String::new(),
        mode: ScriptMode::Silent,
        path,
        needs_arg: false,
        timeout_secs: 5,
    };

    let handle = tokio::spawn(async move { run_script(&script, None).await });
    for _ in 0..100 {
        if marker.is_file() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(marker.is_file());
    assert!(has_running_scripts());

    let out = handle.await.expect("join").expect("run");
    assert!(out.success);
    let _ = fs::remove_dir_all(&dir);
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
    pids.push(parse_pid(&done.stdout));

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
        pids.push(parse_pid(&out));
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    for pid in pids {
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
    let pid = read_pid(&mut stream).await;
    stream.cancel.send(()).expect("cancel");
    while !matches!(
        stream.events.recv().await,
        Some(ScriptEvent::Finished { .. }) | None
    ) {}
    assert!(started.elapsed() < Duration::from_secs(10));
    let _ = fs::remove_dir_all(&dir);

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
        let group = read_pid(&mut stream).await;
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

#[test]
fn windows_python_prefers_real_installs_over_store_stubs() {
    let base = std::env::temp_dir().join(format!("fletch-win-py-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let win_dir = base.join("Windows");
    let py_dir = base.join("Python312");
    let store_dir = base.join("Microsoft").join("WindowsApps");
    fs::create_dir_all(&win_dir).expect("win dir");
    fs::create_dir_all(&py_dir).expect("py dir");
    fs::create_dir_all(&store_dir).expect("store dir");

    // Store stubs only -> falls back to Store python/python3.
    fs::write(store_dir.join("python3.exe"), b"").expect("stub");
    assert_eq!(
        resolve_windows_python_in(std::slice::from_ref(&store_dir)),
        "python3"
    );

    // Real python.exe beats WindowsApps stubs even if WindowsApps comes first in PATH.
    fs::write(py_dir.join("python.exe"), b"").expect("python.exe");
    assert_eq!(
        resolve_windows_python_in(&[store_dir.clone(), py_dir.clone()]),
        "python"
    );

    // py.exe launcher is preferred when installed.
    fs::write(win_dir.join("py.exe"), b"").expect("py.exe");
    assert_eq!(
        resolve_windows_python_in(&[store_dir, py_dir, win_dir]),
        "py"
    );

    assert_eq!(resolve_windows_python_in(&[]), "python");
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn ps_script_command_forces_utf8_escapes_quotes_and_propagates_exit_code() {
    let cmd = ps_script_command(
        Path::new(r"C:\Users\Željko's\run.ps1"),
        Some("it's $env:PATH; rm"),
    );
    assert!(cmd.contains("[Console]::OutputEncoding = [System.Text.Encoding]::UTF8"));
    assert!(cmd.contains("$OutputEncoding = [System.Text.Encoding]::UTF8"));
    assert!(cmd.contains(r"& 'C:\Users\Željko''s\run.ps1' 'it''s $env:PATH; rm'"));
    assert!(cmd.contains("$LASTEXITCODE"));

    let no_arg = ps_script_command(Path::new(r"C:\scripts\test.ps1"), None);
    assert!(no_arg.contains(r"& 'C:\scripts\test.ps1';"));
}
