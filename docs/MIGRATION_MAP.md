# MIGRATION_MAP.md — Kotlin → Rust (terverifikasi dari clone HEAD 41a1f45d)

Sumber: `~/workspace/clones/ArchiveTune` (fork `anythinganywantanywere/ArchiveTune`,
sinkron dengan `rukamori/ArchiveTune`, HEAD `41a1f45d`, 2026-11-18).
Total Kotlin tulis tangan ≈ 282.446 baris / 994 berkas (532.574 − 250.128 baris
data ikon generate di `IconPack`). Struktur Rust: `../rust/`.

## Peta crate

| Rust crate | Milestone | Sumber Kotlin | Berkas / baris |
|---|---|---|---|
| `atune-core` | M1 | — (kosakata bersama) | — |
| `atune-innertube` | M2 | `core/` | 102 / 11.763 |
| `atune-store` | M3 | `app/.../db/` | 40 / 4.864 |
| `atune-lyrics` | M4 | `lyrics/*` (11 provider) + `app/.../lyrics/` | 49 + 29 / 9.560 + 3.731 |
| `atune-scrobble` | M5 | `lastfm/` + ListenBrainz | 2 / 346 (+ wiring app) |
| `atune-sync` | M6 | `spotifycore/` + `app/.../backup/` | 15 + 8 / 2.750 + 824 |
| `atune-modules` | M6 | `modules/` + `MODULES.md` | 11 / 2.052 |
| `atune-audio` | M7 | `playback/CrossfadeHandler.kt` + loudness | sebagian dari 57 berkas playback |
| `atune-queue` | M8 | `playback/queues/` + `QueueRepository.kt` | 8 + 1 |
| `atune-ffi` | M1 | UniFFI surface tunggal | — |

## Tetap Kotlin (platform-only, tanpa padanan Rust matang)

`ui/` 252 berkas / 146.856 baris (Compose + Material 3 Expressive), Media3 /
MediaSession / notifikasi, Android Auto, ShazamKit (proprietari), permissions
(`RECORD_AUDIO` + foreground service mic), dynamic color, widget, AOD, cast,
equalizer sistem, downloads, sponsorblock.

## Rekomendasi buang dari port v1 (ADR 0001 Q4, menunggu pemilik)

`together/` (14 / 2.772 — server Ktor + WebSocket di perangkat), `ai/` (8 /
1.163), `recap/` (7 / 852), `podcast/` (5 / 565), `canvas/` modul (9 / 1.310),
bit-perfect USB `app/src/main/cpp/bitperfect/usb_transport.cpp` (597 baris, M9).

## Seam kritis

- **NewPipeExtractor (M2):** hanya `core/.../innertube/pages/NewPipe.kt`
  (205 baris) yang memakainya — `YoutubeJavaScriptPlayerManager`
  (signature decipher, throttling-param). Rekomendasi: tetap di Kotlin
  selama M2 (ADR 0001 Q3).
- **DB (M3):** 27 skema JSON v1–22, 25, 27, 29, 32, 33; 21 berkas `@Entity`.
- **Modul `.arch` (M6):** `MODULES.md` 806 baris — spesifikasi lengkap.
- **Jangan salin:** `app/persistent-debug.keystore` (ter-commit, debug),
  aset branding/nama/logo (bukan GPLv3), key tertanam bila ada (periksa
  dulu: `App.kt`, `PreferenceKeys.kt`, `LastFMSettings`, `AiIntegrationSettings`).
