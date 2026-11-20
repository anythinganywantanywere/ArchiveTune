//! Port of `ModuleSourceDecoder` (`modules/ModuleSourceDecoder.kt`).
//!
//! A `.arch` package stores `provider.js` either as plain source or inside
//! an `8SM1.` envelope: a custom-alphabet encoding of
//! `nonce(16) || tag(16) || ciphertext`, where the tag is the first 16 bytes
//! of `SHA-256(key || nonce || ciphertext)` and the ciphertext is XORed with
//! a SHA-256 counter keystream seeded by `SHA-256(key || nonce)`.
//!
//! The key material is part of the public module format (it is embedded in
//! the upstream open-source code, exactly as ported here); it is a format
//! key for `.arch` packages, not a user secret. A source may also arrive
//! wrapped as a JS template literal (`export const x = \`...\``), which is
//! unwrapped here, and leading comments/whitespace are stripped.

use crate::error::{ModuleError, ModuleFailure, ModuleLoadStage, ModuleResult};
use crate::json::sha256;

/// Maximum source size (`MAX_SOURCE_BYTES`).
pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;

/// Custom 16-symbol alphabet used by the envelope encoding
/// (`"8spinezkxvqrwmht"` as ASCII codes).
const ALPHABET: [u8; 16] = [
    56, 115, 112, 105, 110, 101, 122, 107, 120, 118, 113, 114, 119, 109, 104, 116,
];

/// Obfuscated key material, verbatim from upstream
/// (`ModuleSourceDecoder.kt`).
const KEY_MATERIAL: &str = "wkriekqeswpwtzesmeiwqttqxenqkekenrwrqrpmehptsvvxkkkwpnzrzknvxisswxxzinxtzi8wte8vvkpqtzq8mnnekv";

/// Derive the envelope key: `SHA-256(unpack(KEY_MATERIAL) XOR mask)`,
/// where `mask = SHA-256("2233412666")` repeating.
fn derive_key() -> [u8; 32] {
    let mask = sha256(b"2233412666");
    let material = unpack(KEY_MATERIAL).unwrap_or_default();
    let mut xored = Vec::with_capacity(material.len());
    for (index, byte) in material.iter().enumerate() {
        // `mask` is 32 bytes, so `index % 32` is always in range.
        let mask_byte = mask.get(index % mask.len()).copied().unwrap_or(0);
        xored.push(byte ^ mask_byte);
    }
    sha256(&xored)
}

/// Decode a stored module source (plain, enveloped, or template-wrapped).
///
/// # Errors
/// `INVALID_DOCUMENT` for oversized, blank, or malformed input;
/// `INTEGRITY` for a bad envelope tag or undecodable bytes.
pub fn decode(input: &str) -> ModuleResult<String> {
    if input.len() > MAX_SOURCE_BYTES {
        return Err(ModuleError::new(ModuleFailure::InvalidDocument));
    }
    let text = input.strip_prefix('\u{feff}').unwrap_or(input).trim();
    let source = if let Some(payload) = text.strip_prefix("8SM1.") {
        decode_envelope(payload)?
    } else {
        text.to_string()
    };
    if source.trim().is_empty() {
        return Err(ModuleError::new(ModuleFailure::InvalidDocument));
    }
    unwrap(&without_header(&source)?)
}

fn decode_envelope(payload: &str) -> ModuleResult<String> {
    let bytes = unpack(payload)?;
    if bytes.len() < 32 {
        return Err(ModuleError::new(ModuleFailure::Integrity));
    }
    let key = derive_key();
    let (nonce, rest) = bytes.split_at(16);
    let (tag, ciphertext) = rest.split_at(16);
    let mut tag_input = Vec::with_capacity(key.len() + nonce.len() + ciphertext.len());
    tag_input.extend_from_slice(&key);
    tag_input.extend_from_slice(nonce);
    tag_input.extend_from_slice(ciphertext);
    let expected_tag = &sha256(&tag_input)[..16];
    if !constant_time_eq(tag, expected_tag) {
        return Err(ModuleError::new(ModuleFailure::Integrity));
    }
    let mut seed_input = Vec::with_capacity(key.len() + nonce.len());
    seed_input.extend_from_slice(&key);
    seed_input.extend_from_slice(nonce);
    let seed = sha256(&seed_input);
    let mut plaintext = Vec::with_capacity(ciphertext.len());
    let mut offset = 0;
    let mut counter: u32 = 0;
    while offset < ciphertext.len() {
        let mut block_input = Vec::with_capacity(seed.len() + 4);
        block_input.extend_from_slice(&seed);
        block_input.extend_from_slice(&counter.to_be_bytes());
        let block = sha256(&block_input);
        counter = counter.wrapping_add(1);
        let take = block.len().min(ciphertext.len() - offset);
        for index in 0..take {
            // `take` is bounded by both lengths, so both lookups hit.
            let cipher = ciphertext.get(offset + index).copied().unwrap_or(0);
            let key = block.get(index).copied().unwrap_or(0);
            plaintext.push(cipher ^ key);
        }
        offset += take;
    }
    String::from_utf8(plaintext).map_err(|_| ModuleError::new(ModuleFailure::Integrity))
}

/// Decode the custom alphabet: two symbols per byte, high nibble first.
fn unpack(value: &str) -> ModuleResult<Vec<u8>> {
    let bytes = value.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(ModuleError::new(ModuleFailure::Integrity));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        // Every chunk has exactly two symbols: odd lengths are
        // rejected above.
        let high = ALPHABET
            .iter()
            .position(|b| pair.first() == Some(b))
            .ok_or_else(|| ModuleError::new(ModuleFailure::Integrity))?;
        let low = ALPHABET
            .iter()
            .position(|b| pair.get(1) == Some(b))
            .ok_or_else(|| ModuleError::new(ModuleFailure::Integrity))?;
        out.push(((high << 4) | low) as u8);
    }
    Ok(out)
}

/// Constant-time equality (Kotlin uses `MessageDigest.isEqual`).
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Unwrap a `export const <name> = \`...\`` template-literal wrapper, if
/// present; otherwise return the value unchanged. Handles the same escape
/// sequences as Kotlin's `unwrap` and rejects `${` interpolation.
fn unwrap(value: &str) -> ModuleResult<String> {
    let chars: Vec<char> = value.chars().collect();
    let Some(start) = match_template_prefix(&chars) else {
        return Ok(value.to_string());
    };
    let mut index = start;
    let mut result = String::new();
    while index < chars.len() {
        let Some(character) = chars.get(index).copied() else {
            break;
        };
        index += 1;
        if character == '`' {
            let rest: String = chars.get(index..).unwrap_or(&[]).iter().collect();
            let trimmed = rest.trim();
            let without_semicolon = trimmed.strip_suffix(';').unwrap_or(trimmed);
            if !without_semicolon.trim().is_empty() {
                return Err(ModuleError::new(ModuleFailure::InvalidDocument));
            }
            return Ok(result);
        }
        if character == '$' && chars.get(index) == Some(&'{') {
            return Err(ModuleError::with_stage(
                ModuleFailure::Unsupported,
                ModuleLoadStage::Decode,
            ));
        }
        if character != '\\' {
            result.push(character);
            continue;
        }
        let Some(escaped) = chars.get(index) else {
            return Err(ModuleError::new(ModuleFailure::InvalidDocument));
        };
        let escaped = *escaped;
        index += 1;
        match escaped {
            'n' => result.push('\n'),
            'r' => result.push('\r'),
            't' => result.push('\t'),
            'b' => result.push('\u{8}'),
            'f' => result.push('\u{c}'),
            'v' => result.push('\u{b}'),
            '0' => result.push('\0'),
            '\n' => {}
            '\r' => {
                if chars.get(index) == Some(&'\n') {
                    index += 1;
                }
            }
            'x' | 'u' => {
                let count = if escaped == 'x' { 2 } else { 4 };
                if index + count > chars.len() {
                    return Err(ModuleError::new(ModuleFailure::InvalidDocument));
                }
                let Some(digits) = chars.get(index..index + count) else {
                    return Err(ModuleError::new(ModuleFailure::InvalidDocument));
                };
                let digits: String = digits.iter().collect();
                let code = u32::from_str_radix(&digits, 16)
                    .map_err(|_| ModuleError::new(ModuleFailure::InvalidDocument))?;
                let decoded = char::from_u32(code)
                    .ok_or_else(|| ModuleError::new(ModuleFailure::InvalidDocument))?;
                result.push(decoded);
                index += count;
            }
            other => result.push(other),
        }
    }
    Err(ModuleError::new(ModuleFailure::InvalidDocument))
}

/// Match `^export\s+const\s+[A-Za-z_$][A-Za-z0-9_$]*\s*=\s*`` and return
/// the index just after the opening backtick, or `None` when absent.
fn match_template_prefix(chars: &[char]) -> Option<usize> {
    let mut index = 0;
    let literal = |chars: &[char], index: &mut usize, word: &str| -> bool {
        if chars.len() - *index < word.len() {
            return false;
        }
        for (offset, expected) in word.chars().enumerate() {
            if chars.get(*index + offset) != Some(&expected) {
                return false;
            }
        }
        *index += word.len();
        true
    };
    let skip_ws = |chars: &[char], index: &mut usize| {
        while chars.get(*index).is_some_and(|c| c.is_ascii_whitespace()) {
            *index += 1;
        }
    };
    if !literal(chars, &mut index, "export") {
        return None;
    }
    skip_ws(chars, &mut index);
    if !literal(chars, &mut index, "const") {
        return None;
    }
    skip_ws(chars, &mut index);
    let first = chars.get(index)?;
    if !(first.is_ascii_alphabetic() || *first == '_' || *first == '$') {
        return None;
    }
    index += 1;
    while let Some(c) = chars.get(index) {
        if c.is_ascii_alphanumeric() || *c == '_' || *c == '$' {
            index += 1;
        } else {
            break;
        }
    }
    skip_ws(chars, &mut index);
    if chars.get(index) != Some(&'=') {
        return None;
    }
    index += 1;
    skip_ws(chars, &mut index);
    if chars.get(index) != Some(&'`') {
        return None;
    }
    Some(index + 1)
}

/// Strip leading whitespace and `//` / `/* */` comments.
fn without_header(value: &str) -> ModuleResult<String> {
    let mut index = 0;
    let bytes = value.as_bytes();
    while index < bytes.len() {
        let rest = &value[index..];
        let first = rest.chars().next().unwrap_or(' ');
        if first.is_whitespace() {
            index += first.len_utf8();
        } else if rest.starts_with("//") {
            match rest.find('\n') {
                Some(pos) => index += pos + 1,
                None => index = value.len(),
            }
        } else if rest.starts_with("/*") {
            match rest.get(2..).and_then(|after| after.find("*/")) {
                Some(pos) => index += 2 + pos + 2,
                None => return Err(ModuleError::new(ModuleFailure::InvalidDocument)),
            }
        } else {
            return Ok(value[index..].to_string());
        }
    }
    Err(ModuleError::new(ModuleFailure::InvalidDocument))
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

    /// Key derivation cross-checked against an independent Python
    /// implementation of the same spec (2026-11-19).
    #[test]
    fn derived_key_matches_reference() {
        let key = derive_key();
        let hex: String = key.iter().fold(String::new(), |mut out, b| {
            out.push_str(&format!("{b:02x}"));
            out
        });
        assert_eq!(
            hex,
            "7ad5daf8bba8043469dcb3149e204d25a768ec011d4bd2d27a5f4e510d088104"
        );
    }

    /// Envelope vector built by the same independent Python implementation.
    #[test]
    fn envelope_round_trip() {
        let envelope = "8SM1.888s8p8i8n8e8z8k8x8v8q8r8w8m8h8tkx8zsrniwrtvpmtnehzmrrskzihkeetehmxwiqzxswkqzmmvxnmnhkkkmnvqmvkqmrwvnwhteh8ehxmwpppnihzvnezqqpixrhqvs8rqmpwmhrt8men8hvvk8esqq8qm";
        assert_eq!(
            decode(envelope).unwrap(),
            "export default { searchTracks: async () => [] };"
        );
    }

    #[test]
    fn plain_source_passes_through() {
        assert_eq!(
            decode("  // hello\n/* x */ export default 1; ").unwrap(),
            "export default 1;"
        );
        assert_eq!(decode("export default 1;").unwrap(), "export default 1;");
    }

    #[test]
    fn template_literal_unwrapped() {
        let wrapped = "export const src = `line1\\nline2\\x41`;";
        assert_eq!(decode(wrapped).unwrap(), "line1\nline2A");
        assert_eq!(
            decode("export const s = `a${b}c`;").unwrap_err().failure,
            ModuleFailure::Unsupported
        );
        assert_eq!(
            decode("export const s = `unterminated;")
                .unwrap_err()
                .failure,
            ModuleFailure::InvalidDocument
        );
    }

    #[test]
    fn bad_envelope_rejected() {
        // Odd-length payload.
        assert_eq!(
            decode("8SM1.abc").unwrap_err().failure,
            ModuleFailure::Integrity
        );
        // Too short (< 32 bytes).
        assert_eq!(
            decode("8SM1.8888").unwrap_err().failure,
            ModuleFailure::Integrity
        );
        // Valid envelope with a flipped tag character.
        let mut bad = "8SM1.888s8p8i8n8e8z8k8x8v8q8r8w8m8h8tkx8zsrniwrtvpmtnehzmrrskzihkeetehmxwiqzxswkqzmmvxnmnhkkkmnvqmvkqmrwvnwhteh8ehxmwpppnihzvnezqqpixrhqvs8rqmpwmhrt8men8hvvk8esqq8qm".to_string();
        bad.replace_range(10..11, "s");
        assert_eq!(decode(&bad).unwrap_err().failure, ModuleFailure::Integrity);
    }

    #[test]
    fn blank_and_unterminated_comment_rejected() {
        assert_eq!(
            decode("   ").unwrap_err().failure,
            ModuleFailure::InvalidDocument
        );
        assert_eq!(
            decode("/* never closed").unwrap_err().failure,
            ModuleFailure::InvalidDocument
        );
    }
}
