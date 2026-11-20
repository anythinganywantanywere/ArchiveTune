//! Spotify REST client (`api.spotify.com/v1/`) — the public-API half of
//! `spotifycore/Spotify.kt`. The Kotlin client prefers the internal
//! GraphQL partner API and gets its token from `SpotifyAuth` (see
//! `spotify.rs`); this client uses the public REST endpoints with a
//! caller-supplied bearer token.

use std::time::Duration;

use atune_core::{AtuneError, Result};

use crate::spotify::{SpotifyPaging, SpotifyPlaylist, SpotifyTrack, SpotifyUser};

pub const SPOTIFY_API_BASE: &str = "https://api.spotify.com/v1/";

pub struct SpotifyClient {
    access_token: String,
    client: reqwest::Client,
}

impl SpotifyClient {
    /// # Errors
    /// Returns `AtuneError::Network` if the HTTP client cannot be built.
    pub fn new(access_token: &str) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(15_000))
            .connect_timeout(Duration::from_millis(10_000))
            .build()
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        Ok(Self {
            access_token: access_token.to_string(),
            client,
        })
    }

    async fn get<T>(&self, path: &str) -> Result<T>
    where
        T: serde::de::DeserializeOwned,
    {
        let url = format!("{SPOTIFY_API_BASE}{path}");
        let text = self
            .client
            .get(url)
            .bearer_auth(&self.access_token)
            .header("Origin", "https://open.spotify.com")
            .header("Referer", "https://open.spotify.com/")
            .send()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .error_for_status()
            .map_err(|e| AtuneError::Network(e.to_string()))?
            .text()
            .await
            .map_err(|e| AtuneError::Network(e.to_string()))?;
        serde_json::from_str(&text).map_err(|e| AtuneError::Parse {
            context: "spotify",
            message: e.to_string(),
        })
    }

    /// `GET /me`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` / `AtuneError::Parse` on failure.
    pub async fn me(&self) -> Result<SpotifyUser> {
        self.get("me").await
    }

    /// `GET /me/playlists?limit&offset`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` / `AtuneError::Parse` on failure.
    pub async fn my_playlists(
        &self,
        limit: i32,
        offset: i32,
    ) -> Result<SpotifyPaging<SpotifyPlaylist>> {
        self.get(&format!("me/playlists?limit={limit}&offset={offset}"))
            .await
    }

    /// `GET /playlists/{id}/tracks`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` / `AtuneError::Parse` on failure.
    pub async fn playlist_tracks(
        &self,
        playlist_id: &str,
        limit: i32,
        offset: i32,
    ) -> Result<SpotifyPaging<PlaylistTrackItem>> {
        self.get(&format!(
            "playlists/{playlist_id}/tracks?limit={limit}&offset={offset}"
        ))
        .await
    }

    /// `GET /search?type=track&q=...`.
    ///
    /// # Errors
    /// Returns `AtuneError::Network` / `AtuneError::Parse` on failure.
    pub async fn search_tracks(&self, query: &str, limit: i32) -> Result<SearchTracksResult> {
        let encoded = urlencoding(query);
        self.get(&format!("search?type=track&limit={limit}&q={encoded}"))
            .await
    }
}

fn urlencoding(query: &str) -> String {
    let mut out = String::new();
    for b in query.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct PlaylistTrackItem {
    #[serde(default, rename = "added_at")]
    pub added_at: Option<String>,
    #[serde(default)]
    pub track: Option<SpotifyTrack>,
    #[serde(default, rename = "is_local")]
    pub is_local: bool,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct SearchTracksResult {
    pub tracks: SpotifyPaging<SpotifyTrack>,
}
