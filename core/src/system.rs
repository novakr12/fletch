use std::io;
#[cfg(not(target_os = "windows"))]
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemActionKind {
    Lock,
    Sleep,
    Reboot,
    Shutdown,
    Logout,
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemCommand {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub keywords: Vec<String>,
    pub action: SystemActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfo {
    pub bus_name: String,
    pub player: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

pub fn builtin_system_commands(media: Option<&MediaInfo>) -> Vec<SystemCommand> {
    let (play_name, play_sub, track_sub) = if let Some(info) = media {
        let track = if info.artist.is_empty() {
            info.title.clone()
        } else if info.title.is_empty() {
            info.artist.clone()
        } else {
            format!("{} — {}", info.title, info.artist)
        };
        let label = if info.playing {
            "Pause Media"
        } else {
            "Play Media"
        };
        let sub = if track.is_empty() {
            info.player.clone()
        } else {
            format!("{track} ({})", info.player)
        };
        (label.to_string(), sub.clone(), sub)
    } else {
        (
            "Play / Pause Media".to_string(),
            "Toggle active media player".to_string(),
            "Active media player".to_string(),
        )
    };

    vec![
        SystemCommand {
            id: "sys:media-play-pause".to_string(),
            name: play_name,
            subtitle: play_sub,
            keywords: vec!["media", "music", "play", "pause", "toggle", "mpris"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::MediaPlayPause,
        },
        SystemCommand {
            id: "sys:media-next".to_string(),
            name: "Next Track".to_string(),
            subtitle: track_sub.clone(),
            keywords: vec!["media", "music", "next", "skip", "forward", "mpris"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::MediaNext,
        },
        SystemCommand {
            id: "sys:media-prev".to_string(),
            name: "Previous Track".to_string(),
            subtitle: track_sub,
            keywords: vec!["media", "music", "previous", "back", "prev", "mpris"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::MediaPrevious,
        },
        SystemCommand {
            id: "sys:lock".to_string(),
            name: "Lock Screen".to_string(),
            subtitle: "Lock the current session".to_string(),
            keywords: vec!["lock", "screen", "security", "session"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::Lock,
        },
        SystemCommand {
            id: "sys:sleep".to_string(),
            name: "Sleep".to_string(),
            subtitle: "Suspend the computer".to_string(),
            keywords: vec!["sleep", "suspend", "standby", "power"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::Sleep,
        },
        SystemCommand {
            id: "sys:logout".to_string(),
            name: "Log Out".to_string(),
            subtitle: "End the current user session".to_string(),
            keywords: vec!["logout", "log out", "sign out", "session"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::Logout,
        },
        SystemCommand {
            id: "sys:reboot".to_string(),
            name: "Restart".to_string(),
            subtitle: "Reboot the computer".to_string(),
            keywords: vec!["restart", "reboot", "power"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::Reboot,
        },
        SystemCommand {
            id: "sys:shutdown".to_string(),
            name: "Shut Down".to_string(),
            subtitle: "Power off the computer".to_string(),
            keywords: vec!["shutdown", "shut down", "power off", "halt"]
                .into_iter()
                .map(ToString::to_string)
                .collect(),
            action: SystemActionKind::Shutdown,
        },
    ]
}

#[cfg(target_os = "linux")]
async fn session_bus() -> io::Result<zbus::Connection> {
    static CONN: tokio::sync::OnceCell<zbus::Connection> = tokio::sync::OnceCell::const_new();
    CONN.get_or_try_init(|| async { zbus::Connection::session().await.map_err(io::Error::other) })
        .await
        .cloned()
}

#[cfg(target_os = "linux")]
pub async fn query_active_media() -> Option<MediaInfo> {
    let future = async {
        let conn = session_bus().await.ok()?;
        let dbus: zbus::Proxy<'_> = zbus::proxy::Builder::new(&conn)
            .destination("org.freedesktop.DBus")
            .ok()?
            .path("/org/freedesktop/DBus")
            .ok()?
            .interface("org.freedesktop.DBus")
            .ok()?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .ok()?;
        let names: Vec<String> = dbus.call("ListNames", &()).await.ok()?;

        let mut fallback: Option<MediaInfo> = None;
        for name in names
            .into_iter()
            .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
        {
            let Ok(player_builder) = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&conn)
                .destination(name.as_str())
                .and_then(|b| b.path("/org/mpris/MediaPlayer2"))
                .and_then(|b| b.interface("org.mpris.MediaPlayer2.Player"))
            else {
                continue;
            };
            let Ok(player) = player_builder
                .cache_properties(zbus::proxy::CacheProperties::No)
                .build()
                .await
            else {
                continue;
            };
            let status: String = player
                .get_property("PlaybackStatus")
                .await
                .unwrap_or_default();
            let playing = status == "Playing";
            let metadata: std::collections::HashMap<String, zbus::zvariant::OwnedValue> =
                player.get_property("Metadata").await.unwrap_or_default();

            let title = metadata
                .get("xesam:title")
                .and_then(|v| v.downcast_ref::<zbus::zvariant::Str>().ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let artist = metadata
                .get("xesam:artist")
                .and_then(|v| v.downcast_ref::<zbus::zvariant::Array>().ok())
                .and_then(|arr| {
                    arr.get::<zbus::zvariant::Str>(0)
                        .ok()
                        .flatten()
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            let short_player = name
                .trim_start_matches("org.mpris.MediaPlayer2.")
                .split('.')
                .next()
                .unwrap_or("Media")
                .to_string();

            let info = MediaInfo {
                bus_name: name,
                player: short_player,
                title,
                artist,
                playing,
            };
            if playing {
                return Some(info);
            }
            if fallback.is_none() {
                fallback = Some(info);
            }
        }
        fallback
    };

    tokio::time::timeout(std::time::Duration::from_millis(1_500), future)
        .await
        .ok()
        .flatten()
}

#[cfg(not(target_os = "linux"))]
pub async fn query_active_media() -> Option<MediaInfo> {
    None
}

#[cfg(target_os = "linux")]
pub async fn control_media(action: SystemActionKind) -> io::Result<()> {
    let method = match action {
        SystemActionKind::MediaPlayPause => "PlayPause",
        SystemActionKind::MediaNext => "Next",
        SystemActionKind::MediaPrevious => "Previous",
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a media action",
            ));
        }
    };

    let target = query_active_media()
        .await
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no active MPRIS player"))?;

    let future = async move {
        let conn = session_bus().await?;
        let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(&conn)
            .destination(target.bus_name.as_str())
            .map_err(io::Error::other)?
            .path("/org/mpris/MediaPlayer2")
            .map_err(io::Error::other)?
            .interface("org.mpris.MediaPlayer2.Player")
            .map_err(io::Error::other)?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .map_err(io::Error::other)?;
        proxy
            .call_noreply(method, &())
            .await
            .map_err(io::Error::other)
    };

    tokio::time::timeout(std::time::Duration::from_millis(1_500), future)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "MPRIS request timed out"))?
}

#[cfg(not(target_os = "linux"))]
pub async fn control_media(action: SystemActionKind) -> io::Result<()> {
    execute_system_action(action)
}

pub fn execute_system_action(action: SystemActionKind) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        match action {
            SystemActionKind::Lock => {
                spawn_quiet("loginctl", &["lock-session"])?;
                Ok(())
            }
            SystemActionKind::Sleep => {
                spawn_quiet("systemctl", &["suspend"])?;
                Ok(())
            }
            SystemActionKind::Reboot => {
                spawn_quiet("systemctl", &["reboot"])?;
                Ok(())
            }
            SystemActionKind::Shutdown => {
                spawn_quiet("systemctl", &["poweroff"])?;
                Ok(())
            }
            SystemActionKind::Logout => {
                if let Ok(session) = std::env::var("XDG_SESSION_ID")
                    && !session.trim().is_empty()
                {
                    spawn_quiet("loginctl", &["terminate-session", session.trim()])?;
                    return Ok(());
                }
                if let Ok(user) = std::env::var("USER")
                    && !user.trim().is_empty()
                {
                    if let Ok(out) = Command::new("loginctl")
                        .args(["list-sessions", "--no-legend"])
                        .output()
                        && out.status.success()
                    {
                        let stdout = String::from_utf8_lossy(&out.stdout);
                        for line in stdout.lines() {
                            let mut parts = line.split_whitespace();
                            let Some(sid) = parts.next() else {
                                continue;
                            };
                            let _uid = parts.next();
                            let Some(sess_user) = parts.next() else {
                                continue;
                            };
                            if sess_user == user.trim() {
                                spawn_quiet("loginctl", &["terminate-session", sid])?;
                                return Ok(());
                            }
                        }
                    }
                    spawn_quiet("loginctl", &["terminate-user", user.trim()])?;
                    return Ok(());
                }
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "cannot determine active session or USER for logout",
                ))
            }
            SystemActionKind::MediaPlayPause
            | SystemActionKind::MediaNext
            | SystemActionKind::MediaPrevious => {
                let arg = match action {
                    SystemActionKind::MediaPlayPause => "play-pause",
                    SystemActionKind::MediaNext => "next",
                    _ => "previous",
                };
                if spawn_quiet("playerctl", &[arg]).is_ok() {
                    return Ok(());
                }
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "use async control_media() for MPRIS or install playerctl",
                ))
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::Power::SetSuspendState;
        use windows::Win32::System::Shutdown::{
            EWX_LOGOFF, ExitWindowsEx, LockWorkStation, SHTDN_REASON_MAJOR_OTHER,
        };
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            KEYEVENTF_KEYUP, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
            keybd_event,
        };

        match action {
            SystemActionKind::Lock => {
                unsafe { LockWorkStation() }.map_err(io::Error::other)?;
                Ok(())
            }
            SystemActionKind::Sleep => {
                let ok = unsafe { SetSuspendState(false, false, false) };
                if ok {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            }
            SystemActionKind::Logout => {
                unsafe { ExitWindowsEx(EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER) }
                    .map_err(io::Error::other)?;
                Ok(())
            }
            SystemActionKind::Reboot => {
                std::process::Command::new("shutdown")
                    .args(["/r", "/t", "0"])
                    .spawn()?;
                Ok(())
            }
            SystemActionKind::Shutdown => {
                std::process::Command::new("shutdown")
                    .args(["/s", "/t", "0"])
                    .spawn()?;
                Ok(())
            }
            SystemActionKind::MediaPlayPause
            | SystemActionKind::MediaNext
            | SystemActionKind::MediaPrevious => {
                let vk = match action {
                    SystemActionKind::MediaPlayPause => VK_MEDIA_PLAY_PAUSE.0 as u8,
                    SystemActionKind::MediaNext => VK_MEDIA_NEXT_TRACK.0 as u8,
                    _ => VK_MEDIA_PREV_TRACK.0 as u8,
                };
                unsafe {
                    keybd_event(vk, 0, Default::default(), 0);
                    keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
                }
                Ok(())
            }
        }
    }

    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    {
        let _ = action;
        let _ = spawn_quiet;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "system action unsupported on this OS",
        ))
    }
}

#[cfg(not(target_os = "windows"))]
fn spawn_quiet(program: &str, args: &[&str]) -> io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    crate::spawn_detached(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_system_commands_reflect_media_state() {
        let cmds_idle = builtin_system_commands(None);
        assert_eq!(cmds_idle.len(), 8);
        assert_eq!(cmds_idle[0].name, "Play / Pause Media");

        let info = MediaInfo {
            bus_name: "org.mpris.MediaPlayer2.spotify".to_string(),
            player: "spotify".to_string(),
            title: "Midnight City".to_string(),
            artist: "M83".to_string(),
            playing: true,
        };
        let cmds_playing = builtin_system_commands(Some(&info));
        assert_eq!(cmds_playing[0].name, "Pause Media");
        assert!(cmds_playing[0].subtitle.contains("Midnight City"));
        assert!(cmds_playing[0].subtitle.contains("M83"));
    }
}
