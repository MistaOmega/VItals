//! Identifies the PC and the runtime, so that only fair comparisons are made.

use std::path::PathBuf;

use vitals_core::run::{Runtime, System};
use vitals_host::Ring;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::System::SystemInformation::GetSystemTime;

pub fn data_dir() -> PathBuf {
    std::env::var_os("VITALS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into())).join("VItals"))
}

fn cpu() -> String {
    use std::arch::x86_64::__cpuid;
    #[allow(unused_unsafe)]
    // SAFETY: every x86-64 processor answers these.
    let text = unsafe {
        if __cpuid(0x8000_0000).eax < 0x8000_0004 {
            return "unknown processor".into();
        }
        (0x8000_0002..=0x8000_0004u32)
            .map(|leaf| __cpuid(leaf))
            .flat_map(|r| [r.eax, r.ebx, r.ecx, r.edx])
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<u8>>()
    };
    String::from_utf8_lossy(&text).trim_matches(['\0', ' ']).to_owned()
}

fn gpu() -> String {
    // SAFETY: every pointer is to a live COM object.
    let adapters = unsafe {
        CreateDXGIFactory1::<IDXGIFactory1>()
            .map(|f| {
                (0..)
                    .map_while(|i| f.EnumAdapters1(i).ok())
                    .filter_map(|a| a.GetDesc1().ok())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    adapters
        .iter()
        // Laptops list an integrated chip too; the game runs on the one with the most memory.
        .max_by_key(|d| d.DedicatedVideoMemory)
        .map(|d| {
            String::from_utf16_lossy(&d.Description)
                .trim_end_matches('\0')
                .to_owned()
        })
        .unwrap_or_else(|| "unknown graphics card".into())
}

pub fn system() -> System {
    let (width, height) = crate::present::size();
    System {
        cpu: cpu(),
        gpu: gpu(),
        width,
        height,
    }
}

pub fn runtime(host: Option<&Ring>) -> Runtime {
    let exe = std::env::current_exe().unwrap_or_default();
    let build = std::fs::read(&exe)
        .map(|b| vitals_core::fingerprint(&b))
        .unwrap_or_default();
    match host.map(Ring::info) {
        Some(info) if !info.name.is_empty() => Runtime {
            name: info.name,
            version: info.version,
            build,
        },
        // Several runtimes ship as larp.exe, and only the build tells them apart.
        _ => {
            let version = build.get(..6).unwrap_or_default().to_owned();
            Runtime {
                name: exe.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                version,
                build,
            }
        }
    }
}

/// UTC, as in `20261225-183000`, so that names sort by time.
pub fn stamp() -> String {
    // SAFETY: it takes no arguments and can't fail.
    let t = unsafe { GetSystemTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}
