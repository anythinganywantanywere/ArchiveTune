//! Port of `ModuleExtensionHost` (`modules/ModuleExtensionHost.kt`).
//!
//! The synchronous host API the QuickJS extension wrapper calls through
//! `__moduleExtensionCall(json)`: configure / begin / remaining /
//! cancelled / request / sessionFetch / sessionStatus / clearCookies /
//! sessionClear / storage* / digest / sleep / version / userAgent / uuid.
//!
//! Deadline model: 5 s at creation, `begin` resets it to 15 s; `sleep`
//! waits on a condition variable so `cancel()` wakes it from another
//! thread. Errors (except cancellation) are recorded as the `problem`
//! the runtime reads as `requestProblem`.
//!
//! Deviations from Kotlin, documented:
//! - Cancellation is a `ModuleError` (`EXECUTION`, diagnostic
//!   `CANCELLED`) instead of a `CancellationException`; the runtime
//!   maps it back the same way.
//! - When no installation storage exists (inspection mode), storage
//!   scopes share one in-memory object, exactly like Kotlin's
//!   `inspectionStorage`; the signed session then also uses an
//!   in-memory storage.
//! - The diagnostic for a `sessionFetch` with no signed session
//!   configured is `EXT_SESSION` (the Kotlin source's exact code was
//!   not recoverable from the reading; the failure class matches).

use crate::error::{ModuleError, ModuleFailure, ModuleLoadStage, ModuleResult};
use crate::http::{CookieJar, ModuleHttpClient, ModuleNetworkPermissions};
use crate::json::{get_string, opt_string};
use crate::session::{SessionRequest, SignedSession};
use crate::storage::ModuleRuntimeStorage;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The first failure recorded by `invoke` (the runtime's
/// `requestProblem`).
pub type HostProblem = (ModuleFailure, String);

fn cancelled_error() -> ModuleError {
    ModuleError::full(
        ModuleFailure::Execution,
        ModuleLoadStage::Provider,
        "CANCELLED",
    )
}

fn unsupported(code: &str) -> ModuleError {
    ModuleError::full(ModuleFailure::Unsupported, ModuleLoadStage::Provider, code)
}

/// Shared mutable state: the deadline/cancel latch, the recorded
/// problem, and the in-memory inspection storage. Shared with the
/// signed session's request closure so both paths see the same state.
struct HostState {
    deadline: Mutex<Instant>,
    cancelled: Mutex<bool>,
    cancel_notify: Condvar,
    problem: Mutex<Option<HostProblem>>,
    inspection_storage: Mutex<serde_json::Value>,
}

impl HostState {
    fn new() -> Self {
        Self {
            deadline: Mutex::new(Instant::now() + Duration::from_secs(5)),
            cancelled: Mutex::new(false),
            cancel_notify: Condvar::new(),
            problem: Mutex::new(None),
            inspection_storage: Mutex::new(serde_json::Value::Object(serde_json::Map::new())),
        }
    }
}

/// The transport context the signed session closes over: the HTTP
/// client, the cookie jar, and the shared host state.
struct RequestContext {
    http: Arc<ModuleHttpClient>,
    cookies: Arc<CookieJar>,
    state: Arc<HostState>,
    storage: Option<Arc<ModuleRuntimeStorage>>,
    permissions: Arc<Mutex<Option<ModuleNetworkPermissions>>>,
    namespace: Arc<Mutex<String>>,
}

impl RequestContext {
    fn check_active(&self) -> ModuleResult<()> {
        if *self
            .state
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            return Err(cancelled_error());
        }
        let deadline = *self
            .state
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if Instant::now() > deadline {
            return Err(ModuleError::new(ModuleFailure::Timeout));
        }
        Ok(())
    }

    /// The host's `request` action: a blocking fetch through the
    /// cookie jar, with the call id assigned when absent.
    fn request(&self, input: &serde_json::Value) -> ModuleResult<serde_json::Value> {
        self.check_active()?;
        if self.storage.is_none() {
            return Err(ModuleError::full(
                ModuleFailure::Execution,
                ModuleLoadStage::Provider,
                "EXT_INITIALIZATION_IO",
            ));
        }
        let permissions = self.permissions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(permissions) = permissions.as_ref() else {
            return Err(ModuleError::full(
                ModuleFailure::Execution,
                ModuleLoadStage::Provider,
                "EXT_INITIALIZATION_IO",
            ));
        };
        let namespace = self
            .namespace
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut request = input.clone();
        if request.get("id").is_none() {
            crate::json::set_field(
                &mut request,
                "id",
                serde_json::Value::String(uuid::Uuid::new_v4().to_string()),
            );
        }
        let response = self.http.fetch_blocking(
            &request.to_string(),
            "",
            &namespace,
            permissions,
            Some(Arc::clone(&self.cookies)),
            &mut |_| {},
        )?;
        serde_json::from_str(&response).map_err(|_| ModuleError::new(ModuleFailure::Execution))
    }
}

/// Port of `ModuleExtensionHost` (`ModuleExtensionHost.kt`).
pub struct ModuleExtensionHost {
    app_version: String,
    storage: Option<Arc<ModuleRuntimeStorage>>,
    state: Arc<HostState>,
    context: Arc<RequestContext>,
    configured: Mutex<bool>,
    session: Mutex<Option<SignedSession>>,
    storage_allowed: Mutex<bool>,
    authentication: Mutex<bool>,
}

impl ModuleExtensionHost {
    /// Create a host for one module installation (`module_id` is the
    /// namespace fetch calls are registered under). `storage` is
    /// `None` in inspection mode (no installation yet).
    #[must_use]
    pub fn new(
        app_version: String,
        module_id: String,
        http: Arc<ModuleHttpClient>,
        storage: Option<Arc<ModuleRuntimeStorage>>,
    ) -> Self {
        let state = Arc::new(HostState::new());
        let cookies = CookieJar::new(storage.clone());
        let context = Arc::new(RequestContext {
            http: Arc::clone(&http),
            cookies,
            state: Arc::clone(&state),
            storage: storage.clone(),
            permissions: Arc::new(Mutex::new(None)),
            namespace: Arc::new(Mutex::new(module_id)),
        });
        Self {
            app_version,
            storage,
            state,
            context,
            configured: Mutex::new(false),
            session: Mutex::new(None),
            storage_allowed: Mutex::new(false),
            authentication: Mutex::new(false),
        }
    }

    /// `invoke(json)`: dispatch one host action, returning its JSON
    /// result. Non-cancellation errors are recorded as the `problem`.
    ///
    /// # Errors
    /// The dispatched action's `ModuleError`.
    pub fn invoke(&self, json: &str) -> ModuleResult<String> {
        let result = self.invoke_inner(json);
        if let Err(error) = &result {
            if error.diagnostic.as_deref() != Some("CANCELLED") {
                let mut problem = self.state.problem.lock().unwrap_or_else(|e| e.into_inner());
                if problem.is_none() {
                    *problem = Some((
                        error.failure,
                        error
                            .diagnostic
                            .clone()
                            .unwrap_or_else(|| format!("EXT_{}", error.failure.as_str())),
                    ));
                }
            }
        }
        result
    }

    fn invoke_inner(&self, json: &str) -> ModuleResult<String> {
        let input: serde_json::Value = serde_json::from_str(json)
            .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
        let action = get_string(&input, "action")?;
        match action.as_str() {
            "configure" => {
                self.configure(
                    input
                        .get("metadata")
                        .cloned()
                        .unwrap_or(serde_json::Value::Object(serde_json::Map::new())),
                )?;
                Ok("null".to_string())
            }
            "begin" => {
                self.begin();
                Ok("null".to_string())
            }
            "remaining" => Ok(serde_json::to_string(&self.remaining_ms())
                .map_err(|_| ModuleError::new(ModuleFailure::Execution))?),
            "cancelled" => Ok(serde_json::to_string(&self.is_cancelled())
                .map_err(|_| ModuleError::new(ModuleFailure::Execution))?),
            "request" => {
                let response = self.context.request(&input)?;
                serde_json::to_string(&response)
                    .map_err(|_| ModuleError::new(ModuleFailure::Execution))
            }
            "sessionFetch" => {
                let response = self.session_fetch(&input)?;
                serde_json::to_string(&response)
                    .map_err(|_| ModuleError::new(ModuleFailure::Execution))
            }
            "sessionStatus" => {
                let authenticated = self
                    .session
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .is_some_and(SignedSession::authenticated);
                Ok(
                    serde_json::to_string(&serde_json::json!({"authenticated": authenticated}))
                        .map_err(|_| ModuleError::new(ModuleFailure::Execution))?,
                )
            }
            "clearCookies" => {
                self.context.cookies.clear();
                Ok("null".to_string())
            }
            "sessionClear" => {
                if let Some(session) = self
                    .session
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                {
                    session.clear()?;
                }
                Ok("null".to_string())
            }
            "storageGet" => {
                let value = self.storage_get(&get_string(&input, "key")?)?;
                serde_json::to_string(&value)
                    .map_err(|_| ModuleError::new(ModuleFailure::Execution))
            }
            "storageSet" => {
                let key = get_string(&input, "key")?;
                let value = input
                    .get("value")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                self.storage_set(&key, value)?;
                Ok("null".to_string())
            }
            "storageRemove" => {
                self.storage_remove(&get_string(&input, "key")?)?;
                Ok("null".to_string())
            }
            "storageClear" => {
                self.storage_clear()?;
                Ok("null".to_string())
            }
            "storageKeys" => {
                let keys = self.storage_keys()?;
                serde_json::to_string(&keys).map_err(|_| ModuleError::new(ModuleFailure::Execution))
            }
            "digest" => {
                let digest = digest(
                    &get_string(&input, "algorithm")?,
                    &get_string(&input, "value")?,
                )?;
                serde_json::to_string(&digest)
                    .map_err(|_| ModuleError::new(ModuleFailure::Execution))
            }
            "sleep" => {
                let millis = crate::json::opt_long(&input, "millis", 0);
                self.sleep(millis)?;
                Ok("null".to_string())
            }
            "version" => serde_json::to_string(&self.app_version)
                .map_err(|_| ModuleError::new(ModuleFailure::Execution)),
            "userAgent" => serde_json::to_string(&format!("Arch/{}", self.app_version))
                .map_err(|_| ModuleError::new(ModuleFailure::Execution)),
            "uuid" => serde_json::to_string(&uuid::Uuid::new_v4().to_string())
                .map_err(|_| ModuleError::new(ModuleFailure::Execution)),
            _ => Err(unsupported("EXT_HOST_ACTION")),
        }
    }

    fn configure(&self, metadata: serde_json::Value) -> ModuleResult<()> {
        let mut configured = self.configured.lock().unwrap_or_else(|e| e.into_inner());
        if *configured {
            return Err(unsupported("EXT_HOST_ALREADY_CONFIGURED"));
        }
        *configured = true;
        drop(configured);
        let permissions = metadata
            .get("permissions")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
        let domains: Vec<String> = permissions
            .get("network")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_lowercase))
                    .collect()
            })
            .unwrap_or_default();
        *self
            .context
            .permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(ModuleNetworkPermissions::new(domains));
        let storage_allowed = permissions
            .get("storage")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        *self
            .storage_allowed
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = storage_allowed;
        *self
            .authentication
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = metadata
            .get("authentication")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if let Some(signed) = metadata.get("signedSession").filter(|v| v.is_object()) {
            let session_storage = self
                .storage
                .clone()
                .unwrap_or_else(|| Arc::new(ModuleRuntimeStorage::memory()));
            let context = Arc::clone(&self.context);
            let request: SessionRequest = Arc::new(move |input| context.request(input));
            let session = SignedSession::new(signed.clone(), session_storage, request)?;
            *self.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
        }
        Ok(())
    }

    /// `begin()`: a new 15 s deadline, cancellation cleared.
    pub fn begin(&self) {
        *self
            .state
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now() + Duration::from_secs(15);
        *self
            .state
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = false;
        self.state.cancel_notify.notify_all();
    }

    /// `cancel()`: wake any sleeping call and fail later `checkActive`.
    pub fn cancel(&self) {
        *self
            .state
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = true;
        self.state.cancel_notify.notify_all();
    }

    /// Milliseconds left on the current deadline, never negative.
    #[must_use]
    pub fn remaining_ms(&self) -> u64 {
        let deadline = *self
            .state
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64
    }

    /// Whether `cancel()` has been called since the last `begin()`.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self
            .state
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The first failure recorded by `invoke`, if any.
    #[must_use]
    pub fn problem(&self) -> Option<HostProblem> {
        self.state
            .problem
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The network-permissions handle (shared with the runtime's fetch
    /// workers; set by `configure`).
    pub(crate) fn permissions_handle(&self) -> Arc<Mutex<Option<ModuleNetworkPermissions>>> {
        Arc::clone(&self.context.permissions)
    }

    /// The configured network domains, if any (for the stream
    /// `allowedDomains` injection).
    pub(crate) fn network_domains(&self) -> Option<Vec<String>> {
        self.context
            .permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|permissions| permissions.domains().to_vec())
    }

    /// Whether the extension declared an `authentication` flag.
    #[must_use]
    pub fn authentication(&self) -> bool {
        *self
            .authentication
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Set the operation deadline to now + `duration` (and clear any
    /// cancellation). Used by the runtime for the 30 s authorization
    /// flows; the normal call deadline is 15 s via `begin()`.
    pub fn set_deadline(&self, duration: Duration) {
        *self
            .state
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now() + duration;
        *self
            .state
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = false;
        self.state.cancel_notify.notify_all();
    }

    /// `authorize()`: the signed session's `begin()` — `None` when a
    /// session is already usable or no signed session is configured,
    /// otherwise the authorization URL. 30 s deadline.
    ///
    /// # Errors
    /// The session's `begin()` errors.
    pub fn authorize(&self) -> ModuleResult<Option<String>> {
        self.set_deadline(Duration::from_secs(30));
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = session.as_ref() else {
            return Ok(None);
        };
        session.begin()
    }

    /// Whether the signed session is currently usable.
    #[must_use]
    pub fn check_authorization(&self) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(SignedSession::authenticated)
    }

    /// `completeAuthorization(callback)`: validate the stored
    /// `authorization` state (constant-time state compare, `until` >
    /// now), then exchange the callback grant for a session.
    ///
    /// # Errors
    /// `INVALID_CONFIGURATION` (`SESSION_CALLBACK`,
    /// `SESSION_CALLBACK_EXPIRED`) on a malformed or expired callback;
    /// the session's `complete()` errors.
    pub fn complete_authorization(&self, callback: &str) -> ModuleResult<bool> {
        use crate::session::SessionCallback;
        self.set_deadline(Duration::from_secs(30));
        let parsed = SessionCallback::parse(callback)?;
        let stored = self.read_scope("authorization")?;
        let state = opt_string(&stored, "state");
        if state.is_empty()
            || !crate::session::constant_time_eq(state.as_bytes(), parsed.state.as_bytes())
        {
            return Ok(false);
        }
        if crate::json::opt_long(&stored, "until", 0) <= chrono::Utc::now().timestamp_millis() {
            return Err(ModuleError::full(
                ModuleFailure::InvalidConfiguration,
                ModuleLoadStage::Provider,
                "SESSION_CALLBACK_EXPIRED",
            ));
        }
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = session.as_ref() else {
            return Ok(false);
        };
        session.complete(&parsed)
    }

    fn session_fetch(&self, input: &serde_json::Value) -> ModuleResult<serde_json::Value> {
        self.context.check_active()?;
        let session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = session.as_ref() else {
            return Err(ModuleError::full(
                ModuleFailure::Execution,
                ModuleLoadStage::Provider,
                "EXT_SESSION",
            ));
        };
        let headers = input
            .get("headers")
            .cloned()
            .unwrap_or(serde_json::Value::Object(serde_json::Map::new()));
        session.fetch(
            &get_string(input, "method").unwrap_or_else(|_| "GET".to_string()),
            &get_string(input, "path").unwrap_or_default(),
            &opt_string(input, "body"),
            &headers,
        )
    }

    fn read_scope(&self, scope: &str) -> ModuleResult<serde_json::Value> {
        match &self.storage {
            Some(storage) => storage.read(scope),
            None => Ok(self
                .state
                .inspection_storage
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()),
        }
    }

    fn write_scope(&self, scope: &str, value: &serde_json::Value) -> ModuleResult<()> {
        match &self.storage {
            Some(storage) => storage.write(scope, value),
            None => {
                *self
                    .state
                    .inspection_storage
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = value.clone();
                Ok(())
            }
        }
    }

    fn require_storage_permission(&self) -> ModuleResult<()> {
        if *self
            .storage_allowed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            Ok(())
        } else {
            Err(unsupported("EXT_STORAGE_PERMISSION"))
        }
    }

    fn storage_get(&self, key: &str) -> ModuleResult<serde_json::Value> {
        self.require_storage_permission()?;
        if key.len() > 1024 {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        let scope = self.read_scope("storage")?;
        Ok(scope.get(key).cloned().unwrap_or(serde_json::Value::Null))
    }

    fn storage_set(&self, key: &str, value: serde_json::Value) -> ModuleResult<()> {
        self.require_storage_permission()?;
        if key.len() > 1024 {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        let mut scope = self.read_scope("storage")?;
        if !scope.is_object() {
            scope = serde_json::Value::Object(serde_json::Map::new());
        }
        scope
            .as_object_mut()
            .map(|object| object.insert(key.to_string(), value));
        self.write_scope("storage", &scope)
    }

    fn storage_remove(&self, key: &str) -> ModuleResult<()> {
        self.require_storage_permission()?;
        let mut scope = self.read_scope("storage")?;
        if let Some(object) = scope.as_object_mut() {
            object.remove(key);
        }
        self.write_scope("storage", &scope)
    }

    fn storage_clear(&self) -> ModuleResult<()> {
        self.require_storage_permission()?;
        self.write_scope(
            "storage",
            &serde_json::Value::Object(serde_json::Map::new()),
        )
    }

    fn storage_keys(&self) -> ModuleResult<Vec<String>> {
        self.require_storage_permission()?;
        let scope = self.read_scope("storage")?;
        let mut keys: Vec<String> = scope
            .as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default();
        keys.sort_unstable();
        Ok(keys)
    }

    fn sleep(&self, millis: i64) -> ModuleResult<()> {
        self.context.check_active()?;
        if millis < 0 {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        if u64::try_from(millis).unwrap_or(u64::MAX) >= self.remaining_ms() {
            return Err(ModuleError::new(ModuleFailure::Timeout));
        }
        // Wait on the condition variable, re-checking the flag each
        // time: a `cancel()` that lands before the wait starts must
        // not be missed (Condvar notifications are not sticky).
        let mut guard = self
            .state
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + Duration::from_millis(millis as u64);
        loop {
            if *guard {
                return Err(cancelled_error());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _) = self
                .state
                .cancel_notify
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
        }
        drop(guard);
        self.context.check_active()
    }
}

/// `digest(algorithm, value)`: sha256 / sha1 / md5 hex of a string.
fn digest(algorithm: &str, value: &str) -> ModuleResult<String> {
    use sha1::Digest as _;
    match algorithm.to_lowercase().as_str() {
        "sha256" => Ok(crate::json::sha256_hex(value.as_bytes())),
        "sha1" => {
            let mut hasher = sha1::Sha1::new();
            hasher.update(value.as_bytes());
            Ok(hasher
                .finalize()
                .iter()
                .fold(String::with_capacity(40), |mut out, b| {
                    out.push_str(&format!("{b:02x}"));
                    out
                }))
        }
        "md5" => Ok(atune_scrobble::md5_hex(value)),
        _ => Err(unsupported("EXT_DIGEST_ALGORITHM")),
    }
}

/// Exposed for tests: the storage-scope helpers.
#[cfg(test)]
pub(crate) fn test_host() -> Arc<ModuleExtensionHost> {
    Arc::new(ModuleExtensionHost::new(
        "16.0.0".to_string(),
        "test.module".to_string(),
        Arc::new(ModuleHttpClient::new()),
        Some(Arc::new(ModuleRuntimeStorage::memory())),
    ))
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

    fn configured_host() -> Arc<ModuleExtensionHost> {
        let host = test_host();
        host.invoke(
            &serde_json::json!({
                "action": "configure",
                "metadata": {
                    "permissions": {
                        "network": ["example.com", "*.cdn.example.com"],
                        "storage": true,
                    },
                },
            })
            .to_string(),
        )
        .unwrap();
        host
    }

    #[test]
    fn configure_twice_is_rejected_and_problem_is_recorded() {
        let host = configured_host();
        let error = host
            .invoke(&serde_json::json!({"action": "configure", "metadata": {}}).to_string())
            .unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Unsupported);
        assert_eq!(
            error.diagnostic.as_deref(),
            Some("EXT_HOST_ALREADY_CONFIGURED")
        );
        let problem = host.problem().expect("problem recorded");
        assert_eq!(problem.0, ModuleFailure::Unsupported);
        assert_eq!(problem.1, "EXT_HOST_ALREADY_CONFIGURED");
    }

    #[test]
    fn storage_round_trip_and_keys() {
        let host = configured_host();
        host.invoke(
            &serde_json::json!({"action": "storageSet", "key": "a", "value": 1}).to_string(),
        )
        .unwrap();
        host.invoke(
            &serde_json::json!({"action": "storageSet", "key": "b", "value": "x"}).to_string(),
        )
        .unwrap();
        assert_eq!(
            host.invoke(&serde_json::json!({"action": "storageGet", "key": "a"}).to_string())
                .unwrap(),
            "1"
        );
        assert_eq!(
            host.invoke(&serde_json::json!({"action": "storageKeys"}).to_string())
                .unwrap(),
            "[\"a\",\"b\"]"
        );
        host.invoke(&serde_json::json!({"action": "storageRemove", "key": "a"}).to_string())
            .unwrap();
        assert_eq!(
            host.invoke(&serde_json::json!({"action": "storageGet", "key": "a"}).to_string())
                .unwrap(),
            "null"
        );
    }

    #[test]
    fn storage_without_permission_is_rejected() {
        let host = test_host();
        host.invoke(
            &serde_json::json!({
                "action": "configure",
                "metadata": {"permissions": {"network": []}},
            })
            .to_string(),
        )
        .unwrap();
        let error = host
            .invoke(&serde_json::json!({"action": "storageGet", "key": "a"}).to_string())
            .unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Unsupported);
        assert_eq!(error.diagnostic.as_deref(), Some("EXT_STORAGE_PERMISSION"));
    }

    #[test]
    fn digest_vectors() {
        assert_eq!(
            digest("sha256", "abc").unwrap(),
            crate::json::sha256_hex(b"abc")
        );
        assert_eq!(
            digest("sha1", "abc").unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            digest("md5", "abc").unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert!(digest("sha512", "abc").is_err());
    }

    #[test]
    fn sleep_and_cancel() {
        let host = test_host();
        host.begin();
        let started = Instant::now();
        host.sleep(50).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(45));
        // Sleeping past the deadline is a timeout.
        assert_eq!(
            host.sleep(i64::MAX).unwrap_err().failure,
            ModuleFailure::Timeout
        );
        // Cancel wakes a sleeping call.
        let other = Arc::clone(&host);
        let handle = std::thread::spawn(move || other.sleep(10_000));
        std::thread::sleep(Duration::from_millis(20));
        host.cancel();
        let result = handle.join().expect("thread joined");
        assert_eq!(result.unwrap_err().diagnostic.as_deref(), Some("CANCELLED"));
    }

    #[test]
    fn version_user_agent_uuid() {
        let host = test_host();
        assert_eq!(
            host.invoke(&serde_json::json!({"action": "version"}).to_string())
                .unwrap(),
            "\"16.0.0\""
        );
        assert_eq!(
            host.invoke(&serde_json::json!({"action": "userAgent"}).to_string())
                .unwrap(),
            "\"Arch/16.0.0\""
        );
        let uuid = host
            .invoke(&serde_json::json!({"action": "uuid"}).to_string())
            .unwrap();
        assert_eq!(uuid.len(), 38); // quoted UUID
    }
}
