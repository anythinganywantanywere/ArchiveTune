# atune-ffi (M1)

Single FFI surface to the Kotlin shell. M1: plain `extern "C"`
(`atune_version` / `atune_version_len`) so the Kotlin app can call Rust
on a real arm64 device via `cargo-ndk`. M1b: switch to `uniffi-rs`
proc-macro when the crate is available; keep Kotlin-visible names stable.
