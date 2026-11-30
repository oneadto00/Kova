use std::collections::BTreeMap;
use std::path::Path;

use kova_protocol::rpc::RpcError;
use kova_protocol::scope::ConnectionRecord;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;
use zeroize::Zeroizing;

/// Optional SSH bastion/jump tunnel specification for remote DB connections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfig {
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_secret_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_forward_port: Option<u16>,
}

fn default_ssh_port() -> u16 {
    22
}

/// Structured result of parsing a database URI (`mysql://`, `postgres://`, `redis://`, `sqlite://`).
/// Never echoes plaintext passwords into `config`; instead suggests a Vault `${secret:...}` ref.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedConnectionUri {
    pub driver: String,
    pub config: BTreeMap<String, Value>,
    pub has_password: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_secret_key: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Parses `mysql://`, `postgres://`, `postgresql://`, `redis://`, `rediss://`, or `sqlite://` URIs.
pub fn parse_connection_uri(
    raw_uri: &str,
    secret_key_hint: Option<&str>,
) -> Result<ParsedConnectionUri, RpcError> {
    let trimmed = raw_uri.trim();
    if trimmed.is_empty() {
        return Err(RpcError::invalid_params("connection URI must not be empty"));
    }

    // Handle sqlite://path or sqlite:///abs/path or sqlite::memory:
    if let Some(rest) = trimmed
        .strip_prefix("sqlite://")
        .or_else(|| trimmed.strip_prefix("sqlite:"))
    {
        let path = if rest.is_empty() || rest == ":memory:" {
            ":memory:".to_string()
        } else {
            rest.to_string()
        };
        let mut config = BTreeMap::new();
        config.insert("path".to_string(), json!(path));
        return Ok(ParsedConnectionUri {
            driver: "sqlite".to_string(),
            config,
            has_password: false,
            suggested_secret_key: None,
            warnings: Vec::new(),
        });
    }

    let parsed = Url::parse(trimmed)
        .map_err(|e| RpcError::invalid_params(format!("invalid database connection URI: {e}")))?;

    let (driver, default_port, default_tls) = match parsed.scheme().to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => ("postgres", 5432u16, "prefer"),
        "mysql" | "mariadb" => ("mysql", 3306u16, "prefer"),
        "redis" => ("redis", 6379u16, "disable"),
        "rediss" => ("redis", 6379u16, "require"),
        other => {
            return Err(RpcError::invalid_params(format!(
                "unsupported database URI scheme `{other}` (supported: mysql, postgres, redis, sqlite)"
            )));
        }
    };

    let host = parsed
        .host_str()
        .ok_or_else(|| RpcError::invalid_params("connection URI missing host"))?
        .to_string();
    let port = parsed.port().unwrap_or(default_port);

    let mut config = BTreeMap::new();
    config.insert("host".to_string(), json!(host));
    config.insert("port".to_string(), json!(port));

    if !parsed.username().is_empty() {
        config.insert("username".to_string(), json!(parsed.username()));
    }

    let has_password = parsed.password().is_some();
    let mut suggested_secret_key = None;
    let mut warnings = Vec::new();
    if has_password {
        let key = secret_key_hint
            .map(str::to_string)
            .unwrap_or_else(|| format!("db_{driver}_{}_password", sanitize_key(&host)));
        config.insert("password".to_string(), json!(format!("${{secret:{key}}}")));
        suggested_secret_key = Some(key);
        warnings.push(
            "Plaintext password omitted from config; store it in Kova Secret Vault using the suggested secretRef."
                .to_string(),
        );
    }

    let path_segment = parsed.path().trim_start_matches('/');
    if driver == "redis" {
        let db_idx = if path_segment.is_empty() {
            0u8
        } else {
            path_segment.parse::<u8>().map_err(|_| {
                RpcError::invalid_params(format!("invalid Redis db index `{path_segment}`"))
            })?
        };
        if db_idx > 15 {
            warnings.push(format!(
                "Redis DB index {db_idx} exceeds default 0..15 range"
            ));
        }
        config.insert("dbIndex".to_string(), json!(db_idx));
        config.insert("keySeparator".to_string(), json!(":"));
    } else if !path_segment.is_empty() {
        config.insert("database".to_string(), json!(path_segment));
    }

    // Parse query parameters (`sslmode`, `tls`, etc.)
    let mut tls_mode = default_tls.to_string();
    for (k, v) in parsed.query_pairs() {
        let kl = k.to_ascii_lowercase();
        if kl == "sslmode" || kl == "tls" {
            tls_mode = v.into_owned();
        }
    }
    config.insert("tlsMode".to_string(), json!(tls_mode));

    Ok(ParsedConnectionUri {
        driver: driver.to_string(),
        config,
        has_password,
        suggested_secret_key,
        warnings,
    })
}

/// Resolves a string config value that may contain `${secret:<key>}` using injected Vault secrets
/// wrapped in `Zeroizing<String>` so plaintext is wiped on drop.
pub fn resolve_secret_field(
    conn: &ConnectionRecord,
    field: &str,
    secrets: &BTreeMap<String, String>,
) -> Option<Zeroizing<String>> {
    if let Some(raw) = conn.config_redacted.get(field).and_then(|v| v.as_str()) {
        if let Some(key) = raw
            .strip_prefix("${secret:")
            .and_then(|s| s.strip_suffix('}'))
        {
            return secrets.get(key).map(|v| Zeroizing::new(v.clone()));
        }
        if raw != "[REDACTED]" && !raw.is_empty() {
            return Some(Zeroizing::new(raw.to_string()));
        }
    }
    // Fallback: if exactly one secret_ref is configured and field is `password`, use it.
    if field == "password" && conn.secret_refs.len() == 1 {
        if let Some(v) = secrets.get(&conn.secret_refs[0]) {
            return Some(Zeroizing::new(v.clone()));
        }
    }
    None
}

/// Validates optional `sshTunnel` config inside a connection record.
pub fn parse_ssh_tunnel(conn: &ConnectionRecord) -> Result<Option<SshTunnelConfig>, RpcError> {
    let Some(val) = conn.config_redacted.get("sshTunnel") else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let cfg: SshTunnelConfig = serde_json::from_value(val.clone())
        .map_err(|e| RpcError::invalid_params(format!("invalid sshTunnel config: {e}")))?;
    if cfg.host.trim().is_empty() || cfg.user.trim().is_empty() {
        return Err(RpcError::invalid_params(
            "sshTunnel requires non-empty `host` and `user`",
        ));
    }
    Ok(Some(cfg))
}

/// Scrubs any known secret plaintext values from error strings before returning to callers.
pub fn scrub_secrets(text: &str, secrets: &BTreeMap<String, String>) -> String {
    let mut clean = text.to_string();
    for val in secrets.values() {
        if !val.is_empty() && clean.contains(val.as_str()) {
            clean = clean.replace(val.as_str(), "[REDACTED]");
        }
    }
    clean
}

/// Read-only discovery of local database candidates from `compose.yaml`, `.env*` key templates
/// (NEVER leaking secret values!), and local `.sqlite`/`.sqlite3`/`.db` files.
pub fn discover_local_candidates(workspace_root: &Path) -> Vec<Value> {
    let mut candidates = Vec::new();

    // 1. Scan compose files
    for fname in [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ] {
        let p = workspace_root.join(fname);
        if p.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Ok(yaml) = serde_yaml::from_str::<Value>(&raw) {
                    if let Some(services) = yaml.get("services").and_then(|v| v.as_object()) {
                        for (svc_name, svc_def) in services {
                            let image = svc_def
                                .get("image")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let driver = if image.contains("postgres") {
                                Some(("postgres", 5432u16))
                            } else if image.contains("mysql") || image.contains("mariadb") {
                                Some(("mysql", 3306u16))
                            } else if image.contains("redis") || image.contains("valkey") {
                                Some(("redis", 6379u16))
                            } else {
                                None
                            };
                            if let Some((drv, default_port)) = driver {
                                let port =
                                    extract_compose_host_port(svc_def).unwrap_or(default_port);
                                candidates.push(json!({
                                    "name": format!("{svc_name} (compose)"),
                                    "driver": drv,
                                    "envTier": "local",
                                    "discoveredFrom": fname,
                                    "config": {
                                        "host": "127.0.0.1",
                                        "port": port,
                                    },
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Scan `.env` templates — STRICTLY key names and host/port templates, NEVER secret values!
    for fname in [".env", ".env.local", ".env.example"] {
        let p = workspace_root.join(fname);
        if p.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&p) {
                let mut found_keys = Vec::new();
                for line in raw.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    if let Some((key, val)) = trimmed.split_once('=') {
                        let k = key.trim();
                        let ku = k.to_ascii_uppercase();
                        if ku.contains("DATABASE_URL")
                            || ku.starts_with("POSTGRES_")
                            || ku.starts_with("PG")
                            || ku.starts_with("MYSQL_")
                            || ku.starts_with("REDIS_")
                        {
                            found_keys.push(k.to_string());
                            // If a URL template is present, parse ONLY scheme/host/port/db without exposing password.
                            let v_clean = val.trim().trim_matches('"').trim_matches('\'');
                            if ku.ends_with("_URL") {
                                if let Ok(parsed) = parse_connection_uri(v_clean, None) {
                                    candidates.push(json!({
                                        "name": format!("{k} ({fname})"),
                                        "driver": parsed.driver,
                                        "envTier": "local",
                                        "discoveredFrom": format!("{fname}:{k}"),
                                        "config": parsed.config,
                                        "requiresSecretSetup": parsed.has_password,
                                    }));
                                }
                            }
                        }
                    }
                }
                if !found_keys.is_empty()
                    && !candidates.iter().any(|c| {
                        c["discoveredFrom"]
                            .as_str()
                            .is_some_and(|s| s.starts_with(fname))
                    })
                {
                    candidates.push(json!({
                        "name": format!("Environment template ({fname})"),
                        "driver": "postgres",
                        "envTier": "local",
                        "discoveredFrom": fname,
                        "envKeysDetected": found_keys,
                        "config": { "host": "127.0.0.1", "port": 5432 },
                    }));
                }
            }
        }
    }

    // 3. Scan local SQLite files (depth <= 3, skipping vendor/build dirs)
    let mut sqlite_paths = Vec::new();
    collect_sqlite_files(workspace_root, 0, 3, &mut sqlite_paths);
    for path in sqlite_paths {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("local.sqlite")
            .to_string();
        candidates.push(json!({
            "name": name,
            "driver": "sqlite",
            "envTier": "local",
            "discoveredFrom": "filesystem",
            "config": {
                "path": path.to_string_lossy(),
            },
        }));
    }

    candidates
}

fn extract_compose_host_port(svc_def: &Value) -> Option<u16> {
    let ports = svc_def.get("ports")?.as_array()?;
    for p in ports {
        if let Some(s) = p.as_str() {
            let clean = s.split('/').next().unwrap_or(s);
            let parts: Vec<&str> = clean.split(':').collect();
            let candidate = match parts.len() {
                1 => parts[0],
                2 => parts[0],
                3 => parts[1],
                _ => continue,
            };
            if let Ok(port) = candidate.parse::<u16>() {
                return Some(port);
            }
        } else if let Some(n) = p.as_u64() {
            if n <= u16::MAX as u64 {
                return Some(n as u16);
            }
        } else if let Some(pub_port) = p.get("published") {
            if let Some(n) = pub_port.as_u64() {
                return Some(n as u16);
            }
            if let Some(s) = pub_port.as_str() {
                if let Ok(port) = s.parse::<u16>() {
                    return Some(port);
                }
            }
        }
    }
    None
}

fn collect_sqlite_files(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<std::path::PathBuf>,
) {
    if depth > max_depth || out.len() >= 32 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if p.is_file() {
            let ext = p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase());
            if matches!(ext.as_deref(), Some("sqlite" | "sqlite3" | "db")) {
                out.push(p);
            }
        } else if p.is_dir()
            && !matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | ".venv" | "dist" | "build"
            )
        {
            collect_sqlite_files(&p, depth + 1, max_depth, out);
        }
    }
}

fn sanitize_key(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}
