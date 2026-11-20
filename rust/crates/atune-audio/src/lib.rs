//! atune-audio — audio normalization + crossfade logic (M7).
//! Kotlin: `app/.../playback/MusicService.kt`
//! (`calculateAudioNormalizationFactor`,
//! `FormatEntity.normalizationLoudnessDb`) and
//! `app/.../playback/CrossfadeHandler.kt` (`CrossfadePlan`, `progress`,
//! fade curves). Audio sink stays Media3 — this crate holds logic
//! only, no audio I/O.
//!
//! Correction to the migration guide (recorded in `docs/PARITY.md`):
//! the app does **not** measure loudness. There is no EBU R128 /
//! `ebur128` measurement anywhere in Kotlin; `loudnessDb` and
//! `perceptualLoudnessDb` arrive in the Innertube `player` response
//! (`PlayerResponse.playerConfig.audioConfig`, see `atune-innertube`
//! `player.rs`), are stored on `FormatEntity`, and are applied here
//! as a volume factor. The old `loudness_lufs` stub assumed the
//! opposite and was removed. Bit-perfect USB
//! (`app/src/main/cpp/bitperfect/usb_transport.cpp`, 597 lines) is M9,
//! high risk, decision gate — NOT part of M7.

/// Minimum audio-normalization factor
/// (`MusicService.MIN_AUDIO_NORMALIZATION_FACTOR`).
pub const MIN_NORMALIZATION_FACTOR: f32 = 0.25;
/// Maximum audio-normalization factor
/// (`MusicService.MAX_AUDIO_NORMALIZATION_FACTOR`).
pub const MAX_NORMALIZATION_FACTOR: f32 = 1.414;

/// Crossfade prepare lead (`CrossfadeHandler.PREPARE_LEAD_MS`).
pub const PREPARE_LEAD_MS: i64 = 10_000;
/// Crossfade frame delay while playing (`FRAME_MS`).
pub const FRAME_MS: i64 = 25;
/// Crossfade frame delay while paused (`IDLE_FRAME_MS`).
pub const IDLE_FRAME_MS: i64 = 150;

/// Crossfade duration in ms, clamped to the 0..=12000 range the Kotlin
/// handler accepts.
pub fn clamp_crossfade_ms(requested_ms: u32) -> u32 {
    requested_ms.min(12_000)
}

/// `FormatEntity.normalizationLoudnessDb`: first finite value of
/// (perceptual, loudness). Returns `None` when neither is finite.
pub fn normalization_loudness_db(
    perceptual_db: Option<f64>,
    loudness_db: Option<f64>,
) -> Option<f32> {
    [perceptual_db, loudness_db]
        .into_iter()
        .flatten()
        .map(|db| db as f32)
        .find(|db| db.is_finite())
}

/// `MusicService.calculateAudioNormalizationFactor`.
///
/// Disabled, or no finite loudness data → `1.0`. Otherwise
/// `10^(-loudnessDb / 20)`, clamped to
/// [`MIN_NORMALIZATION_FACTOR`]..=[`MAX_NORMALIZATION_FACTOR`]; a
/// non-finite raw factor → `1.0`.
pub fn normalization_factor(
    perceptual_db: Option<f64>,
    loudness_db: Option<f64>,
    enabled: bool,
) -> f32 {
    if !enabled {
        return 1.0;
    }
    let Some(db) = normalization_loudness_db(perceptual_db, loudness_db) else {
        return 1.0;
    };
    let raw = 10f32.powf(-db / 20.0);
    if raw.is_finite() {
        raw.clamp(MIN_NORMALIZATION_FACTOR, MAX_NORMALIZATION_FACTOR)
    } else {
        1.0
    }
}

/// `CrossfadeHandler.CrossfadePlan`: when to start preparing and
/// triggering the fade into the next track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrossfadePlan {
    pub trigger_position_ms: i64,
    pub fade_duration_ms: i64,
}

impl CrossfadePlan {
    /// `CrossfadePlan.triggerPositionMs`: `duration - fade`, or `None`
    /// when the duration is unknown (`None`), the fade is `<= 0`, or
    /// the duration is not longer than the fade.
    pub fn new(duration_ms: Option<i64>, fade_duration_ms: i64) -> Option<Self> {
        let duration_ms = duration_ms?;
        if fade_duration_ms <= 0 || duration_ms <= fade_duration_ms {
            return None;
        }
        Some(Self {
            trigger_position_ms: duration_ms - fade_duration_ms,
            fade_duration_ms,
        })
    }

    /// `prepareAtPositionMs`: `trigger - PREPARE_LEAD_MS`, floored at 0.
    pub fn prepare_at_position_ms(&self) -> i64 {
        (self.trigger_position_ms - PREPARE_LEAD_MS).max(0)
    }
}

/// `CrossfadeHandler.progress`: elapsed/total clamped to `[0, 1]`;
/// a non-positive total reads as finished (`1.0`).
pub fn progress(elapsed_ms: i64, total_ms: i64) -> f32 {
    if total_ms <= 0 {
        return 1.0;
    }
    (elapsed_ms as f32 / total_ms as f32).clamp(0.0, 1.0)
}

/// Outgoing-track volume multiplier during a fade
/// (`(1 - p)^2`, quadratic ease-out).
pub fn fade_out(progress: f32) -> f32 {
    (1.0 - progress) * (1.0 - progress)
}

/// Incoming-track volume multiplier during a fade
/// (`1 - (1 - p)^2`, quadratic ease-in).
pub fn fade_in(progress: f32) -> f32 {
    1.0 - (1.0 - progress) * (1.0 - progress)
}
