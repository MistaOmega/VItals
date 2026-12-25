//! VItals as a ViceHook plugin.
#![cfg(windows)]
#![allow(non_snake_case)]

mod app;
mod flight;
mod game;
mod input_guard;
pub mod present;
mod system;
mod ui;
mod vicehook;

use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{HMODULE, TRUE};
use windows::core::BOOL;

use vicehook::ViceHook;

pub(crate) static HOOK: OnceLock<ViceHook> = OnceLock::new();

fn start(module: usize) -> bool {
    let Some(hook) = ViceHook::find() else { return false };
    if HOOK.set(hook).is_ok() {
        HOOK.get().unwrap().register(module as *mut c_void, script);
    }
    true
}

extern "C" fn script() {
    app::main(HOOK.get().expect("registered after it was found"));
}

/// The pause menu's layout is read once, so the row has to be added this early.
#[unsafe(no_mangle)]
pub extern "C" fn ViceHookOnLoad() {
    if let Some(hook) = HOOK.get() {
        app::add_pause_row(hook);
    }
}

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut c_void) -> BOOL {
    const DETACH: u32 = 0;
    const ATTACH: u32 = 1;
    let module = module.0 as usize;
    match reason {
        ATTACH if !start(module) => {
            // Some runtimes load .asi files themselves, and may load this one before ViceHook.
            std::thread::spawn(move || {
                (0..600).any(|_| {
                    std::thread::sleep(Duration::from_millis(100));
                    start(module)
                })
            });
        }
        DETACH => {
            if let Some(hook) = HOOK.get() {
                hook.unregister(module as *mut c_void);
            }
            present::remove();
        }
        _ => {}
    }
    TRUE
}
