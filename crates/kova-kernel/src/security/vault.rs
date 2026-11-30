use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use kova_protocol::rpc::RpcError;
use rand::RngCore;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

const KEYRING_SERVICE: &str = "dev.kova.v2.vault";
const REDACTED_MARKER: &str = "[REDACTED]";

/// Thread-safe secret redactor scrubbing all registered Vault secrets across logs, audits, and MCP.
#[derive(Clone, Default)]
pub struct Redactor {
    secrets: Arc<RwLock<Vec<Zeroizing<String>>>>,
}

impl Redactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update_secrets<I>(&self, values: I)
    where
        I: IntoIterator<Item = Zeroizing<String>>,
    {
        let mut collected: Vec<Zeroizing<String>> =
            values.into_iter().filter(|v| !v.is_empty()).collect();
        // Sort longest-first so shorter substrings don't break longer secret redaction.
        collected.sort_by_key(|a| std::cmp::Reverse(a.len()));
        *self.secrets.write().unwrap() = collected;
    }

    /// Replaces every registered secret value inside `input` with `[REDACTED]`.
    pub fn redact(&self, input: &str) -> String {
        let guard = self.secrets.read().unwrap();
        if guard.is_empty() || input.is_empty() {
            return input.to_string();
        }
        let mut out = input.to_string();
        for secret in guard.iter() {
            if !secret.is_empty() && out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), REDACTED_MARKER);
            }
        }
        out
    }

    /// Recursively scrubs all string values inside a JSON tree.
    pub fn redact_json(&self, value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(self.redact(s)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.redact_json(v)).collect())
            }
            Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (k, v) in map {
                    out.insert(k.clone(), self.redact_json(v));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaultBackendKind {
    Keyring,
    EncryptedFile,
}

#[derive(Serialize, Deserialize)]
struct EncryptedVaultFile {
    version: u32,
    salt_hex: String,
    nonce_hex: String,
    ciphertext_hex: String,
}

/// Zero-plaintext secret vault backed by OS Keychain with Argon2id + AES-256-GCM encrypted file fallback.
pub struct SecretVault {
    kova_home: PathBuf,
    vault_file: PathBuf,
    key_file: PathBuf,
    backend: VaultBackendKind,
    cache: RwLock<BTreeMap<String, Zeroizing<String>>>,
    redactor: Redactor,
}

impl SecretVault {
    pub fn open(kova_home: &Path, redactor: Redactor) -> Result<Self, RpcError> {
        crate::platform::ensure_private_dir(kova_home)
            .map_err(|e| RpcError::internal(format!("failed creating vault home: {e}")))?;

        let vault_file = kova_home.join("vault.enc");
        let key_file = kova_home.join("vault.key");

        // Allow forcing local encrypted file backend (used in automated tests & headless Linux).
        let force_file = std::env::var("KOVA_VAULT_BACKEND")
            .map(|v| v.eq_ignore_ascii_case("file"))
            .unwrap_or(false)
            || cfg!(test);

        let backend = if force_file {
            VaultBackendKind::EncryptedFile
        } else if probe_keyring_available() {
            VaultBackendKind::Keyring
        } else {
            VaultBackendKind::EncryptedFile
        };

        let vault = Self {
            kova_home: kova_home.to_path_buf(),
            vault_file,
            key_file,
            backend,
            cache: RwLock::new(BTreeMap::new()),
            redactor,
        };

        vault.load_initial()?;
        Ok(vault)
    }

    pub fn backend_name(&self) -> &'static str {
        match self.backend {
            VaultBackendKind::Keyring => "os-keychain",
            VaultBackendKind::EncryptedFile => "argon2id-aes256gcm-file",
        }
    }

    pub fn redactor(&self) -> Redactor {
        self.redactor.clone()
    }

    /// Stores or updates a secret by logical key name.
    pub fn set(&self, key: &str, value: Zeroizing<String>) -> Result<(), RpcError> {
        validate_secret_key(key)?;
        {
            let mut map = self.cache.write().unwrap();
            map.insert(key.to_string(), value.clone());
        }
        self.sync_redactor();
        self.persist_secret(key, Some(&value))
    }

    /// Retrieves a secret into a `Zeroizing<String>` memory buffer.
    pub fn get(&self, key: &str) -> Result<Option<Zeroizing<String>>, RpcError> {
        validate_secret_key(key)?;
        if let Some(v) = self.cache.read().unwrap().get(key).cloned() {
            return Ok(Some(v));
        }
        if self.backend == VaultBackendKind::Keyring {
            if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &self.keyring_account(key)) {
                if let Ok(pw) = entry.get_password() {
                    let z = Zeroizing::new(pw);
                    self.cache
                        .write()
                        .unwrap()
                        .insert(key.to_string(), z.clone());
                    self.sync_redactor();
                    return Ok(Some(z));
                }
            }
        }
        Ok(None)
    }

    /// Lists only logical secret keys (never secret values!).
    pub fn list_keys(&self) -> Vec<String> {
        self.cache.read().unwrap().keys().cloned().collect()
    }

    /// Deletes a secret by key and refreshes redactor state.
    pub fn delete(&self, key: &str) -> Result<bool, RpcError> {
        validate_secret_key(key)?;
        let existed = self.cache.write().unwrap().remove(key).is_some();
        self.sync_redactor();
        self.persist_secret(key, None)?;
        Ok(existed)
    }

    /// Resolves `${secret:<key>}` references into a `Zeroizing<String>` in memory.
    pub fn resolve_template(&self, input: &str) -> Result<Zeroizing<String>, RpcError> {
        let re = Regex::new(r"\$\{secret:([A-Za-z0-9_.\-/]+)\}")
            .map_err(|e| RpcError::internal(e.to_string()))?;
        let mut result = input.to_string();
        for caps in re.captures_iter(input) {
            let full = caps.get(0).unwrap().as_str();
            let key = caps.get(1).unwrap().as_str();
            let val = self
                .get(key)?
                .ok_or_else(|| RpcError::not_found(format!("secret `{key}` not found in Vault")))?;
            result = result.replace(full, val.as_str());
        }
        Ok(Zeroizing::new(result))
    }

    fn keyring_account(&self, key: &str) -> String {
        format!("{}::{}", self.kova_home.to_string_lossy(), key)
    }

    fn sync_redactor(&self) {
        let vals: Vec<Zeroizing<String>> = self.cache.read().unwrap().values().cloned().collect();
        self.redactor.update_secrets(vals);
    }

    fn load_initial(&self) -> Result<(), RpcError> {
        if self.vault_file.exists() {
            let loaded = self.read_encrypted_file()?;
            {
                let mut cache = self.cache.write().unwrap();
                for (k, v) in loaded {
                    cache.insert(k, Zeroizing::new(v));
                }
            }
            self.sync_redactor();
        }
        Ok(())
    }

    fn persist_secret(&self, key: &str, value: Option<&Zeroizing<String>>) -> Result<(), RpcError> {
        if self.backend == VaultBackendKind::Keyring {
            if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &self.keyring_account(key)) {
                let res = match value {
                    Some(v) => entry.set_password(v.as_str()),
                    None => entry.delete_credential().or(Ok(())),
                };
                if res.is_ok() {
                    // Maintain encrypted index snapshot as well so listing keys works offline.
                    return self.write_encrypted_file();
                }
            }
        }
        self.write_encrypted_file()
    }

    fn master_passphrase(&self) -> Result<Zeroizing<String>, RpcError> {
        if let Ok(env_pass) = std::env::var("KOVA_VAULT_PASSPHRASE") {
            if !env_pass.is_empty() {
                return Ok(Zeroizing::new(env_pass));
            }
        }

        if self.key_file.exists() {
            let raw = std::fs::read_to_string(&self.key_file)
                .map_err(|e| RpcError::internal(format!("failed reading vault key file: {e}")))?;
            return Ok(Zeroizing::new(raw.trim().to_string()));
        }

        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let hex_key = Zeroizing::new(hex::encode(bytes));
        bytes.zeroize();

        std::fs::write(&self.key_file, hex_key.as_bytes())
            .map_err(|e| RpcError::internal(format!("failed writing vault key file: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.key_file, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| RpcError::internal(format!("failed chmod vault key file: {e}")))?;
        }
        Ok(hex_key)
    }

    fn derive_aes_key(passphrase: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, RpcError> {
        let mut derived = Zeroizing::new([0u8; 32]);
        let argon2 = Argon2::default();
        argon2
            .hash_password_into(passphrase.as_bytes(), salt, derived.as_mut())
            .map_err(|e| RpcError::internal(format!("Argon2id key derivation failed: {e}")))?;
        Ok(derived)
    }

    fn write_encrypted_file(&self) -> Result<(), RpcError> {
        let plain_map: BTreeMap<String, String> = self
            .cache
            .read()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().to_string()))
            .collect();
        let mut plaintext = Zeroizing::new(
            serde_json::to_vec(&plain_map)
                .map_err(|e| RpcError::internal(format!("vault serialize error: {e}")))?,
        );

        let pass = self.master_passphrase()?;
        let mut salt = [0u8; 16];
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut salt);
        rand::thread_rng().fill_bytes(&mut nonce_bytes);

        let key = Self::derive_aes_key(pass.as_str(), &salt)?;
        let cipher = Aes256Gcm::new_from_slice(key.as_ref())
            .map_err(|e| RpcError::internal(format!("AES-256-GCM init failed: {e}")))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_slice())
            .map_err(|e| RpcError::internal(format!("vault encryption failed: {e}")))?;
        plaintext.zeroize();

        let payload = EncryptedVaultFile {
            version: 1,
            salt_hex: hex::encode(salt),
            nonce_hex: hex::encode(nonce_bytes),
            ciphertext_hex: hex::encode(ciphertext),
        };
        let encoded = serde_json::to_vec_pretty(&payload)
            .map_err(|e| RpcError::internal(format!("vault envelope encode failed: {e}")))?;

        let tmp = self.vault_file.with_extension("enc.tmp");
        std::fs::write(&tmp, encoded)
            .map_err(|e| RpcError::internal(format!("vault write failed: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| RpcError::internal(format!("vault chmod failed: {e}")))?;
        }
        std::fs::rename(&tmp, &self.vault_file)
            .map_err(|e| RpcError::internal(format!("vault atomic rename failed: {e}")))?;
        Ok(())
    }

    fn read_encrypted_file(&self) -> Result<BTreeMap<String, String>, RpcError> {
        let raw = std::fs::read(&self.vault_file)
            .map_err(|e| RpcError::internal(format!("vault read failed: {e}")))?;
        let payload: EncryptedVaultFile = serde_json::from_slice(&raw)
            .map_err(|e| RpcError::internal(format!("vault JSON corrupt: {e}")))?;

        let salt = hex::decode(&payload.salt_hex)
            .map_err(|e| RpcError::internal(format!("vault salt decode failed: {e}")))?;
        let nonce_bytes = hex::decode(&payload.nonce_hex)
            .map_err(|e| RpcError::internal(format!("vault nonce decode failed: {e}")))?;
        let ciphertext = hex::decode(&payload.ciphertext_hex)
            .map_err(|e| RpcError::internal(format!("vault ciphertext decode failed: {e}")))?;

        let pass = self.master_passphrase()?;
        let key = Self::derive_aes_key(pass.as_str(), &salt)?;
        let cipher = Aes256Gcm::new_from_slice(key.as_ref())
            .map_err(|e| RpcError::internal(format!("AES-256-GCM init failed: {e}")))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(nonce, ciphertext.as_slice())
                .map_err(|e| RpcError::internal(format!("vault decryption failed: {e}")))?,
        );

        serde_json::from_slice::<BTreeMap<String, String>>(plaintext.as_slice())
            .map_err(|e| RpcError::internal(format!("vault plaintext decode failed: {e}")))
    }
}

fn validate_secret_key(key: &str) -> Result<(), RpcError> {
    if key.is_empty()
        || key.len() > 128
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '/'))
    {
        return Err(RpcError::invalid_params(format!(
            "invalid secret key `{key}`: must be 1..=128 ASCII [A-Za-z0-9_.-/]"
        )));
    }
    Ok(())
}

fn probe_keyring_available() -> bool {
    keyring::Entry::new(KEYRING_SERVICE, "__kova_probe__").is_ok()
}
