// SPDX-License-Identifier: GPL-3.0-only
//! Join links — port of `TogetherLink.kt`.
//!
//! Three shapes decode to the same [`TogetherJoinInfo`]:
//! - deep link: `archivetune://together?host=..&port=..&sid=..&key=..`
//! - WebSocket URL: `ws://host:port/together?sid=..&key=..`
//!   (also `wss`/`http`/`https`; default port 80, or 443 for
//!   `wss`/`https`)
//! - compact: `host|port|sid|key` (whitespace is stripped first)
//!
//! Encoding/decoding of query values uses
//! `application/x-www-form-urlencoded` rules (space as `+`), like
//! Java's `URLEncoder`/`URLDecoder`.

use url::{form_urlencoded, Url};

/// Everything a guest needs to join a session (`TogetherJoinInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TogetherJoinInfo {
    /// Host address (LAN IP or hostname).
    pub host: String,
    /// Port the server listens on.
    pub port: u16,
    /// Session id.
    pub session_id: String,
    /// Session key (shared secret for this session).
    pub session_key: String,
}

impl TogetherJoinInfo {
    /// WebSocket URL of the LAN server (`TogetherJoinInfo.toWebSocketUrl`).
    #[must_use]
    pub fn to_websocket_url(&self) -> String {
        format!("ws://{}:{}/together", self.host, self.port)
    }

    /// Deep link that opens this session (`TogetherJoinInfo.toDeepLink`).
    #[must_use]
    pub fn to_deep_link(&self) -> String {
        let query = [
            ("host", self.host.as_str()),
            ("port", &self.port.to_string()),
            ("sid", self.session_id.as_str()),
            ("key", self.session_key.as_str()),
        ]
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(),
                form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("&");
        format!("archivetune://together?{query}")
    }
}

/// Link parser (`TogetherLink`).
pub struct TogetherLink;

impl TogetherLink {
    /// Encode join info as a deep link (`TogetherLink.encode`).
    #[must_use]
    pub fn encode(join_info: &TogetherJoinInfo) -> String {
        join_info.to_deep_link()
    }

    /// Decode a deep link, a WebSocket URL, or a compact link
    /// (`TogetherLink.decode`). Returns `None` for blank input and
    /// for anything that is not one of the three shapes.
    #[must_use]
    pub fn decode(raw: &str) -> Option<TogetherJoinInfo> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        if let Ok(uri) = Url::parse(trimmed) {
            if let Some(info) = decode_deep_link(&uri) {
                return Some(info);
            }
            if let Some(info) = decode_ws_url(&uri) {
                return Some(info);
            }
        }

        decode_compact(trimmed)
    }
}

fn decode_deep_link(uri: &Url) -> Option<TogetherJoinInfo> {
    if uri.scheme() != "archivetune" {
        return None;
    }
    let authority = uri.host_str()?.to_lowercase();
    if authority != "together" {
        return None;
    }

    let params = parse_query(uri.query());
    let host = params
        .get("host")
        .map(|v| v.trim())
        .unwrap_or("")
        .to_owned();
    let port = params.get("port").and_then(|p| p.parse::<u16>().ok());
    let sid = params.get("sid").map(|v| v.trim()).unwrap_or("").to_owned();
    let key = params.get("key").map(|v| v.trim()).unwrap_or("").to_owned();

    if host.is_empty() || port.is_none() || sid.is_empty() || key.is_empty() {
        return None;
    }
    let port = port.unwrap_or(0);
    if !(1..=65535).contains(&port) {
        return None;
    }

    Some(TogetherJoinInfo {
        host,
        port,
        session_id: sid,
        session_key: key,
    })
}

fn decode_ws_url(uri: &Url) -> Option<TogetherJoinInfo> {
    let scheme = uri.scheme().to_lowercase();
    if scheme != "ws" && scheme != "wss" && scheme != "http" && scheme != "https" {
        return None;
    }

    let host = uri.host_str().map(|v| v.trim()).unwrap_or("").to_owned();
    let port = match uri.port() {
        Some(port) => port,
        None => {
            if scheme == "wss" || scheme == "https" {
                443
            } else {
                80
            }
        }
    };

    let params = parse_query(uri.query());
    let sid = params.get("sid").map(|v| v.trim()).unwrap_or("").to_owned();
    let key = params.get("key").map(|v| v.trim()).unwrap_or("").to_owned();

    if host.is_empty() || sid.is_empty() || key.is_empty() {
        return None;
    }
    if !(1..=65535).contains(&port) {
        return None;
    }

    Some(TogetherJoinInfo {
        host,
        port,
        session_id: sid,
        session_key: key,
    })
}

fn decode_compact(raw: &str) -> Option<TogetherJoinInfo> {
    // Kotlin: `raw.replace("\\s+".toRegex(), "")` — Java `\s` is
    // [\t\n\x0B\f\r ]; match exactly that set, not Unicode whitespace.
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' '))
        .collect();
    let parts: Vec<&str> = cleaned.split('|').collect();
    if parts.len() != 4 {
        return None;
    }
    let host = parts.first()?.trim().to_owned();
    let port = parts.get(1)?.parse::<u16>().ok()?;
    let sid = parts.get(2)?.trim().to_owned();
    let key = parts.get(3)?.trim().to_owned();
    if host.is_empty() || sid.is_empty() || key.is_empty() {
        return None;
    }
    if !(1..=65535).contains(&port) {
        return None;
    }
    Some(TogetherJoinInfo {
        host,
        port,
        session_id: sid,
        session_key: key,
    })
}

/// Parse a raw query string like Kotlin's `TogetherLink.parseQuery`:
/// pairs without `=` (or with an empty key) are skipped, values are
/// form-URL-decoded, and a repeated key keeps the *last* value.
fn parse_query(raw_query: Option<&str>) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let Some(raw_query) = raw_query else {
        return out;
    };
    if raw_query.is_blank() {
        return out;
    }
    for pair in raw_query.split('&') {
        let Some(idx) = pair.find('=') else {
            continue;
        };
        if idx == 0 {
            continue;
        }
        let (k, v) = pair.split_at(idx);
        let v = &v[1..];
        let k = decode_component(k);
        let v = decode_component(v);
        out.insert(k, v);
    }
    out
}

trait IsBlank {
    fn is_blank(&self) -> bool;
}

impl IsBlank for str {
    fn is_blank(&self) -> bool {
        self.trim().is_empty()
    }
}

/// Decode one query component with form-URL rules (`+` is a space,
/// `%XX` is percent-decoded), like Java's `URLDecoder.decode`.
///
/// Deliberate leniency vs Kotlin: a malformed `%` sequence (or
/// invalid UTF-8 after decoding) is kept as-is / lossy-decoded
/// instead of throwing — Kotlin would propagate the exception out
/// of `TogetherLink.decode`, which no caller guards.
fn decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes.get(i) {
            Some(b'+') => {
                out.push(b' ');
                i += 1;
            }
            Some(b'%') if i + 2 < bytes.len() => {
                let hi = bytes.get(i + 1).and_then(|b| hex_val(*b));
                let lo = bytes.get(i + 2).and_then(|b| hex_val(*b));
                match (hi, lo) {
                    (Some(hi), Some(lo)) => {
                        out.push((hi << 4) | lo);
                        i += 3;
                    }
                    _ => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            Some(&b) => {
                out.push(b);
                i += 1;
            }
            None => break,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
