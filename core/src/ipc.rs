use std::io;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::UnboundedSender;

const MAX_IPC_LINE_BYTES: u64 = 256;
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(100);

#[cfg(target_os = "linux")]
static OWNED_SOCKET: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(target_os = "windows")]
static OWNED_PORT_FILE: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

fn verify_reply(cmd: IpcCommand, raw_reply: &str) -> io::Result<String> {
    let reply = raw_reply.trim();
    let expected = if cmd == IpcCommand::Ping {
        "pong"
    } else {
        "ok"
    };
    if reply == expected {
        Ok(reply.to_string())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected IPC reply: {reply:?}"),
        ))
    }
}

/// Remove the IPC socket or port file owned by this daemon instance on shutdown.
pub fn cleanup_server() {
    #[cfg(target_os = "linux")]
    if let Some(path) = OWNED_SOCKET
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        let _ = std::fs::remove_file(path);
    }

    #[cfg(target_os = "windows")]
    if let Some((path, expected)) = OWNED_PORT_FILE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        && std::fs::read_to_string(&path).ok().as_deref() == Some(expected.as_str())
    {
        let _ = std::fs::remove_file(path);
    }
}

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
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime.is_empty()
    {
        PathBuf::from(runtime).join("fletch.sock")
    } else {
        let uid = unsafe { libc::geteuid() };
        std::env::temp_dir()
            .join(format!("fletch-{uid}"))
            .join("fletch.sock")
    }
}

#[cfg(target_os = "windows")]
pub fn port_file_path() -> PathBuf {
    crate::config::data_dir().join("ipc.port")
}

// Cap line length and verify the per-instance token in constant time (used on Windows TCP
// where Unix socket file permissions aren't available).
async fn handle_connection<S>(
    stream: S,
    tx: UnboundedSender<IpcCommand>,
    expected_token: Option<&str>,
) where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half.take(MAX_IPC_LINE_BYTES));
    let mut line = String::new();
    let Ok(Ok(read)) = tokio::time::timeout(IPC_IO_TIMEOUT, reader.read_line(&mut line)).await
    else {
        return;
    };
    if read == 0 {
        return;
    }

    let trimmed = line.trim();
    let cmd_str = match expected_token {
        Some(token) => {
            let Some((provided, rest)) = trimmed.split_once(' ') else {
                return;
            };
            if !constant_time_eq(provided.as_bytes(), token.as_bytes()) {
                return;
            }
            rest
        }
        None => trimmed,
    };

    if let Some(cmd) = IpcCommand::parse(cmd_str) {
        let reply: &[u8] = if cmd == IpcCommand::Ping {
            b"pong\n"
        } else {
            let _ = tx.send(cmd);
            b"ok\n"
        };
        let _ = tokio::time::timeout(IPC_IO_TIMEOUT, write_half.write_all(reply)).await;
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(any(target_os = "windows", test))]
fn generate_auth_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let s1 = RandomState::new().build_hasher().finish();
    let s2 = RandomState::new().build_hasher().finish();
    let pid = u64::from(std::process::id());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    format!("{:016x}{:016x}", s1 ^ pid, s2 ^ nanos)
}

/// Bind an IPC server and forward received commands to `tx`.
#[cfg(target_os = "linux")]
pub async fn serve(path: PathBuf, tx: UnboundedSender<IpcCommand>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::UnixListener;

    if path.exists() {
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
        if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|v| v.is_empty()) {
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }

    let listener = UnixListener::bind(&path)?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    *OWNED_SOCKET.lock().unwrap_or_else(PoisonError::into_inner) = Some(path);

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    handle_connection(stream, tx, None).await;
                });
            }
            Err(_) => {
                tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub async fn send_command_to_socket(path: &Path, cmd: IpcCommand) -> io::Result<String> {
    use tokio::net::UnixStream;

    let mut stream = tokio::time::timeout(IPC_IO_TIMEOUT, UnixStream::connect(path))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC connect timed out"))??;
    let payload = format!("{}\n", cmd.as_wire());
    tokio::time::timeout(IPC_IO_TIMEOUT, async {
        stream.write_all(payload.as_bytes()).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC write timed out"))??;

    let mut reader = BufReader::new(stream.take(MAX_IPC_LINE_BYTES));
    let mut reply = String::new();
    let _ = tokio::time::timeout(IPC_IO_TIMEOUT, reader.read_line(&mut reply))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC read timed out"))??;
    verify_reply(cmd, &reply)
}

#[cfg(target_os = "windows")]
pub async fn serve(port_file: PathBuf, tx: UnboundedSender<IpcCommand>) -> io::Result<()> {
    use std::sync::Arc;
    use tokio::net::TcpListener;

    if port_file.exists()
        && send_command_to_port(&port_file, IpcCommand::Ping)
            .await
            .is_ok()
    {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "another fletch instance is already running",
        ));
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let token = Arc::new(generate_auth_token());
    let contents = format!("{port}:{token}");
    crate::write_file_atomic(&port_file, contents.as_bytes())?;
    *OWNED_PORT_FILE
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some((port_file, contents));

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let tx = tx.clone();
                let token = Arc::clone(&token);
                tokio::spawn(async move {
                    handle_connection(stream, tx, Some(token.as_str())).await;
                });
            }
            Err(_) => {
                tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub async fn send_command_to_port(port_file: &Path, cmd: IpcCommand) -> io::Result<String> {
    use tokio::net::TcpStream;

    let raw = tokio::fs::read_to_string(port_file).await?;
    let (port_str, token) = raw
        .trim()
        .split_once(':')
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid ipc port file"))?;
    let port = port_str
        .parse::<u16>()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ipc port"))?;

    let mut stream = tokio::time::timeout(IPC_IO_TIMEOUT, TcpStream::connect(("127.0.0.1", port)))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC connect timed out"))??;
    let payload = format!("{token} {}\n", cmd.as_wire());
    tokio::time::timeout(IPC_IO_TIMEOUT, async {
        stream.write_all(payload.as_bytes()).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC write timed out"))??;

    let mut reader = BufReader::new(stream.take(MAX_IPC_LINE_BYTES));
    let mut reply = String::new();
    let _ = tokio::time::timeout(IPC_IO_TIMEOUT, reader.read_line(&mut reply))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC read timed out"))??;
    verify_reply(cmd, &reply)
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

    #[test]
    fn auth_token_and_constant_time_eq() {
        let tok = generate_auth_token();
        assert_eq!(tok.len(), 32);
        assert!(constant_time_eq(tok.as_bytes(), tok.as_bytes()));
        assert!(!constant_time_eq(tok.as_bytes(), b"wrong"));
    }

    #[test]
    fn verify_reply_rejects_empty_and_foreign_banners() {
        assert_eq!(
            verify_reply(IpcCommand::Ping, "pong\n").expect("pong"),
            "pong"
        );
        assert_eq!(verify_reply(IpcCommand::Toggle, "ok\n").expect("ok"), "ok");
        assert!(verify_reply(IpcCommand::Ping, "").is_err());
        assert!(verify_reply(IpcCommand::Ping, "ok\n").is_err());
        assert!(verify_reply(IpcCommand::Toggle, "pong\n").is_err());
        assert!(verify_reply(IpcCommand::Ping, "HTTP/1.1 400 Bad Request\r\n").is_err());
        assert!(verify_reply(IpcCommand::Toggle, "SSH-2.0-OpenSSH_9.9\r\n").is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn socket_client_rejects_eof_and_foreign_replies() {
        use tokio::net::UnixListener;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let sock = std::env::temp_dir().join(format!(
            "fletch-ipc-foreign-{}-{nanos}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&sock).expect("bind mock listener");
        let server = tokio::spawn(async move {
            // First connection reads the command and closes immediately (empty EOF).
            let (mut stream, _) = listener.accept().await.expect("accept eof");
            let mut buf = [0u8; 64];
            let _ = stream.read(&mut buf).await;
            let _ = stream.shutdown().await;
            // Second connection reads the command and replies with an HTTP banner.
            let (mut stream, _) = listener.accept().await.expect("accept http");
            let _ = stream.read(&mut buf).await;
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n").await;
            let _ = stream.shutdown().await;
        });

        let eof_err = send_command_to_socket(&sock, IpcCommand::Ping)
            .await
            .expect_err("empty EOF must fail");
        assert_eq!(eof_err.kind(), io::ErrorKind::InvalidData);

        let http_err = send_command_to_socket(&sock, IpcCommand::Ping)
            .await
            .expect_err("foreign banner must fail");
        assert_eq!(http_err.kind(), io::ErrorKind::InvalidData);

        server.await.expect("join mock server");
        let _ = std::fs::remove_file(&sock);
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
        std::fs::write(&sock, b"stale").expect("write stale");

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sock_clone = sock.clone();
        let server = tokio::spawn(async move {
            let _ = serve(sock_clone, tx).await;
        });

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
        cleanup_server();
        assert!(!sock.exists());
    }
}
