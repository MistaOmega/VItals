//! Says what the figures mean, in words a player can use.

use serde::{Deserialize, Serialize};

use crate::run::{Detail, Run, SceneRun};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    #[default]
    Unknown,
    Shaders,
    Copies,
    Gpu,
    Cpu,
    Display,
}

impl Cause {
    /// A wrong cause is worse than none, so one part has to fill most of the frame.
    pub fn of(d: &Detail) -> Self {
        let most = |part: Option<f32>| part.is_some_and(|p| p > d.ms * 0.6);
        if d.shader_misses.is_some_and(|n| n > 0) {
            Self::Shaders
        } else if most(d.copy_ms) {
            Self::Copies
        } else if most(d.gpu_ms) {
            Self::Gpu
        } else if most(d.cpu_ms) {
            Self::Cpu
        } else if most(Some(d.present_ms)) {
            Self::Display
        } else {
            Self::Unknown
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Unknown => "unknown cause",
            Self::Shaders => "shaders still loading",
            Self::Copies => "memory copies",
            Self::Gpu => "graphics card busy",
            Self::Cpu => "processor busy",
            Self::Display => "waiting to show the frame",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Good,
    Fair,
    Poor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnosis {
    pub health: Health,
    pub headline: String,
    pub advice: String,
}

/// Goes by time lost, because one long freeze feels worse than several small hitches.
fn bumpiest(scenes: &[SceneRun]) -> Option<&SceneRun> {
    let lost = |s: &SceneRun| s.hitches.iter().map(|h| h.ms - s.stats.p50_ms).sum::<f32>();
    scenes
        .iter()
        .filter(|s| s.stats.frames > 0)
        .max_by(|a, b| lost(a).total_cmp(&lost(b)))
}

fn main_cause(run: &Run) -> Cause {
    let known = [Cause::Shaders, Cause::Copies, Cause::Gpu, Cause::Cpu, Cause::Display];
    let count = |c: Cause| {
        run.scenes
            .iter()
            .flat_map(|s| &s.hitches)
            .filter(|h| h.cause == c)
            .count()
    };
    let top = known.into_iter().max_by_key(|&c| count(c)).unwrap_or_default();
    if count(top) * 2 > run.overall.hitches {
        top
    } else {
        Cause::Unknown
    }
}

pub fn diagnose(run: &Run) -> Diagnosis {
    let all = &run.overall;
    let say = |health, headline: String, advice: String| Diagnosis {
        health,
        headline,
        advice,
    };
    let (Some(bumpy), Some(slowest)) = (
        bumpiest(&run.scenes),
        run.scenes
            .iter()
            .filter(|s| s.stats.frames > 0)
            .min_by(|a, b| a.stats.fps.total_cmp(&b.stats.fps)),
    ) else {
        return say(
            Health::Poor,
            "No frames were recorded.".into(),
            "Run the check-up again, and keep the game window active.".into(),
        );
    };
    let per_minute = all.hitches as f32 * 60.0 / all.seconds.max(1.0);
    let because = match main_cause(run) {
        Cause::Shaders => {
            "Most hitches came from shaders that were still loading. Run it again: the next run should be smoother."
        }
        Cause::Copies => "Most hitches came from copying memory between the game and the graphics card.",
        Cause::Gpu => "Most hitches came from the graphics card. Try a lower resolution or more upscaling.",
        Cause::Cpu => "Most hitches came from the processor. Close other programs and try again.",
        Cause::Display => {
            "Most hitches came while waiting to show a frame. Check V-Sync, frame rate limits and frame generation."
        }
        Cause::Unknown => "VItals couldn't find the cause. Open the details to see where the hitches happened.",
    };
    if per_minute >= 6.0 {
        return say(
            Health::Poor,
            format!("Irregular. The game stutters most in {}.", bumpy.name),
            because.into(),
        );
    }
    if all.fps < 29.0 {
        return say(
            Health::Poor,
            format!("Weak pulse. The game averages {:.0} FPS.", all.fps),
            format!(
                "{} is the slowest scene, at {:.0} FPS. Try a lower resolution or more upscaling.",
                slowest.name, slowest.stats.fps
            ),
        );
    }
    if all.hitches > 0 {
        let headline = if per_minute < 2.0 {
            "Healthy, but it skips a beat in"
        } else {
            "Fair. It skips a few beats in"
        };
        let health = if per_minute < 2.0 { Health::Good } else { Health::Fair };
        return say(health, format!("{headline} {}.", bumpy.name), because.into());
    }
    if let Some(cap) = all.cap() {
        return say(
            Health::Good,
            format!("Steady, and held at {cap} FPS."),
            "The game, V-Sync or a frame rate limit holds it there.".into(),
        );
    }
    if all.low_1 < all.fps * 0.6 {
        return say(
            Health::Fair,
            format!("Fair. The pace is uneven in {}.", slowest.name),
            "There are no hitches, but the slowest frames take much longer than the rest.".into(),
        );
    }
    say(
        Health::Good,
        "Healthy. A strong, steady pulse.".into(),
        format!(
            "{} is the slowest scene, at {:.0} FPS.",
            slowest.name, slowest.stats.fps
        ),
    )
}

/// Whether the game could keep up with this cap. Judging frames one by one would be too strict:
/// at a cap, the time that a quick frame leaves over makes up for the slow one after it.
fn can_hold(run: &Run, cap: u32) -> bool {
    const MOST_LATE: f32 = 0.1;
    let slot = 1000.0 / cap as f32;
    let mut late_frames = 0;
    for scene in &run.scenes {
        let mut behind = 0.0_f32;
        for ms in &scene.frames {
            // A limiter doesn't rush to win back a long freeze.
            behind = (behind + ms - slot).clamp(0.0, slot);
            late_frames += usize::from(behind > slot * 0.5);
        }
    }
    late_frames as f32 <= run.overall.frames as f32 * MOST_LATE
}

/// What to change next. `None` when nothing was measured.
pub fn suggestion(run: &Run) -> Option<String> {
    const USUAL_CAPS: [u32; 9] = [30, 40, 60, 72, 90, 120, 144, 165, 240];
    let all = &run.overall;
    if all.frames == 0 {
        return None;
    }
    if all.cap().is_some() {
        let place = if run.runtime.name.eq_ignore_ascii_case("vodka") {
            " in Vodka's F10 menu"
        } else {
            ""
        };
        return Some(format!(
            "To see how fast your PC can go, raise the frame rate cap{place} and run the check-up again."
        ));
    }
    Some(match USUAL_CAPS.into_iter().rev().find(|&cap| can_hold(run, cap)) {
        Some(cap) => {
            format!("Suggested frame rate cap: {cap} FPS. Your PC can keep that up, and the pace gets steadier.")
        }
        None => "Suggested: a lower resolution or more upscaling, so that the game stays above 30 FPS.".into(),
    })
}

/// Describes the microstutter, and says so when it couldn't all be seen.
pub fn playback(run: &Run) -> String {
    let mut late: Vec<f32> = run
        .scenes
        .iter()
        .flat_map(|s| &s.microstutters)
        .map(|m| m.late_ms)
        .collect();
    late.sort_by(f32::total_cmp);
    let caveat = match run.scenes.iter().map(|s| s.on_screen).sum::<usize>() {
        0 => " Windows didn't report when frames reached the screen, so there may be more.",
        n if n * 2 <= run.overall.frames => {
            " VItals has screen times for fewer than half of the frames, so there may be more."
        }
        _ => "",
    };
    let (Some(&middle), Some(&worst)) = (late.get(late.len() / 2), late.last()) else {
        return format!("No microstutter found.{caveat}");
    };
    const NOTICEABLE: f32 = 0.03;
    const SMALL_MS: f32 = 8.0;
    let often = late.len() as f32 > run.overall.frames as f32 * NOTICEABLE;
    let size = if middle > 12.0 || (often && middle > SMALL_MS) {
        "Noticeable"
    } else {
        "Minor"
    };
    // Frames that miss the refresh rate are late often, but never by more than about one refresh.
    let misfit = run.refresh_hz().filter(|hz| {
        let refreshes = hz / run.overall.fps.max(1.0);
        often && middle < 1100.0 / hz && (refreshes - refreshes.round()).abs() > 0.15
    });
    let why = misfit
        .map(|hz| {
            format!(
                " {:.0} FPS doesn't divide evenly into your screen's {hz:.0} Hz.",
                run.overall.fps
            )
        })
        .unwrap_or_default();
    let were = if late.len() == 1 { "was" } else { "were" };
    format!(
        "{size} microstutter: {} of {} frames {were} late, usually by {middle:.0} ms and at most {worst:.0} ms.{why}{caveat}",
        late.len(),
        run.overall.frames
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(scenes: Vec<(&str, Vec<Detail>)>) -> Run {
        let scenes = scenes
            .into_iter()
            .map(|(name, mut d)| SceneRun::new(name, &mut d, &[]))
            .collect();
        let mut run = Run {
            scenes,
            ..Default::default()
        };
        run.finish();
        run
    }

    fn uneven(n: usize) -> Vec<Detail> {
        (0..n)
            .map(|i| Detail {
                ms: 9.0 + (i % 5) as f32 * 0.5,
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn headline_fits_the_run() {
        assert_eq!(diagnose(&run(vec![])).health, Health::Poor);
        assert_eq!(
            diagnose(&run(vec![("Beach", uneven(3000))])).headline,
            "Healthy. A strong, steady pulse."
        );
        let mut rain = uneven(4000);
        rain[2000] = Detail {
            ms: 90.0,
            shader_misses: Some(3),
            ..Default::default()
        };
        let d = diagnose(&run(vec![("Beach", uneven(3000)), ("Rain", rain)]));
        assert_eq!(d.headline, "Healthy, but it skips a beat in Rain.");
        assert!(d.advice.contains("shaders"));
        let mut beach = uneven(3000);
        [500, 1000, 1500].into_iter().for_each(|i| beach[i].ms = 30.0);
        let mut rain = uneven(4000);
        rain[2000].ms = 200.0;
        assert!(
            diagnose(&run(vec![("Beach", beach), ("Rain", rain)]))
                .headline
                .ends_with("in Rain.")
        );
        let capped = vec![
            Detail {
                ms: 33.333,
                ..Default::default()
            };
            900
        ];
        assert_eq!(
            diagnose(&run(vec![("Beach", capped)])).headline,
            "Steady, and held at 30 FPS."
        );
        let capped = vec![
            Detail {
                ms: 33.35,
                ..Default::default()
            };
            900
        ];
        assert_eq!(
            diagnose(&run(vec![("Beach", capped)])).headline,
            "Steady, and held at 30 FPS."
        );
    }

    #[test]
    fn playback_says_how_bad_and_what_is_missing() {
        let frame = |ms| Detail {
            ms,
            ..Default::default()
        };
        let mut d = vec![frame(33.3); 1000];
        assert!(playback(&run(vec![("Beach", d.clone())])).starts_with("No microstutter found."));
        (d[100], d[500]) = (frame(38.3), frame(44.3));
        assert!(
            playback(&run(vec![("Beach", d.clone())])).starts_with("Minor microstutter: 2 of 1000 frames were late")
        );
        (0..100).for_each(|i| d[i * 10] = frame(44.0));
        assert!(playback(&run(vec![("Beach", d)])).starts_with("Noticeable"));
        let mut at_165: Vec<Detail> = (0..600)
            .map(|i| Detail {
                at: i as f32 / 30.0,
                ms: 33.33,
                shown_at: Some(((i as f32 * 5.5).floor()) / 165.0),
                ..Default::default()
            })
            .collect();
        let mut r = Run {
            scenes: vec![SceneRun::new("Beach", &mut at_165, &[])],
            ..Default::default()
        };
        r.scenes[0].refresh_hz = Some(165.0);
        r.finish();
        r.scenes[0].on_screen = 200;
        assert!(
            playback(&r).ends_with("VItals has screen times for fewer than half of the frames, so there may be more.")
        );
        r.scenes[0].on_screen = 599;
        let said = playback(&r);
        assert!(
            said.starts_with("Minor microstutter")
                && said.ends_with("30 FPS doesn't divide evenly into your screen's 165 Hz."),
            "{said}"
        );
    }

    #[test]
    fn suggests_a_cap_that_hitches_do_not_change() {
        let suggest = |details| suggestion(&run(vec![("Beach", details)]));
        let mut fast = uneven(3000);
        assert!(suggest(fast.clone()).unwrap().contains("cap: 90 FPS."));
        [100, 900, 1700].into_iter().for_each(|i| fast[i].ms = 400.0);
        assert!(suggest(fast).unwrap().contains("cap: 90 FPS."));
        let swinging = (0..900)
            .map(|i| Detail {
                ms: [18.0, 40.0, 20.0, 28.0][i % 4],
                ..Default::default()
            })
            .collect();
        assert!(suggest(swinging).unwrap().contains("cap: 30 FPS."));
        assert!(
            suggest(vec![
                Detail {
                    ms: 33.333,
                    ..Default::default()
                };
                900
            ])
            .unwrap()
            .contains("raise the frame rate cap")
        );
        let slow = (0..900)
            .map(|i| Detail {
                ms: 38.0 + (i % 5) as f32,
                ..Default::default()
            })
            .collect();
        assert!(suggest(slow).unwrap().contains("lower resolution"));
        assert_eq!(suggestion(&run(vec![])), None);
    }

    #[test]
    fn cause_needs_most_of_the_frame() {
        assert_eq!(
            Cause::of(&Detail {
                ms: 80.0,
                ..Default::default()
            }),
            Cause::Unknown
        );
        assert_eq!(
            Cause::of(&Detail {
                ms: 80.0,
                gpu_ms: Some(20.0),
                ..Default::default()
            }),
            Cause::Unknown
        );
        assert_eq!(
            Cause::of(&Detail {
                ms: 80.0,
                gpu_ms: Some(70.0),
                ..Default::default()
            }),
            Cause::Gpu
        );
    }
}
