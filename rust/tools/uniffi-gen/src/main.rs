//! Generate UniFFI Kotlin bindings for `atune-ffi` from the built cdylib.
//! The standalone `uniffi-bindgen` CLI is not published on crates.io for
//! uniffi 0.32, so this bin drives the `uniffi_bindgen` library API
//! (`bindings::kotlin::generate`) directly.
//!
//! Usage: `cargo run -p uniffi-gen -- <path/to/libatune_ffi.so> <out-dir>`
//! The cdylib must be built first (`cargo build -p atune-ffi` for host,
//! or `cargo ndk ... -p atune-ffi` for the arm64 .so the shell loads).
#![forbid(unsafe_code)]
use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use uniffi_bindgen::bindings::{GenerateOptions, TargetLanguage};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let library = args
        .next()
        .context("usage: uniffi-gen <lib.so> <out-dir>")?;
    let out_dir = args
        .next()
        .context("usage: uniffi-gen <lib.so> <out-dir>")?;
    uniffi_bindgen::bindings::generate(GenerateOptions {
        languages: vec![TargetLanguage::Kotlin],
        source: Utf8PathBuf::from(library),
        out_dir: Utf8PathBuf::from(&out_dir),
        config_override: None,
        format: false,
        crate_filter: Some("atune_ffi".to_string()),
        metadata_no_deps: false,
    })
    .context("generate Kotlin bindings")?;
    println!("Kotlin bindings written to {out_dir}");
    Ok(())
}
