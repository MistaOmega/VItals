//! The parts of VItals that don't need the game, so that they can be tested without it.

pub mod diagnosis;
pub mod real;
pub mod report;
pub mod route;
pub mod run;
pub mod stats;

/// FNV-1a. Good enough to tell routes and builds apart, not for security.
pub fn fingerprint(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{hash:016x}")
}
