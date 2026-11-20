//! Port of `ModuleRuntimeStorage` (`modules/ModuleRuntimeStorage.kt`).
//!
//! Per-installation JSON storage: one file per scope, named by
//! `SHA-256(scope)`, holding `0x01 || iv(12) || AES-256-GCM(scope-AAD)`.
//! Writes are atomic (temp file + rename, with a `.bak` fallback like
//! Android's `AtomicFile`); values are capped at 1 MiB.
//!
//! Deviation (documented): Kotlin keeps the AES key in the Android
//! Keystore (`archivetune.module.runtime`). The Rust port keeps a
//! randomly generated 32-byte key in `<dir>/.key` (mode 0600). The file
//! format is identical, so stored data stays compatible if the shell
//! later injects a Keystore-derived key through JNI.

use crate::error::{ModuleError, ModuleFailure, ModuleLoadStage, ModuleResult};
use crate::json::{parse_manifest_object, sha256_hex};
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const LIMIT: usize = 1024 * 1024;

/// Per-installation encrypted JSON storage.
pub struct ModuleRuntimeStorage {
    dir: Option<PathBuf>,
    memory: Mutex<HashMap<String, serde_json::Value>>,
}

impl ModuleRuntimeStorage {
    /// File-backed storage under `root/module-runtime/<sha256(installation)>`.
    #[must_use]
    pub fn new(root: &Path, installation: &str) -> Self {
        Self {
            dir: Some(
                root.join("module-runtime")
                    .join(sha256_hex(installation.as_bytes())),
            ),
            memory: Mutex::new(HashMap::new()),
        }
    }

    /// In-memory storage (used when there is no installation, e.g.
    /// `inspect()` — Kotlin keeps an `inspectionStorage` object then).
    #[must_use]
    pub fn memory() -> Self {
        Self {
            dir: None,
            memory: Mutex::new(HashMap::new()),
        }
    }

    /// `hash(value)`: SHA-256 hex (also used for file names).
    #[must_use]
    pub fn hash(value: &str) -> String {
        sha256_hex(value.as_bytes())
    }

    /// Read a scope; missing scopes yield an empty object.
    ///
    /// # Errors
    /// `INTEGRITY` for a bad version byte, a decryption failure, or a
    /// non-object payload; `EXECUTION` for I/O failures.
    pub fn read(&self, scope: &str) -> ModuleResult<serde_json::Value> {
        let Some(dir) = &self.dir else {
            let memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
            return Ok(memory
                .get(scope)
                .cloned()
                .unwrap_or(serde_json::Value::Object(serde_json::Map::new())));
        };
        let file = dir.join(sha256_hex(scope.as_bytes()));
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                let backup = file.with_extension("bak");
                match fs::read(&backup) {
                    Ok(bytes) => bytes,
                    Err(_) => return Ok(serde_json::Value::Object(serde_json::Map::new())),
                }
            }
        };
        self.decrypt(scope, &bytes)
    }

    /// Write a scope (JSON value, capped at 1 MiB serialized).
    ///
    /// # Errors
    /// `INVALID_DOCUMENT` when the value is too large; `INTEGRITY` is
    /// never raised here; `EXECUTION` for I/O failures.
    pub fn write(&self, scope: &str, value: &serde_json::Value) -> ModuleResult<()> {
        let Some(dir) = &self.dir else {
            let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
            memory.insert(scope.to_string(), value.clone());
            return Ok(());
        };
        let text = serde_json::to_string(value)
            .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        let bytes = text.as_bytes();
        if bytes.len() > LIMIT {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        fs::create_dir_all(dir).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
        })?;
        let encrypted = self.encrypt(scope, bytes)?;
        let file = dir.join(sha256_hex(scope.as_bytes()));
        atomic_write(&file, &encrypted).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
        })
    }

    /// Delete all stored scopes for this installation.
    ///
    /// # Errors
    /// `EXECUTION` when files cannot be removed.
    pub fn remove(&self) -> ModuleResult<()> {
        let Some(dir) = &self.dir else {
            let mut memory = self.memory.lock().unwrap_or_else(|e| e.into_inner());
            memory.clear();
            return Ok(());
        };
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(|_| {
                ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
            })?;
        }
        Ok(())
    }

    fn key(&self) -> ModuleResult<[u8; 32]> {
        let Some(dir) = &self.dir else {
            return Err(ModuleError::with_stage(
                ModuleFailure::Execution,
                ModuleLoadStage::Storage,
            ));
        };
        let key_path = dir.join(".key");
        if let Ok(bytes) = fs::read(&key_path) {
            if bytes.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&bytes);
                return Ok(key);
            }
        }
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
        })?;
        fs::create_dir_all(dir).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
        })?;
        fs::write(&key_path, key).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
        }
        Ok(key)
    }

    fn encrypt(&self, scope: &str, plaintext: &[u8]) -> ModuleResult<Vec<u8>> {
        let key = self.key()?;
        let mut iv = [0u8; 12];
        getrandom::fill(&mut iv).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
        })?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
        })?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: plaintext,
                    aad: scope.as_bytes(),
                },
            )
            .map_err(|_| {
                ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Storage)
            })?;
        let mut out = Vec::with_capacity(1 + iv.len() + ciphertext.len());
        out.push(1);
        out.extend_from_slice(&iv);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn decrypt(&self, scope: &str, bytes: &[u8]) -> ModuleResult<serde_json::Value> {
        if bytes.len() < 29 || bytes.first() != Some(&1) {
            return Err(ModuleError::with_stage(
                ModuleFailure::Integrity,
                ModuleLoadStage::Storage,
            ));
        }
        let integrity =
            || ModuleError::with_stage(ModuleFailure::Integrity, ModuleLoadStage::Storage);
        let nonce = bytes.get(1..13).ok_or_else(integrity)?;
        let msg = bytes.get(13..).ok_or_else(integrity)?;
        let key = self.key()?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Integrity, ModuleLoadStage::Storage)
        })?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg,
                    aad: scope.as_bytes(),
                },
            )
            .map_err(|_| {
                ModuleError::with_stage(ModuleFailure::Integrity, ModuleLoadStage::Storage)
            })?;
        parse_manifest_object(&plaintext).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::Integrity, ModuleLoadStage::Storage)
        })
    }
}

/// Atomic write with a `.bak` fallback, mirroring Android's `AtomicFile`:
/// the old file is moved to `.bak` first, the new content is written to a
/// temp file and renamed over it, then the backup is removed.
fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let backup = path.with_extension("bak");
    let temp = path.with_extension("tmp");
    if path.exists() {
        fs::rename(path, &backup)?;
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = fs::remove_file(&backup);
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_file(&temp);
            if backup.exists() {
                let _ = fs::rename(&backup, path);
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )]
    // Tests may unwrap/index/panic; production code must not (AGENT.md §6).
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root() -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("atune-storage-test-{id}"))
    }

    #[test]
    fn write_read_round_trip() {
        let root = temp_root();
        let storage = ModuleRuntimeStorage::new(&root, "install-1");
        let value = serde_json::json!({"session_id": "abc", "n": 3});
        storage.write("scope-a", &value).unwrap();
        assert_eq!(storage.read("scope-a").unwrap(), value);
        // Missing scope reads as an empty object.
        assert_eq!(
            storage.read("nope").unwrap(),
            serde_json::Value::Object(serde_json::Map::new())
        );
        // Same installation + scope, new handle: data survives.
        let reopened = ModuleRuntimeStorage::new(&root, "install-1");
        assert_eq!(reopened.read("scope-a").unwrap(), value);
        // A different installation sees nothing.
        let other = ModuleRuntimeStorage::new(&root, "install-2");
        assert_eq!(
            other.read("scope-a").unwrap(),
            serde_json::Value::Object(serde_json::Map::new())
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tampered_file_is_integrity_error() {
        let root = temp_root();
        let storage = ModuleRuntimeStorage::new(&root, "install-1");
        storage
            .write("scope-a", &serde_json::json!({"x": 1}))
            .unwrap();
        let dir = root.join("module-runtime").join(sha256_hex(b"install-1"));
        let file = dir.join(sha256_hex(b"scope-a"));
        let mut bytes = fs::read(&file).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        fs::write(&file, bytes).unwrap();
        let error = storage.read("scope-a").unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Integrity);
        assert_eq!(error.stage, Some(ModuleLoadStage::Storage));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn memory_storage_is_scoped() {
        let storage = ModuleRuntimeStorage::memory();
        storage.write("s", &serde_json::json!({"a": true})).unwrap();
        assert_eq!(storage.read("s").unwrap(), serde_json::json!({"a": true}));
        storage.remove().unwrap();
        assert_eq!(
            storage.read("s").unwrap(),
            serde_json::Value::Object(serde_json::Map::new())
        );
    }
}
