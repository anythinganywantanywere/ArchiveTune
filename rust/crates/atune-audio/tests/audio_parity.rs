//! M7 parity tests: normalization factor + crossfade plan/curves.
//! Vectors from Kotlin `MusicService` / `CrossfadeHandler` (f32 math).
#![allow(clippy::expect_used, clippy::panic)]
use atune_audio::{
    clamp_crossfade_ms, fade_in, fade_out, normalization_factor, normalization_loudness_db,
    progress, CrossfadePlan, FRAME_MS, IDLE_FRAME_MS, MAX_NORMALIZATION_FACTOR,
    MIN_NORMALIZATION_FACTOR, PREPARE_LEAD_MS,
};

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn normalization_factor_vectors() {
    // 10^(-(-7)/20) = 2.2387 -> clamped to MAX.
    assert!(approx(
        normalization_factor(None, Some(-7.0), true),
        MAX_NORMALIZATION_FACTOR
    ));
    // 10^(3/20) = 1.4125376, inside the clamp range.
    assert!(approx(
        normalization_factor(None, Some(-3.0), true),
        1.4125376
    ));
    assert!(approx(normalization_factor(None, Some(0.0), true), 1.0));
    assert!(approx(
        normalization_factor(None, Some(6.0), true),
        0.5011872
    ));
    // 10^(-1) = 0.1 -> clamped to MIN.
    assert!(approx(
        normalization_factor(None, Some(20.0), true),
        MIN_NORMALIZATION_FACTOR
    ));
    // Perceptual wins over plain loudness.
    assert!(approx(
        normalization_factor(Some(-3.0), Some(20.0), true),
        1.4125376
    ));
    // First finite wins: NaN perceptual falls through to loudness.
    assert!(approx(
        normalization_factor(Some(f64::NAN), Some(6.0), true),
        0.5011872
    ));
    // Disabled / missing / non-finite -> 1.0.
    assert_eq!(normalization_factor(None, Some(-3.0), false), 1.0);
    assert_eq!(normalization_factor(None, None, true), 1.0);
    assert_eq!(
        normalization_factor(Some(f64::NAN), Some(f64::INFINITY), true),
        1.0
    );
    assert_eq!(normalization_loudness_db(None, None), None);
    assert_eq!(
        normalization_loudness_db(Some(-3.0), Some(20.0)),
        Some(-3.0)
    );
}

#[test]
fn crossfade_plan() {
    assert_eq!(PREPARE_LEAD_MS, 10_000);
    assert_eq!(FRAME_MS, 25);
    assert_eq!(IDLE_FRAME_MS, 150);
    let plan = CrossfadePlan::new(Some(355_000), 8_000).expect("plan");
    assert_eq!(plan.trigger_position_ms, 347_000);
    assert_eq!(plan.prepare_at_position_ms(), 337_000);
    // Prepare lead longer than the trigger -> floored at 0.
    let plan = CrossfadePlan::new(Some(12_000), 8_000).expect("plan");
    assert_eq!(plan.trigger_position_ms, 4_000);
    assert_eq!(plan.prepare_at_position_ms(), 0);
    // Unknown duration, zero/negative fade, duration <= fade -> None.
    assert_eq!(CrossfadePlan::new(None, 8_000), None);
    assert_eq!(CrossfadePlan::new(Some(355_000), 0), None);
    assert_eq!(CrossfadePlan::new(Some(8_000), 8_000), None);
    assert_eq!(CrossfadePlan::new(Some(5_000), 8_000), None);
    assert_eq!(clamp_crossfade_ms(20_000), 12_000);
    assert_eq!(clamp_crossfade_ms(8_000), 8_000);
}

#[test]
fn crossfade_curves() {
    assert!(approx(progress(500, 1_000), 0.5));
    assert_eq!(progress(0, 0), 1.0);
    assert_eq!(progress(2_000, 1_000), 1.0);
    assert_eq!(progress(-100, 1_000), 0.0);
    assert!(approx(fade_out(0.0), 1.0));
    assert!(approx(fade_out(0.5), 0.25));
    assert!(approx(fade_out(1.0), 0.0));
    assert!(approx(fade_in(0.0), 0.0));
    assert!(approx(fade_in(0.5), 0.75));
    assert!(approx(fade_in(1.0), 1.0));
    // The two curves always sum to 1 (equal-power-ish crossfade).
    for p in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
        assert!(approx(fade_out(p) + fade_in(p), 1.0));
    }
}
