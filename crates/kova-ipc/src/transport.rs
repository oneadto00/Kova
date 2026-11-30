use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::error::IpcError;

/// Resolves `$KOVA_HOME`, defaulting to `~/.kova`.
pub fn default_kova_home() -> PathBuf {
    if let Some(custom) = std::env::var_os("KOVA_HOME") {
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }

    #[cfg(unix)]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".kova");
    }

    #[cfg(windows)]
    if let Some(home) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(home).join(".kova");
    }

    std::env::temp_dir().join("kova-home")
}

/// Ensures `dir` exists and restricts its permissions to owner-only (`0700`) on Unix.
pub fn ensure_secure_dir(dir: &Path) -> Result<(), IpcError> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Cross-platform local IPC endpoint identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcEndpoint {
    UnixSocket(PathBuf),
    NamedPipe(String),
}

impl IpcEndpoint {
    /// Returns the default endpoint for a given `KOVA_HOME` directory.
    pub fn default_for_home(kova_home: &Path) -> Self {
        #[cfg(unix)]
        {
            Self::UnixSocket(kova_home.join("kovad.sock"))
        }
        #[cfg(windows)]
        {
            let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_string());
            let sanitized: String = user
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let home_tag = kova_home
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("default");
            let home_clean: String = home_tag
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            Self::NamedPipe(format!(r"\\.\pipe\kova-v2-{sanitized}-{home_clean}"))
        }
    }

    /// Parses a CLI `--socket` override into a platform-appropriate endpoint.
    pub fn from_override(raw: &str) -> Self {
        #[cfg(windows)]
        {
            if raw.starts_with(r"\\.\pipe\") {
                return Self::NamedPipe(raw.to_string());
            }
            return Self::NamedPipe(format!(r"\\.\pipe\{raw}"));
        }
        #[cfg(unix)]
        {
            Self::UnixSocket(PathBuf::from(raw))
        }
    }

    /// String representation suitable for CLI flags and diagnostics.
    pub fn to_flag_string(&self) -> String {
        match self {
            Self::UnixSocket(path) => path.to_string_lossy().into_owned(),
            Self::NamedPipe(pipe) => pipe.clone(),
        }
    }
}

/// Platform-agnostic local async IPC stream.
pub enum IpcStream {
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
    #[cfg(windows)]
    PipeClient(tokio::net::windows::named_pipe::NamedPipeClient),
    #[cfg(windows)]
    PipeServer(tokio::net::windows::named_pipe::NamedPipeServer),
}

impl AsyncRead for IpcStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for IpcStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_flush(cx),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_flush(cx),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// Connects to an existing local `kovad` IPC endpoint.
pub async fn connect_stream(endpoint: &IpcEndpoint) -> Result<IpcStream, IpcError> {
    match endpoint {
        #[cfg(unix)]
        IpcEndpoint::UnixSocket(path) => {
            let stream = tokio::net::UnixStream::connect(path).await?;
            Ok(IpcStream::Unix(stream))
        }
        #[cfg(not(unix))]
        IpcEndpoint::UnixSocket(_) => Err(IpcError::Protocol(
            "Unix domain sockets are not supported on this platform".to_string(),
        )),
        #[cfg(windows)]
        IpcEndpoint::NamedPipe(pipe_name) => {
            let client = tokio::net::windows::named_pipe::ClientOptions::new().open(pipe_name)?;
            Ok(IpcStream::PipeClient(client))
        }
        #[cfg(not(windows))]
        IpcEndpoint::NamedPipe(_) => Err(IpcError::Protocol(
            "Windows named pipes are not supported on this platform".to_string(),
        )),
    }
}

/// Cross-platform local IPC listener.
pub enum IpcListener {
    #[cfg(unix)]
    Unix {
        listener: tokio::net::UnixListener,
        path: PathBuf,
    },
    #[cfg(windows)]
    NamedPipe {
        pipe_name: String,
        next_server: tokio::net::windows::named_pipe::NamedPipeServer,
    },
}

impl IpcListener {
    /// Binds a local IPC listener with owner-only permissions.
    pub fn bind(endpoint: &IpcEndpoint) -> Result<Self, IpcError> {
        match endpoint {
            #[cfg(unix)]
            IpcEndpoint::UnixSocket(path) => {
                if let Some(parent) = path.parent() {
                    ensure_secure_dir(parent)?;
                }
                if path.exists() {
                    std::fs::remove_file(path)?;
                }
                let listener = tokio::net::UnixListener::bind(path)?;
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
                }
                Ok(Self::Unix {
                    listener,
                    path: path.clone(),
                })
            }
            #[cfg(not(unix))]
            IpcEndpoint::UnixSocket(_) => Err(IpcError::Protocol(
                "Unix domain sockets are not supported on this platform".to_string(),
            )),
            #[cfg(windows)]
            IpcEndpoint::NamedPipe(pipe_name) => {
                let server = tokio::net::windows::named_pipe::ServerOptions::new()
                    .first_pipe_instance(true)
                    .reject_remote_clients(true)
                    .create(pipe_name)?;
                Ok(Self::NamedPipe {
                    pipe_name: pipe_name.clone(),
                    next_server: server,
                })
            }
            #[cfg(not(windows))]
            IpcEndpoint::NamedPipe(_) => Err(IpcError::Protocol(
                "Windows named pipes are not supported on this platform".to_string(),
            )),
        }
    }

    /// Accepts the next inbound local client stream.
    pub async fn accept(&mut self) -> Result<IpcStream, IpcError> {
        match self {
            #[cfg(unix)]
            Self::Unix { listener, .. } => {
                let (stream, _) = listener.accept().await?;
                Ok(IpcStream::Unix(stream))
            }
            #[cfg(windows)]
            Self::NamedPipe {
                pipe_name,
                next_server,
            } => {
                next_server.connect().await?;
                let replacement = tokio::net::windows::named_pipe::ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(pipe_name)?;
                let connected = std::mem::replace(next_server, replacement);
                Ok(IpcStream::PipeServer(connected))
            }
        }
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let Self::Unix { path, .. } = self;
            let _ = std::fs::remove_file(path);
        }
    }
}
