//! Port of `ModuleCatalogReader` (`modules/ModuleCatalogReader.kt`):
//! reads a module catalog (JSON) from a URL, a GitHub repository page,
//! or an HTML index page, following `external_sources` recursively.
//!
//! A catalog is a JSON object with at least one of the keys `modules`,
//! `extensions`, `external_sources`, or `category:*`. Entries carry an
//! id, display name, version, author, description, an optional download
//! URL, a `supported` flag, labels, capabilities, and an optional
//! sha256 checksum.
//!
//! Deviations (documented):
//! - HTML index discovery uses a small regex tag scanner instead of
//!   Jsoup: it finds the first `<link>`/`<a>` whose `type` is
//!   `application/json` or whose href filename is one of `INDEX_NAMES`,
//!   and resolves it against the page URL. It does not decode HTML
//!   entities in attribute values and does not apply `<base>`.
//! - Object key order is unspecified in both implementations (Kotlin's
//!   `org.json` iterates a hash map; Rust's `serde_json::Value` without
//!   the `preserve_order` feature sorts keys), so entry order follows
//!   first-seen append order, not the file's key order.
//! - The 30 s overall timeout is enforced as a deadline checked before
//!   every HTTP fetch; a single in-flight fetch may still overrun it,
//!   exactly like Kotlin's `withTimeoutOrNull` around blocking I/O.

use crate::error::{ModuleError, ModuleFailure, ModuleResult};
use crate::http::ModuleHttpClient;
use crate::json::{opt_string, opt_string_or, strings};
use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Overall read timeout, mirroring Kotlin's `withTimeoutOrNull(30_000)`.
pub const CATALOG_TIMEOUT: Duration = Duration::from_secs(30);

/// `ModuleCatalogReader.kt`: index filenames tried for a directory URL
/// and for a bare GitHub repository URL.
pub const INDEX_NAMES: [&str; 4] = ["registry.json", "index.json", "catalog.json", "source.json"];

const GITHUB_HOSTS: [&str; 2] = ["github.com", "www.github.com"];
const MAX_DEPTH: usize = 4;
const MAX_DOCUMENTS: usize = 32;
const MAX_ENTRIES: usize = 1000;
const MAX_ITEMS_PER_ARRAY: usize = 1000;
const MAX_EXTERNAL_SOURCES: usize = 32;

/// `ModuleCatalogEntry` (`ModuleModels.kt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleCatalogEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub download_url: Option<String>,
    pub supported: bool,
    pub labels: Vec<String>,
    pub capabilities: Vec<String>,
    pub sha256: String,
}

/// `ModuleCatalogDocument` (`ModuleCatalogReader.kt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleCatalogDocument {
    pub origin: String,
    pub name: String,
    pub entries: Vec<ModuleCatalogEntry>,
}

/// `ModuleCatalogReader`: the HTTP client is supplied by the caller
/// (the runtime owns one `ModuleHttpClient` per engine).
pub struct ModuleCatalogReader<'a> {
    http: &'a ModuleHttpClient,
}

impl<'a> ModuleCatalogReader<'a> {
    #[must_use]
    pub fn new(http: &'a ModuleHttpClient) -> Self {
        Self { http }
    }

    /// `read(address, initialText)`: read the catalog at `address`, or
    /// parse `initial_text` as the catalog when supplied (no fetch).
    ///
    /// # Errors
    /// `TIMEOUT` when the 30 s deadline passes, `INVALID_DOCUMENT`
    /// for a malformed catalog, `NETWORK` when a fetch fails.
    pub fn read(
        &self,
        address: &str,
        initial_text: Option<&str>,
    ) -> ModuleResult<ModuleCatalogDocument> {
        let mut loader = Loader {
            http: self.http,
            visited: HashSet::new(),
            documents: 0,
            origin: address.trim().to_string(),
            name: String::new(),
            entries: Vec::new(),
            entry_keys: HashSet::new(),
            deadline: Instant::now() + CATALOG_TIMEOUT,
        };
        loader.load(address.trim(), 0, None, initial_text)?;
        let name = if loader.name.trim().is_empty() {
            host_of(&loader.origin)
        } else {
            loader.name.clone()
        };
        Ok(ModuleCatalogDocument {
            origin: loader.origin,
            name,
            entries: loader.entries,
        })
    }
}

struct Loader<'a> {
    http: &'a ModuleHttpClient,
    visited: HashSet<String>,
    documents: usize,
    origin: String,
    name: String,
    entries: Vec<ModuleCatalogEntry>,
    entry_keys: HashSet<String>,
    deadline: Instant,
}

fn invalid() -> ModuleError {
    ModuleError::new(ModuleFailure::InvalidDocument)
}

fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string))
        .unwrap_or_default()
}

impl<'a> Loader<'a> {
    fn check_deadline(&self) -> ModuleResult<()> {
        if Instant::now() > self.deadline {
            Err(ModuleError::new(ModuleFailure::Timeout))
        } else {
            Ok(())
        }
    }

    fn load(
        &mut self,
        url: &str,
        depth: usize,
        base_override: Option<&str>,
        supplied_text: Option<&str>,
    ) -> ModuleResult<()> {
        if depth > MAX_DEPTH {
            return Err(invalid());
        }
        let normalized = if url.trim().is_empty() && supplied_text.is_some() {
            "file".to_string()
        } else {
            ModuleHttpClient::web_url(url)?
        };
        if !self.visited.insert(normalized.clone()) {
            return Ok(());
        }
        self.documents += 1;
        if self.documents > MAX_DOCUMENTS {
            return Err(invalid());
        }
        let git_hub = if supplied_text.is_none() {
            github_candidates(&normalized)
        } else {
            None
        };
        self.check_deadline()?;
        let (mut text, mut final_url) = match supplied_text {
            Some(supplied) => (supplied.to_string(), url.to_string()),
            None => match &git_hub {
                Some(candidates) => {
                    let mut found = None;
                    for candidate in candidates {
                        self.check_deadline()?;
                        if let Some(document) = self.http.document_if_present(candidate)? {
                            found = Some(document);
                            break;
                        }
                    }
                    found.ok_or_else(invalid)?
                }
                None => self.http.document(&normalized)?,
            },
        };
        if !final_url.trim().is_empty()
            && final_url != normalized
            && !self.visited.insert(final_url.clone())
        {
            return Ok(());
        }
        text = text
            .strip_prefix('\u{feff}')
            .unwrap_or(&text)
            .trim()
            .to_string();
        if text.starts_with('<') {
            let index_url = discover_index(&text, &final_url)?;
            if !self.visited.insert(index_url.clone()) {
                return Err(invalid());
            }
            self.documents += 1;
            if self.documents > MAX_DOCUMENTS {
                return Err(invalid());
            }
            self.check_deadline()?;
            let document = self.http.document(&index_url)?;
            text = document
                .0
                .strip_prefix('\u{feff}')
                .unwrap_or(&document.0)
                .trim()
                .to_string();
            final_url = document.1;
            if final_url != index_url && !self.visited.insert(final_url.clone()) {
                return Ok(());
            }
        }
        let root: serde_json::Value = serde_json::from_str(&text).map_err(|_| invalid())?;
        let Some(object) = root.as_object() else {
            return Err(invalid());
        };
        let keys: Vec<String> = object.keys().cloned().collect();
        if !keys.iter().any(|key| {
            key.starts_with("category:")
                || key == "modules"
                || key == "external_sources"
                || key == "extensions"
        }) {
            return Err(invalid());
        }
        if depth == 0 {
            self.origin = if git_hub.is_some() {
                normalized.clone()
            } else {
                final_url.clone()
            };
            let name = opt_string(&root, "name");
            self.name = if name.trim().is_empty() {
                opt_string(&root, "title")
            } else {
                name
            };
        }
        let base = match base_override.filter(|base| !base.trim().is_empty()) {
            Some(base) => {
                let joined = format!("{}/", base.trim_end_matches('/'));
                ModuleHttpClient::web_url(&ModuleHttpClient::resolve_url(&joined, &final_url)?)?
            }
            None => final_url.clone(),
        };
        for key in &keys {
            if !(key.starts_with("category:") || key == "modules" || key == "extensions") {
                continue;
            }
            let provider_category = key != "category:artworks" && key != "category:testing";
            if let Some(items) = object.get(key).and_then(|value| value.as_array()) {
                self.append(items, provider_category, &base)?;
            }
        }
        let external = object
            .get("external_sources")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        if external.len() > MAX_EXTERNAL_SOURCES {
            return Err(invalid());
        }
        for source in &external {
            let Some(source) = source.as_object() else {
                continue;
            };
            let source_base = {
                let raw = opt_string(&serde_json::Value::Object(source.clone()), "baseUrl");
                if raw.trim().is_empty() {
                    None
                } else {
                    let joined = format!("{}/", raw.trim_end_matches('/'));
                    Some(ModuleHttpClient::web_url(&ModuleHttpClient::resolve_url(
                        &joined, &final_url,
                    )?)?)
                }
            };
            if let Some(inline) = source.get("modules").and_then(|value| value.as_array()) {
                let entry_base = source_base.as_deref().unwrap_or(&base);
                self.append(inline, true, entry_base)?;
            } else {
                let raw = opt_string(&serde_json::Value::Object(source.clone()), "url");
                if !raw.trim().is_empty() {
                    let target = ModuleHttpClient::resolve_url(&raw, &final_url)?;
                    self.load(&target, depth + 1, source_base.as_deref(), None)?;
                }
            }
        }
        Ok(())
    }

    fn append(
        &mut self,
        items: &[serde_json::Value],
        provider_category: bool,
        entry_base: &str,
    ) -> ModuleResult<()> {
        if items.len() > MAX_ITEMS_PER_ARRAY {
            return Err(invalid());
        }
        for item in items {
            let Some(item) = item.as_object() else {
                continue;
            };
            let item = serde_json::Value::Object(item.clone());
            let direct = [
                opt_string(&item, "download"),
                opt_string(&item, "download_url"),
            ]
            .into_iter()
            .find(|value| !value.trim().is_empty())
            .unwrap_or_else(|| opt_string(&item, "url"));
            let file = opt_string(&item, "file");
            let reference = if !direct.trim().is_empty() {
                direct.clone()
            } else {
                let folder = opt_string(&item, "folder");
                let folder = folder.trim_matches('/');
                if file.trim().is_empty() || folder.is_empty() {
                    file.clone()
                } else {
                    format!("{folder}/{file}")
                }
            };
            let download = if reference.trim().is_empty() {
                None
            } else {
                Some(ModuleHttpClient::web_url(&ModuleHttpClient::resolve_url(
                    &reference, entry_base,
                )?)?)
            };
            let id = {
                let raw = opt_string(&item, "id");
                if raw.trim().is_empty() {
                    download.clone().unwrap_or_default()
                } else {
                    raw
                }
            };
            if id.trim().is_empty() {
                continue;
            }
            let checksum = opt_string(&item, "sha256");
            if !checksum.trim().is_empty() && !is_sha256_hex(&checksum) {
                return Err(invalid());
            }
            let kind = opt_string_or(&item, "type", "MODULE");
            let supported =
                provider_category && kind.eq_ignore_ascii_case("MODULE") && download.is_some();
            let mut labels = strings(item.get("labels"));
            labels.extend(strings(item.get("tags")));
            // `distinct()`: keep the first occurrence, unlike `dedup()`
            // which only removes consecutive duplicates.
            let mut seen = HashSet::new();
            labels.retain(|label| seen.insert(label.clone()));
            let entry = ModuleCatalogEntry {
                id: id.clone(),
                name: {
                    let display = opt_string(&item, "display_name");
                    if display.trim().is_empty() {
                        let name = opt_string(&item, "name");
                        if name.trim().is_empty() {
                            id.clone()
                        } else {
                            name
                        }
                    } else {
                        display
                    }
                },
                version: opt_string(&item, "version"),
                author: opt_string(&item, "author"),
                description: opt_string(&item, "description"),
                download_url: download.clone(),
                supported,
                labels,
                capabilities: strings(item.get("capabilities")),
                sha256: checksum,
            };
            let key = download.unwrap_or_else(|| format!("{entry_base}#{id}"));
            if self.entry_keys.insert(key) {
                self.entries.push(entry);
            }
            if self.entries.len() > MAX_ENTRIES {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// `gitHubCandidates`: a `github.com` page URL maps to the matching
/// `raw.githubusercontent.com` candidates for the index filenames.
fn github_candidates(url: &str) -> Option<Vec<String>> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_lowercase();
    if !GITHUB_HOSTS.contains(&host.as_str()) {
        return None;
    }
    let segments: Vec<&str> = parsed
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() < 2 {
        return None;
    }
    let repo = segments.get(1).copied().unwrap_or("");
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let repository = format!(
        "https://raw.githubusercontent.com/{}/{}/",
        segments.first().copied().unwrap_or(""),
        repo
    );
    let location = segments.get(2..).unwrap_or(&[]);
    if location.is_empty() {
        Some(
            INDEX_NAMES
                .iter()
                .map(|name| format!("{repository}HEAD/{name}"))
                .collect(),
        )
    } else if location.first().copied() == Some("tree") && location.len() >= 2 {
        Some(
            INDEX_NAMES
                .iter()
                .map(|name| {
                    format!(
                        "{}{}/{name}",
                        repository,
                        location.get(1..).unwrap_or(&[]).join("/")
                    )
                })
                .collect(),
        )
    } else if (location.first().copied() == Some("blob")
        || location.first().copied() == Some("raw"))
        && location.len() >= 3
    {
        Some(vec![format!(
            "{}{}",
            repository,
            location.get(1..).unwrap_or(&[]).join("/")
        )])
    } else {
        None
    }
}

fn tag_regex() -> ModuleResult<&'static Regex> {
    static TAG: OnceLock<Result<Regex, regex::Error>> = OnceLock::new();
    TAG.get_or_init(|| Regex::new(r"(?i)<(?:link|a)\b[^>]*>"))
        .as_ref()
        .map_err(|_| invalid())
}

fn attr_regex() -> ModuleResult<&'static Regex> {
    static ATTR: OnceLock<Result<Regex, regex::Error>> = OnceLock::new();
    ATTR.get_or_init(|| {
        Regex::new(r#"(?i)(href|type)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+))"#)
    })
    .as_ref()
    .map_err(|_| invalid())
}

/// `discoverIndex`: find the catalog JSON linked from an HTML page.
fn discover_index(html: &str, origin: &str) -> ModuleResult<String> {
    if origin.trim().is_empty() {
        return Err(invalid());
    }
    for tag in tag_regex()?.find_iter(html) {
        let mut href: Option<String> = None;
        let mut kind: String = String::new();
        for capture in attr_regex()?.captures_iter(tag.as_str()) {
            let name = capture.get(1).map(|m| m.as_str().to_lowercase());
            let value = capture
                .get(2)
                .or_else(|| capture.get(3))
                .or_else(|| capture.get(4))
                .map(|m| m.as_str().to_string());
            match (name.as_deref(), value) {
                (Some("href"), Some(value)) => href = Some(value),
                (Some("type"), Some(value)) => kind = value,
                _ => {}
            }
        }
        let Some(href) = href else {
            continue;
        };
        let mime = kind.split(';').next().unwrap_or("").trim();
        let path = href
            .split('?')
            .next()
            .unwrap_or("")
            .split('#')
            .next()
            .unwrap_or("")
            .rsplit('/')
            .next()
            .unwrap_or("");
        if mime.eq_ignore_ascii_case("application/json")
            || INDEX_NAMES.contains(&path.to_lowercase().as_str())
        {
            let target = ModuleHttpClient::resolve_url(&href, origin)?;
            return ModuleHttpClient::web_url(&target);
        }
    }
    let parsed = url::Url::parse(origin).map_err(|_| invalid())?;
    let path = parsed.path();
    if !path.is_empty() && !path.ends_with('/') {
        return Err(invalid());
    }
    let target = ModuleHttpClient::resolve_url("index.json", origin)?;
    ModuleHttpClient::web_url(&target)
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

    fn read_catalog(address: &str, text: &str) -> ModuleResult<ModuleCatalogDocument> {
        let client = ModuleHttpClient::new();
        ModuleCatalogReader::new(&client).read(address, Some(text))
    }

    #[test]
    fn json_catalog_from_supplied_text() {
        let text = r#"{
            "name": "Demo catalog",
            "modules": [
                {"id": "demo", "display_name": "Demo", "version": "1.0",
                 "author": "Someone", "description": "A demo module",
                 "download": "demo.arch", "labels": ["a", "b"], "tags": ["b", "c"],
                 "capabilities": ["searchTracks"],
                 "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}
            ],
            "category:artworks": [
                {"id": "art", "name": "Art", "download": "art.arch", "type": "ARTWORK"}
            ],
            "external_sources": [
                {"baseUrl": "https://example.com/extra",
                 "modules": [{"id": "extra", "download": "extra.arch"}]}
            ]
        }"#;
        let document = read_catalog("https://example.com/catalog.json", text).unwrap();
        assert_eq!(document.origin, "https://example.com/catalog.json");
        assert_eq!(document.name, "Demo catalog");
        assert_eq!(document.entries.len(), 3);
        // Entry order follows first-seen append order, and `serde_json`
        // without `preserve_order` sorts object keys, so `category:*`
        // sorts before `modules` here — look entries up by id instead
        // of assuming file order (see the module docs).
        let by_id = |id: &str| {
            document
                .entries
                .iter()
                .find(|entry| entry.id == id)
                .unwrap()
        };
        let demo = by_id("demo");
        assert_eq!(demo.name, "Demo");
        assert_eq!(
            demo.download_url.as_deref(),
            Some("https://example.com/demo.arch")
        );
        assert!(demo.supported);
        assert_eq!(demo.labels, vec!["a", "b", "c"]);
        assert_eq!(demo.capabilities, vec!["searchTracks"]);
        // Artwork categories are never "supported", even with a download.
        assert!(!by_id("art").supported);
        // Inline external modules resolve against their baseUrl.
        assert_eq!(
            by_id("extra").download_url.as_deref(),
            Some("https://example.com/extra/extra.arch")
        );
    }

    #[test]
    fn catalog_requires_known_top_level_key() {
        let error = read_catalog("https://example.com/x.json", r#"{"foo": 1}"#).unwrap_err();
        assert_eq!(error.failure, ModuleFailure::InvalidDocument);
    }

    #[test]
    fn bad_checksum_rejected() {
        let text = r#"{"modules": [{"id": "x", "download": "x.arch",
            "sha256": "not-a-sha256"}]}"#;
        let error = read_catalog("https://example.com/x.json", text).unwrap_err();
        assert_eq!(error.failure, ModuleFailure::InvalidDocument);
    }

    #[test]
    fn name_falls_back_to_origin_host() {
        let text = r#"{"modules": [{"id": "x", "download": "x.arch"}]}"#;
        let document = read_catalog("https://example.com/x.json", text).unwrap();
        assert_eq!(document.name, "example.com");
    }

    #[test]
    fn github_candidates_cover_shapes() {
        let bare = github_candidates("https://github.com/foo/bar").unwrap();
        assert_eq!(bare.len(), 4);
        assert!(bare[0].starts_with("https://raw.githubusercontent.com/foo/bar/HEAD/"));
        let tree = github_candidates("https://github.com/foo/bar/tree/main/catalogs").unwrap();
        assert!(tree[0].starts_with("https://raw.githubusercontent.com/foo/bar/main/catalogs/"));
        let blob = github_candidates("https://github.com/foo/bar/blob/main/catalog.json").unwrap();
        assert_eq!(
            blob,
            vec!["https://raw.githubusercontent.com/foo/bar/main/catalog.json"]
        );
        assert!(github_candidates("https://example.com/foo/bar").is_none());
        assert!(github_candidates("https://github.com/foo").is_none());
    }

    #[test]
    fn discover_index_prefers_json_link() {
        let html = r#"<html><head>
            <link rel="stylesheet" href="style.css">
            <link rel="alternate" type="application/json" href="feed.json">
            <a href="registry.json">catalog</a>
        </head></html>"#;
        assert_eq!(
            discover_index(html, "https://example.com/docs/").unwrap(),
            "https://example.com/docs/feed.json"
        );
        // No link: a directory URL falls back to index.json.
        assert_eq!(
            discover_index("<html></html>", "https://example.com/docs/").unwrap(),
            "https://example.com/docs/index.json"
        );
        // No link and a file-like URL is invalid.
        assert!(discover_index("<html></html>", "https://example.com/docs/page.html").is_err());
    }
}
