//! GPU enumeration through DXGI. Windows only.

use super::{GpuInfo, GpuVendor};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};

const GIB: u64 = 1 << 30;

fn vendor_from_id(id: u32) -> GpuVendor {
    match id {
        0x10DE => GpuVendor::Nvidia,
        0x1002 | 0x1022 => GpuVendor::Amd,
        0x8086 => GpuVendor::Intel,
        _ => GpuVendor::Other,
    }
}

/// Lists hardware graphics adapters. The Microsoft Basic Render Driver (the
/// software adapter) is skipped. Returns an empty list if DXGI is unavailable.
pub fn enumerate() -> Vec<GpuInfo> {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len])
            .trim()
            .to_string();
        let dedicated = desc.DedicatedVideoMemory as u64;
        let shared = desc.SharedSystemMemory as u64;
        out.push(GpuInfo {
            name,
            vendor: vendor_from_id(desc.VendorId),
            dedicated_vram_bytes: dedicated,
            shared_bytes: shared,
            integrated: dedicated < GIB && shared > 0,
        });
    }
    out
}
