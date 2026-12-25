//! Lets a runtime tell the VItals benchmark about each frame.
//!
//! ```no_run
//! vitals_host::init("my-runtime", env!("CARGO_PKG_VERSION"));
//! let begin = vitals_host::now();
//! // swap_chain.Present(..)
//! vitals_host::frame(&vitals_host::Frame { begin, end: vitals_host::now(), ..Default::default() });
//! ```
//!
//! Records go into shared memory named `Local\VItals-1-<pid>`. `frame` does nothing
//! before `init`, or where shared memory isn't available.

mod ring;
mod sys;

pub use ring::{Frame, Info, Kind, Ring};
pub use sys::{frequency, now};

use std::sync::OnceLock;

static RING: OnceLock<Option<Ring>> = OnceLock::new();

/// Returns false when shared memory isn't available. Only the first call has an effect.
pub fn init(name: &str, version: &str) -> bool {
    RING.get_or_init(|| Ring::create_shared(std::process::id(), name, version))
        .is_some()
}

/// Call this only for a Present that succeeded. Any thread may call it, and it never blocks.
#[inline]
pub fn frame(frame: &Frame) {
    if let Some(Some(ring)) = RING.get() {
        ring.push(frame);
    }
}
