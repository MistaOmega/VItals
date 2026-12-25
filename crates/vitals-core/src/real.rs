//! Tells the game's own frames from the ones frame generation adds.
//!
//! A generated frame often goes out together with a real one, so the gaps
//! between presents can be 0.5 ms and then 32.8 ms at a steady 30 FPS. The
//! gaps alone say little. The game's frame counter says how many were real.

use crate::run::Detail;

/// One reading of the game's frame counter, `at` seconds into the scene.
#[derive(Clone, Copy, Debug)]
pub struct Count {
    pub at: f32,
    pub frames: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Present {
    /// Seconds into the scene.
    pub at: f32,
    /// Time since the last present.
    pub ms: f32,
    /// Only known when the runtime says so.
    pub generated: Option<bool>,
}

struct Pace {
    ms_per_frame: f32,
    presents_per_frame: f32,
}

/// The pace around one moment, because frame generation can switch on and off within a scene.
fn pace(presents: &[Present], counts: &[Count], at: f32) -> Option<Pace> {
    const REACH: f32 = 1.0;
    const SHORTEST: f32 = 0.25;
    // A game that loads a save resets its counter.
    const MOST_FRAMES: u32 = 100_000;
    // Frames counted before our first present would look as if they had no presents.
    let known_from = presents.first()?.at;
    let from = counts.partition_point(|c| c.at < known_from.max(at - REACH));
    let to = counts.partition_point(|c| c.at <= at + REACH);
    let (first, last) = (counts.get(from)?, counts[..to].last()?);
    let frames = last.frames.wrapping_sub(first.frames);
    let seconds = last.at - first.at;
    if seconds < SHORTEST || frames == 0 || frames > MOST_FRAMES {
        return None;
    }
    let presents_until = |at: f32| presents.partition_point(|p| p.at <= at);
    let shown = presents_until(last.at) - presents_until(first.at);
    Some(Pace {
        ms_per_frame: seconds * 1000.0 / frames as f32,
        presents_per_frame: shown as f32 / frames as f32,
    })
}

/// Whether enough time has passed since the last real frame for this present to complete the
/// next one. Half a present early still counts, because presents never land exactly on time.
fn completes_frame(pace: &Pace, ms_since_last: f32) -> bool {
    const NO_GENERATION: f32 = 1.1;
    let slack = 0.5 / pace.presents_per_frame.round().max(2.0);
    pace.presents_per_frame < NO_GENERATION || ms_since_last >= pace.ms_per_frame * (1.0 - slack)
}

/// Returns the index of each present that completes a real frame. The presents
/// between two of them belong to the later one.
pub fn real_frames(presents: &[Present], counts: &[Count]) -> Vec<usize> {
    let mut ms_since_last = 0.0;
    let mut found = Vec::with_capacity(presents.len());
    for (i, present) in presents.iter().enumerate() {
        ms_since_last += present.ms;
        let complete = match present.generated {
            Some(generated) => !generated,
            None => pace(presents, counts, present.at).is_none_or(|pace| completes_frame(&pace, ms_since_last)),
        };
        if complete {
            found.push(i);
            ms_since_last = 0.0;
        }
    }
    found
}

/// Joins presents into real frames. Also writes each frame's times back to the
/// present that completed it, so that the CSV can show both.
pub fn join(details: &mut [Detail], counts: &[Count]) -> Vec<Detail> {
    let presents: Vec<Present> = details
        .iter()
        .map(|d| Present {
            at: d.at,
            ms: d.ms,
            generated: d.generated,
        })
        .collect();
    let (mut last_group, mut group_start) = (0..0, 0);
    let mut frames = Vec::new();
    for i in real_frames(&presents, counts) {
        let group = &details[group_start..=i];
        let slowest = |part: fn(&Detail) -> Option<f32>| group.iter().filter_map(part).reduce(f32::max);
        let frame = Detail {
            ms: group.iter().map(|d| d.ms).sum(),
            screen_ms: time_on_screen(&details[last_group], group),
            present_ms: group.iter().map(|d| d.present_ms).fold(0.0, f32::max),
            cpu_ms: slowest(|d| d.cpu_ms),
            gpu_ms: slowest(|d| d.gpu_ms),
            copy_ms: slowest(|d| d.copy_ms),
            shader_misses: group.iter().filter_map(|d| d.shader_misses).reduce(|a, b| a + b),
            ..details[i]
        };
        details[i].real_ms = Some(frame.ms);
        details[i].screen_ms = frame.screen_ms;
        last_group = group_start..i + 1;
        group_start = i + 1;
        frames.push(frame);
    }
    frames
}

/// Compares presents at the same place in both groups. Comparing a generated
/// frame with a real one would show lateness that isn't there.
fn time_on_screen(last_group: &[Detail], group: &[Detail]) -> Option<f32> {
    let pairs = last_group.iter().rev().zip(group.iter().rev());
    pairs
        .into_iter()
        .find_map(|(last, this)| Some((this.shown_at? - last.shown_at?) * 1000.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(gaps: impl IntoIterator<Item = f32>, game_ms: f32) -> (Vec<Present>, Vec<Count>) {
        let mut at = 0.0;
        let presents: Vec<Present> = gaps
            .into_iter()
            .map(|ms| {
                at += ms / 1000.0;
                Present {
                    at,
                    ms,
                    generated: None,
                }
            })
            .collect();
        let counts = (0..(at * 1000.0 / game_ms) as u32)
            .map(|n| Count {
                at: n as f32 * game_ms / 1000.0,
                frames: n,
            })
            .collect();
        (presents, counts)
    }

    fn times(p: &[Present], c: &[Count]) -> Vec<f32> {
        let mut from = 0;
        real_frames(p, c)
            .into_iter()
            .map(|i| {
                let t = p[from..=i].iter().map(|p| p.ms).sum();
                from = i + 1;
                t
            })
            .collect()
    }

    #[test]
    fn bursts_and_even_pacing_are_one_frame() {
        for pattern in [
            vec![0.5, 32.8],
            vec![5.9, 27.4],
            vec![16.65, 16.65],
            vec![11.1; 3],
            vec![8.33; 4],
            vec![0.4, 0.4, 0.4, 32.1],
        ] {
            let (p, c) = scene(pattern.iter().copied().cycle().take(pattern.len() * 300), 33.3);
            let t = times(&p, &c);
            assert!(t.len().abs_diff(300) <= 1, "{pattern:?}: {}", t.len());
            assert!(t.iter().all(|t| (t - 33.3).abs() < 1.0), "{pattern:?}");
        }
    }

    #[test]
    fn frames_stay_whole_when_older_presents_are_dropped() {
        let (p, c) = scene([0.5, 32.8].repeat(600), 33.3);
        for cut in 900..940 {
            // The live graph drops old presents but keeps all counts.
            let t = times(&p[cut..], &c);
            assert!(
                t[1..].iter().all(|t| (t - 33.3).abs() < 1.0),
                "cut at {cut}: {:?}",
                &t[..6]
            );
        }
    }

    #[test]
    fn only_a_late_frame_reads_as_late_on_screen() {
        let shown = |at: f32, ms, shown_at| Detail {
            at,
            ms,
            shown_at,
            ..Default::default()
        };
        let mut d: Vec<Detail> = (0..200)
            .flat_map(|n| {
                let at = n as f32 * 0.0333;
                // Windows only reports the generated frames here, and frame 100 is 7 ms late.
                [
                    shown(at, 32.8, Some(at + if n == 100 { 0.027 } else { 0.02 })),
                    shown(at + 0.0005, 0.5, None),
                ]
            })
            .collect();
        let counts: Vec<Count> = (0..200)
            .map(|n| Count {
                at: n as f32 * 0.0333,
                frames: n,
            })
            .collect();
        let real = join(&mut d, &counts);
        let screen: Vec<Option<f32>> = real.iter().map(|d| d.screen_ms).collect();
        let late = crate::stats::microstutters(&vec![33.3; real.len()], &screen);
        assert_eq!(late.len(), 1);
        assert!((late[0].1 - 7.0).abs() < 0.1);
    }

    #[test]
    fn a_hitch_survives_and_generation_can_stop_halfway() {
        let mut gaps: Vec<f32> = [0.5, 32.8].repeat(200);
        gaps[201] = 110.0;
        gaps.extend([33.3; 200]);
        let (p, c) = scene(gaps, 33.3);
        let t = times(&p, &c);
        assert_eq!(t.iter().filter(|t| **t > 40.0).count(), 1);
        assert!(t.iter().all(|t| *t > 30.0));
    }

    #[test]
    fn without_generation_nothing_is_joined() {
        let (p, c) = scene((0..500).map(|i| if i % 7 == 0 { 14.0 } else { 6.0 }), 7.14);
        assert_eq!(real_frames(&p, &c).len(), 500);
        assert_eq!(real_frames(&p, &[]).len(), 500);
    }
}
