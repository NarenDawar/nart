//! A plain Markdown hardware report for beta testers to paste on GitHub.
//!
//! `render` takes a fully gathered [`ReportInput`] so it can be tested without
//! touching the real machine or the database. The command in
//! `commands::settings` collects the values and calls it.

use super::{GpuInfo, GpuVendor, HardwareInfo};

pub struct ReportInput {
    pub app_version: String,
    pub os: String,
    pub hw: HardwareInfo,
    pub engine_build: String,
    pub engine_kind: &'static str, // "Vulkan" | "CUDA" | "CPU"
    pub cpu_only_remembered: bool,
    pub calibration_tokens_per_sec: Option<f32>,
    pub last_model_size_bytes: Option<u64>,
    pub last_model_quant: Option<String>,
    pub context_tokens: Option<u32>,
}

/// One size in GB (bytes / 1024^3) with one decimal.
fn gib(bytes: u64) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = write!(s, "{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0));
    s
}

fn vendor_name(vendor: GpuVendor) -> &'static str {
    match vendor {
        GpuVendor::Nvidia => "NVIDIA",
        GpuVendor::Amd => "AMD",
        GpuVendor::Intel => "Intel",
        _ => "Other",
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn gpu_line(index: usize, gpu: &GpuInfo) -> String {
    let kind = if gpu.integrated {
        "integrated"
    } else {
        "dedicated card"
    };
    format!(
        "- GPU {index}: {}, {}, {} dedicated, {} shared, {kind}",
        gpu.name,
        vendor_name(gpu.vendor),
        gib(gpu.dedicated_vram_bytes),
        gib(gpu.shared_bytes),
    )
}

fn last_model(size: Option<u64>, quant: Option<&str>) -> String {
    match size {
        None => "none".into(),
        Some(bytes) => match quant {
            Some(quant) => format!("{}, {quant}", gib(bytes)),
            None => gib(bytes),
        },
    }
}

/// The report, exactly as it is copied to the clipboard.
pub fn render(r: &ReportInput) -> String {
    let mut lines = vec![
        "## Nart hardware report".to_string(),
        String::new(),
        format!("- Nart version: {}", r.app_version),
        format!("- Windows version: {}", r.os),
        format!("- CPU: {} ({} threads)", r.hw.cpu_name, r.hw.cpu_threads),
        format!("- RAM: {}", gib(r.hw.total_ram_bytes)),
    ];
    if r.hw.gpus.is_empty() {
        lines.push("- GPU: none found".to_string());
    } else {
        for (i, gpu) in r.hw.gpus.iter().enumerate() {
            lines.push(gpu_line(i + 1, gpu));
        }
    }
    lines.push(format!("- Engine: {} ({})", r.engine_build, r.engine_kind));
    lines.push(format!(
        "- CPU-only remembered: {}",
        yes_no(r.cpu_only_remembered)
    ));
    lines.push(format!(
        "- Speed check: {}",
        match r.calibration_tokens_per_sec {
            Some(v) => format!("{v:.1} tokens per second"),
            None => "not run".to_string(),
        }
    ));
    lines.push(format!(
        "- Last used model: {}",
        last_model(r.last_model_size_bytes, r.last_model_quant.as_deref())
    ));
    lines.push(format!(
        "- Context: {}",
        match r.context_tokens {
            Some(n) => format!("{n} tokens"),
            None => "automatic".to_string(),
        }
    ));
    lines.push(String::new());
    lines.push("Nothing here was sent anywhere. You pasted it yourself.".to_string());
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// The pinned llama.cpp build, read from `src-tauri/engine.lock`:
/// the line `build = "b12329"` gives `b12329`.
pub fn engine_build() -> String {
    include_str!("../../engine.lock")
        .lines()
        .find_map(|line| {
            let rest = line.trim().strip_prefix("build")?;
            let value = rest.trim_start().strip_prefix('=')?.trim();
            Some(value.trim_matches('"').to_string())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::GIB;

    fn sample() -> ReportInput {
        ReportInput {
            app_version: "0.1.0".into(),
            os: "Windows 11 Home 26300".into(),
            hw: HardwareInfo {
                gpus: vec![GpuInfo {
                    name: "AMD Radeon(TM) Graphics".into(),
                    vendor: GpuVendor::Amd,
                    dedicated_vram_bytes: 512 * 1024 * 1024,
                    shared_bytes: 8 * GIB,
                    integrated: true,
                }],
                total_ram_bytes: 16 * GIB,
                available_ram_bytes: 8 * GIB,
                free_disk_bytes: None,
                cpu_name: "AMD Ryzen 7 7730U".into(),
                cpu_threads: 16,
            },
            engine_build: "b12329".into(),
            engine_kind: "Vulkan",
            cpu_only_remembered: false,
            calibration_tokens_per_sec: Some(12.3),
            last_model_size_bytes: Some(2_576_980_378),
            last_model_quant: Some("Q4_K_M".into()),
            context_tokens: Some(8192),
        }
    }

    #[test]
    fn report_lists_every_field() {
        let expected = "\
## Nart hardware report

- Nart version: 0.1.0
- Windows version: Windows 11 Home 26300
- CPU: AMD Ryzen 7 7730U (16 threads)
- RAM: 16.0 GB
- GPU 1: AMD Radeon(TM) Graphics, AMD, 0.5 GB dedicated, 8.0 GB shared, integrated
- Engine: b12329 (Vulkan)
- CPU-only remembered: no
- Speed check: 12.3 tokens per second
- Last used model: 2.4 GB, Q4_K_M
- Context: 8192 tokens

Nothing here was sent anywhere. You pasted it yourself.
";
        assert_eq!(render(&sample()), expected);
    }

    #[test]
    fn report_has_no_paths_or_user_name() {
        let text = render(&sample());
        assert!(!text.contains('\\'), "{text}");
        assert!(!text.contains('/'), "{text}");
        assert!(!text.contains(".gguf"), "{text}");
        if let Some(name) = std::env::var("USERNAME").ok().filter(|n| !n.is_empty()) {
            assert!(!text.contains(&name), "{text}");
        }
    }

    #[test]
    fn report_rounds_sizes_to_gib() {
        let mut input = sample();
        input.hw.total_ram_bytes = 17_179_869_184;
        assert!(render(&input).contains("- RAM: 16.0 GB"));
    }

    #[test]
    fn no_gpu_and_nothing_measured() {
        let mut input = sample();
        input.hw.gpus.clear();
        input.calibration_tokens_per_sec = None;
        input.last_model_size_bytes = None;
        input.last_model_quant = None;
        input.context_tokens = None;
        let text = render(&input);
        assert!(text.contains("- GPU: none found"), "{text}");
        assert!(text.contains("- Speed check: not run"), "{text}");
        assert!(text.contains("- Last used model: none"), "{text}");
        assert!(text.contains("- Context: automatic"), "{text}");
    }

    #[test]
    fn engine_build_reads_the_lock() {
        let build = engine_build();
        assert!(build.starts_with('b'), "{build}");
        assert!(!build.is_empty());
    }
}
