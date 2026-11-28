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
    /// `None` when the drive could not be identified.
    pub free_disk_bytes: Option<u64>,
    pub cpu_name: String,
    pub cpu_threads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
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
/// `None` when the drive cannot be identified (never reported as zero).
pub fn free_disk_bytes(dir: &Path) -> Option<u64> {
    let mut probe = dir;
    let resolved = loop {
        match probe.canonicalize() {
            Ok(p) => break p,
            Err(_) => match probe.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => probe = parent,
                _ => return None,
            },
        }
    };
    let resolved = strip_verbatim(&resolved);
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|d| resolved.starts_with(strip_verbatim(d.mount_point())))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

/// Windows canonical paths carry a verbatim prefix that sysinfo mount points
/// lack: the verbatim form of `C:\x` becomes `C:\x`, and the verbatim UNC form
/// of `\\srv\share` becomes `\\srv\share`.
fn strip_verbatim(p: &Path) -> std::path::PathBuf {
    const BS: char = '\u{5c}';
    let verbatim = format!("{BS}{BS}?{BS}");
    let unc = format!("{verbatim}UNC{BS}");
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(&unc) {
        std::path::PathBuf::from(format!("{BS}{BS}{rest}"))
    } else if let Some(rest) = s.strip_prefix(&verbatim) {
        std::path::PathBuf::from(rest.to_string())
    } else {
        p.to_path_buf()
    }
}

/// Decides whether an adapter shares system memory (an APU or integrated chip).
///
/// Rule: NVIDIA is always discrete and Apple always integrated. For AMD and
/// Intel, an adapter with under 1 GiB dedicated is integrated; one with more is
/// still integrated unless its name carries a discrete-card marker (Radeon RX,
/// Radeon Pro, Arc A/B series), because a Ryzen can reserve 2 to 4 GiB of RAM
/// as "dedicated". Other vendors keep the plain test: under 1 GiB dedicated
/// and some shared memory.
pub(crate) fn is_integrated(
    vendor: GpuVendor,
    name: &str,
    dedicated_bytes: u64,
    shared_bytes: u64,
) -> bool {
    match vendor {
        GpuVendor::Nvidia => false,
        GpuVendor::Apple => true,
        GpuVendor::Amd | GpuVendor::Intel => dedicated_bytes < GIB || !has_discrete_marker(name),
        GpuVendor::Other => dedicated_bytes < GIB && shared_bytes > 0,
    }
}

/// True for names like "RX 7600", "RX7600", "Radeon Pro W7800", "Arc A770", "Arc B580".
fn has_discrete_marker(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let words: Vec<&str> = n
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    let series = |w: &&str, letters: &[char]| {
        w.len() > 1
            && w.starts_with(|c: char| letters.contains(&c))
            && w[1..].chars().all(|c| c.is_ascii_digit())
    };
    has("rx")
        || words.iter().any(|w| {
            w.len() > 2 && w.starts_with("rx") && w[2..].chars().all(|c| c.is_ascii_digit())
        })
        || (has("radeon") && has("pro"))
        || has("instinct")
        || (has("arc") && words.iter().any(|w| series(w, &['a', 'b'])))
}

/// The common marketed sizes people say for a PC's total memory.
const COMMON_RAM_GB: [u64; 10] = [4, 8, 12, 16, 24, 32, 48, 64, 96, 128];

/// Total memory as people say it. Windows reports about 15.3 GiB for a
/// "16 GB" laptop because hardware reserves some, so plain rounding says 15.
/// Rule: the nearest common size, if within 15 percent; otherwise plain rounding.
fn round_total_ram_gb(bytes: u64) -> u64 {
    let gib = bytes as f64 / GIB as f64;
    let nearest = COMMON_RAM_GB
        .iter()
        .copied()
        .min_by(|a, b| (*a as f64 - gib).abs().total_cmp(&(*b as f64 - gib).abs()))
        .unwrap_or(0);
    if nearest > 0 && (nearest as f64 - gib).abs() <= nearest as f64 * 0.15 {
        nearest
    } else {
        gib.round() as u64
    }
}

/// Plain nearest whole GB, for video memory.
fn round_gb(bytes: u64) -> u64 {
    (bytes as f64 / GIB as f64).round() as u64
}

/// Biggest dedicated video memory among discrete cards. An integrated chip's
/// "dedicated" share is carved out of system RAM, which is counted already.
fn max_vram(hw: &HardwareInfo) -> u64 {
    hw.gpus
        .iter()
        .filter(|g| !g.integrated)
        .map(|g| g.dedicated_vram_bytes)
        .max()
        .unwrap_or(0)
}

/// Memory a model could use: free RAM plus the biggest discrete card's own memory.
pub(crate) fn effective_memory(hw: &HardwareInfo) -> u64 {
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
    let ram = round_total_ram_gb(hw.total_ram_bytes);
    let words = size_words(effective_memory(hw));
    // A discrete card with the most video memory leads; otherwise the integrated chip.
    let discrete = hw
        .gpus
        .iter()
        .filter(|g| !g.integrated)
        .max_by_key(|g| g.dedicated_vram_bytes);
    match discrete.or_else(|| hw.gpus.iter().max_by_key(|g| g.shared_bytes)) {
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
/// Memory is checked first. An unknown free-disk figure is never treated as
/// "full": the choice then rests on memory alone.
pub fn recommend(hw: &HardwareInfo, catalog: &Catalog) -> Recommendation {
    let default = catalog.default_model();
    let fallback = catalog.fallback_model();
    let effective = effective_memory(hw);
    let short_on_disk = |m: &crate::catalog::CatalogModel| {
        hw.free_disk_bytes.is_some_and(|d| d < m.size_bytes + GIB)
    };
    let (model, reason) = if effective < 8 * GIB {
        // Rounded down so the figure never reaches the 8 GB threshold.
        (
            fallback,
            format!(
                "This PC has about {} GB of memory to use, so the smaller {} will run more smoothly.",
                effective / GIB,
                fallback.name
            ),
        )
    } else if short_on_disk(default) {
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
    let reason = if model.id == fallback.id && short_on_disk(fallback) {
        let free = hw.free_disk_bytes.unwrap_or(0);
        let need = (fallback.size_bytes + GIB)
            .saturating_sub(free)
            .div_ceil(GIB);
        format!(
            "{reason} There is not enough free space on this drive even for that one. Free up about {need} GB and try again."
        )
    } else {
        reason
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
            free_disk_bytes: Some(200 * GIB),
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
        assert_eq!(round_total_ram_gb(gib(15.3)), 16);
        assert_eq!(round_total_ram_gb(gib(7.4)), 8);
        assert_eq!(round_total_ram_gb(gib(31.4)), 32);
        assert_eq!(round_total_ram_gb(gib(16.0)), 16);
        assert_eq!(round_total_ram_gb(gib(2.0)), 2);
        assert_eq!(round_total_ram_gb(gib(20.0)), 20);
        assert_eq!(round_gb(gib(11.9)), 12);
        assert_eq!(round_gb(gib(5.4)), 5);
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
        hw.free_disk_bytes = Some(c.default_model().size_bytes + GIB - 1);
        let r = recommend(&hw, &c);
        assert_eq!(r.model_id, c.fallback_model().id);
        assert!(r.reason.contains("space"), "{}", r.reason);
        hw.free_disk_bytes = Some(c.default_model().size_bytes + GIB);
        assert_eq!(recommend(&hw, &c).model_id, c.default_model().id);
    }

    #[test]
    fn detect_reports_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        let hw = detect(dir.path());
        assert!(hw.total_ram_bytes > 0);
        assert!(hw.available_ram_bytes <= hw.total_ram_bytes);
        assert!(hw.cpu_threads > 0);
        assert!(hw.free_disk_bytes.unwrap() > 0);
        println!("DETECTED: {hw:?}");
        println!("SUMMARY: {}", summary(&hw));
    }

    #[test]
    fn detect_handles_a_missing_models_folder() {
        let dir = tempfile::tempdir().unwrap();
        let hw = detect(&dir.path().join("not").join("created").join("yet"));
        assert!(hw.free_disk_bytes.unwrap() > 0);
    }

    fn gpu(name: &str, vendor: GpuVendor, ded_gib: f64, shared_gib: f64) -> GpuInfo {
        GpuInfo {
            name: name.into(),
            vendor,
            dedicated_vram_bytes: gib(ded_gib),
            shared_bytes: gib(shared_gib),
            integrated: is_integrated(vendor, name, gib(ded_gib), gib(shared_gib)),
        }
    }

    #[test]
    fn integrated_rule() {
        let amd = GpuVendor::Amd;
        // Ryzen iGPU with a 4 GiB carve-out is still integrated.
        assert!(is_integrated(
            amd,
            "AMD Radeon(TM) Graphics",
            gib(4.0),
            gib(8.0)
        ));
        assert!(is_integrated(
            amd,
            "AMD Radeon 780M Graphics",
            gib(0.5),
            gib(8.0)
        ));
        assert!(is_integrated(
            GpuVendor::Intel,
            "Intel(R) Arc(TM) Graphics",
            gib(0.1),
            gib(16.0)
        ));
        // Discrete cards.
        assert!(!is_integrated(
            amd,
            "AMD Radeon RX 7600",
            gib(8.0),
            gib(16.0)
        ));
        assert!(!is_integrated(
            amd,
            "AMD Radeon Pro W7800",
            gib(32.0),
            gib(16.0)
        ));
        assert!(!is_integrated(
            GpuVendor::Intel,
            "Intel(R) Arc(TM) A770 Graphics",
            gib(16.0),
            gib(16.0)
        ));
        assert!(!is_integrated(
            GpuVendor::Intel,
            "Intel(R) Arc(TM) B580 Graphics",
            gib(12.0),
            gib(16.0)
        ));
        // NVIDIA is always discrete, even with a small card.
        assert!(!is_integrated(
            GpuVendor::Nvidia,
            "NVIDIA GeForce MX150",
            gib(0.5),
            gib(8.0)
        ));
    }

    #[test]
    fn igpu_carve_out_does_not_add_to_effective_memory() {
        let c = catalog::load();
        let mut hw = base(5.0);
        hw.gpus = vec![gpu("AMD Radeon(TM) Graphics", GpuVendor::Amd, 4.0, 8.0)];
        assert!(hw.gpus[0].integrated);
        assert_eq!(recommend(&hw, &c).model_id, c.fallback_model().id);
        assert!(summary(&hw).contains("built into the processor"));
    }

    #[test]
    fn multi_gpu_uses_the_discrete_card() {
        let c = catalog::load();
        let mut hw = base(3.0);
        hw.gpus = vec![
            gpu("AMD Radeon(TM) Graphics", GpuVendor::Amd, 4.0, 8.0),
            gpu("NVIDIA GeForce RTX 3060", GpuVendor::Nvidia, 12.0, 8.0),
        ];
        assert_eq!(effective_memory(&hw), gib(15.0));
        assert_eq!(recommend(&hw, &c).model_id, c.default_model().id);
        let expected = "Your PC has an NVIDIA GeForce RTX 3060 with 12 GB of graphics memory, which is good for small and medium models.";
        assert_eq!(summary(&hw), expected);
        hw.gpus.reverse();
        assert_eq!(summary(&hw), expected);
    }

    #[test]
    fn reason_never_quotes_a_figure_at_or_above_the_threshold() {
        let c = catalog::load();
        let r = recommend(&base(7.9), &c);
        assert_eq!(r.model_id, c.fallback_model().id);
        assert!(r.reason.contains("about 7 GB"), "{}", r.reason);
        assert!(!r.reason.contains("free memory"));
    }

    #[test]
    fn unknown_disk_recommends_by_memory_only() {
        let c = catalog::load();
        let mut hw = base(9.0);
        hw.free_disk_bytes = None;
        assert_eq!(recommend(&hw, &c).model_id, c.default_model().id);
        hw.available_ram_bytes = gib(5.0);
        let r = recommend(&hw, &c);
        assert_eq!(r.model_id, c.fallback_model().id);
        assert!(!r.reason.contains("space"), "{}", r.reason);
    }

    #[test]
    fn fallback_size_is_checked_against_disk_too() {
        let c = catalog::load();
        let mut hw = base(5.0);
        hw.free_disk_bytes = Some(GIB / 2);
        let r = recommend(&hw, &c);
        assert_eq!(r.model_id, c.fallback_model().id);
        assert!(r.reason.contains("free space"), "{}", r.reason);
        assert!(r.reason.contains("Free up"), "{}", r.reason);
    }

    #[test]
    fn strips_verbatim_prefixes() {
        let bs = '\u{5c}';
        let p = |s: String| std::path::PathBuf::from(s);
        assert_eq!(
            strip_verbatim(&p(format!("{bs}{bs}?{bs}C:{bs}Users"))),
            p(format!("C:{bs}Users"))
        );
        assert_eq!(
            strip_verbatim(&p(format!("{bs}{bs}?{bs}UNC{bs}srv{bs}share{bs}x"))),
            p(format!("{bs}{bs}srv{bs}share{bs}x"))
        );
    }
}
