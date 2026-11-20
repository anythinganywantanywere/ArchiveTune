//! Port of `ModuleRuntime` (`modules/ModuleRuntime.kt`).
//!
//! One QuickJS engine per loaded module (LRU, max 2), with the two
//! asset shims (`module-host.js`, `module-extension.js`) evaluated
//! first, then the decoded provider source wrapped in an IIFE that
//! binds `module`/`exports` and assigns `globalThis.__provider`.
//!
//! Event-loop model: the engine runs synchronously on the calling
//! thread; `__moduleFetch` and `__moduleDelay` return promises whose
//! resolve/reject functions live in JS globals (`__resolve_<id>` /
//! `__reject_<id>`); worker threads do the blocking fetch / sleep and
//! send the outcome over a channel; the pump loop resolves the
//! promises and runs `execute_pending_job()` until
//! `__moduleResult` is set or the call times out.
//!
//! `ModuleRuntime` is intentionally **not `Send`**: it owns QuickJS
//! engines, which are single-threaded. Use it from one thread (the
//! JS thread); only the fetch/delay worker threads run elsewhere.
//!
//! Deviations from Kotlin, documented:
//! - `__moduleAbort` records the id; the in-flight HTTP request is
//!   not cancelled, only its result is discarded (reqwest has no
//!   per-request abort wired here).
//! - A cleared timer's promise rejects when its worker wakes, not
//!   instantly (bounded by the timer delay and the call timeout).
//! - The call-result size cap `MAX_BODY_BYTES` is 1 MiB (the Kotlin
//!   constant's value was not recoverable from the reading; the
//!   storage cap is the same 1 MiB).
//! - `__moduleTimerCreate` is a no-op: the JS shim tracks active
//!   timers itself; only cancellations are recorded on the Rust side.

use crate::decoder;
use crate::error::{ModuleError, ModuleFailure, ModuleLoadStage, ModuleResult};
use crate::host::{HostProblem, ModuleExtensionHost};
use crate::http::{ModuleHttpClient, ModuleNetworkPermissions};
use crate::json::{opt_string, parse_json_value, quote};
use crate::manifest::ModuleManifest;
use crate::models::{ModuleStream, ModuleTrack};
use crate::storage::ModuleRuntimeStorage;
use rquickjs::{context::EvalOptions, Context, Ctx, Function, Runtime, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// QuickJS memory limit per engine (32 MiB).
pub const MEMORY_LIMIT_BYTES: usize = 32 * 1024 * 1024;
/// QuickJS max stack per engine (1 MiB).
pub const MAX_STACK_BYTES: usize = 1024 * 1024;
/// Eval/call timeout (15 s).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// `inspect()` timeout (5 s).
pub const INSPECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Authorization flow timeout (30 s).
pub const AUTHORIZE_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum cached engines (LRU).
pub const MAX_ENGINES: usize = 2;
/// Maximum call-result body (1 MiB).
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
/// Maximum tracks returned by `search()`.
pub const MAX_TRACKS: usize = 100;

const MODULE_HOST_JS: &str = include_str!("../assets/module-host.js");
const MODULE_EXTENSION_JS: &str = include_str!("../assets/module-extension.js");

/// An async outcome from a fetch/delay worker thread.
enum PendingOutcome {
    Fetch {
        id: String,
        result: ModuleResult<String>,
    },
    Delay {
        id: String,
        cancelled: bool,
    },
}

/// State shared between the JS-thread host functions and the worker
/// threads (all `Send + Sync`; no JS values cross the boundary).
struct EngineShared {
    tx: mpsc::Sender<PendingOutcome>,
    aborted_fetches: Arc<Mutex<HashSet<String>>>,
    cancelled_timers: Arc<Mutex<HashSet<String>>>,
    http: Arc<ModuleHttpClient>,
    permissions: Arc<Mutex<Option<ModuleNetworkPermissions>>>,
    namespace: String,
}

/// One loaded module's QuickJS engine.
///
/// The `Context` keeps its `Runtime` alive internally (it clones it
/// on creation), so no separate runtime field is needed here.
struct Engine {
    context: Context,
    host: Arc<ModuleExtensionHost>,
    source_hash: String,
    rx: mpsc::Receiver<PendingOutcome>,
    deadline: Arc<AtomicI64>,
    manifest: ModuleManifest,
    authentication: bool,
}

/// The validated manifest of a loaded module.
#[derive(Debug, Clone)]
pub struct InspectedManifest {
    pub manifest: ModuleManifest,
    pub authentication: bool,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// `ModuleRuntime` (`ModuleRuntime.kt`).
pub struct ModuleRuntime {
    app_version: String,
    http: Arc<ModuleHttpClient>,
    storage_root: Option<PathBuf>,
    engines: HashMap<String, Engine>,
    order: Vec<String>,
}

impl ModuleRuntime {
    /// Create a runtime. `storage_root` is the directory under which
    /// per-installation storage lives (`<root>/module-runtime/…`);
    /// `None` keeps all storage in memory.
    #[must_use]
    pub fn new(app_version: String, storage_root: Option<PathBuf>) -> Self {
        Self {
            app_version,
            http: Arc::new(ModuleHttpClient::new()),
            storage_root,
            engines: HashMap::new(),
            order: Vec::new(),
        }
    }

    /// `inspect(id, source)`: create an engine, extract the manifest,
    /// close it again. 5 s timeout.
    ///
    /// # Errors
    /// Any engine-creation or manifest-extraction failure.
    pub fn inspect(&self, id: &str, source: &str) -> ModuleResult<InspectedManifest> {
        let engine = create_engine(
            &self.app_version,
            id,
            id,
            source,
            self.storage_root.as_deref(),
            &self.http,
            INSPECT_TIMEOUT,
        )?;
        Ok(InspectedManifest {
            manifest: engine.manifest,
            authentication: engine.authentication,
        })
    }

    /// `load(id, source, installation)`: create (or reuse) the cached
    /// engine for a module and return its manifest. 15 s timeout for
    /// a new engine; the source hash decides reuse.
    ///
    /// # Errors
    /// Any engine-creation or manifest-extraction failure.
    pub fn load(
        &mut self,
        id: &str,
        source: &str,
        installation: &str,
    ) -> ModuleResult<InspectedManifest> {
        let hash = crate::json::sha256_hex(source.as_bytes());
        let cached = self
            .engines
            .get(id)
            .filter(|engine| engine.source_hash == hash)
            .map(|engine| (engine.manifest.clone(), engine.authentication));
        if let Some((manifest, authentication)) = cached {
            self.touch(id);
            return Ok(InspectedManifest {
                manifest,
                authentication,
            });
        }
        let engine = create_engine(
            &self.app_version,
            id,
            installation,
            source,
            self.storage_root.as_deref(),
            &self.http,
            CALL_TIMEOUT,
        )?;
        let inspected = InspectedManifest {
            manifest: engine.manifest.clone(),
            authentication: engine.authentication,
        };
        self.engines.insert(id.to_string(), engine);
        self.touch(id);
        while self.order.len() > MAX_ENGINES {
            if let Some(oldest) = self.order.first().cloned() {
                self.close_engine(&oldest);
            } else {
                break;
            }
        }
        Ok(inspected)
    }

    /// `unload(id)`: close engines with key == id or starting `id:`.
    pub fn unload(&mut self, id: &str) {
        let keys: Vec<String> = self
            .engines
            .keys()
            .filter(|key| *key == id || key.starts_with(&format!("{id}:")))
            .cloned()
            .collect();
        for key in keys {
            self.close_engine(&key);
        }
    }

    /// `forget(id)`: unload + remove the installation's storage.
    pub fn forget(&mut self, id: &str) {
        self.unload(id);
        if let Some(root) = &self.storage_root {
            let storage = ModuleRuntimeStorage::new(root, id);
            let _ = storage.remove();
        }
    }

    /// `search(id, query, settings)`: `searchTracks(query, 10,
    /// context)` and normalize the tracks.
    ///
    /// # Errors
    /// Engine or provider failures; an empty result with a recorded
    /// host problem reports that problem.
    pub fn search(
        &mut self,
        id: &str,
        query: &str,
        settings: &serde_json::Value,
    ) -> ModuleResult<Vec<ModuleTrack>> {
        let context = build_context(settings, None);
        let result = self.call_js(
            id,
            "searchTracks",
            &[
                format!(
                    "JSON.parse({})",
                    quote(&serde_json::to_string(&query).unwrap_or_default())
                ),
                "10".to_string(),
                format!("JSON.parse({})", quote(&context.to_string())),
            ],
            CALL_TIMEOUT,
        )?;
        let values: Vec<serde_json::Value> = match &result {
            serde_json::Value::Array(items) => items.clone(),
            serde_json::Value::Object(map) => map
                .get("tracks")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut tracks: Vec<ModuleTrack> = values
            .iter()
            .filter_map(normalize_track)
            .take(MAX_TRACKS)
            .collect();
        if tracks.is_empty() {
            if let Some((failure, diagnostic)) = self.host_problem(id) {
                return Err(ModuleError::full(
                    failure,
                    ModuleLoadStage::Provider,
                    &diagnostic,
                ));
            }
        }
        tracks.dedup_by(|a, b| a.id == b.id);
        Ok(tracks)
    }

    /// `stream(id, track, settings)`: `getTrackStreamUrl(trackId,
    /// quality, context)` and normalize the stream.
    ///
    /// # Errors
    /// Engine, provider, or stream-validation failures.
    pub fn stream(
        &mut self,
        id: &str,
        track: &ModuleTrack,
        settings: &serde_json::Value,
    ) -> ModuleResult<ModuleStream> {
        let quality = settings
            .get("quality")
            .map(|value| match value {
                serde_json::Value::String(text) => {
                    parse_json_value(text).unwrap_or(serde_json::Value::Null)
                }
                other => other.clone(),
            })
            .unwrap_or(serde_json::Value::Null);
        let quality_expr = if quality.is_null() {
            "undefined".to_string()
        } else {
            format!("JSON.parse({})", quote(&quality.to_string()))
        };
        let context = build_context(settings, Some(track));
        let result = self.call_js(
            id,
            "getTrackStreamUrl",
            &[
                format!(
                    "JSON.parse({})",
                    quote(&serde_json::to_string(&track.id).unwrap_or_default())
                ),
                quality_expr,
                format!("JSON.parse({})", quote(&context.to_string())),
            ],
            CALL_TIMEOUT,
        )?;
        let (value, domains) = {
            let engine = self
                .engines
                .get(id)
                .ok_or_else(|| ModuleError::new(ModuleFailure::Execution))?;
            (result.clone(), engine.host.network_domains())
        };
        normalize_stream(&value, track, domains)
    }

    /// `authorize(id)`: the signed session's `begin()` — the
    /// authorization URL, or `None` when already authorized or no
    /// session is configured. 30 s timeout.
    ///
    /// # Errors
    /// The session's `begin()` errors.
    pub fn authorize(&mut self, id: &str) -> ModuleResult<Option<String>> {
        let Some(engine) = self.engines.get(id) else {
            return Ok(None);
        };
        engine.host.authorize()
    }

    /// `completeAuthorization(id, callback)`: validate the stored
    /// authorization state, then exchange the callback grant.
    ///
    /// # Errors
    /// Malformed or expired callbacks; the session's `complete()`
    /// errors.
    pub fn complete_authorization(&mut self, id: &str, callback: &str) -> ModuleResult<bool> {
        let Some(engine) = self.engines.get(id) else {
            return Ok(false);
        };
        engine.host.complete_authorization(callback)
    }

    /// `checkAuthorization(id)`: whether the signed session is usable.
    #[must_use]
    pub fn check_authorization(&self, id: &str) -> bool {
        self.engines
            .get(id)
            .is_some_and(|engine| engine.host.check_authorization())
    }

    fn host_problem(&self, id: &str) -> Option<HostProblem> {
        self.engines
            .get(id)
            .and_then(|engine| engine.host.problem())
    }

    fn touch(&mut self, id: &str) {
        self.order.retain(|key| key != id);
        self.order.push(id.to_string());
    }

    fn close_engine(&mut self, id: &str) {
        self.engines.remove(id);
        self.order.retain(|key| key != id);
    }

    /// Evaluate the async-IIFE call wrapper for `fn_name` with the
    /// pre-rendered JS argument expressions, pump until
    /// `__moduleResult` is set, and parse the envelope. Any failure
    /// closes the engine.
    fn call_js(
        &mut self,
        id: &str,
        fn_name: &str,
        arg_exprs: &[String],
        timeout: Duration,
    ) -> ModuleResult<serde_json::Value> {
        if !self.engines.contains_key(id) {
            return Err(ModuleError::with_stage(
                ModuleFailure::Execution,
                ModuleLoadStage::Provider,
            ));
        }
        let wrapper = call_wrapper(fn_name, arg_exprs);
        let eval_failed = {
            let engine = self
                .engines
                .get_mut(id)
                .ok_or_else(|| ModuleError::new(ModuleFailure::Execution))?;
            engine.set_deadline(timeout);
            engine
                .context
                .with(|ctx| ctx.eval_with_options::<(), _>(wrapper, eval_options("module-call.js")))
                .is_err()
        };
        if eval_failed {
            self.close_engine(id);
            return Err(ModuleError::with_stage(
                ModuleFailure::Execution,
                ModuleLoadStage::Provider,
            ));
        }
        let pumped = {
            let engine = self
                .engines
                .get_mut(id)
                .ok_or_else(|| ModuleError::new(ModuleFailure::Execution))?;
            engine.pump(timeout)
        };
        let result_text = match pumped {
            Ok(text) => text,
            Err(error) => {
                self.close_engine(id);
                return Err(error);
            }
        };
        {
            let engine = self
                .engines
                .get_mut(id)
                .ok_or_else(|| ModuleError::new(ModuleFailure::Execution))?;
            engine.context.with(|ctx| {
                let _ = ctx.eval::<(), _>("globalThis.__moduleClearTimers();");
            });
        }
        // The problem is read after the pump: host failures during the
        // call are recorded by `__moduleExtensionCall` while pumping.
        parse_call_result(&result_text, self.host_problem(id))
    }
}

impl Engine {
    fn set_deadline(&self, timeout: Duration) {
        self.deadline.store(
            now_ms() + i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX),
            Ordering::SeqCst,
        );
    }

    /// Pump the event loop until `__moduleResult` is set or the
    /// deadline passes.
    fn pump(&mut self, timeout: Duration) -> ModuleResult<String> {
        let deadline = Instant::now() + timeout;
        self.set_deadline(timeout);
        loop {
            while let Ok(outcome) = self.rx.try_recv() {
                self.apply_outcome(outcome);
            }
            self.context.with(|ctx| while ctx.execute_pending_job() {});
            let result = self.context.with(|ctx| {
                ctx.globals()
                    .get::<_, Option<String>>("__moduleResult")
                    .unwrap_or(None)
            });
            if let Some(result) = result {
                self.context.with(|ctx| {
                    let _ = ctx.globals().set("__moduleResult", ());
                });
                return Ok(result);
            }
            if Instant::now() >= deadline {
                return Err(ModuleError::new(ModuleFailure::Timeout));
            }
            match self.rx.recv_timeout(Duration::from_millis(1)) {
                Ok(outcome) => self.apply_outcome(outcome),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// Resolve or reject the pending promise for one worker outcome.
    fn apply_outcome(&self, outcome: PendingOutcome) {
        self.context.with(|ctx| {
            let globals = ctx.globals();
            match outcome {
                PendingOutcome::Fetch { id, result } => {
                    match result {
                        Ok(text) => {
                            if let Ok(resolve) =
                                globals.get::<_, Function>(format!("__resolve_{id}"))
                            {
                                let _ = resolve.call::<_, ()>((text,));
                            }
                        }
                        Err(error) => {
                            if let Ok(reject) = globals.get::<_, Function>(format!("__reject_{id}"))
                            {
                                let message = format!(
                                    "{}: {}",
                                    error.failure.as_str(),
                                    error.diagnostic.clone().unwrap_or_default()
                                );
                                if let Ok(value) =
                                    ctx.eval::<Value, _>(format!("new Error({})", quote(&message)))
                                {
                                    let _ = reject.call::<_, ()>((value,));
                                }
                            }
                        }
                    }
                    let _ = globals.remove(format!("__resolve_{id}"));
                    let _ = globals.remove(format!("__reject_{id}"));
                }
                PendingOutcome::Delay { id, cancelled } => {
                    if cancelled {
                        if let Ok(reject) = globals.get::<_, Function>(format!("__reject_{id}")) {
                            if let Ok(value) =
                                ctx.eval::<Value, _>("new Error(\"Cancelled\")".to_string())
                            {
                                let _ = reject.call::<_, ()>((value,));
                            }
                        }
                    } else if let Ok(resolve) =
                        globals.get::<_, Function>(format!("__resolve_{id}"))
                    {
                        let _ = resolve.call::<_, ()>(((),));
                    }
                    let _ = globals.remove(format!("__resolve_{id}"));
                    let _ = globals.remove(format!("__reject_{id}"));
                }
            }
        });
    }
}

/// Create one engine: host functions, the two asset shims, the
/// decoded provider source, and the manifest extraction.
#[allow(clippy::too_many_lines)]
fn create_engine(
    app_version: &str,
    module_id: &str,
    installation: &str,
    source: &str,
    storage_root: Option<&Path>,
    http: &Arc<ModuleHttpClient>,
    timeout: Duration,
) -> ModuleResult<Engine> {
    let storage = Arc::new(match storage_root {
        Some(root) => ModuleRuntimeStorage::new(root, installation),
        None => ModuleRuntimeStorage::memory(),
    });
    let host = Arc::new(ModuleExtensionHost::new(
        app_version.to_string(),
        module_id.to_string(),
        Arc::clone(http),
        Some(Arc::clone(&storage)),
    ));
    let deadline = Arc::new(AtomicI64::new(
        now_ms() + i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX),
    ));
    let deadline_for_handler = Arc::clone(&deadline);
    let runtime = Runtime::new()
        .map_err(|_| ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Engine))?;
    runtime.set_memory_limit(MEMORY_LIMIT_BYTES);
    runtime.set_max_stack_size(MAX_STACK_BYTES);
    runtime.set_interrupt_handler(Some(Box::new(move || {
        now_ms() > deadline_for_handler.load(Ordering::SeqCst)
    })));
    let context = Context::full(&runtime)
        .map_err(|_| ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Engine))?;
    let (tx, rx) = mpsc::channel::<PendingOutcome>();
    let shared = Arc::new(EngineShared {
        tx,
        aborted_fetches: Arc::new(Mutex::new(HashSet::new())),
        cancelled_timers: Arc::new(Mutex::new(HashSet::new())),
        http: Arc::clone(http),
        permissions: host.permissions_handle(),
        namespace: module_id.to_string(),
    });
    let decoded = decoder::decode(source)?;
    let manifest_text = context.with(|ctx| {
        register_host_functions(&ctx, &host, &shared)?;
        eval_named(&ctx, MODULE_HOST_JS, "module-host.js")?;
        eval_named(&ctx, MODULE_EXTENSION_JS, "module-extension.js")?;
        eval_named(&ctx, ASYNC_WRAPPER_JS, "module-host.js")?;
        // `export default` → `return `, then the IIFE that binds
        // `module`/`exports` and assigns `globalThis.__provider`.
        let mut body = decoded.trim_start().to_string();
        if body.starts_with("export default") {
            body = body.replacen("export default", "return ", 1);
        }
        let wrapped = format!(
            "globalThis.__provider = (function() {{ const module = {{exports:{{}}}}; const exports = module.exports; {body} return module.exports; }})();"
        );
        eval_named(&ctx, &wrapped, "module-provider.js")?;
        let manifest: String = ctx.eval_with_options(
            MANIFEST_SNIPPET,
            eval_options("module-call.js"),
        )?;
        Ok::<String, rquickjs::Error>(manifest)
    });
    let manifest_text = manifest_text
        .map_err(|_| ModuleError::with_stage(ModuleFailure::Execution, ModuleLoadStage::Engine))?;
    let mut extracted: serde_json::Value = serde_json::from_str(&manifest_text)
        .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
    let authentication = host.authentication();
    crate::json::set_field(
        &mut extracted,
        "authentication",
        serde_json::Value::Bool(authentication),
    );
    let manifest = {
        let root = serde_json::json!({
            "format": "archivetune.module",
            "formatVersion": 1,
            "apiVersion": 1,
            "entry": "provider.js",
            "module": extracted,
        });
        ModuleManifest::parse(&root.to_string()).map_err(|_| {
            ModuleError::with_stage(ModuleFailure::InvalidDocument, ModuleLoadStage::Manifest)
        })?
    };
    Ok(Engine {
        context,
        host,
        source_hash: crate::json::sha256_hex(source.as_bytes()),
        rx,
        deadline,
        manifest,
        authentication,
    })
}

fn eval_options(filename: &str) -> EvalOptions {
    let mut options = EvalOptions::default();
    options.global = true;
    options.filename = Some(filename.to_string());
    options
}

fn eval_named(ctx: &Ctx<'_>, source: &str, filename: &str) -> rquickjs::Result<()> {
    ctx.eval_with_options::<(), _>(source.to_string(), eval_options(filename))
}

/// The manifest extraction snippet: reads `__provider` into JSON.
const MANIFEST_SNIPPET: &str = r#"JSON.stringify({
  id: globalThis.__provider.id,
  name: globalThis.__provider.name,
  version: globalThis.__provider.version,
  author: globalThis.__provider.author,
  description: globalThis.__provider.description,
  displayName: globalThis.__provider.displayName,
  homepage: globalThis.__provider.homepage,
  repository: globalThis.__provider.repository,
  license: globalThis.__provider.license,
  type: globalThis.__provider.type,
  minAppVersion: globalThis.__provider.minAppVersion,
  requiredRuntimeFeatures: globalThis.__provider.requiredRuntimeFeatures,
  iconBase64: globalThis.__provider.iconBase64,
  authentication: globalThis.__provider.authentication,
  labels: [...(globalThis.__provider.labels || []), ...(globalThis.__provider.tags || [])],
  settings: globalThis.__provider.settings || {},
  capabilities: ["searchTracks","getTrackStreamUrl","getAlbum","getArtist","getPlaylist"].filter((name) => typeof globalThis.__provider[name] === "function")
})"#;

/// Register the `__module*` host functions on the engine's globals.
fn register_host_functions(
    ctx: &Ctx<'_>,
    host: &Arc<ModuleExtensionHost>,
    shared: &Arc<EngineShared>,
) -> rquickjs::Result<()> {
    // __moduleExtensionCall (sync).
    {
        let host = Arc::clone(host);
        let call = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'_>, input: String| -> rquickjs::Result<String> {
                match host.invoke(&input) {
                    Ok(result) => Ok(result),
                    Err(error) => {
                        let message = format!(
                            "{}: {}",
                            error.failure.as_str(),
                            error.diagnostic.clone().unwrap_or_default()
                        );
                        let value: Value = ctx.eval(format!("new Error({})", quote(&message)))?;
                        Err(ctx.throw(value))
                    }
                }
            },
        )?;
        ctx.globals().set("__moduleExtensionCall", call)?;
    }
    // __moduleUrl (sync).
    {
        let url_fn = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'_>, value: String, base: Option<String>| -> rquickjs::Result<String> {
                match url_parts(&value, base.as_deref()) {
                    Ok(parts) => Ok(serde_json::to_string(&parts).unwrap_or_default()),
                    Err(()) => {
                        let value: Value =
                            ctx.eval("new TypeError(\"Invalid URL\")".to_string())?;
                        Err(ctx.throw(value))
                    }
                }
            },
        )?;
        ctx.globals().set("__moduleUrl", url_fn)?;
    }
    // __moduleTimerCreate (sync, no-op: the JS shim tracks timers).
    {
        let timer_create = Function::new(ctx.clone(), move |_id: String| {})?;
        ctx.globals().set("__moduleTimerCreate", timer_create)?;
    }
    // __moduleClearTimer (sync).
    {
        let shared = Arc::clone(shared);
        let clear = Function::new(ctx.clone(), move |id: String| {
            if let Ok(mut cancelled) = shared.cancelled_timers.lock() {
                cancelled.insert(id);
            }
        })?;
        ctx.globals().set("__moduleClearTimer", clear)?;
    }
    // __moduleAbort (sync).
    {
        let shared = Arc::clone(shared);
        let abort = Function::new(ctx.clone(), move |id: String| {
            if let Ok(mut aborted) = shared.aborted_fetches.lock() {
                aborted.insert(id);
            }
        })?;
        ctx.globals().set("__moduleAbort", abort)?;
    }
    // __moduleDelayRust (async worker spawn; the JS wrapper in
    // `ASYNC_WRAPPER_JS` builds the promise).
    {
        let shared = Arc::clone(shared);
        let delay = Function::new(ctx.clone(), move |ctx: Ctx<'_>, input: String| {
            module_delay(ctx, &shared, input)
        })?;
        ctx.globals().set("__moduleDelayRust", delay)?;
    }
    // __moduleFetchRust (async worker spawn; the JS wrapper in
    // `ASYNC_WRAPPER_JS` builds the promise).
    {
        let shared = Arc::clone(shared);
        let fetch = Function::new(ctx.clone(), move |ctx: Ctx<'_>, input: String| {
            module_fetch(ctx, &shared, input)
        })?;
        ctx.globals().set("__moduleFetchRust", fetch)?;
    }
    Ok(())
}

/// JS wrapper that turns the Rust worker-spawn functions
/// (`__moduleFetchRust` / `__moduleDelayRust`, which return nothing)
/// into the promise-returning `__moduleFetch` / `__moduleDelay` the
/// host shims await. The promise is created in JS so no Rust host
/// function has to return a lifetime-bound JS value.
const ASYNC_WRAPPER_JS: &str = r#"(function() {
  const rustFetch = globalThis.__moduleFetchRust;
  globalThis.__moduleFetch = function(input) {
    const id = JSON.parse(input).id;
    const promise = new Promise((resolve, reject) => {
      globalThis["__resolve_" + id] = resolve;
      globalThis["__reject_" + id] = reject;
    });
    try { rustFetch(input); } catch (e) {
      delete globalThis["__resolve_" + id];
      delete globalThis["__reject_" + id];
      throw e;
    }
    return promise;
  };
  const rustDelay = globalThis.__moduleDelayRust;
  globalThis.__moduleDelay = function(input) {
    const id = JSON.parse(input).id;
    const promise = new Promise((resolve, reject) => {
      globalThis["__resolve_" + id] = resolve;
      globalThis["__reject_" + id] = reject;
    });
    try { rustDelay(input); } catch (e) {
      delete globalThis["__resolve_" + id];
      delete globalThis["__reject_" + id];
      throw e;
    }
    return promise;
  };
})();"#;

/// `__moduleDelayRust(input)`: validate and spawn the sleep worker.
fn module_delay(ctx: Ctx<'_>, shared: &Arc<EngineShared>, input: String) -> rquickjs::Result<()> {
    let request: serde_json::Value =
        serde_json::from_str(&input).map_err(|_| js_error(&ctx, "Invalid timer"))?;
    let id = opt_string(&request, "id");
    if !valid_async_id(&id) {
        return Err(js_error(&ctx, "Invalid timer"));
    }
    let millis = crate::json::opt_long(&request, "millis", 0);
    let millis = u64::try_from(millis).unwrap_or(0);
    let tx = shared.tx.clone();
    let cancelled = Arc::clone(&shared.cancelled_timers);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(millis));
        let was_cancelled = cancelled
            .lock()
            .map(|set| set.contains(&id))
            .unwrap_or(false);
        let _ = tx.send(PendingOutcome::Delay {
            id,
            cancelled: was_cancelled,
        });
    });
    Ok(())
}

/// `__moduleFetchRust(input)`: validate and spawn the blocking fetch
/// worker.
fn module_fetch(ctx: Ctx<'_>, shared: &Arc<EngineShared>, input: String) -> rquickjs::Result<()> {
    let parsed: serde_json::Value =
        serde_json::from_str(&input).map_err(|_| js_error(&ctx, "Invalid request"))?;
    let id = opt_string(&parsed, "id");
    if !valid_async_id(&id) {
        return Err(js_error(&ctx, "Invalid request"));
    }
    let tx = shared.tx.clone();
    let http = Arc::clone(&shared.http);
    let permissions = Arc::clone(&shared.permissions);
    let namespace = shared.namespace.clone();
    let aborted = Arc::clone(&shared.aborted_fetches);
    std::thread::spawn(move || {
        let perms = permissions
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or(None);
        let result = http.fetch(&input, "", &namespace, perms.as_ref(), &mut |_| {});
        let was_aborted = aborted.lock().map(|set| set.contains(&id)).unwrap_or(false);
        let result = if was_aborted {
            Err(ModuleError::full(
                ModuleFailure::Execution,
                ModuleLoadStage::Provider,
                "ABORTED",
            ))
        } else {
            result
        };
        let _ = tx.send(PendingOutcome::Fetch { id, result });
    });
    Ok(())
}

/// Throw a JS `Error` with the given message.
fn js_error(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    ctx.eval::<Value, _>(format!("new Error({})", quote(message)))
        .map_or_else(|error| error, |value| ctx.throw(value))
}

/// Async ids (fetch request ids, timer ids) are embedded in JS
/// source; only safe characters are allowed.
fn valid_async_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `__moduleUrl(value, base)`: URL parts for the JS `URL` class.
fn url_parts(value: &str, base: Option<&str>) -> Result<serde_json::Value, ()> {
    let url = match base {
        Some(base) => url::Url::parse(base)
            .and_then(|parsed| parsed.join(value))
            .map_err(|_| ())?,
        None => url::Url::parse(value).map_err(|_| ())?,
    };
    let host = url.host_str().unwrap_or("");
    let origin = match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    };
    let host_with_port = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    Ok(serde_json::json!({
        "origin": origin,
        "protocol": format!("{}:", url.scheme()),
        "hostname": host,
        "host": host_with_port,
        "pathname": url.path(),
        "search": url.query().map(|q| format!("?{q}")).unwrap_or_default(),
        "hash": url.fragment().map(|f| format!("#{f}")).unwrap_or_default(),
    }))
}

/// The async-IIFE call wrapper: awaits `__provider[fn](...args)` and
/// JSON-stringifies the result or the error envelope into
/// `globalThis.__moduleResult`.
fn call_wrapper(fn_name: &str, arg_exprs: &[String]) -> String {
    format!(
        r#"(async () => {{
  try {{
    const value = await globalThis.__provider[{fn}]({args});
    globalThis.__moduleResult = JSON.stringify({{ ok: true, value }});
  }} catch (e) {{
    const names = ["Error","EvalError","RangeError","ReferenceError","SyntaxError","TypeError","URIError","AggregateError","AbortError"];
    const name = (e && names.includes(e.name)) ? e.name : "Error";
    const code = (e && (e.code === "RESOLUTION_TIMEOUT" || e.code === "VERIFY_REQUIRED")) ? e.code : null;
    let frame = null;
    const stack = (e && e.stack) ? String(e.stack) : "";
    const match = stack.match(/module-(host|provider|call)\.js:\d+(?::\d+)?/);
    if (match) frame = match[0];
    const message = (e && e.message) ? String(e.message) : String(e);
    globalThis.__moduleResult = JSON.stringify({{ failed: true, name, code, frame, message }});
  }}
}})();"#,
        fn = quote(fn_name),
        args = arg_exprs.join(", ")
    )
}

/// Parse a `__moduleResult` envelope into a value or a `ModuleError`.
fn parse_call_result(text: &str, problem: Option<HostProblem>) -> ModuleResult<serde_json::Value> {
    let invalid_result = || {
        ModuleError::full(
            ModuleFailure::Execution,
            ModuleLoadStage::Provider,
            "INVALID_RESULT",
        )
    };
    if text.is_empty() || text.len() > MAX_BODY_BYTES {
        return Err(invalid_result());
    }
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| invalid_result())?;
    if value
        .get("failed")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        let name = opt_string(&value, "name");
        let code = value.get("code").and_then(|v| v.as_str()).unwrap_or("");
        let frame = value.get("frame").and_then(|v| v.as_str()).unwrap_or("");
        let message = opt_string(&value, "message");
        let diagnostic = if !code.is_empty() {
            code.to_string()
        } else if !frame.is_empty() {
            frame.to_string()
        } else {
            message
        };
        return match code {
            "RESOLUTION_TIMEOUT" => Err(ModuleError::full(
                ModuleFailure::Timeout,
                ModuleLoadStage::Provider,
                "RESOLUTION_TIMEOUT",
            )),
            "VERIFY_REQUIRED" => Err(ModuleError::full(
                ModuleFailure::InvalidConfiguration,
                ModuleLoadStage::Provider,
                "VERIFY_REQUIRED",
            )),
            _ => {
                if (name == "Error" || name == "AbortError") && problem.is_some() {
                    let (failure, diagnostic) =
                        problem.unwrap_or_else(|| (ModuleFailure::Execution, diagnostic.clone()));
                    Err(ModuleError::full(
                        failure,
                        ModuleLoadStage::Provider,
                        &diagnostic,
                    ))
                } else {
                    Err(ModuleError::full(
                        ModuleFailure::Execution,
                        ModuleLoadStage::Provider,
                        &diagnostic,
                    ))
                }
            }
        };
    }
    if value
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(value
            .get("value")
            .cloned()
            .unwrap_or(serde_json::Value::Null));
    }
    Err(invalid_result())
}

/// `context(settings, track)` (`ModuleRuntime.kt`).
fn build_context(settings: &serde_json::Value, track: Option<&ModuleTrack>) -> serde_json::Value {
    let mut settings_object = serde_json::Map::new();
    if let Some(object) = settings.as_object() {
        for (key, value) in object {
            let parsed = match value {
                serde_json::Value::String(text) => {
                    parse_json_value(text).unwrap_or(serde_json::Value::Null)
                }
                other => other.clone(),
            };
            settings_object.insert(key.clone(), serde_json::json!({"value": parsed}));
        }
    }
    let mut context = serde_json::json!({"settings": settings_object});
    if let Some(track) = track {
        let mut track_object = serde_json::Map::new();
        track_object.insert(
            "id".to_string(),
            serde_json::Value::String(track.id.clone()),
        );
        track_object.insert(
            "title".to_string(),
            serde_json::Value::String(track.title.clone()),
        );
        track_object.insert(
            "artist".to_string(),
            serde_json::Value::String(track.artists.join(", ")),
        );
        track_object.insert(
            "artists".to_string(),
            serde_json::Value::Array(
                track
                    .artists
                    .iter()
                    .map(|artist| serde_json::Value::String(artist.clone()))
                    .collect(),
            ),
        );
        if let Some(album) = &track.album {
            track_object.insert(
                "album".to_string(),
                serde_json::Value::String(album.clone()),
            );
        }
        if let Some(duration) = track.duration_seconds {
            track_object.insert("duration".to_string(), serde_json::Value::from(duration));
        }
        if let Some(explicit) = track.explicit {
            track_object.insert("explicit".to_string(), serde_json::Value::Bool(explicit));
        }
        if let Some(isrc) = &track.isrc {
            track_object.insert("isrc".to_string(), serde_json::Value::String(isrc.clone()));
        }
        crate::json::set_field(
            &mut context,
            "track",
            serde_json::Value::Object(track_object),
        );
    }
    context
}

/// Normalize one search-result item; `None` drops it.
fn normalize_track(item: &serde_json::Value) -> Option<ModuleTrack> {
    let id = item
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())?
        .to_string();
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .or_else(|| item.get("name").and_then(|v| v.as_str()))
        .filter(|s| !s.trim().is_empty())?
        .to_string();
    let artists = match item.get("artists") {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|value| match value {
                serde_json::Value::String(text) => {
                    if text.is_empty() {
                        None
                    } else {
                        Some(text.clone())
                    }
                }
                serde_json::Value::Object(_) => {
                    let name = opt_string(value, "name");
                    if name.is_empty() {
                        None
                    } else {
                        Some(name)
                    }
                }
                _ => None,
            })
            .collect(),
        _ => item
            .get("artist")
            .and_then(|v| v.as_str())
            .map(|artist| vec![artist.to_string()])
            .unwrap_or_default(),
    };
    let album = match item.get("album") {
        Some(serde_json::Value::Object(_)) => item.get("album").and_then(|album| {
            album
                .get("title")
                .and_then(|v| v.as_str())
                .or_else(|| album.get("name").and_then(|v| v.as_str()))
                .map(str::to_string)
        }),
        Some(serde_json::Value::String(text)) => Some(text.clone()),
        _ => None,
    };
    let duration_seconds = match item.get("durationMs").and_then(|v| v.as_f64()) {
        Some(millis) => Some(millis / 1000.0).filter(|seconds| *seconds > 0.0),
        None => item
            .get("duration")
            .and_then(|v| v.as_f64())
            .filter(|seconds| *seconds > 0.0),
    };
    let explicit = item.get("explicit").and_then(serde_json::Value::as_bool);
    let isrc = item
        .get("isrc")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let extra = item
        .as_object()
        .map(|object| {
            object
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    Some(ModuleTrack {
        id,
        title,
        artists,
        album,
        duration_seconds,
        explicit,
        isrc,
        extra,
    })
}

/// Normalize a `getTrackStreamUrl` result into a `ModuleStream`.
fn normalize_stream(
    value: &serde_json::Value,
    track: &ModuleTrack,
    allowed_domains: Option<Vec<String>>,
) -> ModuleResult<ModuleStream> {
    let stream_url = value
        .get("streamUrl")
        .and_then(|v| v.as_str())
        .or_else(|| value.get("url").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    let stream_url = ModuleHttpClient::web_url(&stream_url)?;
    if let Some(domains) = &allowed_domains {
        ModuleNetworkPermissions::new(domains.clone()).require_allowed(&stream_url)?;
    }
    let mut headers = merge_headers(&[
        track.extra.get("headers").cloned().unwrap_or_default(),
        value.get("streamHeaders").cloned().unwrap_or_default(),
        value.get("requestHeaders").cloned().unwrap_or_default(),
        value.get("headers").cloned().unwrap_or_default(),
    ]);
    if !headers
        .keys()
        .any(|key| key.eq_ignore_ascii_case("user-agent"))
    {
        let user_agent = value
            .get("userAgent")
            .and_then(|v| v.as_str())
            .or_else(|| track.extra.get("userAgent").and_then(|v| v.as_str()));
        if let Some(user_agent) = user_agent {
            headers.insert("User-Agent".to_string(), user_agent.to_string());
        }
    }
    let mime_type = value
        .get("mimeType")
        .and_then(|v| v.as_str())
        .or_else(|| track.extra.get("mimeType").and_then(|v| v.as_str()))
        .map(str::to_string)
        .unwrap_or_else(|| {
            let stream_type = value
                .get("streamType")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match stream_type {
                "hls" => "application/x-mpegURL".to_string(),
                "dash" => "application/dash+xml".to_string(),
                _ => mime_from_extension(&stream_url).to_string(),
            }
        });
    let lifetime = value
        .get("expiresInSeconds")
        .and_then(|v| v.as_i64())
        .or_else(|| value.get("expiresIn").and_then(|v| v.as_i64()))
        .unwrap_or(300)
        .clamp(1, 86_400);
    let expiry = {
        let at = value
            .get("expiresAtMs")
            .and_then(|v| v.as_i64())
            .or_else(|| value.get("expiresAt").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        if at <= 0 {
            now_ms() + lifetime * 1000
        } else if at < 10_000_000_000 {
            at * 1000
        } else {
            at
        }
    };
    if expiry <= now_ms() {
        return Err(ModuleError::new(ModuleFailure::Execution));
    }
    let inline_manifest = value
        .get("inlineManifest")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if let Some(manifest) = &inline_manifest {
        if manifest.len() > MAX_BODY_BYTES
            || !(mime_type == "application/dash+xml" || mime_type == "application/x-mpegURL")
        {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        }
        if mime_type == "application/dash+xml" {
            let re = regex::Regex::new(r"(?i)<(?:[A-Za-z0-9_-]+:)?ContentProtection\b")
                .unwrap_or_else(|_| unreachable!());
            if re.is_match(manifest) {
                return Err(ModuleError::full(
                    ModuleFailure::Unsupported,
                    ModuleLoadStage::Provider,
                    "PROTECTED_MANIFEST",
                ));
            }
        }
    }
    let codecs = value
        .get("codecs")
        .and_then(|v| v.as_str())
        .or_else(|| value.get("codec").and_then(|v| v.as_str()))
        .or_else(|| track.extra.get("codecs").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    let bitrate = track
        .extra
        .get("bitrate")
        .and_then(|v| v.as_i64())
        .or_else(|| value.get("bitrate").and_then(|v| v.as_i64()))
        .unwrap_or(0);
    let sample_rate = track
        .extra
        .get("sampleRate")
        .and_then(|v| v.as_f64())
        .or_else(|| value.get("sampleRate").and_then(|v| v.as_f64()))
        .and_then(|rate| {
            if rate.is_finite() && rate > 0.0 {
                let rate = if rate < 1000.0 { rate * 1000.0 } else { rate };
                Some(rate as i64)
            } else {
                None
            }
        });
    let content_length = value
        .get("contentLength")
        .and_then(|v| v.as_i64())
        .or_else(|| track.extra.get("contentLength").and_then(|v| v.as_i64()))
        .unwrap_or(0);
    let variant = value
        .get("variant")
        .and_then(|v| v.as_str())
        .or_else(|| value.get("audioQuality").and_then(|v| v.as_str()))
        .or_else(|| track.extra.get("audioQuality").and_then(|v| v.as_str()))
        .or_else(|| track.extra.get("formatId").and_then(|v| v.as_str()))
        .or_else(|| track.extra.get("format").and_then(|v| v.as_str()))
        .unwrap_or(&mime_type)
        .to_string();
    let upstream_provider = value
        .get("provider")
        .and_then(|v| v.as_str())
        .or_else(|| track.extra.get("provider").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    let upstream_id = track
        .extra
        .get("sourceId")
        .and_then(|v| v.as_str())
        .or_else(|| track.extra.get("id").and_then(|v| v.as_str()))
        .unwrap_or(&track.id)
        .to_string();
    Ok(ModuleStream {
        url: stream_url,
        headers,
        mime_type,
        codecs,
        bitrate,
        sample_rate,
        content_length,
        expires_at_ms: expiry,
        variant,
        upstream_provider,
        upstream_id,
        inline_manifest,
        allowed_domains: allowed_domains.unwrap_or_default(),
    })
}

/// Merge header objects case-insensitively, later sources winning.
fn merge_headers(sources: &[serde_json::Value]) -> HashMap<String, String> {
    let mut merged: HashMap<String, String> = HashMap::new();
    for source in sources {
        if let Some(object) = source.as_object() {
            for (key, value) in object {
                let Some(text) = value.as_str() else {
                    continue;
                };
                let lower = key.to_lowercase();
                merged.retain(|existing, _| existing.to_lowercase() != lower);
                merged.insert(key.clone(), text.to_string());
            }
        }
    }
    merged
}

/// MIME type from a stream URL's extension.
fn mime_from_extension(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let extension = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match extension.as_str() {
        "m3u8" => "application/x-mpegURL",
        "mpd" => "application/dash+xml",
        "flac" => "audio/flac",
        "m4a" | "mp4" => "audio/mp4",
        "opus" | "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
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
    use crate::decoder;

    fn plain_provider_source() -> String {
        "module.exports = { id: \"demo.plain\", name: \"Demo\", version: \"1.0.0\", capabilities: [\"searchTracks\", \"getTrackStreamUrl\"], searchTracks: async (query, limit) => [{ id: \"t1\", title: \"Song One\", artists: [\"Artist A\"], durationMs: 180000 }], getTrackStreamUrl: async (id) => ({ streamUrl: \"https://cdn.example.com/audio.mp3\", mimeType: \"audio/mpeg\" }) };".to_string()
    }

    fn wrapped_source() -> String {
        // The package reader's wrapper around the plain provider.
        let metadata = serde_json::json!({
            "id": "demo.plain", "name": "Demo", "version": "1.0.0",
            "capabilities": ["searchTracks", "getTrackStreamUrl"],
        });
        crate::reader::read(
            &crate::reader::tests::build_arch_for_test(
                &serde_json::json!({
                    "format": "archivetune.module", "formatVersion": 1, "apiVersion": 1,
                    "entry": "provider.js",
                    "sha256": crate::json::sha256_hex(plain_provider_source().as_bytes()),
                    "module": metadata,
                }),
                plain_provider_source().as_bytes(),
            ),
            "16.0.0",
        )
        .unwrap()
    }

    #[test]
    fn inspect_plain_provider() {
        let runtime = ModuleRuntime::new("16.0.0".to_string(), None);
        let inspected = runtime.inspect("demo.plain", &wrapped_source()).unwrap();
        assert_eq!(inspected.manifest.module.id, "demo.plain");
        assert_eq!(inspected.manifest.module.name, "Demo");
        assert!(!inspected.authentication);
    }

    #[test]
    fn search_and_stream_plain_provider() {
        let mut runtime = ModuleRuntime::new("16.0.0".to_string(), None);
        runtime
            .load("demo.plain", &wrapped_source(), "demo.plain")
            .unwrap();
        let tracks = runtime
            .search("demo.plain", "song", &serde_json::json!({}))
            .unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "t1");
        assert_eq!(tracks[0].title, "Song One");
        assert_eq!(tracks[0].artists, vec!["Artist A"]);
        assert_eq!(tracks[0].duration_seconds, Some(180.0));
        let stream = runtime
            .stream("demo.plain", &tracks[0], &serde_json::json!({}))
            .unwrap();
        assert_eq!(stream.url, "https://cdn.example.com/audio.mp3");
        assert_eq!(stream.mime_type, "audio/mpeg");
        assert!(stream.expires_at_ms > now_ms());
    }

    #[test]
    fn export_default_provider_loads() {
        let source = decoder::decode(
            "export default { id: \"demo.ed\", name: \"ED\", version: \"1.0.0\", searchTracks: async () => [], getTrackStreamUrl: async () => ({}) };",
        )
        .unwrap();
        let runtime = ModuleRuntime::new("16.0.0".to_string(), None);
        let inspected = runtime.inspect("demo.ed", &source).unwrap();
        assert_eq!(inspected.manifest.module.id, "demo.ed");
    }

    #[test]
    fn throwing_provider_is_execution() {
        let source = "module.exports = { id: \"demo.bad\", name: \"Bad\", version: \"1.0.0\", searchTracks: async () => { throw new Error(\"boom\"); }, getTrackStreamUrl: async () => ({}) };".to_string();
        let mut runtime = ModuleRuntime::new("16.0.0".to_string(), None);
        runtime.load("demo.bad", &source, "demo.bad").unwrap();
        let error = runtime
            .search("demo.bad", "x", &serde_json::json!({}))
            .unwrap_err();
        assert_eq!(error.failure, ModuleFailure::Execution);
    }

    #[test]
    fn set_timeout_provider_resolves() {
        let source = "module.exports = { id: \"demo.timer\", name: \"Timer\", version: \"1.0.0\", searchTracks: async () => { await new Promise((resolve) => setTimeout(resolve, 50)); return [{ id: \"t1\", title: \"Timed\" }]; }, getTrackStreamUrl: async () => ({}) };".to_string();
        let mut runtime = ModuleRuntime::new("16.0.0".to_string(), None);
        runtime.load("demo.timer", &source, "demo.timer").unwrap();
        let tracks = runtime
            .search("demo.timer", "x", &serde_json::json!({}))
            .unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Timed");
    }

    #[test]
    fn url_parts_shapes() {
        let parts = url_parts("https://cdn.example.com:8443/a/b?x=1#frag", None).unwrap();
        assert_eq!(parts["origin"], "https://cdn.example.com:8443");
        assert_eq!(parts["protocol"], "https:");
        assert_eq!(parts["hostname"], "cdn.example.com");
        assert_eq!(parts["host"], "cdn.example.com:8443");
        assert_eq!(parts["pathname"], "/a/b");
        assert_eq!(parts["search"], "?x=1");
        assert_eq!(parts["hash"], "#frag");
        let relative = url_parts("/a/b", Some("https://example.com/base/")).unwrap();
        assert_eq!(relative["href"].as_str(), None); // no href field
        assert_eq!(relative["pathname"], "/a/b");
        assert!(url_parts("not a url", None).is_err());
    }

    #[test]
    fn normalize_stream_expiry_and_mime() {
        let track = ModuleTrack {
            id: "t1".to_string(),
            title: "T".to_string(),
            artists: vec![],
            album: None,
            duration_seconds: None,
            explicit: None,
            isrc: None,
            extra: HashMap::new(),
        };
        let stream = normalize_stream(
            &serde_json::json!({"streamUrl": "https://cdn.example.com/a.flac", "expiresInSeconds": 60}),
            &track,
            None,
        )
        .unwrap();
        assert_eq!(stream.mime_type, "audio/flac");
        assert!(stream.expires_at_ms > now_ms());
        assert!(stream.expires_at_ms <= now_ms() + 61_000);
        let expired = normalize_stream(
            &serde_json::json!({"streamUrl": "https://cdn.example.com/a.mp3", "expiresAtMs": 1}),
            &track,
            None,
        );
        assert!(expired.is_err());
    }
}
