//! Keeps the player's input from the game while VItals is open.
//!
//! ViceHook's block only lasts one frame, and scripts miss some frames. In those,
//! the d-pad would reach the phone and the radio. So the block is renewed on
//! every present too, for a short time after each script tick. It has to lapse
//! when scripts stop, or the player couldn't use the pause menu.

use std::sync::atomic::{AtomicU64, Ordering::*};

use vitals_host::{frequency, now};

use crate::vicehook::ViceHook;

static HOLD_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Call this on every script tick for as long as the game must get no input.
pub fn hold(hook: &ViceHook) {
    HOLD_UNTIL.store(now() + frequency() / 4, Relaxed);
    hook.block_input();
}

pub fn release() {
    HOLD_UNTIL.store(0, Relaxed);
}

/// Any thread.
pub fn presented() {
    if now() < HOLD_UNTIL.load(Relaxed)
        && let Some(hook) = crate::HOOK.get()
    {
        hook.block_input();
    }
}
