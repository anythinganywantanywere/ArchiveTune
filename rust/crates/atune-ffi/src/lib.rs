//! atune-ffi — the single UniFFI surface to the Kotlin shell (M1b).
//!
//! M1 shipped a plain `extern "C"` hello-world because `uniffi` was not
//! in the local registry cache. M1b switches to `uniffi` 0.32
//! proc-macro exports (`#[uniffi::export]` + `setup_scaffolding!`);
//! the old C symbols (`atune_version`/`atune_version_len` as raw
//! `extern "C"` fns) are gone — the Kotlin side now uses the generated
//! bindings in `bindings/kotlin/` (see `tools/uniffi-gen`).
//!
//! Notes:
//! - The standalone `uniffi-bindgen` CLI binary is NOT published on
//!   crates.io for 0.32 (no `[[bin]]` in either the `uniffi` or the
//!   `uniffi_bindgen` crate), so bindings are generated with the
//!   library API through `tools/uniffi-gen` instead of `cargo install`.
//! - Panics must never cross FFI: UniFFI-generated scaffolding handles
//!   that (exported Rust fns only return values/errors through it).
#![forbid(unsafe_code)]

uniffi::setup_scaffolding!();

/// The atune-core version string, e.g. `"0.1.0"`.
#[uniffi::export]
pub fn atune_version() -> String {
    atune_core::version().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_core() {
        assert_eq!(atune_version(), atune_core::version());
    }
}
