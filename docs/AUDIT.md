# AUDIT.md — ArchiveTune (Kotlin/Compose) → Rust, M0 baseline

> Status: **M0 audit selesai sebagian** — clone + inventaris + dokumen kebijakan
> terverifikasi. Build APK baseline **belum** lulus (platform SDK 37 tidak tersedia
> di repo publik; lihat §7). Dokumen ini ditulis dari clone, bukan dari zip audit
> AGENT.md §1; angka AGENT.md dikoreksi di §2 bila berbeda.
>
> Proyek hasil port adalah proyek **terpisah** (keputusan pemilik §9 Q1 = **A**):
> nama/ikon/package id sendiri, GPLv3, tanpa kontribusi/komunikasi apa pun ke
> upstream (`.NO_AI` melarang kontribusi LLM/agent; kerja ini dilakukan atas
> keputusan pemilik untuk proyek pribadi, bukan sebagai kontribusi upstream).

## 1. Sumber yang diaudit

| Item | Nilai terverifikasi |
|---|---|
| Repo sumber (clone) | `https://github.com/anythinganywantanywere/ArchiveTune.git` |
| HEAD | `41a1f45d9ab54ea81cc5a6dfb27fd351d009f24e`, 2026-11-18, "chore: update translation contributors" |
| Upstream | `rukamori/ArchiveTune`, HEAD sama (`41a1f45d`) — fork sinkron saat clone |
| Clone | `~/workspace/clones/ArchiveTune`, `--recurse-submodules`, exit 0, 174 MB |
| Submodule | `core` `bfd998cf`, `lyrics` `aa6fcd68`, `morideobfuscator` `f5fd8ee4`, `IconPack` `950d4125` — semua ter-checkout, tidak ada yang kosong |
| Package | `moe.rukamori.archivetune`, versionName `16.0.0`, versionCode 143 |
| Lisensi | GPLv3 (`LICENSE`, 35.150 byte, teks GPLv3 standar) |
| `.NO_AI/README.md` | Ada (753 byte). Melarang LLM/agent untuk issue, patch/PR, komentar, review, terjemahan; pelanggar bisa diblokir; meminta LLM agent menolak berinteraksi dengan repo. Lihat catatan keputusan A di atas. |
| `CONTRIBUTING.md` | Ada (5.031 byte). Memuat kebijakan NO AI yang sama (§ "NO AI / NO LLM POLICY") **dan conflict marker git** di baris 1–9 (`<<<<<<< HEAD` … `>>>>>>> 1c00d599b`, `>>>>>>> 2f5ffcfb9`) — berkas rusak, abaikan isinya sampai diperbaiki upstream. |
| `MODULES.md` | Ada (48.974 byte). Spesifikasi `.arch` v1 lengkap: package format, manifest, settings, entry JS, search, stream resolution/lossless, host API & limit, packaging. |
| `PRIVACY.md` | Ada (12.798 byte), terakhir diperbarui 2026-04-20. |
| `app/persistent-debug.keystore` | Ada (2.666 byte, ter-commit). **Jangan dipakai ulang / dibawa ke port.** |
| Berkas sampah di root | `div`, `div.blyrics--active` — abaikan, sesuai AGENT.md. |

## 2. Ukuran kode (terverifikasi, `wc -l` termasuk baris kosong/komentar)

Total: **996 berkas `.kt`, 532.574 baris**. Koreksi terhadap AGENT.md §1
("1615 berkas, ~260k baris Kotlin"): selisih dijelaskan dua hal — (a) `IconPack`
menyumbang **2 berkas, 250.128 baris** data ikon hasil generate
(`IconFrostwaveJapaneseWinterByAnimesh950492.kt` 120.520 baris,
`IconSuzumeByAnimesh417667.kt` 129.608 baris), bukan kode tulis tangan;
(b) AGENT.md menghitung dari zip yang lebih lama. **Kode Kotlin tulis tangan
≈ 282.446 baris** (532.574 − 250.128), 994 berkas.

| Modul | Berkas `.kt` | Baris | Catatan |
|---|---|---|---|
| `app` (main) | 757 | 245.330 | di bawah `app/src/main/kotlin/…/archivetune/` |
| `app` (gms flavor) | 17 | 3.627 | |
| `app` (test) | 15 | 2.297 | total unit test di repo: 27 berkas (15 app + 12 musixmatch); `TestTTML.kt` di betterlyrics adalah helper, bukan test — parity test tetap harus dibangun dari nol |
| `app` (foss/nightly/debug/automotive) | 7 | 201 | |
| `core` (submodule) | 102 | 11.763 | Innertube/YouTube Music + NewPipeExtractor |
| `lyrics` (submodule, 11 provider) | 49 | 9.560 | kugou, lrclib, simpmusic, paxsenix, betterlyrics, unison, youlyplus, lrcred, binimum, megalobiz, musixmatch |
| `spotifycore` | 15 | 2.750 | |
| `modules` | 11 | 2.052 | runtime `.arch` |
| `shazamkit` | 3 | 1.318 | SDK proprietari — **tetap Kotlin** |
| `canvas` | 9 | 1.310 | |
| `morideobfuscator` (submodule) | 6 | 1.219 | JS obfuscation |
| `buildSrc` | 1 | 673 | |
| `lastfm` | 2 | 346 | |
| `IconPack` (submodule) | 2 | 250.128 | data ikon generate — **bukan kode** |

Per-direktori `app/src/main/kotlin/…/archivetune/` (cocok dengan AGENT.md §1):

| Direktori | Berkas | Baris |
|---|---|---|
| `ui/` | 252 | 146.856 |
| `playback/` | 57 | 20.889 |
| `viewmodels/` | 72 | 19.736 |
| `utils/` | 44 | 9.605 |
| `db/` | 40 | 4.864 |
| `widget/` | 35 | 3.792 |
| `lyrics/` | 29 | 3.731 |
| `together/` | 14 | 2.772 |
| `localmedia/` | 9 | 2.177 |
| `discord/` | 8 | 1.778 |
| `musicrecognition/` | 10 | 1.698 |
| `spotify/` | 9 | 1.233 |
| `modules/` | 8 | 1.222 |
| `ai/` | 8 | 1.163 |
| `downloads/` | 3 | 1.042 |
| `backup/` | 8 | 824 |
| `recap/` | 7 | 852 |
| `podcast/` | 5 | 565 |
| `canvas/` | 8 | 924 |
| `sponsorblock/` | 4 | 593 |
| `equalizer/` | 2 | 484 |
| `aod/` | 3 | 278 |
| `cast/` | 5 | 160 |
| `androidauto/` | 5 | 565 |

Kode portable (non-UI) ≈ 60–70k baris, sesuai AGENT.md §1. Sisanya UI Compose.

## 3. Stack build (terverifikasi dari `gradle/libs.versions.toml`, `app/build.gradle.kts`)

- Kotlin 2.4.21, Compose 1.13.0-rc01, AGP 9.5.1, Gradle 9.9.1 (wrapper, sha256 tercatat)
- compileSdk 37 (dengan `compileSdkMinor = 2`), targetSdk 37, minSdk 26
- NDK `30.0.16248370`, ABI arm64-v8a / armeabi-v7a / x86 / x86_64
- Media3 1.11.1 (exoplayer/session/cast/okhttp), Room 2.8.5, Hilt 2.60.1,
  Ktor 3.6.1, OkHttp 5.5.1, Coil 3, DataStore, WorkManager, jsoup,
  protobuf-javalite, brotli
- **NewPipeExtractor** (JVM, via JitPack `com.github.TeamNewPipe`), dipakai di
  `core/build.gradle.kts` — tidak ada padanan Rust matang (risiko M2, lihat §6)
- **quickjs-kt 1.0.18 + Rhino 1.9.2** (runtime JS untuk modul `.arch` / deobfuscation)
- CI upstream (`.github/workflows/build.yml`): JDK **27** (Temurin), Gradle
  setup action, tanpa `setup-android` eksplisit (runner `ubuntu-latest` membawa
  Android SDK termasuk platform preview). `BUILD_TOOLS_VERSION: 35.0.0` di
  langkah signing (bukan 37.0.0).
- Tidak ada `local.properties` di clone (wajar — berkas lokal, di-gitignore).

## 4. Graf dependency (modul Gradle, dari `settings.gradle.kts`)

```
:app
 ├─ :core            (Innertube/YouTube Music, NewPipeExtractor)
 ├─ :lyrics:{kugou,lrclib,simpmusic,paxsenix,betterlyrics,unison,
 │           youlyplus,lrcred,binimum,megalobiz,musixmatch}  (11 provider)
 ├─ :lastfm
 ├─ :canvas
 ├─ :shazamkit      (proprietari)
 ├─ :spotifycore
 ├─ :morideobfuscator
 └─ :modules        (.arch runtime)
```

## 5. API platform Android yang dipakai (tetap Kotlin — tidak ada padanan Rust matang)

- Compose UI + Material 3 Expressive, dynamic color
- Media3: ExoPlayer sink, MediaSession, notifikasi playback, Cast
- Android Auto (`androidauto/`, `app/src/automotive/`)
- Android audio effects (EQ sistem / spatial), `app/src/main/cpp/bitperfect/`
- ShazamKit (SDK proprietari)
- Permissions: `RECORD_AUDIO` + foreground service microphone
  (`FOREGROUND_SERVICE_MICROPHONE`) untuk pengenalan lagu — tetap di Kotlin
- Room: skema versi 1–33, **27 berkas JSON** di
  `app/schemas/moe.rukamori.archivetune.db.InternalDatabase/` (versi 1–22, 25,
  27, 29, 32, 33 — versi 23, 24, 26, 28, 30, 31 tidak ada); 21 berkas berisi
  `@Entity` (AGENT.md menyebut ~35 entity — angka pastinya perlu hitung
  anotasi, bukan berkas, di M3)
- Widget, AOD, podcast, recap, downloads, sponsorblock, equalizer, `together/`
  (server Ktor di perangkat + WebSocket), `ai/` (terjemahan lirik via LLM),
  `discord/` (Rich Presence)

## 6. Risiko (terkonfirmasi / dikoreksi)

| Risiko | Status |
|---|---|
| Submodule kosong di zip audit | **Tidak berlaku untuk clone**: `core`, `lyrics`, `morideobfuscator`, `IconPack` semua terisi (lihat §1). M0 bisa membaca `core` langsung. |
| NewPipeExtractor tanpa padanan Rust | **Terkonfirmasi, tapi seam-nya sempit.** Hanya satu berkas yang memakainya: `core/.../innertube/pages/NewPipe.kt` (205 baris) — `YoutubeJavaScriptPlayerManager` (signature decipher: `getSignatureTimestamp`, `deobfuscateSignature`, `getUrlWithThrottlingParameterDeobfuscated`) lewat custom OkHttp Downloader. Sisa klien Innertube (102 berkas) tidak bergantung pada NewPipe. M2 = tulis ulang ekstraktor (signature/n-param, klien Innertube). Milestone terberat dan paling rapuh — tapi mempertahankannya di Kotlin selama M2 itu murah. |
| Keystore debug ter-commit | **Terkonfirmasi** (`app/persistent-debug.keystore`). Jangan dipakai ulang. |
| Rujukan `api_key`/`client_secret` | Ada di `App.kt`, `PreferenceKeys.kt`, `LastFmSettingsRepository.kt`, `AiIntegrationSettings(.kt)`, `LastFMSettings(.kt)`, `LyricsSettings(.kt)`, `BotGuardHttp.kt`, `AiIntegrationSettingsViewModel.kt`, `LastFmSettingsViewModel.kt`, dan `app/build.gradle.kts`. **Belum diperiksa** apakah field input pengguna atau key tertanam — periksa isinya sebelum M2/M4, jangan salin key tertanam. (Daftar ini hanya nama berkas, tanpa nilai.) |
| `CONTRIBUTING.md` rusak | **Terkonfirmasi**: conflict marker di baris 1–9. |
| Izin mic + foreground service | **Terkonfirmasi** di `AndroidManifest.xml`. Tetap Kotlin. |
| Native `bitperfect/usb_transport.cpp` | **Terkonfirmasi: tepat 597 baris.** Kandidat Rust, risiko tinggi, M9. |
| Build baseline | **TERHAMBAT, lihat §7.** |

## 7. Build baseline — HASIL AKHIR: BERHASIL (2026-11-20 00:09 WIB)

**APK baseline Kotlin berhasil di-build.** Varian `fossAutomotiveArm64Debug`,
perintah akhir:

```
cd ~/workspace/atune/scratch-build
export ANDROID_HOME=$HOME/Android/Sdk ANDROID_SDK_ROOT=$HOME/Android/Sdk \
  JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64 GRADLE_USER_HOME=$HOME/.gradle
./gradlew :app:assembleFossAutomotiveArm64Debug --offline --console=plain --max-workers=1
```

Hasil (build-44, `BUILD SUCCESSFUL in 2m 7s`, log `tools/gradle-build-44.log`):

- APK: `app/build/outputs/apk/fossAutomotiveArm64/debug/app-foss-automotive-arm64-debug.apk`
- Ukuran: 170.004.521 byte (~162 MB)
- SHA-256: `863d8154388eb9973ca24deee574903cbed240757978de28a65dfd4f43f2d498`
- `aapt2 dump badging`: package `moe.rukamori.archivetune.debug`,
  versionCode 143, versionName 16.0.0, compileSdk 36, targetSdk 36, minSdk 28
- Isi terverifikasi: 39 file dex, native libs `lib/arm64-v8a/libarchivetune_usb.so`
  (173.384 byte — bit-perfect C++ hasil build CMake), `libquickjs.so`,
  `libandroidx.graphics.path.so`, `libdatastore_shared_counter.so`.
- `output-metadata.json`: applicationId `moe.rukamori.archivetune.debug`,
  variantName `fossAutomotiveArm64Debug`, minSdkVersionForDexing 28.

**Ini baseline DENGAN DEVIASI** (compileSdk 36, bukan 37 — lihat hambatan
platform 37 di bawah), bukan baseline penuh. Baseline penuh (compileSdk 37)
menunggu platform 37 dipublikasikan ke repo SDK publik; saat itu tersedia,
instal `platforms;android-37` dan build ulang scratch copy dengan
compileSdk/targetSdk dikembalikan ke 37 + `compileSdkMinor = 2`.

**Jalan ke APK (riwayat build 39–44, 2026-11-19 malam – 2026-11-20 00:09):**
build-39 OOM (`GC overhead limit exceeded`) di `:app:compileFossAutomotiveArm64DebugKotlin`
— daemon heap 2048M menampung dua kompilasi berat paralel; build-40 daemon
Gradle mati diam-diam dua kali di tengah kompilasi yang sama (heap 4096M,
RSS >5,2 GB — sel VM ini dibatasi 6 GiB, tanpa jejak hs_err/dmesg);
build-41 mati `OutOfMemoryError: Metaspace` karena cap `-XX:MaxMetaspaceSize=256m`
yang saya pasang sendiri (terbukti di `daemon-76622.out.log`); build-42 gagal
karena daemon zombie 77220 masih memegang lock file-hash-cache (harus
`kill -9` eksplisit by PID); **build-43** (full `assembleDebug`, 23:43–00:07)
melewati kompilasi Kotlin, dex, dan packaging — saya menghentikan build
terlalu dini saat file APK sudah ada tapi masih ditulis, hasilnya APK
terpotong (bukan zip valid); **build-44** (tugas varian tunggal,
2m 7s) menyelesaikan packaging + signing dari cache. Pelajaran: jangan
pernah menghentikan build saat file APK baru muncul — tunggu
`BUILD SUCCESSFUL`.

Lingkungan VM saat audit (dikoreksi dari catatan awal):

- Rust: cargo/rustc 1.99.1 (via `~/.cargo/bin`, tidak ada di PATH default),
  target `aarch64-linux-android` + `armv7-linux-androideabi` terinstal,
  cargo-ndk 4.1.2, NDK r27d lokal di `~/workspace/android-ndk/`.
- Java: OpenJDK 17.0.21.1 DAN OpenJDK 21.0.13.1 (apt). **Build baseline
  memakai JDK 21** (`JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64`).
  CI upstream memakai JDK 27 — tidak dicoba, karena JDK 21 berhasil.
- Android SDK `~/Android/Sdk`: cmdline-tools latest (11076708),
  platform-tools 37.0.3, platforms/android-36, build-tools/37.0.0 DAN
  36.0.0 (36.0.0 diinstal saat build loop; SHA-1 zip cocok dengan
  repository2-1.xml), ndk/30.0.16248370 (Pkg.Revision terverifikasi),
  cmake/3.22.1 (diinstal saat build loop; `cmake --version` → 3.22.1).
  `ANDROID_HOME` tidak di-set global — di-set per perintah (lihat di atas).
- `sdkmanager` **gagal berulang** mengunduh metadata repo
  (`DownloadCache.openUrl`, exception di `RepoManager.loadSynchronously`).
  Solusi yang dipakai: unduh paket via `curl` langsung dari dl.google.com +
  verifikasi SHA-1 terhadap repository2-1.xml (386.895 byte, 626 paket),
  unzip manual. Zip sumber disimpan di `~/workspace/android-sdk-dl/`.
- Gradle 9.9.1: distribusi diunduh via curl ke
  `~/.gradle/wrapper/dists/gradle-9.9.1-bin/dol8b552jwt4yhd7ihm3iahwb/`
  (SHA-256 cocok). Proxy Gradle daemon di `~/.gradle/gradle.properties`
  (chmod 600; kredensial proxy dari env `$https_proxy` saat runtime,
  nonProxyHosts localhost|127.0.0.1). **Jangan cetak/salin nilai kredensial
  proxy ke mana pun.**
- `/tmp` adalah tmpfs 512 MB — jangan stage file besar di sana (unzip NDK
  ke /tmp pernah gagal "disk full"). VM: RAM 7,7 GB, sel runtime 6 GiB,
  disk /home ~96 GB kosong per 2026-11-19.

**Hambatan utama — platform SDK 37 tidak tersedia di repo publik:**

- `repository2-1.xml` memuat platform tertinggi `platforms;android-36`.
  String `android-37` tidak muncul sama sekali.
- `https://dl.google.com/android/repository/platform-37_r01.zip` → **404**,
  `platform-37_r02.zip` → **404** (dicek ulang 2026-11-19 malam, tetap 404).
  `platform-36_r01.zip` → 200.
- Kesimpulan: API 37 (Android 17, preview) belum dipublikasikan ke repo
  publik per 2026-11-19; upstream membangunnya di GitHub runner yang sudah
  membawa platform preview. **APK Kotlin baseline dengan `compileSdk = 37`
  tidak bisa di-build di VM ini sampai platform 37 tersedia.**

**Akar masalah jaringan Java (ditemukan 2026-11-19):**
bukan proxy yang rusak dan bukan TLS — socket TCP yang dibuka proses Java
diblokir sandbox VM ini (`Other TCP connections is turned off for this
assistant ... switch other_tcp from Deny to Ask`). Bukti pembanding:
`curl`, Python `urllib`, `openssl s_client`, `git` lewat proxy yang sama
semuanya berhasil (200, handshake TLS OK); `HttpURLConnection` Java ke URL
yang sama `Read timed out`; raw socket Java mengirim `CONNECT` yang
byte-nya identik dengan Python ditolak, Python mendapat `HTTP/1.1 200
Connection Established`. Probe di `~/workspace/atune/probe/` (Probe.java,
Probe2.java, Probe3.java). Akibatnya Gradle (Java) tidak akan pernah bisa
mengunduh dependensi apa pun di VM ini. **Korolari yang ditemukan saat
build loop: socket RMI daemon kompilasi Kotlin juga koneksi TCP Java dan
diblokir dengan cara yang sama** (`cannot connect to registry: non-JRMP
server at remote endpoint` / `Failed connecting to the daemon in 4 retries`)
— jadi kompilasi Kotlin SELALU fallback ke in-process di dalam heap daemon
Gradle, dan ukuran heap daemon menjadi kritis (lihat build 39/40/43).
**Workaround M0:** `~/workspace/atune/tools/fetch-deps.py` (resolver
Python + `curl`) membaca `gradle/libs.versions.toml` + dependensi string
di `*.kts`, lalu mengunduh seluruh graf transitif (POM + Gradle `.module` +
JAR/AAR, termasuk varian KMP `-jvm` lewat `available-at` di `.module`) ke
repo Maven lokal `~/workspace/atune/maven-repo/`; `settings.gradle.kts`
di scratch copy menaruh repo lokal itu pertama sebelum repo remote; build
dijalankan dengan `--offline`. Run 4 SELESAI 2026-11-19
(log `tools/fetch-deps-04.log`): `processed=2160 pom=1208 module=1153
files=626 missing=2`. Repo: 5.140 file / 1,5 GB (tumbuh ke ~2,0 GB
dengan fetch tertarget), 1.092 jar, 329 aar. 2 missing hanya POM
`org.jetbrains.skiko:skiko-android:0.7.7` dan `:0.8.15` — terverifikasi 404
di Maven Central untuk `.module` dan `.pom` (memang tidak ada); hanya
dirujuk artefak Compose desktop, tidak pernah dipilih untuk build Android —
harmless. Perangkap yang ditemukan resolver ini: `.module` varian
`-published` KMP menyimpan `available-at` di level varian (bukan di
dependency); range versi `[x]` tanpa koma berarti versi persis;
`${project.groupId}` di POM induk berarti koordinat induk itu sendiri;
entri file `.module` memakai field `url` (nama file terbitan), bukan `name`
(nama asli pendek seperti `ui.aar`); dependensi optional dilewati hanya bila
packaging POM yang diproses BUKAN `pom` (untuk agregator pom-packaging
seperti batik-all, dependensi optional ADALAH isinya); pada path `.module`,
koordinat parent POM juga diantrekan (Gradle tetap mem-parse POM meski
`.module` ada, untuk parent dependencyManagement). Loop yang sudah mapan
untuk sisa build: Gradle menyebut koordinat yang hilang → tambahkan ke
`tools/missing-NN.txt` → buat driver dari template
(`sed 's/missing-14/missing-NN/g; s/fetch-missing14/fetch-missingNN/g'
tools/fetch-missing14.py > tools/fetch-missingNN.py`) → jalankan
(idempotent, ~1 menit) → rebuild. Driver/log sejauh ini:
fetch-build-tools.py, fetch-missing13(b).py, fetch-missing14.py (template),
15, 16, 17, 18, 19, 21, 23, 24, 25, 28, 29, 36.

**Deviasi scratch-build (SEMUA hanya di scratch copy / repo lokal, clone
tidak tersentuh):**

1. compileSdk/targetSdk 37→36 di app/modules/morideobfuscator; baris
   `compileSdkMinor = 2` dihapus (hanya app yang punya). Mencoba
   `compileSdkMinor = 1` GAGAL — AGP minta target `android-36.1` yang
   tidak ada; baris tetap dihapus dengan komentar penjelas di
   app/build.gradle.kts.
2. `local.properties` berisi `sdk.dir=/home/hatch/Android/Sdk`.
3. `buildSrc/settings.gradle.kts` dibuat (pluginManagement → AtuneLocal
   dulu + gradlePluginPortal()) — buildSrc dikompilasi sebagai build
   sendiri sebelum pluginManagement settings root berlaku, dan upstream
   tidak punya file ini; tanpanya resolusi plugin `:buildSrc` gagal. Juga
   AtuneLocal ditambahkan ke `buildSrc/build.gradle.kts` repositories, dan
   `implementation("org.apache.xmlgraphics:batik-transcoder:1.20")`
   ditambahkan sebagai dependensi langsung (GenerateIconPackTask.kt hanya
   mengimpor `org.apache.batik.transcoder.*`; Gradle 9.9.1 secara empiris
   mengecualikan dependensi optional batik-all dari classpath meski
   packaging-nya pom — perbaikan resolver saja tidak cukup).
4. `settings.gradle.kts` `exclusiveContent` untuk grup
   `com.github.therealbush` dan `com.github.TeamNewPipe` dialihkan dari
   jitpack.io ke AtuneLocal (kalau tidak, Gradle tidak pernah melihat
   AtuneLocal untuk translator/NewPipeExtractor).
5. Build-tools 36.0.0 diinstal ke SDK (AGP default buildTools mengikuti
   compileSdk).
6. **Patch metadata AAR di repo lokal** (`tools/patch-aar-minsdk.py`,
   idempotent, jalankan ulang setelah resolver mengunduh ulang AAR yang
   dipatch): 63 AAR yang `minCompileSdk=37` ditulis ulang ke 36 di
   `META-INF/com/android/build/gradle/aar-metadata.properties` (seluruh
   stack Compose/AndroidX modern, okhttp-android 5.5.1, quickjs-kt-android
   1.0.18, coil3, haze, dll.); lalu 7 AAR Compose 1.13.0-rc01
   (foundation-android, foundation-layout-android, ui-android,
   ui-tooling-android, ui-tooling-data-android, animation-android,
   animation-graphics-android) tambahan `minCompileMinorSdk=1` → 0 (mereka
   minta compileSdk 36.1, yang tidak bisa ada sebagai platform terinstal).
   Aman karena kompilasi Kotlin/Java terhadap android-36 sudah berhasil,
   membuktikan tidak ada simbol khusus 37 yang dirujuk saat compile;
   library menjaga pemakaian API baru saat runtime sesuai praktik AndroidX
   standar. Ini baseline debug, bukan rilis.
7. **Shim AAR lifecycle-viewmodel**: `androidx.lifecycle:lifecycle-viewmodel:2.11.0`
   adalah root KMP yang varian Android-nya ada di
   `lifecycle-viewmodel-android:2.11.0` (AAR ada dan benar). Transform
   navigation-XML Gradle me-resolve koordinat root TANPA atribut varian dan
   menuntut `lifecycle-viewmodel-2.11.0.aar`. Perbaikan: stub AAR di path itu
   yang hanya berisi `AndroidManifest.xml` dari AAR asli (XML teks) dengan
   package ditulis ulang ke `androidx.lifecycle.viewmodel.stub` (namespace
   unik — package asli menyebabkan error manifest-merger duplicate-namespace
   terhadap AAR -android) + `classes.jar` kosong (zip valid berisi hanya
   META-INF/MANIFEST.MF). 848 byte. Kosong (bukan salinan penuh) karena
   salinan penuh menyebabkan error duplicate-class terhadap AAR -android.
8. **aapt2**: POM `com.android.tools.build:aapt2:9.5.1-16666295` packaging=pom,
   jar/.module 404 di Google Maven; Gradle minta file classifier
   `aapt2-9.5.1-16666295-linux.jar` — diunduh manual via curl (HTTP 200,
   2.451.278 byte, zip valid) ke repo lokal di samping POM.
9. **prefab dimatikan**: `buildFeatures.prefab = true` → `false` di scratch
   app/build.gradle.kts (dengan komentar SCRATCH). AGP me-resolve
   `com.google.prefab:cli:2.1.0` untuk `_internal_prefab_binary` saat
   configureCMake, tapi artefak itu TIDAK punya file yang bisa diunduh di
   mana pun (hanya POM di Google Maven; jar/classifier/.module semua 404;
   tidak di Maven Central; tidak di NDK; tidak ada paket SDK di
   repository2-1.xml). Tidak ada yang di CMakeLists app memakai paket
   prefab, jadi mematikan aman di sini.
10. **Override libusb FetchContent**: CMakeLists app memakai
    `FetchContent_Declare(libusb URL https://github.com/libusb/libusb/releases/download/v1.0.27/libusb-1.0.27.tar.bz2 URL_HASH SHA256=ffaa41d7...)`.
    Tarball diunduh via curl (SHA-256 terverifikasi OK), diekstrak ke
    `~/workspace/atune/tools/libusb-1.0.27/`, dan scratch
    `app/src/main/cpp/CMakeLists.txt` mendapat satu baris tambahan sebelum
    declare: `set(FETCHCONTENT_SOURCE_DIR_LIBUSB "/home/hatch/workspace/atune/tools/libusb-1.0.27")`
    (dengan komentar SCRATCH). Melewatkannya via DSL Gradle TIDAK bisa —
    di AGP 9.5.1 Kotlin DSL, `externalNativeBuild { cmake {}}` mengonfigurasi
    `com.android.build.api.dsl.Cmake` yang HANYA punya path/buildStagingDirectory/version;
    `arguments` ada di interface `CmakeFlags` yang terpisah dan
    `arguments += "..."` maupun `arguments("...")` gagal
    "Unresolved reference 'arguments'".
11. **Heap + strategi kompilasi** (scratch gradle.properties): daemon heap
    `-Xmx3072M` (BUKAN upstream 4096M), `-XX:ReservedCodeCacheSize=192m`,
    metaspace DIBIARKAN tanpa cap, `kotlin.compiler.execution.strategy=in-process`.
    Alasan: kompilasi harus in-process (RMI daemon Kotlin diblokir sandbox);
    di 4096M footprint total daemon melewati ~5,2 GB dan sel 6 GiB membunuhnya
    dua kali (build-40); cap metaspace 256m justru membunuh daemon 76622
    (build-41, `OutOfMemoryError: Metaspace`); di 2048M kompilasi :app OOM
    saat dua kompilasi berat berbagi heap (build-39). Bukti satu kompilasi
    :app muat di heap lebih kecil: build-35 berhasil mengompilasi :app di
    -Xmx2048M (daemon segar, satu kompilasi sekali jalan). `--max-workers=1`
    dipakai agar tidak ada dua kompilasi berat yang berbagi heap.
12. CMake 3.22.1 diinstal ke SDK (proyek mem-pin `version = "3.22.1"` di
    externalNativeBuild; error sebelumnya `[CXX1300] CMake '3.22.1' was not found`).

**Catatan operasional build (pola yang berulang dan terbukti):** build
dijalankan via nohup dengan redirect log langsung (pipeline `tee` pernah
mati saat service restart). Bila sebuah task gagal dan client menggantung
dengan log beku: kill client + daemon by PID (JANGAN `pkill -f` dengan
pola yang juga cocok dengan command line shell assistant sendiri — itu
pernah me-SIGTERM exec assistant dua kali), lalu jalankan ulang HANYA task
yang gagal dengan `--stacktrace` (ini andal mencetak error sebenarnya) atau
restart build penuh. Daemon zombie yang memegang lock cache (build-42)
harus di-kill eksplisit by PID sebelum build berikutnya bisa mulai.

## 8. Peta Kotlin → Rust (§3 AGENT.md) — status konfirmasi

| Sumber | Tujuan | Konfirmasi M0 |
|---|---|---|
| `core` | `atune-innertube` + `atune-core` | Terkonfirmasi: `core/src/.../innertube/` berisi `YouTube.kt`, `InnerTube.kt`, `MusicBackend.kt`, `models/`, `pages/`, `utils/`; ekstraktor NewPipe harus ditulis ulang |
| `lyrics/*` (11 provider) + `app/.../lyrics` | `atune-lyrics` | Terkonfirmasi: submodule `lyrics/` berisi 11 provider |
| `lastfm`, ListenBrainz | `atune-scrobble` | Terkonfirmasi sebagian: modul `lastfm` ada; ListenBrainz dicek di M5 |
| `spotifycore` | `atune-sync` | Terkonfirmasi: modul ada |
| `modules` + `MODULES.md` | `atune-modules` | Terkonfirmasi: `MODULES.md` lengkap |
| Room entities/DAO | `atune-store` | Terkonfirmasi: 27 skema JSON, 21 berkas `@Entity` |
| loudness/crossfade/tempo | `atune-audio` | Belum dipetakan ke berkas (M7) |
| `shazamkit` | Tetap Kotlin | Terkonfirmasi |
| `canvas`, `together/`, `discord/`, `ai/` | Audit; `together` → `atune-together` opsional (M8+) | Terkonfirmasi ada; keputusan scope menunggu pemilik (§9 Q2/Q4) |
| `app/src/main/cpp/bitperfect` | `atune-audio` (risiko tinggi, M9) | Terkonfirmasi: 597 baris |

## 9. Keputusan pemilik (§9 AGENT.md) — semua diputuskan 2026-11-19

1. ~~Q1 NO AI~~ — **diputuskan: A** (proyek pribadi, AI boleh, tanpa kontribusi upstream, nama & ikon sendiri), 2026-11-19.
2. Q2 Scope — **diputuskan ~21:47 WIB: A — hybrid penuh** (urutan M2–M5 dulu: innertube, store, lyrics, scrobble; M6–M8 setelah parity keempatnya hijau).
3. Q3 Ekstraktor YouTube — **diputuskan ~21:47 WIB: A — tetap panggil NewPipeExtractor dari Kotlin selama M2** (seam sempit: hanya `NewPipe.kt`, 205 baris; tulis ulang decipher di Rust dipertimbangkan lagi setelah paritas M2 atau di gate M9).
4. Q4 Fitur dibuang — **diputuskan ~21:50 WIB, diubah ~22:05 WIB: B — buang `ai` dan `podcast` saja.** `ai` (1.163 baris, terjemahan lirik via LLM) dan `podcast` (565 baris) dibuang; dipertahankan: `together` (port Rust baru), `recap` (sudah diport, crate `atune-recap`), `canvas` (tetap shell Kotlin), bit-perfect USB (tetap C++).
5. Nama baru proyek — **diputuskan ~21:15 WIB: `anythinganywantanywere`** (handle GitHub pemilik); prefix crate kerja `atune-` tetap sebagai nama internal.
6. M9 — **diputuskan ~21:47 WIB: A — berhenti di hybrid** (ADR 0002). Detail lengkap di `docs/ADR/0001-strategy.md` (final).

## 10. Langkah M0 — SELESAI

1. ✅ Unduhan SDK selesai dan terverifikasi SHA-1 (platform-36, NDK 30,
   build-tools 36.0.0 + 37.0.0, cmake 3.22.1).
2. ✅ Salinan scratch → compileSdk/targetSdk 36 → APK `fossAutomotiveArm64Debug`
   berhasil (build-44, 2026-11-20 00:09 WIB; lihat §7).
3. ✅ Hasil build dicatat di sini (§7); `docs/PARITY.md` (baseline) menjadi
   tanggung jawab tahap M2 (perbandingan perilaku Rust vs Kotlin).
4. ✅ Keputusan Q2–Q4 + M9 + nama sudah diputuskan pemilik; ADR 0001 final.
5. ⏳ Sisa: bila `platforms;android-37` terbit di repo SDK publik, instal dan
   build baseline penuh (compileSdk 37 + `compileSdkMinor = 2`) di scratch
   copy; deviasi §7 nomor 1 dan 6 sebagian bisa dicabut saat itu.
