//! Last.fm / libre.fm client — port of `lastfm/LastFM.kt`.
//!
//! Credentials are runtime config only (env / `local.properties` /
//! gitignored file, AGENT.md §0.5). There is deliberately NO hardcoded
//! fallback key/secret: the Kotlin `initialize()` falls back to keys
//! embedded in the app source, and this port does not reproduce that.

use std::collections::BTreeMap;
use std::time::Duration;

use atune_core::{AtuneError, Result};
use serde::Deserialize;

use crate::md5::md5_hex;

pub const DEFAULT_API_ENDPOINT: &str = "https://ws.audioscrobbler.com/2.0/";
pub const LIBREFM_API_ENDPOINT: &str = "https://libre.fm/2.0/";

/// `LastFM.DEFAULT_SCROBBLE_DELAY_PERCENT` etc. (see `timer.rs`).
pub const DEFAULT_SCROBBLE_DELAY_PERCENT: f32 = 0.5;
pub const DEFAULT_SCROBBLE_MIN_SONG_DURATION: i64 = 30;
pub const DEFAULT_SCROBBLE_DELAY_SECONDS: i64 = 180;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub endpoint: String,
    pub api_key: String,
    pub secret: String,
    pub session_key: Option<String>,
}

impl RuntimeConfig {
    /// # Errors
    ///
    /// Returns an error when the endpoint is not a valid http(s) URL.
    pub fn new(endpoint: &str, api_key: &str, secret: &str) -> Result<Self> {
        Ok(Self {
            endpoint: normalize_endpoint(endpoint)?,
            api_key: api_key.to_string(),
            secret: secret.to_string(),
            session_key: None,
        })
    }

    pub fn is_initialized(&self) -> bool {
        !self.api_key.is_empty() && !self.secret.is_empty()
    }
}

/// `LastFM.normalizeEndpoint`: http(s) only, no query/fragment, path
/// defaults to `/2.0`, trailing slash enforced.
///
/// # Errors
///
/// Returns an error when the endpoint is not a valid http(s) URL, has no
/// host, or carries a query/fragment.
pub fn normalize_endpoint(endpoint: &str) -> Result<String> {
    let url = reqwest::Url::parse(endpoint.trim())
        .map_err(|e| AtuneError::InvalidArgument(e.to_string()))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(AtuneError::InvalidArgument(
            "endpoint must be http(s)".to_string(),
        ));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(AtuneError::InvalidArgument(
            "endpoint needs a host".to_string(),
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(AtuneError::InvalidArgument(
            "endpoint must have no query/fragment".to_string(),
        ));
    }
    let path = url.path();
    let base = if path.is_empty() || path == "/" {
        "/2.0".to_string()
    } else {
        path.trim_end_matches('/').to_string()
    };
    let mut out = url.clone();
    out.set_path(&format!("{base}/"));
    out.set_query(None);
    out.set_fragment(None);
    Ok(out.to_string())
}

/// `Map<String, String>.apiSig`: sort keys, concat key+value, append
/// secret, MD5 hex.
pub fn api_sig(params: &BTreeMap<String, String>, secret: &str) -> String {
    let mut to_hash = String::new();
    for (k, v) in params {
        to_hash.push_str(k);
        to_hash.push_str(v);
    }
    to_hash.push_str(secret);
    md5_hex(&to_hash)
}

/// Legacy mobile-session token: `md5(username.lower + md5(password))`.
pub fn legacy_auth_token(username: &str, password: &str) -> String {
    md5_hex(&format!("{}{}", username.to_lowercase(), md5_hex(password)))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Session {
    pub name: String,
    pub key: String,
    #[serde(default)]
    pub subscriber: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Authentication {
    pub session: Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TokenResponse {
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LastFmError {
    pub error: i32,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastFmException {
    pub code: i32,
    pub message: String,
}

impl std::fmt::Display for LastFmException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "LastFmException(code={}, message={})",
            self.code, self.message
        )
    }
}

impl std::error::Error for LastFmException {}

pub struct LastFmClient {
    config: RuntimeConfig,
    client: reqwest::Client,
}

impl LastFmClient {
    /// # Errors
    /// Returns `AtuneError::InvalidArgument` for a bad endpoint and
    /// `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new(config: RuntimeConfig) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(15_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self { config, client })
    }

    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    pub fn set_session_key(&mut self, key: Option<String>) {
        self.config.session_key = key;
    }

    pub fn get_auth_url(&self, token: &str) -> String {
        if self.config.endpoint == LIBREFM_API_ENDPOINT {
            format!(
                "https://libre.fm/api/auth?api_key={}&token={token}",
                self.config.api_key
            )
        } else {
            format!(
                "https://www.last.fm/api/auth/?api_key={}&token={token}",
                self.config.api_key
            )
        }
    }

    fn signed_form(
        &self,
        method: &str,
        session_key: Option<&str>,
        extra: &BTreeMap<String, String>,
    ) -> Vec<(String, String)> {
        let mut params: BTreeMap<String, String> = BTreeMap::new();
        params.insert("method".to_string(), method.to_string());
        params.insert("api_key".to_string(), self.config.api_key.clone());
        if let Some(sk) = session_key {
            params.insert("sk".to_string(), sk.to_string());
        }
        for (k, v) in extra {
            params.insert(k.clone(), v.clone());
        }
        let sig = api_sig(&params, &self.config.secret);
        let mut form: Vec<(String, String)> = params.into_iter().collect();
        form.push(("api_sig".to_string(), sig));
        form.push(("format".to_string(), "json".to_string()));
        form
    }

    async fn post(
        &self,
        method: &str,
        session_key: Option<&str>,
        extra: &BTreeMap<String, String>,
    ) -> Result<String> {
        let form = self.signed_form(method, session_key, extra);
        let response = self
            .client
            .post(self.config.endpoint.clone())
            .header(
                reqwest::header::USER_AGENT,
                "ArchiveTune (https://github.com/rukamori/ArchiveTune)",
            )
            .form(&form)
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        if !status.is_success() {
            return Err(AtuneError::Network(format!(
                "Last.fm HTTP {} {}",
                status.as_u16(),
                status.canonical_reason().unwrap_or("")
            )));
        }
        if text.contains("\"error\"") {
            if let Ok(err) = serde_json::from_str::<LastFmError>(&text) {
                return Err(AtuneError::Network(format!(
                    "LastFmException(code={}, message={})",
                    err.error, err.message
                )));
            }
        }
        Ok(text)
    }

    fn require_session_key(&self) -> Result<&str> {
        self.config.session_key.as_deref().ok_or_else(|| {
            AtuneError::Network("LastFmException(code=9, message=Session key missing)".to_string())
        })
    }

    /// `LastFM.getToken`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` / `AtuneError::Parse` on failure.
    pub async fn get_token(&self) -> Result<TokenResponse> {
        let text = self.post("auth.getToken", None, &BTreeMap::new()).await?;
        serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "lastfm",
            message: e.to_string(),
        })
    }

    /// `LastFM.getSession`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` / `AtuneError::Parse` on failure.
    pub async fn get_session(&self, token: &str) -> Result<Authentication> {
        let mut extra = BTreeMap::new();
        extra.insert("token".to_string(), token.to_string());
        let text = self.post("auth.getSession", None, &extra).await?;
        serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "lastfm",
            message: e.to_string(),
        })
    }

    /// `LastFM.getMobileSession` — password mode, or legacy token mode.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` / `AtuneError::Parse` on failure.
    pub async fn get_mobile_session(
        &self,
        username: &str,
        password: &str,
        legacy_token: bool,
    ) -> Result<Authentication> {
        let mut extra = BTreeMap::new();
        extra.insert("username".to_string(), username.to_string());
        if legacy_token {
            extra.insert(
                "authToken".to_string(),
                legacy_auth_token(username, password),
            );
        } else {
            extra.insert("password".to_string(), password.to_string());
        }
        let text = self.post("auth.getMobileSession", None, &extra).await?;
        serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "lastfm",
            message: e.to_string(),
        })
    }

    /// `LastFM.updateNowPlaying`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on failure.
    pub async fn update_now_playing(
        &self,
        artist: &str,
        track: &str,
        album: Option<&str>,
        track_number: Option<i32>,
        duration_secs: Option<i32>,
    ) -> Result<()> {
        let sk = self.require_session_key()?.to_string();
        let mut extra = BTreeMap::new();
        extra.insert("artist".to_string(), artist.to_string());
        extra.insert("track".to_string(), track.to_string());
        if let Some(album) = album {
            extra.insert("album".to_string(), album.to_string());
        }
        if let Some(n) = track_number {
            extra.insert("trackNumber".to_string(), n.to_string());
        }
        if let Some(d) = duration_secs {
            extra.insert("duration".to_string(), d.to_string());
        }
        self.post("track.updateNowPlaying", Some(&sk), &extra)
            .await?;
        Ok(())
    }

    /// `LastFM.scrobble` — single track, indexed `[0]` params.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` on failure.
    pub async fn scrobble(
        &self,
        artist: &str,
        track: &str,
        timestamp_secs: i64,
        album: Option<&str>,
        track_number: Option<i32>,
        duration_secs: Option<i32>,
    ) -> Result<()> {
        let sk = self.require_session_key()?.to_string();
        let mut extra = BTreeMap::new();
        extra.insert("artist[0]".to_string(), artist.to_string());
        extra.insert("track[0]".to_string(), track.to_string());
        extra.insert("timestamp[0]".to_string(), timestamp_secs.to_string());
        if let Some(album) = album {
            extra.insert("album[0]".to_string(), album.to_string());
        }
        if let Some(n) = track_number {
            extra.insert("trackNumber[0]".to_string(), n.to_string());
        }
        if let Some(d) = duration_secs {
            extra.insert("duration[0]".to_string(), d.to_string());
        }
        self.post("track.scrobble", Some(&sk), &extra).await?;
        Ok(())
    }
}
