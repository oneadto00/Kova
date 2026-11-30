use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kova_protocol::rpc::RpcError;
use rand::RngCore;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::hub::artifact::ArtifactRegistry;
use crate::hub::workspace::{resolve_sandboxed_path, WorkspaceHub};

/// Localhost-only (`127.0.0.1:0`) read-only HTTP bridge with 256-bit session token authentication
/// and strict path-traversal / symlink-escape protection for `<iframe sandbox>` previews.
pub struct PreviewBridge {
    addr: SocketAddr,
    session_token: String,
    shutdown_tx: watch::Sender<bool>,
    server_task: tokio::task::JoinHandle<()>,
}

impl PreviewBridge {
    pub async fn start(
        workspaces: Arc<WorkspaceHub>,
        artifacts: Arc<ArtifactRegistry>,
    ) -> Result<Self, RpcError> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| RpcError::internal(format!("preview bridge bind failed: {e}")))?;
        let addr = listener
            .local_addr()
            .map_err(|e| RpcError::internal(format!("preview bridge local_addr failed: {e}")))?;

        let mut token_bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut token_bytes);
        let session_token = hex::encode(token_bytes);

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let token_clone = session_token.clone();

        let server_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        if let Ok((stream, _)) = accepted {
                            let ws = Arc::clone(&workspaces);
                            let arts = Arc::clone(&artifacts);
                            let tok = token_clone.clone();
                            tokio::spawn(async move {
                                let _ = handle_http_connection(stream, &tok, ws, arts).await;
                            });
                        }
                    }
                }
            }
        });

        Ok(Self {
            addr,
            session_token,
            shutdown_tx,
            server_task,
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn session_token(&self) -> &str {
        &self.session_token
    }

    pub fn artifact_url(&self, artifact_id: &str) -> String {
        format!(
            "http://{}/artifacts/{}?token={}",
            self.addr, artifact_id, self.session_token
        )
    }

    pub fn workspace_file_url(&self, workspace_id: &str, relative_path: &str) -> String {
        let trimmed = relative_path.trim_start_matches('/');
        format!(
            "http://{}/workspace/{}/{}?token={}",
            self.addr, workspace_id, trimmed, self.session_token
        )
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        self.server_task.abort();
    }
}

impl Drop for PreviewBridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn handle_http_connection(
    stream: TcpStream,
    expected_token: &str,
    workspaces: Arc<WorkspaceHub>,
    artifacts: Arc<ArtifactRegistry>,
) -> std::io::Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return send_response(
            &mut write_half,
            400,
            "Bad Request",
            "text/plain",
            b"Bad Request",
            false,
        )
        .await;
    }

    let method = parts[0];
    let raw_target = parts[1];

    // Read headers until blank line.
    let mut header_token: Option<String> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("x-kova-token") {
                header_token = Some(val.trim().to_string());
            }
        }
    }

    // 1. Strict read-only HTTP method enforcement.
    let is_head = match method {
        "GET" => false,
        "HEAD" => true,
        _ => {
            return send_response(
                &mut write_half,
                405,
                "Method Not Allowed",
                "text/plain",
                b"Read-only preview bridge only permits GET and HEAD",
                false,
            )
            .await;
        }
    };

    // 2. Parse path & query string and authenticate 256-bit session token (constant-time).
    let (raw_path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (raw_target, None),
    };

    let query_token = query.and_then(|q| {
        q.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            if k == "token" {
                Some(percent_decode(v))
            } else {
                None
            }
        })
    });

    let supplied = header_token.or(query_token).unwrap_or_default();
    if !constant_time_eq(supplied.as_bytes(), expected_token.as_bytes()) {
        return send_response(
            &mut write_half,
            403,
            "Forbidden",
            "text/plain",
            b"Invalid or missing session token",
            is_head,
        )
        .await;
    }

    let decoded_path = percent_decode(raw_path);
    if decoded_path.contains('\0') || decoded_path.contains("..") || raw_path.contains("..") {
        return send_response(
            &mut write_half,
            403,
            "Forbidden",
            "text/plain",
            b"Path traversal forbidden",
            is_head,
        )
        .await;
    }

    // 3. Dispatch `/artifacts/<id>` or `/workspace/<ws_id>/<rel_path>`.
    let resolved: Result<(PathBuf, String), (u16, &'static str)> =
        if let Some(art_id) = decoded_path.strip_prefix("/artifacts/") {
            if art_id.is_empty() || art_id.contains('/') {
                Err((400, "Bad Request"))
            } else {
                match artifacts.get(art_id) {
                    Ok(Some(rec)) => {
                        let p = PathBuf::from(&rec.path);
                        if p.is_file() {
                            Ok((p, rec.mime))
                        } else {
                            Err((404, "Not Found"))
                        }
                    }
                    Ok(None) => Err((404, "Not Found")),
                    Err(_) => Err((500, "Internal Server Error")),
                }
            }
        } else if let Some(rest) = decoded_path.strip_prefix("/workspace/") {
            match rest.split_once('/') {
                Some((ws_id, rel_path)) if !ws_id.is_empty() && !rel_path.is_empty() => {
                    match workspaces.get_workspace(ws_id) {
                        Ok(Some(ws)) => {
                            match resolve_sandboxed_path(Path::new(&ws.root_path), rel_path) {
                                Ok(canonical) if canonical.is_file() => {
                                    let mime = guess_mime(&canonical).to_string();
                                    Ok((canonical, mime))
                                }
                                Ok(_) => Err((404, "Not Found")),
                                Err(err) => {
                                    if matches!(
                                        err.code,
                                        kova_protocol::rpc::RpcErrorCode::Unauthorized
                                    ) {
                                        Err((403, "Forbidden"))
                                    } else {
                                        Err((404, "Not Found"))
                                    }
                                }
                            }
                        }
                        Ok(None) => Err((404, "Not Found")),
                        Err(_) => Err((500, "Internal Server Error")),
                    }
                }
                _ => Err((400, "Bad Request")),
            }
        } else {
            Err((404, "Not Found"))
        };

    match resolved {
        Ok((file_path, mime)) => match tokio::fs::read(&file_path).await {
            Ok(bytes) => send_response(&mut write_half, 200, "OK", &mime, &bytes, is_head).await,
            Err(_) => {
                send_response(
                    &mut write_half,
                    404,
                    "Not Found",
                    "text/plain",
                    b"Asset unreadable",
                    is_head,
                )
                .await
            }
        },
        Err((status, reason)) => {
            send_response(
                &mut write_half,
                status,
                reason,
                "text/plain",
                reason.as_bytes(),
                is_head,
            )
            .await
        }
    }
}

async fn send_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Content-Security-Policy: sandbox allow-scripts; default-src 'self' 'unsafe-inline' data: blob:;\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    writer.write_all(header.as_bytes()).await?;
    if !head_only {
        writer.write_all(body).await?;
    }
    writer.flush().await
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

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json; charset=utf-8",
        Some("md" | "markdown") => "text/markdown; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("txt" | "log") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
