use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;
use uuid::Uuid;

use crate::error::{KernelError, KernelResult};
use crate::preview::detect::mime_for_extension;

pub const PREVIEW_TEMP_SCOPE_ID: &str = "__preview_tmp__";

struct BridgeServerState {
    port: u16,
    stop_flag: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

/// Local read-only loopback HTTP/1.1 preview bridge bound strictly to `127.0.0.1:0`.
///
/// Lazily initialized on first URL/port request so headless `kova-mcp` standalone mode
/// binds ZERO TCP ports until HTML/PDF/image preview is actually needed, and cleanly
/// stops its listener thread on `KovaKernel::shutdown()`.
///
/// Security invariants:
/// 1. Listens ONLY on `127.0.0.1` (never `0.0.0.0`).
/// 2. Every request MUST supply the 256-bit random `session_token` in `/preview/<token>/<scope>/<rel>`.
/// 3. Only registered root directories are served; canonicalized paths are verified to stay within root.
/// 4. Rejects `..`, backslashes, NUL bytes, symlink escapes (`403`), and all non-GET/HEAD methods (`405`).
/// 5. Applies strict `X-Content-Type-Options: nosniff` and HTML CSP headers (scripts disabled by default).
pub struct PreviewHttpBridge {
    session_token: String,
    roots: Arc<RwLock<HashMap<String, PathBuf>>>,
    temp_dir: PathBuf,
    server: Mutex<Option<BridgeServerState>>,
}

impl PreviewHttpBridge {
    /// Creates a lazy preview bridge without binding any TCP port until first use.
    pub fn lazy(temp_dir: PathBuf) -> KernelResult<Self> {
        fs::create_dir_all(&temp_dir)?;
        let session_token = generate_256bit_token();
        let roots = Arc::new(RwLock::new(HashMap::new()));
        if let Ok(canonical_tmp) = fs::canonicalize(&temp_dir) {
            if let Ok(mut guard) = roots.write() {
                guard.insert(PREVIEW_TEMP_SCOPE_ID.to_string(), canonical_tmp);
            }
        }
        Ok(Self {
            session_token,
            roots,
            temp_dir,
            server: Mutex::new(None),
        })
    }

    /// Creates and eagerly starts the preview bridge (kept for backwards compatibility).
    pub fn start(temp_dir: PathBuf) -> KernelResult<Self> {
        let bridge = Self::lazy(temp_dir)?;
        bridge.ensure_started()?;
        Ok(bridge)
    }

    /// Returns `true` if the local loopback HTTP listener is currently running.
    pub fn is_running(&self) -> bool {
        self.server
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| !s.stop_flag.load(Ordering::Relaxed)))
            .unwrap_or(false)
    }

    /// Lazily binds `127.0.0.1:0` and spawns the stoppable accept thread on first need.
    pub fn ensure_started(&self) -> KernelResult<u16> {
        let mut guard = self
            .server
            .lock()
            .map_err(|_| KernelError::Internal("preview bridge state lock poisoned".into()))?;
        if let Some(ref srv) = *guard {
            if !srv.stop_flag.load(Ordering::Relaxed) {
                return Ok(srv.port);
            }
        }

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| KernelError::Internal(format!("failed binding preview bridge: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| KernelError::Internal(format!("failed reading preview bridge port: {e}")))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| KernelError::Internal(format!("failed setting preview bridge nonblocking: {e}")))?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_flag);
        let token_clone = self.session_token.clone();
        let roots_clone = Arc::clone(&self.roots);

        let handle = std::thread::Builder::new()
            .name("kova-preview-bridge".to_string())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let tok = token_clone.clone();
                            let rts = Arc::clone(&roots_clone);
                            std::thread::spawn(move || {
                                handle_connection(stream, &tok, &rts);
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Err(_) => {
                            if stop_bg.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            })
            .map_err(|e| KernelError::Internal(format!("failed spawning preview bridge: {e}")))?;

        *guard = Some(BridgeServerState {
            port,
            stop_flag,
            accept_thread: Some(handle),
        });
        Ok(port)
    }

    /// Gracefully stops the loopback preview listener thread if running.
    pub fn stop(&self) {
        let state = self.server.lock().ok().and_then(|mut g| g.take());
        if let Some(mut srv) = state {
            srv.stop_flag.store(true, Ordering::SeqCst);
            if let Some(handle) = srv.accept_thread.take() {
                let _ = handle.join();
            }
        }
    }

    pub fn port(&self) -> u16 {
        self.ensure_started().unwrap_or(0)
    }

    pub fn session_token(&self) -> &str {
        &self.session_token
    }

    pub fn temp_dir(&self) -> &Path {
        &self.temp_dir
    }

    pub fn register_root(&self, scope_id: &str, root: PathBuf) -> KernelResult<()> {
        let canonical = fs::canonicalize(&root).map_err(|e| {
            KernelError::NotFound(format!("preview root unavailable ({}): {e}", root.display()))
        })?;
        if !canonical.is_dir() {
            return Err(KernelError::InvalidInput(format!(
                "preview root is not a directory: {}",
                root.display()
            )));
        }
        let mut guard = self
            .roots
            .write()
            .map_err(|_| KernelError::Internal("preview roots lock poisoned".into()))?;
        guard.insert(scope_id.to_string(), canonical);
        Ok(())
    }

    /// Registers the parent directory of an explicitly opened local file and returns `(scope_id, file_name)`.
    pub fn register_file_parent(&self, file_path: &Path) -> KernelResult<(String, String)> {
        let canonical_file = fs::canonicalize(file_path).map_err(|e| {
            KernelError::NotFound(format!("file unavailable ({}): {e}", file_path.display()))
        })?;
        let parent = canonical_file.parent().ok_or_else(|| {
            KernelError::InvalidInput(format!("file has no parent dir: {}", file_path.display()))
        })?;
        let file_name = canonical_file
            .file_name()
            .ok_or_else(|| KernelError::InvalidInput("invalid file name".into()))?
            .to_string_lossy()
            .into_owned();

        let mut hasher = Sha256::new();
        hasher.update(parent.to_string_lossy().as_bytes());
        let digest = hex_encode(&hasher.finalize());
        let scope_id = format!("ext_{}", &digest[..16]);

        self.register_root(&scope_id, parent.to_path_buf())?;
        Ok((scope_id, file_name))
    }

    pub fn build_url(&self, scope_id: &str, rel_path: &str, query: Option<&str>) -> String {
        let port = self.port();
        let clean_rel = rel_path.replace('\\', "/");
        let encoded_rel = clean_rel
            .trim_start_matches('/')
            .split('/')
            .filter(|seg| !seg.is_empty())
            .map(percent_encode_segment)
            .collect::<Vec<_>>()
            .join("/");
        match query {
            Some(q) if !q.is_empty() => format!(
                "http://127.0.0.1:{}/preview/{}/{}/{}?{}",
                port,
                self.session_token,
                percent_encode_segment(scope_id),
                encoded_rel,
                q
            ),
            _ => format!(
                "http://127.0.0.1:{}/preview/{}/{}/{}",
                port,
                self.session_token,
                percent_encode_segment(scope_id),
                encoded_rel
            ),
        }
    }
}

impl Drop for PreviewHttpBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

fn handle_connection(
    mut stream: TcpStream,
    expected_token: &str,
    roots: &Arc<RwLock<HashMap<String, PathBuf>>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let mut req_buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                req_buf.extend_from_slice(&chunk[..n]);
                if req_buf.windows(4).any(|w| w == b"\r\n\r\n") || req_buf.len() >= 16_384 {
                    break;
                }
            }
            Err(_) => return,
        }
    }

    if req_buf.is_empty() {
        return;
    }

    let req_str = String::from_utf8_lossy(&req_buf);
    let mut lines = req_str.split("\r\n");
    let Some(request_line) = lines.next() else {
        let _ = send_error(&mut stream, 400, "Bad Request", "malformed request");
        return;
    };

    let mut parts = request_line.split_whitespace();
    let Some(method) = parts.next() else {
        let _ = send_error(&mut stream, 400, "Bad Request", "missing method");
        return;
    };
    let Some(raw_target) = parts.next() else {
        let _ = send_error(&mut stream, 400, "Bad Request", "missing target");
        return;
    };

    // Strict read-only enforcement
    if method != "GET" && method != "HEAD" {
        let _ = send_method_not_allowed(&mut stream);
        return;
    }

    // Parse Range header if present
    let mut range_header: Option<String> = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                range_header = Some(v.trim().to_string());
            }
        }
    }

    let (raw_path, raw_query) = match raw_target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (raw_target, None),
    };

    // Reject raw traversal attempts immediately before segment splitting
    let decoded_full = match percent_decode(raw_path) {
        Ok(s) => s,
        Err(_) => {
            let _ = send_error(&mut stream, 400, "Bad Request", "invalid percent encoding");
            return;
        }
    };
    if decoded_full.contains('\0') || decoded_full.contains('\\') {
        let _ = send_error(&mut stream, 403, "Forbidden", "forbidden path characters");
        return;
    }

    // Expected: /preview/<token>/<scope_id>/<rel_path...>
    let trimmed = raw_path.trim_start_matches('/');
    let mut segs = trimmed.splitn(4, '/');
    let prefix = segs.next().unwrap_or("");
    let token = segs.next().unwrap_or("");
    let scope_raw = segs.next().unwrap_or("");
    let rel_raw = segs.next().unwrap_or("");

    if prefix != "preview" || !constant_time_eq(token.as_bytes(), expected_token.as_bytes()) {
        let _ = send_error(&mut stream, 403, "Forbidden", "invalid preview session token");
        return;
    }

    let scope_id = match percent_decode(scope_raw) {
        Ok(s) if !s.is_empty() => s,
        _ => {
            let _ = send_error(&mut stream, 403, "Forbidden", "invalid scope id");
            return;
        }
    };

    let rel_decoded = match percent_decode(rel_raw) {
        Ok(s) if !s.is_empty() => s,
        _ => {
            let _ = send_error(&mut stream, 403, "Forbidden", "invalid relative path");
            return;
        }
    };

    if rel_decoded.contains('\0') || rel_decoded.contains('\\') {
        let _ = send_error(&mut stream, 403, "Forbidden", "forbidden path characters");
        return;
    }

    // Check every segment strictly against directory traversal (`..`)
    let mut clean_rel = PathBuf::new();
    for seg in rel_decoded.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let _ = send_error(&mut stream, 403, "Forbidden", "path traversal blocked");
            return;
        }
        clean_rel.push(seg);
    }
    if clean_rel.as_os_str().is_empty() {
        let _ = send_error(&mut stream, 403, "Forbidden", "empty relative path");
        return;
    }

    let allowed_root = {
        let Ok(guard) = roots.read() else {
            let _ = send_error(&mut stream, 500, "Internal Server Error", "lock error");
            return;
        };
        guard.get(&scope_id).cloned()
    };

    let Some(canonical_root) = allowed_root else {
        let _ = send_error(&mut stream, 403, "Forbidden", "unregistered preview root");
        return;
    };

    let candidate = canonical_root.join(&clean_rel);
    let canonical_target = match fs::canonicalize(&candidate) {
        Ok(p) => p,
        Err(_) => {
            let _ = send_error(&mut stream, 404, "Not Found", "resource not found");
            return;
        }
    };

    // Secondary canonicalization check catches any symlink escape outside allowed_root
    if !canonical_target.starts_with(&canonical_root) {
        let _ = send_error(
            &mut stream,
            403,
            "Forbidden",
            "canonical path escapes registered root",
        );
        return;
    }

    if !canonical_target.is_file() {
        let _ = send_error(&mut stream, 404, "Not Found", "target is not a file");
        return;
    }

    let ext = canonical_target
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let content_type = mime_for_extension(ext);
    let is_html = matches!(ext.to_lowercase().as_str(), "html" | "htm" | "xhtml");

    let interactive_mode = raw_query
        .map(|q| {
            q.split('&')
                .any(|kv| kv.eq_ignore_ascii_case("mode=interactive"))
        })
        .unwrap_or(false);

    let extra_headers = if is_html {
        if interactive_mode {
            "Content-Security-Policy: default-src 'self' data: blob:; script-src 'self' 'unsafe-inline' 'unsafe-eval' blob:; style-src 'self' 'unsafe-inline' data:; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' data: blob:; object-src 'none';\r\n"
        } else {
            "Content-Security-Policy: default-src 'self' data: blob:; script-src 'none'; style-src 'self' 'unsafe-inline' data:; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' data: blob:; object-src 'none';\r\n"
        }
    } else {
        ""
    };

    let Ok(mut file) = File::open(&canonical_target) else {
        let _ = send_error(&mut stream, 404, "Not Found", "unable to open file");
        return;
    };
    let Ok(meta) = file.metadata() else {
        let _ = send_error(&mut stream, 500, "Internal Server Error", "metadata error");
        return;
    };
    let total_len = meta.len();

    // Handle optional HTTP Range request for PDF / media
    if let Some(range_val) = range_header {
        if let Some((start, end)) = parse_byte_range(&range_val, total_len) {
            let chunk_len = end - start + 1;
            let header = format!(
                "HTTP/1.1 206 Partial Content\r\n\
                 Content-Type: {content_type}\r\n\
                 Content-Length: {chunk_len}\r\n\
                 Content-Range: bytes {start}-{end}/{total_len}\r\n\
                 Accept-Ranges: bytes\r\n\
                 X-Content-Type-Options: nosniff\r\n\
                 Cache-Control: no-store\r\n\
                 {extra_headers}\
                 Connection: close\r\n\r\n"
            );
            if stream.write_all(header.as_bytes()).is_err() {
                return;
            }
            if method == "GET" && file.seek(SeekFrom::Start(start)).is_ok() {
                let _ = std::io::copy(&mut file.take(chunk_len), &mut stream);
            }
            let _ = stream.flush();
            return;
        }
    }

    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {total_len}\r\n\
         Accept-Ranges: bytes\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         {extra_headers}\
         Connection: close\r\n\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }
    if method == "GET" {
        let _ = std::io::copy(&mut file, &mut stream);
    }
    let _ = stream.flush();
}

fn send_error(stream: &mut TcpStream, status: u16, reason: &str, body: &str) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn send_method_not_allowed(stream: &mut TcpStream) -> std::io::Result<()> {
    let body = "read-only preview server: only GET and HEAD are allowed";
    let resp = format!(
        "HTTP/1.1 405 Method Not Allowed\r\n\
         Allow: GET, HEAD\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn parse_byte_range(header: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = header.strip_prefix("bytes=")?;
    let first_range = spec.split(',').next()?.trim();
    let (start_s, end_s) = first_range.split_once('-')?;
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total_len - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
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

fn generate_256bit_token() -> String {
    let mut hasher = Sha256::new();
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hex_encode(&hasher.finalize())
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

fn percent_encode_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn percent_decode(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(());
            }
            let hi = hex_val(bytes[i + 1]).ok_or(())?;
            let lo = hex_val(bytes[i + 2]).ok_or(())?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
