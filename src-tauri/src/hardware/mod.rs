//! Hardware detection, a plain-language summary, and model recommendation.

use crate::catalog::Catalog;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[cfg(windows)]
mod gpu_windows;

const GIB: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub dedicated_vram_bytes: u64,
    pub shared_bytes: u64,
    pub integrated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareInfo {
    pub gpus: Vec<GpuInfo>,
    pub total_ram_bytes: u64,
    pub available_ram_bytes: u64,
    pub free_disk_bytes: u64,
    pub cpu_name: String,
    pub cpu_threads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recommendation {
    pub model_id: String,
    pub reason: String,
}

/// Reads RAM, CPU, disk and graphics adapters. `models_dir` picks which drive
/// to measure free space on; it does not need to exist yet.
pub fn detect(models_dir: &Path) -> HardwareInfo {
    use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
    let sys = System::new_with_specifics(
        RefreshKind::nothing()
            .with_memory(MemoryRefreshKind::everything())
            .with_cpu(CpuRefreshKind::nothing()),
    );
    let cpu_name = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_default();
    #[cfg(windows)]
    let gpus = gpu_windows::enumerate();
    #[cfg(not(windows))]
    let gpus = Vec::new();
    HardwareInfo {
        gpus,
        total_ram_bytes: sys.total_memory(),
        available_ram_bytes: sys.available_memory(),
        free_disk_bytes: free_disk_bytes(models_dir),
        cpu_name,
        cpu_threads: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1),
    }
}

/// Free space on the drive holding `dir` (or its nearest existing parent).
fn free_disk_bytes(dir: &Path) -> u64 {
    let mut probe = dir;
    let resolved = loop {
        match probe.canonicalize() {
            Ok(p) => break Some(p),
            Err(_) => match probe.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => probe = parent,
                _ => break None,
            },
        }
    };
    let Some(resolved) = resolved else { return 0 };
    let resolved = strip_verbatim(&resolved);
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|d| resolved.starts_with(strip_verbatim(d.mount_point())))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
        .unwrap_or(0)
}

/// Windows canonical paths start with the verbatim prefix, which sysinfo mount points lack.
fn strip_verbatim(p: &Path) -> std::path::PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix("\\\\?\\") {
        Some(rest) => std::path::PathBuf::from(rest),
        None => p.to_path_buf(),
    }
}

/// Memory sizes as people say them. Windows reports about 15.3 GiB for a
/// "16 GB" laptop because hardware reserves some, so plain rounding says 15.
/// Rule: the smallest common size that is at least `gib - 0.5`; sizes past the
/// list round to the nearest whole GB.
fn round_gb(bytes: u64) -> u64 {
    const COMMON: [u64; 17] = [
        1, 2, 3, 4, 6, 8, 10, 12, 16, 20, 24, 32, 48, 64, 96, 128, 256,
    ];
    let gib = bytes as f64 / GIB as f64;
    COMMON
        .iter()
        .copied()
        .find(|&s| s as f64 >= gib - 0.5)
        .unwrap_or_else(|| gib.round() as u64)
}

fn max_vram(hw: &HardwareInfo) -> u64 {
    hw.gpus
        .iter()
        .map(|g| g.dedicated_vram_bytes)
        .max()
        .unwrap_or(0)
}

/// Memory a model could use: free RAM plus the biggest graphics card's own memory.
fn effective_memory(hw: &HardwareInfo) -> u64 {
    hw.available_ram_bytes + max_vram(hw)
}

fn size_words(effective: u64) -> &'static str {
    if effective < 10 * GIB {
        "small models"
    } else if effective <= 24 * GIB {
        "small and medium models"
    } else {
        "medium and large models"
    }
}

/// "an NVIDIA ...", "an AMD ...", "an Intel ...", "a Radeon ...".
fn with_article(name: &str) -> String {
    let first = name.chars().next().unwrap_or('x').to_ascii_lowercase();
    let spelled_out = name
        .split_whitespace()
        .next()
        .is_some_and(|w| w.len() <= 6 && w.chars().all(|c| c.is_ascii_uppercase()));
    // Initialisms read aloud letter by letter start with a vowel sound for these letters.
    let an = "aeiou".contains(first) || (spelled_out && "nhmrsfxl".contains(first));
    format!("{} {name}", if an { "an" } else { "a" })
}

/// One plain sentence describing the PC.
pub fn summary(hw: &HardwareInfo) -> String {
    let ram = round_gb(hw.total_ram_bytes);
    let words = size_words(effective_memory(hw));
    // The card with the most dedicated memory leads; integrated ones are described as built in.
    match hw.gpus.iter().max_by_key(|g| g.dedicated_vram_bytes) {
        Some(g) if !g.integrated => format!(
            "Your PC has {} with {} GB of graphics memory, which is good for {words}.",
            with_article(&clean_gpu_name(&g.name)),
            round_gb(g.dedicated_vram_bytes)
        ),
        Some(g) => format!(
            "Your PC has {} built into the processor and {ram} GB of memory, which is good for {words}.",
            clean_gpu_name(&g.name)
        ),
        None => format!(
            "Your PC has {ram} GB of memory and no dedicated graphics card, which is good for {words}."
        ),
    }
}

/// Drops trademark marks that Windows puts in adapter names.
fn clean_gpu_name(name: &str) -> String {
    name.replace("(TM)", "")
        .replace("(R)", "")
        .replace(['\u{2122}', '\u{00ae}'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Picks the default model when memory and disk allow it, otherwise the small one.
/// Memory is checked first, so a PC short on both hears about memory.
pub fn recommend(hw: &HardwareInfo, catalog: &Catalog) -> Recommendation {
    let default = catalog.default_model();
    let fallback = catalog.fallback_model();
    let (model, reason) = if effective_memory(hw) < 8 * GIB {
        (
            fallback,
            format!(
                "This PC has about {} GB of free memory, so the smaller {} will run more smoothly.",
                round_gb(effective_memory(hw)),
                fallback.name
            ),
        )
    } else if hw.free_disk_bytes < default.size_bytes + GIB {
        (
            fallback,
            format!(
                "There is not enough free space on this drive for {}, so the smaller {} is suggested.",
                default.name, fallback.name
            ),
        )
    } else {
        (
            default,
            format!(
                "{} fits this PC's memory and free space and gives the best answers it can run well.",
                default.name
            ),
        )
    };
    Recommendation {
        model_id: model.id.clone(),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn gib(n: f64) -> u64 {
        (n * GIB as f64) as u64
    }

    fn base(avail_gib: f64) -> HardwareInfo {
        HardwareInfo {
            gpus: vec![],
            total_ram_bytes: gib(15.3),
            available_ram_bytes: gib(avail_gib),
            free_disk_bytes: 200 * GIB,
            cpu_name: "Test CPU".into(),
            cpu_threads: 16,
        }
    }

    fn fixture_7730u() -> HardwareInfo {
        HardwareInfo {
            gpus: vec![GpuInfo {
                name: "AMD Radeon(TM) Graphics".into(),
                vendor: GpuVendor::Amd,
                dedicated_vram_bytes: 512 * 1024 * 1024,
                shared_bytes: 7 * GIB,
                integrated: true,
            }],
            ..base(9.0)
        }
    }

    fn fixture_3060() -> HardwareInfo {
        HardwareInfo {
            gpus: vec![GpuInfo {
                name: "NVIDIA GeForce RTX 3060".into(),
                vendor: GpuVendor::Nvidia,
                dedicated_vram_bytes: 12 * GIB,
                shared_bytes: 8 * GIB,
                integrated: false,
            }],
            total_ram_bytes: gib(15.9),
            ..base(8.0)
        }
    }

    #[test]
    fn summary_for_integrated_amd_laptop() {
        assert_eq!(
            summary(&fixture_7730u()),
            "Your PC has AMD Radeon Graphics built into the processor and 16 GB of memory, which is good for small models."
        );
    }

    #[test]
    fn summary_for_discrete_nvidia() {
        assert_eq!(
            summary(&fixture_3060()),
            "Your PC has an NVIDIA GeForce RTX 3060 with 12 GB of graphics memory, which is good for small and medium models."
        );
    }

    #[test]
    fn summary_without_a_graphics_card() {
        assert_eq!(
            summary(&base(9.0)),
            "Your PC has 16 GB of memory and no dedicated graphics card, which is good for small models."
        );
    }

    #[test]
    fn summary_size_words_follow_effective_memory() {
        assert!(summary(&base(30.0)).ends_with("medium and large models."));
    }

    #[test]
    fn memory_rounds_to_the_size_people_say() {
        assert_eq!(round_gb(gib(15.3)), 16);
        assert_eq!(round_gb(gib(7.4)), 8);
        assert_eq!(round_gb(gib(31.4)), 32);
        assert_eq!(round_gb(gib(16.0)), 16);
        assert_eq!(round_gb(gib(11.9)), 12);
    }

    #[test]
    fn recommends_default_with_8gb_available() {
        let c = catalog::load();
        let r = recommend(&base(9.0), &c);
        assert_eq!(r.model_id, c.default_model().id);
    }

    #[test]
    fn vram_counts_toward_the_threshold() {
        let c = catalog::load();
        let mut hw = fixture_3060();
        hw.available_ram_bytes = gib(3.0);
        assert_eq!(recommend(&hw, &c).model_id, c.default_model().id);
    }

    #[test]
    fn recommends_fallback_on_low_memory() {
        let c = catalog::load();
        let r = recommend(&base(5.0), &c);
        assert_eq!(r.model_id, c.fallback_model().id);
        assert!(r.reason.contains("memory"), "{}", r.reason);
    }

    #[test]
    fn recommends_fallback_when_disk_too_small() {
        let c = catalog::load();
        let mut hw = base(9.0);
        hw.free_disk_bytes = c.default_model().size_bytes + GIB - 1;
        let r = recommend(&hw, &c);
        assert_eq!(r.model_id, c.fallback_model().id);
        assert!(r.reason.contains("space"), "{}", r.reason);
        hw.free_disk_bytes = c.default_model().size_bytes + GIB;
        assert_eq!(recommend(&hw, &c).model_id, c.default_model().id);
    }

    #[test]
    fn detect_reports_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        let hw = detect(dir.path());
        assert!(hw.total_ram_bytes > 0);
        assert!(hw.available_ram_bytes <= hw.total_ram_bytes);
        assert!(hw.cpu_threads > 0);
        assert!(hw.free_disk_bytes > 0);
        println!("DETECTED: {hw:?}");
        println!("SUMMARY: {}", summary(&hw));
    }

    #[test]
    fn detect_handles_a_missing_models_folder() {
        let dir = tempfile::tempdir().unwrap();
        let hw = detect(&dir.path().join("not").join("created").join("yet"));
        assert!(hw.free_disk_bytes > 0);
    }
}
