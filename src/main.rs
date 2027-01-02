#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod appearance;
mod hotkey;
mod icons;
mod keybinds;
mod reexec;
mod theme;
mod tray;

use app::App;
use app::model::PaletteMode;
use fletch_core::config::Config;
use fletch_core::ipc::{self, IpcCommand};
use fletch_core::scripts::{self, ScriptMode};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Run {
        start_hidden: bool,
    },
    Send(IpcCommand),
    AddScript {
        command_or_path: String,
        title: Option<String>,
    },
    Help,
    Version,
}

impl CliAction {
    /// Short-lived CLI commands that write to stdout or stderr.
    #[cfg(any(target_os = "windows", test))]
    fn needs_console(&self) -> bool {
        matches!(self, Self::Help | Self::Version | Self::AddScript { .. })
    }
}

#[cfg(target_os = "windows")]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // Keeps redirected stdout/stderr handles intact while restoring terminal output.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(target_os = "windows")]
mod win_instance {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE,
    };

    const MUTEX_NAME: &str = "Local\\io.github.novakr12.Fletch";

    fn wide_mutex_name() -> Vec<u16> {
        OsStr::new(MUTEX_NAME)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// Holds the named instance mutex while the daemon runs so Inno Setup and
    /// `--quit` can detect when Fletch has finished exiting.
    pub struct InstanceGuard(HANDLE);

    impl InstanceGuard {
        pub fn acquire() -> Self {
            let wide = wide_mutex_name();
            let handle = unsafe { CreateMutexW(core::ptr::null(), 0, wide.as_ptr()) };
            Self(handle)
        }
    }

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub fn is_running() -> bool {
        let wide = wide_mutex_name();
        let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide.as_ptr()) };
        if handle.is_null() {
            false
        } else {
            unsafe {
                CloseHandle(handle);
            }
            true
        }
    }
}

fn parse_cli_args(args: &[String]) -> CliAction {
    match args.first().map(String::as_str) {
        Some("--toggle" | "-t") => CliAction::Send(IpcCommand::Toggle),
        Some("--show" | "-s") => CliAction::Send(IpcCommand::Show),
        Some("--hide") => CliAction::Send(IpcCommand::Hide),
        Some("--clipboard" | "-c") => CliAction::Send(IpcCommand::Clipboard),
        Some("--reload" | "-r") => CliAction::Send(IpcCommand::Reload),
        Some("--quit" | "-q") => CliAction::Send(IpcCommand::Quit),
        Some("--daemon" | "-d" | "--hidden") => CliAction::Run { start_hidden: true },
        Some("--add-script") => match args.get(1) {
            Some(cmd) if !cmd.trim().is_empty() => CliAction::AddScript {
                command_or_path: cmd.clone(),
                title: args.get(2).cloned().filter(|t| !t.trim().is_empty()),
            },
            _ => CliAction::Help,
        },
        Some("--help" | "-h") => CliAction::Help,
        Some("--version" | "-v" | "-V") => CliAction::Version,
        _ => CliAction::Run {
            start_hidden: false,
        },
    }
}

fn print_help() {
    println!(
        "fletch {} — local-first command palette, launcher & clipboard hub\n\n\
         USAGE:\n  \
           fletch [FLAG]\n\n\
         FLAGS:\n  \
           --toggle, -t                 Toggle the palette (starts daemon if not running)\n  \
           --show, -s                   Show the palette (starts daemon if not running)\n  \
           --clipboard, -c              Toggle directly into Clipboard History\n  \
           --add-script <cmd|path> [t]  Add a script or command to Fletch and reload\n  \
           --reload, -r                 Reload apps, files, and scripts in running daemon\n  \
           --hide                       Hide the palette if running\n  \
           --daemon, -d                 Start in the background / system tray\n  \
           --quit, -q                   Quit a running Fletch instance\n  \
           --version, -v                Print version information\n  \
           --help, -h                   Print this help message",
        env!("CARGO_PKG_VERSION")
    );
}

fn send_ipc(cmd: IpcCommand) -> bool {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    rt.block_on(ipc::send_command(cmd)).is_ok()
}

fn wait_for_daemon_exit() {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let ipc_alive = rt.block_on(ipc::send_command(IpcCommand::Ping)).is_ok();
        #[cfg(target_os = "windows")]
        let mutex_alive = win_instance::is_running();
        #[cfg(not(target_os = "windows"))]
        let mutex_alive = false;
        if !ipc_alive && !mutex_alive {
            #[cfg(target_os = "windows")]
            // Give Windows a brief moment to release the exiting image handle.
            std::thread::sleep(std::time::Duration::from_millis(100));
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = parse_cli_args(&args);
    #[cfg(target_os = "windows")]
    if action.needs_console() {
        attach_parent_console();
    }
    let (start_hidden, initial_mode) = match action {
        CliAction::Help => {
            print_help();
            return Ok(());
        }
        CliAction::Version => {
            println!("fletch {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        CliAction::AddScript {
            command_or_path,
            title,
        } => {
            let resolved_title = title.unwrap_or_else(|| {
                let p = Path::new(&command_or_path);
                if p.is_file() {
                    scripts::humanize_filename(p)
                } else {
                    "Custom Script".to_string()
                }
            });
            match scripts::create_script(
                &resolved_title,
                "",
                &command_or_path,
                ScriptMode::Full,
                false,
                60,
            ) {
                Ok(path) => {
                    println!("Added script \"{resolved_title}\" at {}", path.display());
                    let _ = send_ipc(IpcCommand::Reload);
                }
                Err(err) => {
                    eprintln!("Failed to add script: {err}");
                    std::process::exit(1);
                }
            }
            return Ok(());
        }
        CliAction::Send(cmd) => {
            if send_ipc(cmd) {
                if cmd == IpcCommand::Quit {
                    wait_for_daemon_exit();
                }
                return Ok(());
            }
            match cmd {
                IpcCommand::Hide | IpcCommand::Reload | IpcCommand::Quit | IpcCommand::Ping => {
                    return Ok(());
                }
                IpcCommand::Clipboard => (false, PaletteMode::Clipboard),
                IpcCommand::Toggle | IpcCommand::Show => (false, PaletteMode::Search),
            }
        }
        CliAction::Run { start_hidden } => {
            if start_hidden {
                if send_ipc(IpcCommand::Ping) {
                    return Ok(());
                }
            } else if send_ipc(IpcCommand::Toggle) {
                return Ok(());
            }
            (
                start_hidden || Config::load().start_in_tray,
                PaletteMode::Search,
            )
        }
    };

    #[cfg(target_os = "windows")]
    let _instance_guard = win_instance::InstanceGuard::acquire();
    reexec::record_current_binary();
    let result = iced::daemon(
        move || App::boot(start_hidden, initial_mode.clone()),
        App::update,
        App::view,
    )
    .title(App::title)
    .theme(App::theme)
    .subscription(App::subscription)
    .antialiasing(true)
    .run();
    ipc::cleanup_server();
    #[cfg(unix)]
    scripts::stop_running_scripts();
    fletch_core::clipboard::release_os_clipboard();
    reexec::exec_if_pending();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_flags() {
        assert_eq!(
            parse_cli_args(&[]),
            CliAction::Run {
                start_hidden: false
            }
        );
        assert_eq!(
            parse_cli_args(&["--daemon".into()]),
            CliAction::Run { start_hidden: true }
        );
        assert_eq!(
            parse_cli_args(&["--toggle".into()]),
            CliAction::Send(IpcCommand::Toggle)
        );
        assert_eq!(
            parse_cli_args(&["--show".into()]),
            CliAction::Send(IpcCommand::Show)
        );
        assert_eq!(
            parse_cli_args(&["--clipboard".into()]),
            CliAction::Send(IpcCommand::Clipboard)
        );
        assert_eq!(
            parse_cli_args(&["-c".into()]),
            CliAction::Send(IpcCommand::Clipboard)
        );
        assert_eq!(
            parse_cli_args(&["--reload".into()]),
            CliAction::Send(IpcCommand::Reload)
        );
        assert_eq!(
            parse_cli_args(&[
                "--add-script".into(),
                "/tmp/test.sh".into(),
                "My Script".into()
            ]),
            CliAction::AddScript {
                command_or_path: "/tmp/test.sh".into(),
                title: Some("My Script".into()),
            }
        );
        assert_eq!(
            parse_cli_args(&["--hide".into()]),
            CliAction::Send(IpcCommand::Hide)
        );
        assert_eq!(
            parse_cli_args(&["--quit".into()]),
            CliAction::Send(IpcCommand::Quit)
        );
        assert_eq!(parse_cli_args(&["--help".into()]), CliAction::Help);
        assert_eq!(parse_cli_args(&["--version".into()]), CliAction::Version);
        assert!(CliAction::Help.needs_console());
        assert!(CliAction::Version.needs_console());
        assert!(
            CliAction::AddScript {
                command_or_path: "echo hi".into(),
                title: None,
            }
            .needs_console()
        );
        assert!(
            !CliAction::Run {
                start_hidden: false
            }
            .needs_console()
        );
        assert!(!CliAction::Run { start_hidden: true }.needs_console());
        assert!(!CliAction::Send(IpcCommand::Toggle).needs_console());
        assert!(!CliAction::Send(IpcCommand::Quit).needs_console());
    }
}
