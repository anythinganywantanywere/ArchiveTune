# ADR 0002 — Gate M9: berhenti di hybrid atau lanjut UI/playback native Rust

- Status: **DIPUTUSKAN 2026-11-19 ~21:47 WIB: Opsi A — berhenti di hybrid.**
  Gate M9 ditutup oleh pemilik sesuai rekomendasi di bawah ini.
- Tanggal: 2026-11-19 (sesudah M8; disusun dari bukti M0–M8)
- Konteks: `docs/ADR/0001-strategy.md` (hybrid strangler-fig), `docs/PARITY.md`
  (M0–M8 selesai kecuali item yang terblokir Q2/Q3/Q4), `docs/AUDIT.md`.

## Pertanyaan

Setelah Rust core selesai (M2–M8) dan shell Kotlin masih memegang UI +
playback, apakah port ini berhenti di hybrid, atau dilanjutkan ke UI
native Rust dan/atau playback native Rust?

## Bukti yang ada saat gate ini ditulis

- Rust core: 9 crate (`atune-core`, `innertube`, `lyrics`, `scrobble`,
  `store`, `sync`, `modules`, `audio`, `queue`) + `atune-ffi` (UniFFI 0.32,
  binding Kotlin ter-generate di `crates/atune-ffi/bindings/kotlin/`).
- Gate: fmt OK, clippy 0 warning, 66 test hijau, `cargo deny` OK,
  `libatune_ffi.so` arm64 306.864 byte.
- Yang terbukti di host: parsing Innertube (search + player), Room open +
  migrasi v1–v33 → v41 tanpa kehilangan data, lyrics, scrobble, modul
  `.arch`, sync, queue, normalisasi audio + crossfade.
- Yang BELUM terbukti: integrasi shell (`.so` + binding belum dipasang ke
  app Kotlin), playback di perangkat, dan semua item yang menunggu Q2/Q3/Q4.
- Koreksi penting dari M7: app tidak mengukur loudness (tidak ada EBU R128
  di Kotlin); bit-perfect USB adalah C++ (`usb_transport.cpp`, 597 baris),
  bukan Kotlin — ia bukan bagian dari UI/playback Kotlin yang hendak
  diganti.

## Opsi A — Berhenti di hybrid (DIREKOMENDASIKAN)

Kotlin shell tetap: Compose UI (146.856 baris), Media3 sink, MediaSession,
notifikasi, Android Auto, ShazamKit, permissions. Rust core tetap di balik
UniFFI. M10 = hapus Kotlin yang sudah diganti, rebrand, docs, lisensi, rilis.

- Biaya: tidak ada biaya baru yang besar. Sisa pekerjaan adalah integrasi
  shell (pasang `.so` + binding, hapus modul Kotlin yang diganti satu per
  satu dengan parity test + verifikasi perangkat) — pekerjaan yang sudah
  direncanakan di AGENT.md, bukan pekerjaan baru.
- Risiko: rendah. Semua API platform (Auto, Cast, MediaSession, EQ sistem,
  dynamic color, Material 3 Expressive) tetap milik platform; tidak ada
  yang ditulis ulang.
- Yang hilang: tidak ada. Ini adalah arsitektur yang direncanakan sejak ADR
  0001, dan ADR 0001 sudah menolak rewrite total sebagai default.

## Opsi B — UI native Rust

Tulis ulang 146.856 baris Compose di Rust (egui atau sejenisnya) +
jembatan JNI untuk semua API platform.

- Biaya: sangat besar. UI adalah produknya: Material 3 Expressive, dynamic
  color, navigasi, animasi, aksesibilitas, Android Auto (tidak ada padanan
  Rust yang matang), ShazamKit (tidak ada padanan Rust), notifikasi +
  MediaSession harus dibangun ulang lewat JNI. Estimasi kasar: berlipat
  dari seluruh M0–M8 digabung, tanpa parity test yang bisa ditulis sebelum
  UI-nya ada.
- Risiko: tinggi. Kehilangan Auto dan Cast praktis pasti; regresi visual
  tidak bisa dideteksi oleh test otomatis; setiap rilis Android baru
  berpotensi mematahkan jembatan JNI yang ditulis tangan.
- Keuntungan yang diklaim: satu bahasa untuk semuanya; ukuran biner lebih
  kecil. Keduanya tidak sebanding dengan biaya di atas untuk app pemutar
  musik yang UI-nya adalah nilai jualnya.

## Opsi C — Playback native Rust, UI tetap Compose

Ganti Media3 sink dengan audio Rust (decode + output + crossfade +
loudness) sambil UI tetap Kotlin.

- Biaya: sedang–besar. Media3 menangani ExoPlayer (decode, cache,
  gapless), audio focus, Bluetooth/A2DP, Cast, EQ sistem, dan
  `MediaSession` — semuanya harus diganti dengan decode Rust
  (mis. symphonia) + output audio Android (AAudio/OpenSL ES via JNI) +
  jembatan MediaSession. Crossfade + normalisasi sudah diport (M7), tapi
  itu logika murni — bukan sink audio.
- Risiko: sedang–tinggi. Regresi paling mungkin terasa di telinga pengguna
  (gapless putus, fokus audio salah, Bluetooth tertunda) dan tidak tertangkap
  test host; verifikasi butuh perangkat + banyak skenario.
- Keuntungan yang diklaim: kontrol penuh atas rantai audio; potensi
  bit-perfect yang lebih bersih.
- Catatan: satu-satunya bagian playback yang *sudah* native adalah
  bit-perfect USB (C++ `usb_transport.cpp`). Ia tidak perlu ditulis ulang
  ke Rust — ia bisa tetap dipakai apa adanya dan dipanggil dari Rust bila
  diperlukan. Menulis ulangnya ke Rust adalah biaya tanpa keuntungan
  fungsional.

## Rekomendasi

**Opsi A — berhenti di hybrid.** Alasannya:

1. ADR 0001 sudah memutuskan ini sebagai default, dengan M9 sebagai gate
   untuk menguji ulang — dan bukti M0–M8 tidak mengubah premisnya: UI dan
   playback adalah API platform, bukan logika portable.
2. Sisa risiko terbesar proyek ini bukan di UI/playback, melainkan di M2
   (ekstraktor, Q3) dan integrasi shell — keduanya diselesaikan di dalam
   hybrid, bukan dengan keluar darinya.
3. Bila suatu saat ada alasan kuat untuk playback native (mis. bit-perfect
   di luar USB), jalurnya adalah Opsi C yang sempit (sink saja, UI tetap),
   bukan Opsi B — dan itu pun keputusan terpisah dengan ADR sendiri.

## Keputusan terbuka (pemilik)

| # | Pertanyaan | Rekomendasi |
|---|---|---|
| M9 | Lanjut UI/playback native Rust, atau berhenti di hybrid? | **DIPUTUSKAN 2026-11-19 ~21:47 WIB: Opsi A — berhenti di hybrid.** Opsi C hanya bila ada kebutuhan playback spesifik, dengan ADR terpisah. Opsi B ditolak. |

## Konsekuensi bila Opsi A diputuskan

- M10 berjalan sesuai rencana: hapus Kotlin yang diganti, rebrand (nama
  masih menunggu keputusan M10), docs, lisensi, rilis.
- `usb_transport.cpp` (bit-perfect) tetap C++ dan tetap dipakai apa adanya;
  tidak ada penulisan ulang ke Rust.
- Bila pemilik memilih Opsi C di kemudian hari, ADR baru ditulis sebelum
  ada kode playback Rust — tidak ada pekerjaan M0–M8 yang terbuang, karena
  logika audio (M7) sudah terisolasi dari sink.
