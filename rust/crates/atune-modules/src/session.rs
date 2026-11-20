//! Port of `ModuleSignedSession` (`modules/ModuleSignedSession.kt`).
//!
//! HMAC-signed session protocol for extensions: bootstrap (get a session
//! or an authorization URL), challenge/exchange (complete the OAuth-style
//! callback), refresh, and per-request signing (`X-Sig-*` headers with a
//! rolling key derived from the session secret and a time window).
//!
//! The request transport is injected (`SessionRequest`): the host passes
//! its blocking `request()` implementation, which returns the same
//! response object shape as `ModuleHttpClient::fetch_blocking`.

use crate::error::{ModuleError, ModuleFailure, ModuleLoadStage, ModuleResult};
use crate::json::{get_string, opt_string, parse_manifest_object, sha256_hex};
use crate::storage::ModuleRuntimeStorage;
use base64::Engine as _;
use hmac::{Hmac, Mac as _};
use sha2::Sha256;
use std::sync::Arc;
use url::Url;

pub const CALLBACK: &str = "archivetune://module-session";

/// The transport for signed-session requests: takes the same request JSON
/// as the extension host (`{url, method, body, headers, exact}`) and
/// returns the fetch response object (`{statusCode, ok, status,
/// statusText, body, url, headers, base64}`).
pub type SessionRequest =
    Arc<dyn Fn(&serde_json::Value) -> ModuleResult<serde_json::Value> + Send + Sync>;

/// Port of `ModuleSessionCallback` (`ModuleSignedSession.kt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCallback {
    pub state: String,
    pub grant: String,
}

impl SessionCallback {
    /// Parse an `archivetune://module-session?state=…&grant=…` callback
    /// URL (or `code=` instead of `grant=`).
    ///
    /// # Errors
    /// `INVALID_CONFIGURATION` with `SESSION_CALLBACK` for any malformed
    /// callback.
    pub fn parse(value: &str) -> ModuleResult<Self> {
        let invalid = || {
            ModuleError::full(
                ModuleFailure::InvalidConfiguration,
                ModuleLoadStage::Provider,
                "SESSION_CALLBACK",
            )
        };
        if value.len() > 16_384 {
            return Err(invalid());
        }
        let uri = Url::parse(value).map_err(|_| invalid())?;
        if uri.scheme() != "archivetune"
            || uri.host_str() != Some("module-session")
            || uri.port().is_some()
            || !uri.username().is_empty()
            || !uri.path().is_empty()
            || uri.fragment().is_some()
        {
            return Err(invalid());
        }
        let states: Vec<String> = uri
            .query_pairs()
            .filter(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .collect();
        let Some(state) = states.first() else {
            return Err(invalid());
        };
        if states.len() != 1 || state.len() < 16 || state.len() > 256 || state.trim().is_empty() {
            return Err(invalid());
        }
        let grants: Vec<String> = uri
            .query_pairs()
            .filter(|(k, _)| k == "grant")
            .map(|(_, v)| v.into_owned())
            .collect();
        let codes: Vec<String> = uri
            .query_pairs()
            .filter(|(k, _)| k == "code")
            .map(|(_, v)| v.into_owned())
            .collect();
        if !grants.is_empty() && !codes.is_empty() {
            return Err(invalid());
        }
        let tokens = if grants.is_empty() { codes } else { grants };
        let Some(token) = tokens.first() else {
            return Err(invalid());
        };
        if tokens.len() != 1 || token.trim().is_empty() || token.len() > 12_288 {
            return Err(invalid());
        }
        Ok(Self {
            state: state.clone(),
            grant: token.clone(),
        })
    }
}

/// Port of `ModuleSignedSession` (`ModuleSignedSession.kt`).
pub struct SignedSession {
    config: serde_json::Value,
    storage: Arc<ModuleRuntimeStorage>,
    request: SessionRequest,
    scope: String,
    base: String,
    endpoints: serde_json::Value,
}

impl SignedSession {
    /// Create a session from the extension's `signedSession` config
    /// object, its storage, and a request transport.
    ///
    /// # Errors
    /// `INVALID_DOCUMENT` when `baseUrl` is missing.
    pub fn new(
        config: serde_json::Value,
        storage: Arc<ModuleRuntimeStorage>,
        request: SessionRequest,
    ) -> ModuleResult<Self> {
        let base_url = get_string(&config, "baseUrl")?;
        // `scope`: SHA-256 of "namespace\nbaseUrl\nappVersion\nplatform"
        // with appVersion defaulting to "ext-1.0" and platform to
        // "extension" when absent.
        let scope = {
            let namespace = opt_string(&config, "namespace");
            let app_version = if config.get("appVersion").is_some() {
                opt_string(&config, "appVersion")
            } else {
                "ext-1.0".to_string()
            };
            let platform = if config.get("platform").is_some() {
                opt_string(&config, "platform")
            } else {
                "extension".to_string()
            };
            format!(
                "session:{}",
                sha256_hex(
                    [namespace, base_url.clone(), app_version, platform]
                        .join("\n")
                        .as_bytes()
                )
            )
        };
        let base = format!("{}/", base_url.trim_end_matches('/'));
        let endpoints = config
            .get("endpoints")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
        Ok(Self {
            config,
            storage,
            request,
            scope,
            base,
            endpoints,
        })
    }

    /// `authenticated()`: a usable session record exists.
    #[must_use]
    pub fn authenticated(&self) -> bool {
        self.storage
            .read(&self.scope)
            .map(|record| Self::usable(&record))
            .unwrap_or(false)
    }

    /// `begin()`: `None` when a session is already usable, otherwise the
    /// authorization URL the user must open (or `None` when the bootstrap
    /// returned a session directly).
    ///
    /// # Errors
    /// `NETWORK` (`SESSION_HTTP_<status>`) on a failed bootstrap;
    /// `INVALID_CONFIGURATION` (`SESSION_CHALLENGE`,
    /// `SESSION_CALLBACK_EXPIRED`) on a malformed session response.
    pub fn begin(&self) -> ModuleResult<Option<String>> {
        let record = self.record()?;
        if Self::usable(&record) {
            return Ok(None);
        }
        if crate::json::opt_long(&record, "pendingUntil", 0) > now_ms() {
            let url = opt_string(&record, "authorizationUrl");
            if !url.is_empty() {
                return Ok(Some(url));
            }
        }
        let url = format!(
            "{}?app_version={}&install_id={}",
            self.endpoint("bootstrap", "/bootstrap")?,
            url_encode(&self.app_version()),
            url_encode(&crate::json::get_string(&record, "install_id")?)
        );
        let response =
            (self.request)(&serde_json::json!({"url": url, "method": "GET", "exact": true}))?;
        Self::require_success(&response)?;
        let value = Self::response_document(&response)?;
        if !opt_string(&value, "session_id").is_empty()
            && !opt_string(&value, "session_secret").is_empty()
        {
            self.save_session(&record, &value)?;
            return Ok(None);
        }
        let random_state = random_hex(32);
        let supplied = opt_string(&value, "auth_url");
        let supplied = if supplied.is_empty() {
            opt_string(&value, "challenge_url")
        } else {
            supplied
        };
        let state = if supplied.is_empty() {
            random_state
        } else {
            Url::parse(&supplied)
                .ok()
                .and_then(|uri| {
                    uri.query_pairs()
                        .find(|(k, _)| k == "state")
                        .map(|(_, v)| v.into_owned())
                })
                .filter(|s| s.len() >= 16 && s.len() <= 256)
                .unwrap_or(random_state)
        };
        let callback = callback_url(&state);
        let target = if !supplied.is_empty() {
            let parsed = Url::parse(&crate::http::ModuleHttpClient::web_url(&supplied)?)
                .map_err(|_| Self::fail("SESSION_CHALLENGE"))?;
            let kept: Vec<(String, String)> = parsed
                .query_pairs()
                .filter(|(k, _)| !matches!(k.as_ref(), "cb" | "callback" | "state"))
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            let mut target = parsed.clone();
            target.set_query(None);
            {
                let mut pairs = target.query_pairs_mut();
                for (k, v) in &kept {
                    pairs.append_pair(k, v);
                }
                pairs.append_pair("cb", &callback);
                pairs.append_pair("state", &state);
            }
            target.to_string()
        } else {
            let challenge = opt_string(&value, "challenge_id");
            if challenge.is_empty() || challenge.len() > 1024 {
                return Err(Self::fail("SESSION_CHALLENGE"));
            }
            format!(
                "{}?id={}&cb={}",
                self.endpoint("challenge", "/challenge")?,
                url_encode(&challenge),
                url_encode(&callback)
            )
        };
        if !target.starts_with("https://") || target.len() > 8192 {
            return Err(Self::fail("SESSION_CHALLENGE"));
        }
        let mut record = record;
        crate::json::set_field(
            &mut record,
            "pendingState",
            serde_json::Value::String(state.clone()),
        );
        crate::json::set_field(
            &mut record,
            "pendingUntil",
            serde_json::Value::Number((now_ms() + 180_000).into()),
        );
        crate::json::set_field(
            &mut record,
            "authorizationUrl",
            serde_json::Value::String(target.clone()),
        );
        self.storage.write(&self.scope, &record)?;
        self.storage.write(
            "authorization",
            &serde_json::json!({"state": state, "until": now_ms() + 180_000}),
        )?;
        Ok(Some(target))
    }

    /// `complete(callback)`: exchange the callback grant for a session.
    ///
    /// # Errors
    /// `NETWORK` (`SESSION_HTTP_<status>`) on a failed exchange;
    /// `INVALID_CONFIGURATION` on an expired or malformed callback.
    pub fn complete(&self, callback: &SessionCallback) -> ModuleResult<bool> {
        let record = self.storage.read(&self.scope)?;
        let pending = opt_string(&record, "pendingState");
        if pending.is_empty() || !constant_time_eq(pending.as_bytes(), callback.state.as_bytes()) {
            return Ok(false);
        }
        if crate::json::opt_long(&record, "pendingUntil", 0) <= now_ms() {
            return Err(Self::fail("SESSION_CALLBACK_EXPIRED"));
        }
        let body = serde_json::json!({
            "grant": callback.grant,
            "install_id": crate::json::get_string(&record, "install_id")?,
            "app_version": self.app_version(),
            "platform": self.platform(),
        });
        let response = (self.request)(&serde_json::json!({
            "url": self.endpoint("exchange", "/session/exchange")?,
            "method": "POST",
            "body": body.to_string(),
            "headers": {"Content-Type": "application/json"},
            "exact": true,
        }))?;
        Self::require_success(&response)?;
        let value = Self::response_document(&response)?;
        self.save_session(&record, &value)?;
        Ok(true)
    }

    /// `clear()`: drop the session, keep the install id.
    ///
    /// # Errors
    /// Storage I/O failures.
    pub fn clear(&self) -> ModuleResult<()> {
        let record = self.record()?;
        let install_id = crate::json::get_string(&record, "install_id")?;
        self.storage
            .write(&self.scope, &serde_json::json!({"install_id": install_id}))?;
        self.storage.write(
            "authorization",
            &serde_json::Value::Object(serde_json::Map::new()),
        )
    }

    /// `fetch(method, path, body, declared)`: a signed request to the
    /// session's own API (never to the private bootstrap/exchange
    /// endpoints).
    ///
    /// # Errors
    /// `INVALID_CONFIGURATION` (`SESSION_PRIVATE_ENDPOINT`,
    /// `SESSION_ORIGIN`, `VERIFY_REQUIRED` handling returns a
    /// verification object instead); `NETWORK` on transport failure.
    pub fn fetch(
        &self,
        method: &str,
        path: &str,
        body: &str,
        declared: &serde_json::Value,
    ) -> ModuleResult<serde_json::Value> {
        let target = self.resolve(path)?;
        let private_endpoints = {
            let mut endpoints = vec![
                self.endpoint("bootstrap", "/bootstrap")?,
                self.endpoint("exchange", "/session/exchange")?,
            ];
            if let Some(refresh) = self.endpoints.get("refresh").and_then(|v| v.as_str()) {
                if !refresh.is_empty() {
                    endpoints.push(self.resolve(refresh)?);
                }
            }
            endpoints
        };
        if private_endpoints
            .iter()
            .any(|endpoint| normalize_path(endpoint) == normalize_path(&target))
        {
            return Err(Self::fail("SESSION_PRIVATE_ENDPOINT"));
        }
        let mut record = self.record()?;
        if !Self::usable(&record) {
            if self.begin()?.is_some() {
                return Ok(verification());
            }
            record = self.record()?;
        }
        let expiry = Self::expires(&record);
        if expiry - now_ms() < 3_600_000 && self.endpoints.get("refresh").is_some() {
            let response = self.signed(
                &record,
                "POST",
                &self.endpoint("refresh", "")?,
                &serde_json::json!({"install_id": crate::json::get_string(&record, "install_id")?})
                    .to_string(),
                &serde_json::Value::Object(serde_json::Map::new()),
            )?;
            if response
                .get("ok")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                let mut updated = Self::response_document(&response)?;
                for key in ["session_id", "session_secret", "expires_at"] {
                    if opt_string(&updated, key).is_empty() {
                        if let Some(value) = record.get(key) {
                            crate::json::set_field(&mut updated, key, value.clone());
                        }
                    }
                }
                self.save_session(&record, &updated)?;
                record = self.record()?;
            } else {
                return Ok(response);
            }
        }
        let response = self.signed(&record, method, &target, body, declared)?;
        if !response
            .get("ok")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let contract = response
                .get("body")
                .and_then(|b| b.as_str())
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
            let origin = opt_string(&contract, "origin");
            let action = opt_string(&contract, "action");
            let status = crate::json::opt_long(&response, "statusCode", 0);
            if origin == "gateway"
                && ((status == 401
                    && opt_string(&contract, "code") == "SESSION_INVALID"
                    && action == "bootstrap_session")
                    || (status == 428
                        && opt_string(&contract, "code") == "VERIFY_REQUIRED"
                        && action == "verify"))
            {
                self.clear()?;
                return Ok(verification());
            }
            let mut response = response;
            for (key, source) in [
                ("code", "code"),
                ("origin", "origin"),
                ("action", "action"),
                ("retryMode", "retry_mode"),
                ("retryable", "retryable"),
                ("retryAfterSeconds", "retry_after_seconds"),
            ] {
                if let Some(value) = contract.get(source) {
                    crate::json::set_field(&mut response, key, value.clone());
                }
            }
            return Ok(response);
        }
        Ok(response)
    }

    fn signed(
        &self,
        record: &serde_json::Value,
        method: &str,
        url: &str,
        body: &str,
        declared: &serde_json::Value,
    ) -> ModuleResult<serde_json::Value> {
        let now = now_ms();
        let date = chrono::DateTime::from_timestamp_millis(now)
            .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
            .unwrap_or_default();
        let nonce = random_hex(16);
        let window = now / 1000 / i64::from(self.time_window_seconds());
        let session = crate::json::get_string(record, "session_id")?;
        let app_version = self.app_version();
        let platform = self.platform();
        let rolling = hmac_base64url(
            crate::json::get_string(record, "session_secret")?.as_bytes(),
            format!("{window}:{session}").as_bytes(),
        );
        let body_hash = sha256_hex(body.as_bytes());
        let path = Url::parse(url)
            .map(|u| {
                let raw = u.path();
                if raw.is_empty() {
                    "/".to_string()
                } else {
                    raw.to_string()
                }
            })
            .unwrap_or_else(|_| "/".to_string());
        let message = [
            self.scheme_label(),
            method.to_uppercase(),
            path,
            String::new(),
            body_hash.clone(),
            date.clone(),
            nonce.clone(),
            session.clone(),
            app_version.clone(),
            platform.clone(),
        ]
        .join("\n");
        let prefix = if self.config.get("headerPrefix").is_some() {
            opt_string(&self.config, "headerPrefix")
        } else {
            "X-Sig-".to_string()
        };
        let mut headers = serde_json::Map::new();
        if let Some(object) = declared.as_object() {
            for (key, value) in object {
                if !key.to_lowercase().starts_with(&prefix.to_lowercase()) {
                    headers.insert(key.clone(), value.clone());
                }
            }
        }
        headers.insert(
            "Content-Type".to_string(),
            serde_json::Value::String("application/json".to_string()),
        );
        for (key, value) in [
            ("Session", session),
            ("Timestamp", date),
            ("Nonce", nonce),
            ("Body-SHA256", body_hash),
            (
                "Signature",
                hmac_base64url(rolling.as_bytes(), message.as_bytes()),
            ),
            ("App-Version", app_version),
            ("Platform", platform),
        ] {
            headers.insert(format!("{prefix}{key}"), serde_json::Value::String(value));
        }
        (self.request)(&serde_json::json!({
            "url": url,
            "method": method,
            "body": body,
            "headers": headers,
            "exact": true,
        }))
    }

    fn record(&self) -> ModuleResult<serde_json::Value> {
        let mut record = self.storage.read(&self.scope)?;
        if opt_string(&record, "install_id").is_empty() {
            crate::json::set_field(
                &mut record,
                "install_id",
                serde_json::Value::String(uuid::Uuid::new_v4().to_string()),
            );
            self.storage.write(&self.scope, &record)?;
        }
        Ok(record)
    }

    fn save_session(
        &self,
        record: &serde_json::Value,
        value: &serde_json::Value,
    ) -> ModuleResult<()> {
        let session_id = opt_string(value, "session_id");
        let session_secret = opt_string(value, "session_secret");
        if session_id.is_empty()
            || session_id.len() > 4096
            || session_secret.is_empty()
            || session_secret.len() > 4096
            || Self::expires(value) <= now_ms()
        {
            return Err(Self::fail("SESSION_RESPONSE"));
        }
        let saved = serde_json::json!({
            "install_id": crate::json::get_string(record, "install_id")?,
            "session_id": session_id,
            "session_secret": session_secret,
            "expires_at": opt_string(value, "expires_at"),
        });
        self.storage.write(&self.scope, &saved)?;
        self.storage.write(
            "authorization",
            &serde_json::Value::Object(serde_json::Map::new()),
        )
    }

    fn usable(record: &serde_json::Value) -> bool {
        !opt_string(record, "session_id").is_empty()
            && !opt_string(record, "session_secret").is_empty()
            && Self::expires(record) > now_ms()
    }

    fn expires(record: &serde_json::Value) -> i64 {
        let text = opt_string(record, "expires_at");
        chrono::DateTime::parse_from_rfc3339(&text)
            .map(|d| d.timestamp_millis())
            .unwrap_or(0)
    }

    fn endpoint(&self, key: &str, fallback: &str) -> ModuleResult<String> {
        let path = self
            .endpoints
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or(fallback)
            .to_string();
        self.resolve(&path)
    }

    fn resolve(&self, path: &str) -> ModuleResult<String> {
        let trimmed = path.trim_start_matches('/');
        let joined = crate::http::ModuleHttpClient::resolve_url(trimmed, &self.base)?;
        let url = crate::http::ModuleHttpClient::web_url(&joined)?;
        let parsed =
            Url::parse(&url).map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        let expected =
            Url::parse(&self.base).map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        let port = parsed.port_or_known_default().unwrap_or(443);
        let expected_port = expected.port_or_known_default().unwrap_or(443);
        if parsed.scheme() != "https"
            || parsed.host_str() != expected.host_str()
            || port != expected_port
        {
            return Err(Self::fail("SESSION_ORIGIN"));
        }
        Ok(url)
    }

    fn require_success(response: &serde_json::Value) -> ModuleResult<()> {
        if response["ok"].as_bool().unwrap_or(false) {
            Ok(())
        } else {
            Err(ModuleError::full(
                ModuleFailure::Network,
                ModuleLoadStage::Provider,
                &format!(
                    "SESSION_HTTP_{}",
                    crate::json::opt_long(response, "statusCode", 0)
                ),
            ))
        }
    }

    fn response_document(response: &serde_json::Value) -> ModuleResult<serde_json::Value> {
        let body = opt_string(response, "body");
        parse_manifest_object(body.as_bytes())
    }

    fn app_version(&self) -> String {
        if self.config.get("appVersion").is_some() {
            opt_string(&self.config, "appVersion")
        } else {
            "ext-1.0".to_string()
        }
    }

    fn platform(&self) -> String {
        if self.config.get("platform").is_some() {
            opt_string(&self.config, "platform")
        } else {
            "extension".to_string()
        }
    }

    fn scheme_label(&self) -> String {
        get_string(&self.config, "schemeLabel").unwrap_or_default()
    }

    fn time_window_seconds(&self) -> u32 {
        let value = crate::json::opt_long(&self.config, "timeWindowSeconds", 300);
        u32::try_from(value).unwrap_or(300)
    }

    fn fail(code: &str) -> ModuleError {
        ModuleError::full(
            ModuleFailure::InvalidConfiguration,
            ModuleLoadStage::Provider,
            code,
        )
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn random_hex(size: usize) -> String {
    let mut bytes = vec![0u8; size];
    let _ = getrandom::fill(&mut bytes);
    bytes
        .iter()
        .fold(String::with_capacity(size * 2), |mut out, b| {
            out.push_str(&format!("{b:02x}"));
            out
        })
}

fn hmac_base64url(key: &[u8], message: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap_or_else(|_| {
        // HMAC accepts any key length; this branch is unreachable.
        Hmac::<Sha256>::new_from_slice(b"").unwrap_or_else(|_| unreachable!())
    });
    mac.update(message);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

pub(crate) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// `archivetune://module-session?cb_version=v2grant&state=<state>`.
fn callback_url(state: &str) -> String {
    let mut url = Url::parse(CALLBACK).unwrap_or_else(|_| {
        Url::parse("archivetune://module-session").unwrap_or_else(|_| unreachable!())
    });
    url.query_pairs_mut()
        .append_pair("cb_version", "v2grant")
        .append_pair("state", state);
    url.to_string()
}

/// Percent-encode a query value (form encoding, as `Uri.Builder` does).
fn url_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `normalized(url)`: the URL's path, dot-segments resolved, trailing
/// slashes trimmed — used to compare endpoint paths.
fn normalize_path(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_string();
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in parsed.path().split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("/{}", segments.join("/"))
}

fn verification() -> serde_json::Value {
    serde_json::json!({
        "ok": false,
        "needsVerification": true,
        "error": "VERIFY_REQUIRED",
        "statusCode": 428,
        "status": 428,
        "code": "VERIFY_REQUIRED",
        "auth_url": "",
        "open_auth_url": "",
    })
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
    use std::sync::Mutex;

    fn test_storage() -> Arc<ModuleRuntimeStorage> {
        Arc::new(ModuleRuntimeStorage::memory())
    }

    fn config() -> serde_json::Value {
        serde_json::json!({
            "namespace": "test-ns",
            "baseUrl": "https://api.example.com/",
            "schemeLabel": "test",
        })
    }

    fn session_response(body: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "status": 200, "statusCode": 200, "ok": true, "statusText": "OK",
            "url": "https://api.example.com/bootstrap",
            "headers": {}, "body": body.to_string(), "base64": "",
        })
    }

    #[test]
    fn callback_parse() {
        let ok = SessionCallback::parse(
            "archivetune://module-session?state=0123456789abcdef&grant=tok123",
        )
        .unwrap();
        assert_eq!(ok.state, "0123456789abcdef");
        assert_eq!(ok.grant, "tok123");
        let code = SessionCallback::parse(
            "archivetune://module-session?state=0123456789abcdef&code=tok456",
        )
        .unwrap();
        assert_eq!(code.grant, "tok456");
        for bad in [
            "https://example.com/?state=0123456789abcdef&grant=x",
            "archivetune://other?state=0123456789abcdef&grant=x",
            "archivetune://module-session?state=short&grant=x",
            "archivetune://module-session?state=0123456789abcdef&grant=a&code=b",
            "archivetune://module-session?state=0123456789abcdef",
            "archivetune://module-session/path?state=0123456789abcdef&grant=x",
        ] {
            assert!(SessionCallback::parse(bad).is_err(), "should reject: {bad}");
        }
    }

    #[test]
    fn begin_returns_session_when_bootstrap_provides_one() {
        let storage = test_storage();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let request: SessionRequest = Arc::new(move |input| {
            seen.lock().unwrap().push(input.clone());
            Ok(session_response(serde_json::json!({
                "session_id": "sid-1",
                "session_secret": "sec-1",
                "expires_at": "2999-01-01T00:00:00.000Z",
            })))
        });
        let session = SignedSession::new(config(), Arc::clone(&storage), request).unwrap();
        assert_eq!(session.begin().unwrap(), None);
        assert!(session.authenticated());
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0]["url"]
            .as_str()
            .unwrap()
            .starts_with("https://api.example.com/bootstrap?"));
    }

    #[test]
    fn begin_returns_authorization_url_and_complete_exchanges() {
        let storage = test_storage();
        let state_holder = Arc::new(Mutex::new(String::new()));
        let holder = Arc::clone(&state_holder);
        let request: SessionRequest = Arc::new(move |input| {
            let url = input["url"].as_str().unwrap_or("");
            if url.contains("/bootstrap") {
                Ok(session_response(serde_json::json!({
                    "auth_url": "https://auth.example.com/login?next=1",
                })))
            } else if url.contains("/session/exchange") {
                Ok(session_response(serde_json::json!({
                    "session_id": "sid-2",
                    "session_secret": "sec-2",
                    "expires_at": "2999-01-01T00:00:00.000Z",
                })))
            } else {
                Ok(session_response(serde_json::json!({})))
            }
        });
        let session = SignedSession::new(config(), Arc::clone(&storage), request).unwrap();
        let url = session.begin().unwrap().expect("auth url");
        assert!(url.starts_with("https://auth.example.com/login?"));
        assert!(url.contains("cb=archivetune%3A%2F%2Fmodule-session"));
        // The pending state is recorded in storage.
        let pending = storage.read("authorization").unwrap();
        let state = pending["state"].as_str().unwrap().to_string();
        assert!(state.len() >= 16);
        *holder.lock().unwrap() = state.clone();
        // Wrong state does not complete.
        assert!(!session
            .complete(&SessionCallback {
                state: "0000000000000000".to_string(),
                grant: "g".to_string(),
            })
            .unwrap());
        // Right state completes.
        assert!(session
            .complete(&SessionCallback {
                state,
                grant: "grant-token".to_string(),
            })
            .unwrap());
        assert!(session.authenticated());
    }

    #[test]
    fn signed_request_headers_verify() {
        let storage = test_storage();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&captured);
        let request: SessionRequest = Arc::new(move |input| {
            seen.lock().unwrap().push(input.clone());
            Ok(session_response(serde_json::json!({"ok": true})))
        });
        let session = SignedSession::new(config(), Arc::clone(&storage), request).unwrap();
        // Seed a usable session directly in storage.
        let scope = {
            let config = config();
            let namespace = opt_string(&config, "namespace");
            let base_url = "https://api.example.com/".to_string();
            format!(
                "session:{}",
                sha256_hex(
                    [
                        namespace,
                        base_url,
                        "ext-1.0".to_string(),
                        "extension".to_string()
                    ]
                    .join("\n")
                    .as_bytes()
                )
            )
        };
        storage
            .write(
                &scope,
                &serde_json::json!({
                    "install_id": "inst-1",
                    "session_id": "sid-9",
                    "session_secret": "sec-9",
                    "expires_at": "2999-01-01T00:00:00.000Z",
                }),
            )
            .unwrap();
        let response = session
            .fetch(
                "GET",
                "/v1/tracks",
                "",
                &serde_json::json!({"Accept": "text/plain"}),
            )
            .unwrap();
        assert_eq!(response["ok"], true);
        let calls = captured.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let headers = calls[0]["headers"].as_object().unwrap();
        assert_eq!(headers["X-Sig-Session"], "sid-9");
        assert_eq!(
            headers["X-Sig-Body-SHA256"].as_str().unwrap(),
            sha256_hex(b"")
        );
        assert_eq!(headers["Accept"], "text/plain");
        // Recompute the signature independently.
        let timestamp = headers["X-Sig-Timestamp"].as_str().unwrap();
        let nonce = headers["X-Sig-Nonce"].as_str().unwrap();
        assert_eq!(nonce.len(), 32);
        let ts_ms = chrono::DateTime::parse_from_rfc3339(timestamp)
            .unwrap()
            .timestamp_millis();
        let window = ts_ms / 1000 / 300;
        let rolling = hmac_base64url(b"sec-9", format!("{window}:sid-9").as_bytes());
        let body_hash = sha256_hex(b"");
        let message = [
            "test",
            "GET",
            "/v1/tracks",
            "",
            body_hash.as_str(),
            timestamp,
            nonce,
            "sid-9",
            "ext-1.0",
            "extension",
        ]
        .join("\n");
        assert_eq!(
            headers["X-Sig-Signature"].as_str().unwrap(),
            hmac_base64url(rolling.as_bytes(), message.as_bytes())
        );
    }

    #[test]
    fn private_endpoint_is_rejected() {
        let storage = test_storage();
        let request: SessionRequest =
            Arc::new(move |_| Ok(session_response(serde_json::json!({"ok": true}))));
        let session = SignedSession::new(config(), Arc::clone(&storage), request).unwrap();
        let error = session
            .fetch("GET", "/bootstrap", "", &serde_json::json!({}))
            .unwrap_err();
        assert_eq!(error.failure, ModuleFailure::InvalidConfiguration);
        assert_eq!(
            error.diagnostic.as_deref(),
            Some("SESSION_PRIVATE_ENDPOINT")
        );
    }
}
