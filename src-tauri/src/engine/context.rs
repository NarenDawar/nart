//! Picks how many tokens of context to give the model on this PC.

use crate::hardware::{HardwareInfo, effective_memory};

const GIB: u64 = 1 << 30;
/// Memory left alone for the app, Windows and the model's working buffers.
const HEADROOM: u64 = GIB * 3 / 2;
/// Context tokens allowed per full GiB of spare memory.
const TOKENS_PER_GIB: u64 = 8192;
const FLOOR: u32 = 2048;
const CEILING: u32 = 32768;

/// Memory budget = free RAM + discrete video memory (the same figure the model
/// recommendation uses, so an integrated chip's carve-out is not counted twice)
/// minus the model file minus 1.5 GiB headroom. Each full GiB of budget allows
/// 8192 tokens. The result is clamped to `[2048, min(model_max, 32768)]` and
/// rounded down to a multiple of 1024. If the model itself allows fewer than
/// 2048 tokens, its own limit is used.
pub fn choose_context_size(model_max: u32, model_file_bytes: u64, hw: &HardwareInfo) -> u32 {
    let upper = model_max.min(CEILING);
    if upper < FLOOR {
        return upper;
    }
    let budget = effective_memory(hw)
        .saturating_sub(model_file_bytes)
        .saturating_sub(HEADROOM);
    let tokens = (budget / GIB).saturating_mul(TOKENS_PER_GIB);
    let tokens = u32::try_from(tokens).unwrap_or(u32::MAX);
    let clamped = tokens.clamp(FLOOR, upper);
    clamped / 1024 * 1024
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{GpuInfo, GpuVendor};

    const GIB_2_5: u64 = GIB * 5 / 2;

    fn hw(avail: u64, gpus: Vec<GpuInfo>) -> HardwareInfo {
        HardwareInfo {
            gpus,
            total_ram_bytes: 32 * GIB,
            available_ram_bytes: avail,
            free_disk_bytes: Some(100 * GIB),
            cpu_name: "Test CPU".into(),
            cpu_threads: 8,
        }
    }

    fn discrete(vram: u64) -> GpuInfo {
        GpuInfo {
            name: "NVIDIA GeForce RTX 3050 Laptop GPU".into(),
            vendor: GpuVendor::Nvidia,
            dedicated_vram_bytes: vram,
            shared_bytes: 8 * GIB,
            integrated: false,
        }
    }

    fn big_hw() -> HardwareInfo {
        hw(24 * GIB, vec![])
    }

    /// 5 GiB available RAM + 0.5 GiB discrete VRAM.
    fn laptop_busy() -> HardwareInfo {
        hw(5 * GIB, vec![discrete(GIB / 2)])
    }

    fn tiny_hw() -> HardwareInfo {
        hw(3 * GIB, vec![])
    }

    #[test]
    fn context_capped_by_model_max() {
        assert!(choose_context_size(8192, GIB_2_5, &big_hw()) <= 8192);
    }

    // laptop_busy(): 5 GiB available RAM + 0.5 GiB VRAM -> budget 1.5 GiB -> 1 full GiB -> 8192
    #[test]
    fn context_shrinks_on_low_memory() {
        assert_eq!(choose_context_size(262_144, GIB_2_5, &laptop_busy()), 8192);
    }

    // big_hw(): 24 GiB available -> clamps to 32768
    #[test]
    fn context_capped_at_32k() {
        assert_eq!(choose_context_size(262_144, GIB_2_5, &big_hw()), 32768);
    }

    // tiny_hw(): 3 GiB available -> negative budget -> floor
    #[test]
    fn context_never_below_floor() {
        assert_eq!(choose_context_size(262_144, GIB_2_5, &tiny_hw()), 2048);
    }

    #[test]
    fn integrated_carve_out_is_not_counted() {
        let mut igpu = discrete(4 * GIB);
        igpu.integrated = true;
        // 5 GiB RAM - 2.5 - 1.5 = 1 GiB -> 8192. A 4 GiB iGPU carve-out must not raise it.
        assert_eq!(
            choose_context_size(262_144, GIB_2_5, &hw(5 * GIB, vec![igpu])),
            8192
        );
    }

    #[test]
    fn small_model_max_is_respected_and_rounded() {
        assert_eq!(choose_context_size(4000, GIB_2_5, &big_hw()), 3072);
        assert_eq!(choose_context_size(1500, GIB_2_5, &big_hw()), 1500);
    }
}
