# ADR 0001 — Strategi migrasi ArchiveTune → Rust (hybrid strangler-fig)

- Status: **DIPUTUSKAN** — semua keputusan pemilik sudah dibuat (lihat §9).
  Q1 = **A** (proyek pribadi, AI boleh, tanpa kontribusi upstream,
  nama & ikon sendiri); Q2 = **A** (hybrid penuh);
  Q3 = **A** (tetap NewPipeExtractor Kotlin selama M2);
  Q4 = **B** (buang `ai` + `podcast`, diputuskan 2026-11-19 ~21:50 WIB,
  diubah ~22:05 WIB);
  M9 = **A** (berhenti di hybrid, ADR 0002).
- Tanggal: 2026-11-19 (M0)
- Konteks: `docs/AUDIT.md` (clone HEAD `41a1f45d`, 2026-11-18)

## Keputusan (yang diusulkan)

Hybrid strangler-fig, sesuai AGENT.md §2: Kotlin shell (Compose UI, Media3 sink,
MediaSession, Auto, permissions) + Rust core lewat UniFFI (innertube, lyrics,
scrobble, db, sync, modules, DSP, queue). **Bukan rewrite total.**

## Alasan

1. UI Compose (146.856 baris), MediaSession, notifikasi, Android Auto, dynamic
   color, dan ShazamKit adalah API platform Android; tidak ada padanan Rust
   yang matang. Menulis ulang UI di Rust berarti kehilangan Material 3
   Expressive dan Auto.
2. Kode portable (non-UI) hanya ≈ 60–70k baris dari total ≈ 282k baris
   tulis tangan — bagian yang layak dipindah terisolasi dengan cukup jelas
   (`core`, `lyrics/*`, `lastfm`, `spotifycore`, `modules`, Room, DSP).
3. `core` (Innertube) sudah berbentuk modul Gradle terpisah dengan permukaan
   API yang relatif kecil (102 berkas, 11.763 baris) — titik strangler-fig
   yang alami: ganti implementasi di balik interface yang sama, satu
   milestone per modul, parity test per modul.
4. Risiko terbesar terkonsentrasi di satu tempat (M2: ekstraktor NewPipe —
   tidak ada padanan Rust; signature/n-param Innertube rapuh dan berubah
   tanpa pemberitahuan). Hybrid memungkinkan M2 ditunda/diganti strategi
   (tetap panggil NewPipeExtractor dari Kotlin) tanpa membatalkan modul lain.

## Alternatif yang ditolak

- **Rewrite total (UI + playback native Rust):** ditolak sebagai default.
  Biaya: kehilangan Auto, Cast, MediaSession, EQ sistem, bit-perfect/DAC;
  tidak ada runtime UI Rust yang setara Compose. Diputuskan ulang di M9
  (decision gate), default TIDAK.
- **Tetap Kotlin sepenuhnya:** ditolak — itu bukan proyek ini; pemilik
  meminta migrasi Rust untuk bagian jaringan/parsing/persistensi.
- **Fork + kontribusi upstream:** ditolak oleh keputusan Q1 = A dan oleh
  kebijakan `.NO_AI` upstream. Hasil port adalah proyek terpisah (GPLv3,
  nama/ikon/package id sendiri).

## Konsekuensi

- Binding: `uniffi-rs` (proc-macro), runtime `tokio`, HTTP `reqwest`
  (rustls), `serde`, `thiserror` di library / `anyhow` hanya di bin/tools.
- Satu crate/modul per milestone, satu commit kecil per task; Kotlin tidak
  dihapus sebelum ekuivalen Rust lulus parity test dan verifikasi perangkat.
- Panic tidak boleh melintasi FFI; semua fungsi async publik punya timeout +
  cancellation; `unwrap()`/`expect()` dilarang di jalur produksi.
- Semua dependency Rust harus kompatibel GPLv3 (`cargo deny check licenses`).

## Keputusan terbuka (pemilik)

| # | Pertanyaan | Rekomendasi awal (untuk diputuskan pemilik) |
|---|---|---|
| Q2 | Scope: hybrid penuh atau sebagian modul? | **DIPUTUSKAN 2026-11-19 ~21:47 WIB: A — hybrid penuh**, urutan M2–M5 dulu (innertube, store, lyrics, scrobble); M6–M8 setelah parity keempatnya hijau. Bila waktu menipis, potong dari M6 (`together`/modul `.arch`), bukan dari M2–M5. |
| Q3 | Ekstraktor YouTube: tulis ulang di Rust, atau tetap NewPipeExtractor dari Kotlin selama M2? | **DIPUTUSKAN 2026-11-19 ~21:47 WIB: A — tetap panggil NewPipeExtractor dari Kotlin selama M2** (jalur aman): seam-nya sempit — hanya satu berkas, `core/.../innertube/pages/NewPipe.kt` (205 baris), memakai `YoutubeJavaScriptPlayerManager` (signature decipher) lewat custom OkHttp Downloader; sisa klien Innertube (102 berkas) tidak bergantung pada NewPipe. Tulis ulang decipher di Rust dipertimbangkan lagi setelah paritas M2, atau di gate M9 — bukan bagian dari M2. |
| Q4 | Fitur dibuang: `together`, `ai`, `recap`, `podcast`, `canvas`, bit-perfect USB? | **DIPUTUSKAN 2026-11-19 ~21:50 WIB, diubah ~22:05 WIB: B — buang `ai` dan `podcast`.** `ai` (1.163 baris, terjemahan lirik via LLM) dibuang — butuh provider + API key + jaringan + biaya jalan, dan bisa ditambah lagi nanti sebagai lapisan tipis. `podcast` (565 baris) dibuang atas permintaan pemilik 2026-11-19 ~22:05 WIB; port Rust-nya sempat dimulai lalu dihentikan sebelum ada berkas yang ditulis, workspace terverifikasi bersih. **Dipertahankan: `together` (2.772 baris — server Ktor di perangkat + host WebSocket; port Rust baru), `recap` (852 baris, hitungan lokal di atas `song.db` — sudah diport, crate `atune-recap`), `canvas` (1.310 baris, modul Gradle sendiri, murni UI — tetap di shell Kotlin, tanpa port Rust), bit-perfect USB (597 baris C++ — tetap C++ apa adanya, tanpa port Rust). Widget/cast/aod/equalizer/downloads/sponsorblock tetap di shell Kotlin, jadi tidak ada biaya Rust. |
| — | Nama baru proyek | **DIPUTUSKAN 2026-11-19 ~21:15 WIB: `anythinganywantanywere`** — handle GitHub pemilik (awalnya diketik `anythingnanywantanywere`, dikonfirmasi sebagai handle lewat pilihan). Nama kerja `atune` (prefix crate) tetap sebagai nama internal; nama rebrand dipakai untuk identitas yang menghadap keluar: package binding Kotlin (`uniffi.toml`), nama klien ListenBrainz (`SUBMISSION_CLIENT`), dan nanti applicationId/label/ikon shell Android di M10. User-Agent wire ke provider lirik/Last.fm **tidak** diubah — itu string paritas persis Kotlin, bukan branding aplikasi. |

## Catatan

- Keputusan Q1 = A dicatat di `docs/AUDIT.md` §1 dan §9.
- Bila pemilik menolak rekomendasi Q3 (tetap Kotlin dulu) dan memilih tulis
  ulang ekstraktor langsung di M2, ekspektasi waktu M2 naik tajam dan
  acceptance M2 ("parity fixture 100%") harus dibatasi ke endpoint yang
  dipakai app + fixture terekam, bukan ke seluruh permukaan NewPipeExtractor.
