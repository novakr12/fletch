use std::io;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcCommand {
    Toggle,
    Show,
    Hide,
    Clipboard,
    Reload,
    Quit,
    Ping,
}

impl IpcCommand {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Show => "show",
            Self::Hide => "hide",
            Self::Clipboard => "clipboard",
            Self::Reload => "reload",
            Self::Quit => "quit",
            Self::Ping => "ping",
        }
    }

    pub fn parse(line: &str) -> Option<Self> {
        match line.trim().to_ascii_lowercase().as_str() {
            "toggle" => Some(Self::Toggle),
            "show" => Some(Self::Show),
            "hide" => Some(Self::Hide),
            "clipboard" => Some(Self::Clipboard),
            "reload" => Some(Self::Reload),
            "quit" => Some(Self::Quit),
            "ping" => Some(Self::Ping),
            _ => None,
        }
    }
}

#[cfg(target_os = "linux")]
pub fn socket_path() -> PathBuf {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        PathBuf::from(runtime).join("fletch.sock")
    } else {
        std::env::temp_dir().join("fletch.sock")
    }
}

#[cfg(target_os = "windows")]
pub fn port_file_path() -> PathBuf {
    crate::config::data_dir().join("ipc.port")
}

/// Bind an IPC server and forward received commands to `tx`.
#[cfg(target_os = "linux")]
pub async fn serve(
    path: PathBuf,
    tx: tokio::sync::mpsc::UnboundedSender<IpcCommand>,
) -> io::Result<()> {
    use tokio::net::UnixListener;

    if path.exists() {
        // Check if another instance is actively listening.
        if send_command_to_socket(&path, IpcCommand::Ping)
            .await
            .is_ok()
        {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "another fletch instance is already running",
            ));
        }
        let _ = std::fs::remove_file(&path);
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let listener = UnixListener::bind(&path)?;
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let tx = tx.clone();
        tokio::spawn(async move {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.is_ok()
                && let Some(cmd) = IpcCommand::parse(&line)
            {
                if cmd == IpcCommand::Ping {
                    let _ = write_half.write_all(b"pong\n").await;
                } else {
                    let _ = tx.send(cmd);
                    let _ = write_half.write_all(b"ok\n").await;
                }
            }
        });
    }
}

#[cfg(target_os = "linux")]
pub async fn send_command_to_socket(path: &Path, cmd: IpcCommand) -> io::Result<String> {
    use tokio::net::UnixStream;

    let mut stream = UnixStream::connect(path).await?;
    stream.write_all(cmd.as_wire().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;

    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    let _ = reader.read_line(&mut reply).await?;
    Ok(reply.trim().to_string())
}

#[cfg(target_os = "windows")]
pub async fn serve(
    port_file: PathBuf,
    tx: tokio::sync::mpsc::UnboundedSender<IpcCommand>,
) -> io::Result<()> {
    use tokio::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    crate::write_file_atomic(&port_file, port.to_string().as_bytes())?;

    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let tx = tx.clone();
        tokio::spawn(async move {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.is_ok()
                && let Some(cmd) = IpcCommand::parse(&line)
            {
                if cmd == IpcCommand::Ping {
                    let _ = write_half.write_all(b"pong\n").await;
                } else {
                    let _ = tx.send(cmd);
                    let _ = write_half.write_all(b"ok\n").await;
                }
            }
        });
    }
}

#[cfg(target_os = "windows")]
pub async fn send_command_to_port(port_file: &Path, cmd: IpcCommand) -> io::Result<String> {
    use tokio::net::TcpStream;

    let raw = std::fs::read_to_string(port_file)?;
    let port = raw
        .trim()
        .parse::<u16>()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ipc port"))?;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream.write_all(cmd.as_wire().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;

    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    let _ = reader.read_line(&mut reply).await?;
    Ok(reply.trim().to_string())
}

pub async fn send_command(cmd: IpcCommand) -> io::Result<String> {
    #[cfg(target_os = "linux")]
    {
        send_command_to_socket(&socket_path(), cmd).await
    }
    #[cfg(target_os = "windows")]
    {
        send_command_to_port(&port_file_path(), cmd).await
    }
    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    {
        let _ = cmd;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "IPC unsupported on this OS",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_wire_round_trip() {
        for cmd in [
            IpcCommand::Toggle,
            IpcCommand::Show,
            IpcCommand::Hide,
            IpcCommand::Clipboard,
            IpcCommand::Reload,
            IpcCommand::Quit,
            IpcCommand::Ping,
        ] {
            assert_eq!(IpcCommand::parse(cmd.as_wire()), Some(cmd));
        }
        assert_eq!(IpcCommand::parse("  TOGGLE\n"), Some(IpcCommand::Toggle));
        assert_eq!(IpcCommand::parse("unknown"), None);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn unix_socket_round_trip_and_stale_cleanup() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let sock =
            std::env::temp_dir().join(format!("fletch-ipc-{}-{nanos}.sock", std::process::id()));
        // Create a stale file to verify serve() removes it cleanly.
        std::fs::write(&sock, b"stale").expect("write stale");

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sock_clone = sock.clone();
        let server = tokio::spawn(async move {
            let _ = serve(sock_clone, tx).await;
        });

        // Wait briefly for socket bind.
        let mut ready = false;
        for _ in 0..20 {
            if let Ok(reply) = send_command_to_socket(&sock, IpcCommand::Ping).await
                && reply == "pong"
            {
                ready = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(ready, "IPC server did not answer ping");

        let reply = send_command_to_socket(&sock, IpcCommand::Toggle)
            .await
            .expect("send toggle");
        assert_eq!(reply, "ok");
        assert_eq!(rx.recv().await, Some(IpcCommand::Toggle));

        server.abort();
        let _ = std::fs::remove_file(&sock);
    }
}
