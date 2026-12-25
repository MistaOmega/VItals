//! Times the game's frames as they are handed to Windows, on any runtime.
//!
//! All DXGI swap chains share one method table. That is why hooking a
//! throwaway swap chain also catches the game's.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use vitals_host::{Frame, Ring, frequency, now};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
    MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongW, WS_EX_LAYERED, WS_EX_TRANSPARENT};
use windows::core::{HRESULT, Interface, PCWSTR};

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
type Present1Fn = unsafe extern "system" fn(*mut c_void, u32, u32, *const c_void) -> HRESULT;

const PRESENT: usize = 8;
const PRESENT1: usize = 22;
const DXGI_PRESENT_TEST: u32 = 1;

static TABLE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL1: AtomicUsize = AtomicUsize::new(0);
static CALLS_RUNNING: AtomicU32 = AtomicU32::new(0);
static RING: OnceLock<Ring> = OnceLock::new();

static GAME_CHAIN: AtomicUsize = AtomicUsize::new(0);
static GAME_LAST_SEEN: AtomicU64 = AtomicU64::new(0);
static GAME_PRESENTS: AtomicU32 = AtomicU32::new(0);
static GAME_SIZE: AtomicU64 = AtomicU64::new(0);
static GAME_WINDOW: AtomicUsize = AtomicUsize::new(0);

thread_local!(static IN_PRESENT: Cell<bool> = const { Cell::new(false) });

/// Windows' report on a frame that reached the screen. Times are in ticks, positions in screen refreshes.
#[derive(Clone, Copy)]
pub struct ScreenReport {
    /// Matches [`Frame::id`].
    pub present: u32,
    pub refresh: u32,
    pub latest_refresh: u32,
    pub latest_time: u64,
}

static SCREEN_REPORTS: Mutex<Vec<ScreenReport>> = Mutex::new(Vec::new());

/// Empties the list: each report is returned once.
pub fn take_screen_reports() -> Vec<ScreenReport> {
    std::mem::take(&mut *SCREEN_REPORTS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Returns the present's number. Call it on the thread that presented.
fn report_screen(chain: *mut c_void) -> u64 {
    const KEEP: usize = 4096;
    // SAFETY: called from inside the chain's own Present, so it is alive.
    let Some(chain) = (unsafe { IDXGISwapChain::from_raw_borrowed(&chain) }) else {
        return 0;
    };
    let mut s = DXGI_FRAME_STATISTICS::default();
    let known = unsafe { chain.GetFrameStatistics(&mut s) }.is_ok() && s.SyncQPCTime > 0;
    if let Some(mut list) = SCREEN_REPORTS.try_lock().ok().filter(|l| known && l.len() < KEEP) {
        list.push(ScreenReport {
            present: s.PresentCount,
            refresh: s.PresentRefreshCount,
            latest_refresh: s.SyncRefreshCount,
            latest_time: s.SyncQPCTime as u64,
        });
    }
    unsafe { chain.GetLastPresentCount() }.map_or(0, u64::from)
}

pub fn ring() -> &'static Ring {
    RING.get_or_init(Ring::local)
}

/// In pixels, 0 x 0 before the game's first frame.
pub fn size() -> (u32, u32) {
    let size = GAME_SIZE.load(Relaxed);
    ((size >> 32) as u32, size as u32)
}

/// The refresh rate that the game's monitor is set to.
pub fn monitor_hz() -> Option<f32> {
    let window = HWND(GAME_WINDOW.load(Relaxed) as *mut c_void);
    let mut monitor = MONITORINFOEXW::default();
    monitor.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: both structs are live locals that carry their size, and any window handle is allowed.
    let known = unsafe {
        let handle = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(handle, (&raw mut monitor).cast()).as_bool()
            && EnumDisplaySettingsW(PCWSTR(monitor.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool()
    };
    // Windows uses 0 and 1 for "the default", which says nothing.
    (known && mode.dmDisplayFrequency > 1).then_some(mode.dmDisplayFrequency as f32)
}

/// Overlays present too, and their frames must not count.
fn is_game(chain: *mut c_void, at: u64) -> bool {
    let main = GAME_CHAIN.load(Relaxed);
    if main == chain as usize {
        GAME_LAST_SEEN.store(at, Relaxed);
        // Checked again now and then, because the size can change and addresses get reused.
        const CHECK_EVERY: u32 = 256;
        if !GAME_PRESENTS.fetch_add(1, Relaxed).is_multiple_of(CHECK_EVERY) {
            return true;
        }
    } else if main != 0 && at.saturating_sub(GAME_LAST_SEEN.load(Relaxed)) < frequency() {
        return false;
    }
    // SAFETY: called from inside the chain's own Present, so it is alive.
    let desc = unsafe { IDXGISwapChain::from_raw_borrowed(&chain).and_then(|c| c.GetDesc().ok()) };
    let Some(desc) = desc.filter(|d| !d.OutputWindow.is_invalid()) else {
        return false;
    };
    // SAFETY: any window handle is allowed; a dead one reads as 0.
    let style = unsafe { GetWindowLongW(desc.OutputWindow, GWL_EXSTYLE) } as u32;
    if style & (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) != 0 {
        return false;
    }
    GAME_SIZE.store(
        u64::from(desc.BufferDesc.Width) << 32 | u64::from(desc.BufferDesc.Height),
        Relaxed,
    );
    GAME_WINDOW.store(desc.OutputWindow.0 as usize, Relaxed);
    GAME_CHAIN.store(chain as usize, Relaxed);
    GAME_LAST_SEEN.store(at, Relaxed);
    true
}

fn timed(chain: *mut c_void, flags: u32, call: impl FnOnce() -> HRESULT) -> HRESULT {
    CALLS_RUNNING.fetch_add(1, AcqRel);
    // Present may call Present1 inside itself, which would count one frame twice.
    let nested = IN_PRESENT.replace(true);
    let begin = now();
    let result = call();
    let end = now();
    if !nested {
        IN_PRESENT.set(false);
        if result.0 == 0 && flags & DXGI_PRESENT_TEST == 0 && is_game(chain, begin) {
            crate::input_guard::presented();
            ring().push(&Frame {
                begin,
                end,
                id: report_screen(chain),
                ..Default::default()
            });
        }
    }
    CALLS_RUNNING.fetch_sub(1, AcqRel);
    result
}

unsafe extern "system" fn present(chain: *mut c_void, sync: u32, flags: u32) -> HRESULT {
    // SAFETY: stored before the table pointed here.
    let original: PresentFn = unsafe { std::mem::transmute(ORIGINAL.load(Acquire)) };
    timed(chain, flags, || unsafe { original(chain, sync, flags) })
}

unsafe extern "system" fn present1(chain: *mut c_void, sync: u32, flags: u32, parameters: *const c_void) -> HRESULT {
    // SAFETY: stored before the table pointed here.
    let original: Present1Fn = unsafe { std::mem::transmute(ORIGINAL1.load(Acquire)) };
    timed(chain, flags, || unsafe { original(chain, sync, flags, parameters) })
}

fn method_table() -> windows::core::Result<usize> {
    // A composition chain, because it needs no window.
    // SAFETY: every pointer is to a live local or COM object.
    unsafe {
        let mut device = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.ok_or_else(windows::core::Error::from_thread)?;
        let factory: IDXGIFactory2 = CreateDXGIFactory1()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 8,
            Height: 8,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            ..Default::default()
        };
        let chain = factory.CreateSwapChainForComposition(&device, &desc, None)?;
        Ok(*chain.as_raw().cast::<usize>())
    }
}

/// Fails if another mod changed the entry since `expected` was read.
fn swap(slot: usize, expected: usize, new: usize) -> bool {
    let entry = (TABLE.load(Acquire) + slot * size_of::<usize>()) as *mut c_void;
    let mut old = PAGE_PROTECTION_FLAGS::default();
    // SAFETY: the entry is inside dxgi.dll's method table, written as one aligned word.
    unsafe {
        if VirtualProtect(entry, size_of::<usize>(), PAGE_READWRITE, &mut old).is_err() {
            return false;
        }
        let done = AtomicUsize::from_ptr(entry.cast())
            .compare_exchange(expected, new, AcqRel, Acquire)
            .is_ok();
        let _ = VirtualProtect(entry, size_of::<usize>(), old, &mut old);
        done
    }
}

fn entry(slot: usize) -> usize {
    // SAFETY: the entry is inside dxgi.dll's method table, which is never unloaded while the game presents.
    unsafe { AtomicUsize::from_ptr((TABLE.load(Acquire) + slot * size_of::<usize>()) as *mut usize).load(Acquire) }
}

/// Don't call this on a script fiber: Direct3D may need more stack than it has.
pub fn install() -> Result<(), String> {
    if TABLE.load(Acquire) != 0 {
        return Ok(());
    }
    ring();
    TABLE.store(method_table().map_err(|e| e.message())?, Release);
    for (slot, original, ours) in [
        (PRESENT, &ORIGINAL, present as *const () as usize),
        (PRESENT1, &ORIGINAL1, present1 as *const () as usize),
    ] {
        let theirs = entry(slot);
        original.store(theirs, Release);
        if !swap(slot, theirs, ours) {
            return Err("DXGI's method table can't be changed".into());
        }
    }
    Ok(())
}

/// A mod that hooked Present after us calls through our code, so unloading would crash the game.
pub fn stay_loaded_if_chained() {
    static STAYS: AtomicBool = AtomicBool::new(false);
    if TABLE.load(Acquire) == 0
        || (entry(PRESENT) == present as *const () as usize && entry(PRESENT1) == present1 as *const () as usize)
    {
        return;
    }
    if !STAYS.swap(true, AcqRel) {
        let mut module = HMODULE::default();
        // SAFETY: the address is inside this module.
        let _ = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(present as *const () as *const u16),
                &mut module,
            )
        };
    }
}

/// Waits for running calls to finish, because their code is about to be unloaded.
pub fn remove() {
    if TABLE.load(Acquire) == 0 {
        return;
    }
    swap(PRESENT, present as *const () as usize, ORIGINAL.load(Acquire));
    swap(PRESENT1, present1 as *const () as usize, ORIGINAL1.load(Acquire));
    for _ in 0..200 {
        if CALLS_RUNNING.load(Acquire) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // The last call still has a few instructions to run after it lowers the count.
    std::thread::sleep(Duration::from_millis(5));
}
