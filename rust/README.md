# rust/ — ArchiveTune Kotlin → Rust (hybrid strangler-fig)

Sumber Kotlin: `~/workspace/clones/ArchiveTune` (fork
`anythinganywantanywere/ArchiveTune`, HEAD `41a1f45d`, sinkron dengan
`rukamori/ArchiveTune`). Audit: `../docs/AUDIT.md`. Strategi:
`../docs/ADR/0001-strategy.md` (DRAFT — Q2/Q3/Q4 menunggu pemilik).

## Layout

| Crate | Milestone | Sumber Kotlin | Status |
|---|---|---|---|
| `atune-core` | M1 | tipe domain, error, config | skeleton, compiles |
| `atune-innertube` | M2 | `core/` (102 berkas, 11.763 baris) | skeleton |
| `atune-store` | M3 | `app/.../db/` (40 berkas, 4.864 baris; 27 skema JSON) | skeleton |
| `atune-lyrics` | M4 | `lyrics/*` 11 provider (49 berkas) + `app/.../lyrics/` (29) | skeleton |
| `atune-scrobble` | M5 | `lastfm/` (2 berkas) + ListenBrainz | skeleton |
| `atune-sync` | M6 | `spotifycore/` (15) + backup/restore | skeleton |
| `atune-modules` | M6 | `modules/` (11) + `MODULES.md` | skeleton |
| `atune-audio` | M7 | `CrossfadeHandler.kt`, loudness; `bitperfect/` (M9, risiko tinggi) | skeleton |
| `atune-queue` | M8 | `playback/queues/` (8) + `QueueRepository.kt` | skeleton |
| `atune-ffi` | M1 | UniFFI surface tunggal ke Kotlin | hello-world `extern "C"` |

Tetap Kotlin (tidak dipindah): Compose UI (146.856 baris), MediaSession/
Media3, Android Auto, ShazamKit, permissions, dynamic color.
Dibuang dari port v1 (rekomendasi ADR, menunggu Q4): `together/`, `ai/`,
`recap/`, `podcast/`, `canvas/`, bit-perfect USB.

## Perintah (PATH cargo: `~/.cargo/bin`)

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings 2>&1 | tail -n 60
cargo test --workspace 2>&1 | grep -E "test result|FAILED|panicked|error"
cargo deny check licenses 2>&1 | tail -n 30
# Android arm64 (M1 acceptance: app memanggil fungsi Rust di perangkat):
cargo ndk -t arm64-v8a -o ../../clones/ArchiveTune/app/src/main/jniLibs build --release -p atune-ffi 2>&1 | tail -n 30
```

Aturan (§6 AGENT.md): tanpa `unwrap()`/`expect()` di jalur produksi,
`unsafe` hanya dengan komentar `// SAFETY:`, panic tidak boleh melintasi
FFI, semua fungsi async publik punya timeout + cancellation.
Satu task = satu crate/modul = satu commit kecil. Jangan hapus kode Kotlin
sebelum ekuivalen Rust lulus parity test + verifikasi perangkat.
