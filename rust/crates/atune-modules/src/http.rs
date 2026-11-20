//! Port of `ModuleHttpClient` (`modules/ModuleHttpClient.kt`) and
//! `ModuleNetworkPermissions` (`ModuleExtensionHost.kt`).
//!
//! A shared blocking HTTP client for module code: connect 10 s, call
//! 20 s, no retries, at most 64 queued and 8 active requests. Bodies are
//! capped (`MAX_BODY_BYTES` = 8 MiB, source documents 4 MiB). Redirects
//! are followed, but every hop is checked against the calling module's
//! network permissions (Kotlin does this in an OkHttp network
//! interceptor; here the redirect policy consults a thread-local set by
//! the executing call).
//!
//! Deviations (documented): the reason phrase comes from the status
//! code's canonical phrase (reqwest does not expose the wire phrase);
//! `Url` normalisation adds a trailing slash to bare hosts, where
//! `java.net.URI` keeps the raw string; an aborted request is not
//! cancelled mid-flight (the result is discarded instead) — see
//! `ModuleHttpClient::abort`.

use crate::error::{ModuleError, ModuleFailure, ModuleResult};
use crate::json::{opt_bool, opt_string};
use crate::storage::ModuleRuntimeStorage;
use base64::Engine as _;
use reqwest::blocking::Client;
use reqwest::cookie::CookieStore;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;

thread_local! {
    static CURRENT_PERMISSIONS: RefCell<Option<Arc<ModuleNetworkPermissions>>> =
        const { RefCell::new(None) };
    static REDIRECT_BLOCKED: RefCell<bool> = const { RefCell::new(false) };
}

/// Port of `ModuleNetworkPermissions` (`ModuleExtensionHost.kt`).
#[derive(Clone, Debug)]
pub struct ModuleNetworkPermissions {
    domains: Vec<String>,
}

impl ModuleNetworkPermissions {
    #[must_use]
    pub fn new(domains: Vec<String>) -> Self {
        Self { domains }
    }

    /// The declared domains (for the stream `allowedDomains`
    /// injection).
    #[must_use]
    pub fn domains(&self) -> &[String] {
        &self.domains
    }

    /// `requireAllowed(url)`: the host must equal a declared domain, or
    /// match a `*.domain` wildcard (which does not match the bare domain).
    ///
    /// # Errors
    /// `INVALID_DOCUMENT` for an unparseable URL (Kotlin's `webUrl`
    /// throws there); `UNSUPPORTED` with `EXT_NETWORK_PERMISSION` when
    /// the host is not allowed.
    pub fn require_allowed(&self, url: &str) -> ModuleResult<()> {
        let parsed =
            Url::parse(url).map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        let host = parsed.host_str().unwrap_or("").to_lowercase();
        let allowed = self.domains.iter().any(|domain| {
            host == *domain
                || (domain.starts_with("*.") && host.ends_with(&domain[1..]) && host != domain[2..])
        });
        if allowed {
            Ok(())
        } else {
            Err(ModuleError::with_diagnostic(
                ModuleFailure::Unsupported,
                "EXT_NETWORK_PERMISSION",
            ))
        }
    }
}

/// A stored cookie (RFC 6265 subset, matching OkHttp's `Cookie`).
#[derive(Clone, Debug)]
struct StoredCookie {
    origin: String,
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    expires_at_ms: Option<i64>,
    secure: bool,
}

impl StoredCookie {
    /// Parse a `Set-Cookie` header value for a request URL.
    fn parse(origin: &Url, header: &str) -> Option<Self> {
        let mut parts = header.split(';');
        let first = parts.next()?.trim();
        let (name, value) = first.split_once('=')?;
        let name = name.trim();
        let value = value.trim();
        if name.is_empty()
            || name
                .bytes()
                .any(|b| b < 0x20 || b == 0x7f || b == b';' || b == b',')
            || value.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return None;
        }
        let mut cookie = StoredCookie {
            origin: origin.to_string(),
            name: name.to_string(),
            value: value.to_string(),
            domain: origin.host_str().unwrap_or("").to_lowercase(),
            host_only: true,
            path: default_path(origin.path()),
            expires_at_ms: None,
            secure: false,
        };
        let mut max_age: Option<i64> = None;
        let mut expires: Option<i64> = None;
        for part in parts {
            let part = part.trim();
            let (key, val) = match part.split_once('=') {
                Some((k, v)) => (k.trim().to_lowercase(), Some(v.trim())),
                None => (part.to_lowercase(), None),
            };
            match (key.as_str(), val) {
                ("expires", Some(date)) => {
                    expires = chrono::DateTime::parse_from_str(date, "%a, %d %b %Y %H:%M:%S GMT")
                        .ok()
                        .map(|d| d.timestamp_millis());
                }
                ("max-age", Some(seconds)) => {
                    max_age = seconds.parse::<i64>().ok();
                }
                ("domain", Some(domain)) => {
                    let domain = domain.trim_start_matches('.').to_lowercase();
                    if !domain.is_empty() {
                        cookie.domain = domain;
                        cookie.host_only = false;
                    }
                }
                ("path", Some(path)) => {
                    if path.starts_with('/') {
                        cookie.path = path.to_string();
                    }
                }
                ("secure", _) => cookie.secure = true,
                _ => {}
            }
        }
        let now = chrono::Utc::now().timestamp_millis();
        cookie.expires_at_ms = match max_age {
            Some(seconds) => Some(now + seconds.saturating_mul(1000)),
            None => expires,
        };
        if cookie.expires_at_ms.is_some_and(|exp| exp <= now) {
            return None;
        }
        Some(cookie)
    }

    fn matches(&self, url: &Url) -> bool {
        let now = chrono::Utc::now().timestamp_millis();
        if self.expires_at_ms.is_some_and(|exp| exp <= now) {
            return false;
        }
        let host = url.host_str().unwrap_or("").to_lowercase();
        let domain_ok = if self.host_only {
            host == self.domain
        } else {
            host == self.domain || host.ends_with(&format!(".{}", self.domain))
        };
        if !domain_ok {
            return false;
        }
        let path = url.path();
        if !path.starts_with(&self.path) {
            return false;
        }
        if path.len() > self.path.len()
            && !self.path.ends_with('/')
            && !path[self.path.len()..].starts_with('/')
        {
            return false;
        }
        if self.secure && url.scheme() != "https" {
            return false;
        }
        true
    }

    /// Serialise back to a `Set-Cookie`-like string for storage
    /// (Kotlin stores `Cookie.toString()` and re-parses on read).
    fn to_cookie_string(&self) -> String {
        let mut out = format!("{}={}", self.name, self.value);
        if !self.host_only {
            out.push_str(&format!("; Domain={}", self.domain));
        }
        out.push_str(&format!("; Path={}", self.path));
        if let Some(exp) = self.expires_at_ms {
            let date = chrono::DateTime::from_timestamp_millis(exp)
                .map(|d| d.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
                .unwrap_or_default();
            out.push_str(&format!("; Expires={date}"));
        }
        if self.secure {
            out.push_str("; Secure");
        }
        out
    }
}

fn default_path(request_path: &str) -> String {
    match request_path.rfind('/') {
        Some(0) => "/".to_string(),
        Some(index) => request_path[..index].to_string(),
        None => "/".to_string(),
    }
}

/// Cookie jar, port of the `ModuleCookieJar` in `ModuleExtensionHost.kt`.
/// Implements reqwest's `CookieStore` so the HTTP client applies it
/// automatically. Persists to the `cookies` scope of the module storage
/// when one is attached (same JSON shape as Kotlin).
pub struct CookieJar {
    cookies: Mutex<Vec<StoredCookie>>,
    storage: Option<Arc<ModuleRuntimeStorage>>,
}

impl CookieJar {
    /// Create a jar; when `storage` is given, cookies are loaded from
    /// the `cookies` scope and written back on every change.
    #[must_use]
    pub fn new(storage: Option<Arc<ModuleRuntimeStorage>>) -> Arc<Self> {
        let jar = Arc::new(Self {
            cookies: Mutex::new(Vec::new()),
            storage,
        });
        if let Some(storage) = &jar.storage {
            if let Ok(saved) = storage.read("cookies") {
                let items = saved
                    .get("values")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let mut cookies = jar.cookies.lock().unwrap_or_else(|e| e.into_inner());
                for item in &items {
                    let origin = crate::json::opt_string(item, "url");
                    let cookie = crate::json::opt_string(item, "cookie");
                    if let Ok(url) = Url::parse(&origin) {
                        if let Some(stored) = StoredCookie::parse(&url, &cookie) {
                            cookies.push(stored);
                        }
                    }
                }
            }
        }
        jar
    }

    /// Clear all cookies (and the stored scope).
    pub fn clear(&self) {
        let mut cookies = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        cookies.clear();
        drop(cookies);
        self.persist();
    }

    fn persist(&self) {
        let Some(storage) = &self.storage else {
            return;
        };
        let cookies = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        let values: Vec<serde_json::Value> = cookies
            .iter()
            .map(|cookie| {
                serde_json::json!({
                    "url": cookie.origin,
                    "cookie": cookie.to_cookie_string(),
                })
            })
            .collect();
        let _ = storage.write("cookies", &serde_json::json!({ "values": values }));
    }
}

impl CookieStore for CookieJar {
    fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let mut cookies = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        for header in cookie_headers {
            let Ok(text) = header.to_str() else {
                continue;
            };
            let Some(parsed) = StoredCookie::parse(url, text) else {
                continue;
            };
            cookies.retain(|c| {
                !(c.domain == parsed.domain && c.path == parsed.path && c.name == parsed.name)
            });
            cookies.push(parsed);
        }
        cookies.retain(|c| {
            c.expires_at_ms
                .is_none_or(|exp| exp > chrono::Utc::now().timestamp_millis())
        });
        while cookies.len() > 512 {
            cookies.remove(0);
        }
        drop(cookies);
        self.persist();
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let cookies = self.cookies.lock().unwrap_or_else(|e| e.into_inner());
        let matching: Vec<String> = cookies
            .iter()
            .filter(|c| c.matches(url))
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();
        if matching.is_empty() {
            return None;
        }
        HeaderValue::from_str(&matching.join("; ")).ok()
    }
}

/// RAII guard for a counting semaphore with try-acquire semantics
/// (Kotlin's `Semaphore.tryAcquire` fails immediately when full).
struct SemaphoreGuard {
    count: Arc<Mutex<usize>>,
}

impl Drop for SemaphoreGuard {
    fn drop(&mut self) {
        let mut count = self.count.lock().unwrap_or_else(|e| e.into_inner());
        *count = count.saturating_sub(1);
    }
}

fn try_acquire(count: &Arc<Mutex<usize>>, max: usize) -> Option<SemaphoreGuard> {
    let mut guard = count.lock().unwrap_or_else(|e| e.into_inner());
    if *guard >= max {
        return None;
    }
    *guard += 1;
    Some(SemaphoreGuard {
        count: Arc::clone(count),
    })
}

fn build_client(jar: Option<Arc<CookieJar>>, exact: bool) -> Client {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let allowed = CURRENT_PERMISSIONS.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|permissions| permissions.require_allowed(attempt.url().as_str()).is_ok())
                    .unwrap_or(true)
            });
            if allowed {
                attempt.follow()
            } else {
                REDIRECT_BLOCKED.with(|cell| *cell.borrow_mut() = true);
                attempt.stop()
            }
        }));
    if exact {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    if let Some(jar) = jar {
        builder = builder.cookie_provider(jar);
    }
    builder.build().unwrap_or_else(|_| Client::new())
}

/// Port of `ModuleHttpClient` (`ModuleHttpClient.kt`).
pub struct ModuleHttpClient {
    client: Client,
    calls: Mutex<HashSet<String>>,
    aborted: Mutex<HashSet<String>>,
    cancelled: Mutex<HashSet<String>>,
    closed_namespaces: Mutex<HashSet<String>>,
    active_requests: Arc<Mutex<usize>>,
    request_slots: Arc<Mutex<usize>>,
}

impl Default for ModuleHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ModuleHttpClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            client: build_client(None, false),
            calls: Mutex::new(HashSet::new()),
            aborted: Mutex::new(HashSet::new()),
            cancelled: Mutex::new(HashSet::new()),
            closed_namespaces: Mutex::new(HashSet::new()),
            active_requests: Arc::new(Mutex::new(0)),
            request_slots: Arc::new(Mutex::new(0)),
        }
    }

    /// `webUrl(value)`: only `http`/`https`, non-blank host, no userinfo.
    ///
    /// # Errors
    /// `INVALID_DOCUMENT` for anything else.
    pub fn web_url(value: &str) -> ModuleResult<String> {
        let url =
            Url::parse(value).map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        if !matches!(url.scheme(), "https" | "http")
            || url.host_str().unwrap_or("").is_empty()
            || !url.username().is_empty()
        {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        Ok(url.to_string())
    }

    /// `resolveUrl(value, base)`: absolute values pass through, relative
    /// ones resolve against the base (RFC 3986, as `URI.resolve` does).
    ///
    /// # Errors
    /// `INVALID_DOCUMENT` for an unparseable value or base.
    pub fn resolve_url(value: &str, base: &str) -> ModuleResult<String> {
        if let Ok(url) = Url::parse(value) {
            return Ok(url.to_string());
        }
        let base =
            Url::parse(base).map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        base.join(value)
            .map(|url| url.to_string())
            .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))
    }

    /// `fetch(json, baseUrl, namespace, permissions, onStatus)`: the
    /// async host `fetch` path (no cookie jar, redirects followed).
    ///
    /// # Errors
    /// `NETWORK` on transport failure, `TIMEOUT` on an interrupted call,
    /// `INVALID_DOCUMENT` on a bad request or an over-large body,
    /// `UNSUPPORTED` (`EXT_NETWORK_PERMISSION`) when a hop leaves the
    /// allowed domains.
    pub fn fetch(
        &self,
        json: &str,
        base_url: &str,
        namespace: &str,
        permissions: Option<&ModuleNetworkPermissions>,
        on_status: &mut dyn FnMut(i32),
    ) -> ModuleResult<String> {
        let value = self.execute_json(json, base_url, namespace, permissions, None, on_status)?;
        serde_json::to_string(&value).map_err(|_| ModuleError::new(ModuleFailure::Execution))
    }

    /// `fetchBlocking(...)`: the extension-host `request` path (cookie
    /// jar, `exact` selects the no-redirect client).
    ///
    /// # Errors
    /// Same taxonomy as [`ModuleHttpClient::fetch`].
    pub fn fetch_blocking(
        &self,
        json: &str,
        base_url: &str,
        namespace: &str,
        permissions: &ModuleNetworkPermissions,
        cookie_jar: Option<Arc<CookieJar>>,
        on_status: &mut dyn FnMut(i32),
    ) -> ModuleResult<String> {
        let value = self.execute_json(
            json,
            base_url,
            namespace,
            Some(permissions),
            cookie_jar,
            on_status,
        )?;
        serde_json::to_string(&value).map_err(|_| ModuleError::new(ModuleFailure::Execution))
    }

    /// `document(url)`: GET and decode the body as UTF-8.
    ///
    /// # Errors
    /// `NETWORK` when the response is not 2xx.
    pub fn document(&self, url: &str) -> ModuleResult<(String, String)> {
        let (bytes, origin) = self.source(url)?;
        Ok((String::from_utf8_lossy(&bytes).into_owned(), origin))
    }

    /// `documentIfPresent(url)`: `None` on 404, `NETWORK` on other
    /// non-2xx responses.
    ///
    /// # Errors
    /// `NETWORK` for a non-404 failure.
    pub fn document_if_present(&self, url: &str) -> ModuleResult<Option<(String, String)>> {
        let response = self.source_response(url)?;
        if response.get("status").and_then(|v| v.as_i64()) == Some(404) {
            return Ok(None);
        }
        if !response
            .get("ok")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return Err(ModuleError::new(ModuleFailure::Network));
        }
        let base64 = crate::json::opt_string(&response, "base64");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(base64.as_bytes())
            .map_err(|_| ModuleError::new(ModuleFailure::Network))?;
        Ok(Some((
            String::from_utf8_lossy(&bytes).into_owned(),
            crate::json::opt_string(&response, "url"),
        )))
    }

    /// `source(url)`: GET and return the raw bytes plus the final URL.
    ///
    /// # Errors
    /// `NETWORK` when the response is not 2xx.
    pub fn source(&self, url: &str) -> ModuleResult<(Vec<u8>, String)> {
        let response = self.source_response(url)?;
        if !response
            .get("ok")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return Err(ModuleError::new(ModuleFailure::Network));
        }
        let base64 = crate::json::opt_string(&response, "base64");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(base64.as_bytes())
            .map_err(|_| ModuleError::new(ModuleFailure::Network))?;
        Ok((bytes, crate::json::opt_string(&response, "url")))
    }

    fn source_response(&self, url: &str) -> ModuleResult<serde_json::Value> {
        let id = format!("document:{}", uuid::Uuid::new_v4());
        let request = reqwest::blocking::Request::new(
            reqwest::Method::GET,
            Url::parse(&Self::web_url(url)?)
                .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?,
        );
        self.execute(
            request,
            &id,
            MAX_SOURCE_BYTES,
            false,
            None,
            None,
            &mut |_| {},
        )
    }

    /// Cancel all in-flight calls of a namespace (host `cancel()`).
    pub fn close_namespace(&self, namespace: &str) {
        let mut closed = self
            .closed_namespaces
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        closed.insert(namespace.to_string());
        while closed.len() > 128 {
            if let Some(first) = closed.iter().next().cloned() {
                closed.remove(&first);
            }
        }
        drop(closed);
        let calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        let mut cancelled = self.cancelled.lock().unwrap_or_else(|e| e.into_inner());
        for id in calls.iter() {
            if id.starts_with(&format!("{namespace}:")) {
                cancelled.insert(id.clone());
            }
        }
    }

    /// Abort one call by id (`__moduleAbort`).
    pub fn abort(&self, id: &str) {
        let calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        if calls.contains(id) {
            let mut cancelled = self.cancelled.lock().unwrap_or_else(|e| e.into_inner());
            cancelled.insert(id.to_string());
        } else {
            let mut aborted = self.aborted.lock().unwrap_or_else(|e| e.into_inner());
            aborted.insert(id.to_string());
            while aborted.len() > 128 {
                if let Some(first) = aborted.iter().next().cloned() {
                    aborted.remove(&first);
                }
            }
        }
    }

    fn execute_json(
        &self,
        json: &str,
        base_url: &str,
        namespace: &str,
        permissions: Option<&ModuleNetworkPermissions>,
        cookie_jar: Option<Arc<CookieJar>>,
        on_status: &mut dyn FnMut(i32),
    ) -> ModuleResult<serde_json::Value> {
        let input: serde_json::Value = serde_json::from_str(json)
            .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        let id = format!("{namespace}:{}", crate::json::get_string(&input, "id")?);
        let exact = opt_bool(&input, "exact", false);
        let request = self.build_request(&input, base_url)?;
        if let Some(permissions) = permissions {
            permissions.require_allowed(request.url().as_str())?;
        }
        self.execute(
            request,
            &id,
            MAX_BODY_BYTES,
            exact,
            cookie_jar,
            permissions,
            on_status,
        )
    }

    fn build_request(
        &self,
        input: &serde_json::Value,
        base_url: &str,
    ) -> ModuleResult<reqwest::blocking::Request> {
        let url = Self::web_url(&Self::resolve_url(
            &crate::json::get_string(input, "url")?,
            base_url,
        )?)?;
        let method = opt_string(input, "method").to_uppercase();
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        let mut builder = reqwest::blocking::Request::new(
            method.clone(),
            Url::parse(&url).map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?,
        );
        if let Some(headers) = input.get("headers").filter(|v| v.is_object()) {
            let Some(object) = headers.as_object() else {
                return Err(ModuleError::new(ModuleFailure::InvalidDocument));
            };
            let mut map = HeaderMap::new();
            for (key, value) in object {
                let name = HeaderName::from_bytes(key.as_bytes())
                    .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
                let header_value = match value {
                    serde_json::Value::String(s) => s.clone(),
                    _ => return Err(ModuleError::new(ModuleFailure::InvalidDocument)),
                };
                let header = HeaderValue::from_str(&header_value)
                    .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
                map.insert(name, header);
            }
            *builder.headers_mut() = map;
        }
        let body: Option<Vec<u8>> = if let Some(encoded) = input.get("bodyBase64") {
            let text = match encoded {
                serde_json::Value::String(s) => s.clone(),
                _ => return Err(ModuleError::new(ModuleFailure::InvalidDocument)),
            };
            Some(
                base64::engine::general_purpose::STANDARD
                    .decode(text.as_bytes())
                    .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?,
            )
        } else if let Some(body) = input.get("body").filter(|v| !v.is_null()) {
            match body {
                serde_json::Value::String(s) => Some(s.clone().into_bytes()),
                _ => return Err(ModuleError::new(ModuleFailure::InvalidDocument)),
            }
        } else {
            None
        };
        if let Some(body) = &body {
            if body.len() > MAX_BODY_BYTES {
                return Err(ModuleError::new(ModuleFailure::InvalidDocument));
            }
        }
        if !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD) {
            *builder.body_mut() = Some(body.unwrap_or_default().into());
        }
        Ok(builder)
    }

    // Mirrors the Kotlin `execute` signature (request, id, cap,
    // exact, cookies, permissions, callback); grouping the args
    // would diverge from the port.
    #[allow(clippy::too_many_arguments)]
    fn execute(
        &self,
        request: reqwest::blocking::Request,
        id: &str,
        maximum_bytes: usize,
        exact: bool,
        cookie_jar: Option<Arc<CookieJar>>,
        permissions: Option<&ModuleNetworkPermissions>,
        on_status: &mut dyn FnMut(i32),
    ) -> ModuleResult<serde_json::Value> {
        let _slot = try_acquire(&self.request_slots, 64)
            .ok_or_else(|| ModuleError::new(ModuleFailure::Execution))?;
        let _active = try_acquire(&self.active_requests, 8)
            .ok_or_else(|| ModuleError::new(ModuleFailure::Execution))?;
        if !self.register(id) {
            return Err(ModuleError::new(ModuleFailure::Execution));
        }
        let result = self.execute_inner(
            request,
            id,
            maximum_bytes,
            exact,
            cookie_jar,
            permissions,
            on_status,
        );
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_inner(
        &self,
        request: reqwest::blocking::Request,
        id: &str,
        maximum_bytes: usize,
        exact: bool,
        cookie_jar: Option<Arc<CookieJar>>,
        permissions: Option<&ModuleNetworkPermissions>,
        on_status: &mut dyn FnMut(i32),
    ) -> ModuleResult<serde_json::Value> {
        CURRENT_PERMISSIONS.with(|cell| {
            *cell.borrow_mut() = permissions.map(|p| Arc::new(p.clone()));
        });
        REDIRECT_BLOCKED.with(|cell| *cell.borrow_mut() = false);
        let client = if cookie_jar.is_some() || exact {
            build_client(cookie_jar, exact)
        } else {
            self.client.clone()
        };
        let response = client.execute(request).map_err(|error| {
            if error.is_timeout() {
                ModuleError::new(ModuleFailure::Timeout)
            } else {
                ModuleError::new(ModuleFailure::Network)
            }
        });
        CURRENT_PERMISSIONS.with(|cell| {
            *cell.borrow_mut() = None;
        });
        let blocked = REDIRECT_BLOCKED.with(|cell| *cell.borrow());
        if blocked {
            return Err(ModuleError::with_diagnostic(
                ModuleFailure::Unsupported,
                "EXT_NETWORK_PERMISSION",
            ));
        }
        if self
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
        {
            return Err(ModuleError::with_diagnostic(
                ModuleFailure::Execution,
                "ABORTED",
            ));
        }
        let mut response = response?;
        on_status(i32::from(response.status().as_u16()));
        Self::response_value(&mut response, maximum_bytes)
    }

    fn response_value(
        response: &mut reqwest::blocking::Response,
        maximum_bytes: usize,
    ) -> ModuleResult<serde_json::Value> {
        if response
            .content_length()
            .is_some_and(|len| len > maximum_bytes as u64)
        {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        let status = i64::from(response.status().as_u16());
        let ok = response.status().is_success();
        let status_text = response
            .status()
            .canonical_reason()
            .unwrap_or("")
            .to_string();
        let url = response.url().to_string();
        let mut headers = serde_json::Map::new();
        let mut seen: HashMap<String, Vec<String>> = HashMap::new();
        for (name, value) in response.headers().iter() {
            let text = value.to_str().unwrap_or("").to_string();
            seen.entry(name.to_string()).or_default().push(text);
        }
        for (name, values) in seen {
            match values.as_slice() {
                [only] => {
                    headers.insert(name, serde_json::Value::String(only.clone()));
                }
                _ => {
                    headers.insert(
                        name,
                        serde_json::Value::Array(
                            values.into_iter().map(serde_json::Value::String).collect(),
                        ),
                    );
                }
            }
        }
        let bytes = crate::json::read_capped(response, maximum_bytes)?;
        let base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(serde_json::json!({
            "status": status,
            "ok": ok,
            "statusText": status_text,
            "url": url,
            "headers": headers,
            "text": String::from_utf8_lossy(&bytes).into_owned(),
            "base64": base64,
        }))
    }

    fn register(&self, id: &str) -> bool {
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        let namespace = id.split(':').next().unwrap_or("");
        let closed = self
            .closed_namespaces
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if closed.contains(namespace) {
            return false;
        }
        let mut aborted = self.aborted.lock().unwrap_or_else(|e| e.into_inner());
        if aborted.remove(id) {
            return false;
        }
        if calls.contains(id) {
            return false;
        }
        calls.insert(id.to_string());
        true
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
    use std::io::Read as _;
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn web_url_validation() {
        assert_eq!(
            ModuleHttpClient::web_url("https://example.com/x").unwrap(),
            "https://example.com/x"
        );
        assert_eq!(
            ModuleHttpClient::web_url("http://example.com").unwrap(),
            "http://example.com/"
        );
        for bad in [
            "ftp://example.com",
            "https://",
            "https://user@example.com",
            "not a url",
            "",
        ] {
            assert_eq!(
                ModuleHttpClient::web_url(bad).unwrap_err().failure,
                ModuleFailure::InvalidDocument,
                "{bad}"
            );
        }
    }

    #[test]
    fn resolve_url_cases() {
        assert_eq!(
            ModuleHttpClient::resolve_url("/a/b", "https://example.com/x/y").unwrap(),
            "https://example.com/a/b"
        );
        assert_eq!(
            ModuleHttpClient::resolve_url("https://other.com/z", "https://example.com/").unwrap(),
            "https://other.com/z"
        );
        assert_eq!(
            ModuleHttpClient::resolve_url("b", "https://example.com/x/y").unwrap(),
            "https://example.com/x/b"
        );
    }

    #[test]
    fn network_permissions() {
        let permissions = ModuleNetworkPermissions::new(vec![
            "example.com".to_string(),
            "*.cdn.example.org".to_string(),
        ]);
        permissions
            .require_allowed("https://example.com/a")
            .unwrap();
        permissions
            .require_allowed("https://a.cdn.example.org/b")
            .unwrap();
        assert_eq!(
            permissions
                .require_allowed("https://cdn.example.org/")
                .unwrap_err()
                .diagnostic
                .as_deref(),
            Some("EXT_NETWORK_PERMISSION")
        );
        assert_eq!(
            permissions
                .require_allowed("https://evil.com/")
                .unwrap_err()
                .failure,
            ModuleFailure::Unsupported
        );
    }

    /// One-shot local HTTP server for fetch tests (no external network).
    fn serve_once(listener: TcpListener, response: &'static str) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let body = response;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes());
        })
    }

    #[test]
    fn fetch_against_local_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = serve_once(listener, r#"{"hello":"world"}"#);
        let client = ModuleHttpClient::new();
        let request = serde_json::json!({
            "id": "req-1",
            "url": format!("http://127.0.0.1:{port}/api"),
            "method": "GET",
            "headers": {"X-Test": "1"},
        });
        let mut seen_status = 0;
        let raw = client
            .fetch(
                &request.to_string(),
                "http://127.0.0.1/",
                "ns",
                None,
                &mut |status| seen_status = status,
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(seen_status, 200);
        assert_eq!(value["ok"], true);
        assert_eq!(value["status"], 200);
        assert_eq!(value["text"], r#"{"hello":"world"}"#);
        assert_eq!(value["headers"]["content-type"], "application/json");
        handle.join().unwrap();
    }

    #[test]
    fn cookie_jar_round_trip() {
        let jar = CookieJar::new(None);
        let url = Url::parse("https://example.com/login").unwrap();
        let headers = [HeaderValue::from_static(
            "session=abc123; Path=/; Max-Age=3600; Secure",
        )];
        jar.set_cookies(&mut headers.iter(), &url);
        let target = Url::parse("https://example.com/api").unwrap();
        let header = jar.cookies(&target).unwrap();
        assert_eq!(header.to_str().unwrap(), "session=abc123");
        // A different host gets nothing; http (not https) gets nothing for Secure.
        assert!(jar
            .cookies(&Url::parse("https://other.com/").unwrap())
            .is_none());
        assert!(jar
            .cookies(&Url::parse("http://example.com/").unwrap())
            .is_none());
        jar.clear();
        assert!(jar.cookies(&target).is_none());
    }
}
