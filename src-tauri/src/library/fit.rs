//! Fit estimate for the library badges (spec 6.4.1).
//!
//! A model fits when its file plus the working memory for the chat (the KV
//! cache, which grows with the context size, and a fixed buffer) are within
//! what this PC can give a model (`model_memory`). Speed is only known after
//! the speed check: it is scaled from the measured tokens per second by the
//! ratio of parameter counts. Without a measurement there is no speed and the
//! badge rests on memory alone.
//!
//! The constants are rules of thumb, not measurements. Spec 6.4.1 asks for a
//! check on two GPU classes and on the processor-only path; that check is
//! still open (see the ledger).

use crate::engine::calibrate::Calibration;
use crate::hardware::{HardwareInfo, model_memory};
use serde::Serialize;

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;

/// KV cache bytes per context token, per billion parameters. Dense 4 to 9 B
/// models with grouped-query attention measure about 100 to 150 KiB per
/// token at 4 B; 32 KiB per billion is a little above that on purpose.
pub const KV_BYTES_PER_TOKEN_PER_B: u64 = 32 * KIB;
/// Compute buffers and the engine's own memory, on top of weights and cache.
pub const RUNTIME_OVERHEAD: u64 = 512 * MIB;
/// A model that needs more than this share of model memory squeezes the
/// rest of the PC and is called slow, even when it fits.
pub const TIGHT_FRACTION_PERCENT: u64 = 85;
/// Below this many tokens per second a reply drags (about three words a
/// second is the slowest pace that still reads comfortably).
pub const SLOW_TOKENS_PER_SEC: f32 = 5.0;
/// The context the badge assumes, capped by what the model supports. The
/// engine picks its real context from free memory when it starts.
pub const FIT_CONTEXT_TOKENS: u32 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    RunsWell,
    RunsSlowly,
    TooBig,
}

impl Fit {
    /// The words shown on the badge.
    pub fn label(self) -> &'static str {
        match self {
            Fit::RunsWell => "Runs well",
            Fit::RunsSlowly => "Runs, but slowly",
            Fit::TooBig => "Too big for this PC",
        }
    }
}

/// Memory the model needs to run a chat of `ctx_tokens`.
pub fn memory_needed(file_bytes: u64, ctx_tokens: u32, params_b: f32) -> u64 {
    let per_token = (KV_BYTES_PER_TOKEN_PER_B as f64 * f64::from(params_b.max(0.0))) as u64;
    file_bytes
        .saturating_add(per_token.saturating_mul(u64::from(ctx_tokens)))
        .saturating_add(RUNTIME_OVERHEAD)
}

/// The badge and, when a speed check exists, the estimated tokens per second.
pub fn estimate(
    file_bytes: u64,
    ctx_tokens: u32,
    params_b: f32,
    hw: &HardwareInfo,
    calibration: Option<Calibration>,
) -> (Fit, Option<f32>) {
    let needed = memory_needed(file_bytes, ctx_tokens, params_b);
    let memory = model_memory(hw);
    if needed > memory {
        return (Fit::TooBig, None);
    }
    let speed = calibration.and_then(|c| scaled_speed(&c, params_b));
    let tight = u128::from(needed) * 100 > u128::from(memory) * u128::from(TIGHT_FRACTION_PERCENT);
    let slow = speed.is_some_and(|s| s < SLOW_TOKENS_PER_SEC);
    let fit = if tight || slow {
        Fit::RunsSlowly
    } else {
        Fit::RunsWell
    };
    (fit, speed)
}

/// The measured speed, scaled to a model with `params_b` billion parameters.
/// Writing speed is limited by how much of the model is read for every
/// token, so it falls in proportion to the parameter count. `None` when the
/// check does not say which model it timed.
fn scaled_speed(c: &Calibration, params_b: f32) -> Option<f32> {
    let measured_on = c.model_params_b.filter(|p| *p > 0.0)?;
    (params_b > 0.0 && c.tokens_per_sec > 0.0).then(|| c.tokens_per_sec * measured_on / params_b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{GpuInfo, GpuVendor};

    const GIB: u64 = 1 << 30;

    fn pc(ram_gib: u64, vram_gib: u64) -> HardwareInfo {
        HardwareInfo {
            gpus: if vram_gib == 0 {
                vec![]
            } else {
                vec![GpuInfo {
                    name: "NVIDIA GeForce RTX 3060".into(),
                    vendor: GpuVendor::Nvidia,
                    dedicated_vram_bytes: vram_gib * GIB,
                    shared_bytes: 0,
                    integrated: false,
                }]
            },
            total_ram_bytes: ram_gib * GIB,
            available_ram_bytes: ram_gib * GIB / 2,
            free_disk_bytes: Some(100 * GIB),
            cpu_name: "Test CPU".into(),
            cpu_threads: 8,
        }
    }

    fn measured(tps: f32, params_b: f32) -> Calibration {
        Calibration {
            tokens_per_sec: tps,
            tokens: 64,
            millis: 4000,
            cpu_only: false,
            model_params_b: Some(params_b),
        }
    }

    #[test]
    fn fit_runs_well_small_model_16gb() {
        // The 2 B catalog model on a 16 GB PC with no graphics card.
        let (fit, speed) = estimate(1_280_835_840, 8192, 2.0, &pc(16, 0), None);
        assert_eq!(fit, Fit::RunsWell);
        assert_eq!(speed, None);
        // And with a measurement that shows a comfortable pace.
        let (fit, speed) = estimate(
            1_280_835_840,
            8192,
            2.0,
            &pc(16, 0),
            Some(measured(20.0, 2.0)),
        );
        assert_eq!(fit, Fit::RunsWell);
        assert_eq!(speed, Some(20.0));
    }

    #[test]
    fn fit_too_big_when_over_model_memory() {
        // 16 GB of RAM leaves 12 GiB for a model: a 16 GB file cannot fit.
        let (fit, speed) = estimate(
            16_740_812_704,
            8192,
            27.0,
            &pc(16, 0),
            Some(measured(20.0, 4.0)),
        );
        assert_eq!(fit, Fit::TooBig);
        assert_eq!(speed, None);
        // A card's own memory counts, so the same file fits on a 24 GB card.
        let (fit, _) = estimate(16_740_812_704, 4096, 27.0, &pc(32, 24), None);
        assert_ne!(fit, Fit::TooBig);
        // The working memory counts too: the file alone fits, with the
        // cache for a long context it does not.
        let file = 11 * GIB;
        let hw = pc(16, 0);
        assert_ne!(estimate(file, 2048, 1.0, &hw, None).0, Fit::TooBig);
        assert_eq!(estimate(file, 131_072, 9.0, &hw, None).0, Fit::TooBig);
        // A too-big model has no speed to promise.
        assert_eq!(
            estimate(file, 131_072, 9.0, &hw, Some(measured(20.0, 4.0))).1,
            None
        );
    }

    #[test]
    fn fit_slow_when_estimated_under_threshold() {
        // Measured 12 tokens/s on a 4 B model: a 27 B model scales to about
        // 1.8, under the threshold, even though it fits in 64 GB.
        let hw = pc(64, 0);
        let (fit, speed) = estimate(16_740_812_704, 8192, 27.0, &hw, Some(measured(12.0, 4.0)));
        assert_eq!(fit, Fit::RunsSlowly);
        let speed = speed.unwrap();
        assert!((speed - 12.0 * 4.0 / 27.0).abs() < 1e-4, "{speed}");
        assert!(speed < SLOW_TOKENS_PER_SEC);
        // The 9 B model scales to 5.3: over the threshold, so it runs well.
        let (fit, speed) = estimate(5_680_522_464, 8192, 9.0, &hw, Some(measured(12.0, 4.0)));
        assert_eq!(fit, Fit::RunsWell);
        assert!(speed.unwrap() >= SLOW_TOKENS_PER_SEC);
        // A model that fits but takes most of the memory is slow too.
        let tight = pc(16, 0); // 12 GiB for models
        let (fit, _) = estimate(10 * GIB, 2048, 1.0, &tight, None);
        assert_eq!(fit, Fit::RunsSlowly);
    }

    #[test]
    fn fit_without_calibration_has_no_speed() {
        for params in [0.8f32, 4.0, 27.0] {
            let (_, speed) = estimate(2 * GIB, 8192, params, &pc(32, 0), None);
            assert_eq!(speed, None);
        }
        // A measurement that does not say which model it came from cannot be
        // scaled, so it gives no speed either.
        let mut c = measured(12.0, 4.0);
        c.model_params_b = None;
        let (fit, speed) = estimate(2 * GIB, 8192, 4.0, &pc(32, 0), Some(c));
        assert_eq!(speed, None);
        assert_eq!(fit, Fit::RunsWell);
    }

    #[test]
    fn labels_are_the_plain_words() {
        assert_eq!(Fit::RunsWell.label(), "Runs well");
        assert_eq!(Fit::RunsSlowly.label(), "Runs, but slowly");
        assert_eq!(Fit::TooBig.label(), "Too big for this PC");
    }
}
