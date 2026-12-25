//! A finished check-up, and the folder that keeps them.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::diagnosis::Cause;
use crate::real::{Count, join};
use crate::stats::{Stats, hitches, microstutters};

/// Raise this when scores change meaning. Runs with another number are left out, because comparing
/// them would mislead.
pub const SCHEMA: u32 = 3;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Run {
    pub schema: u32,
    /// When it was made, in UTC, as in `20261225-183000`. Also the folder's name.
    pub id: String,
    pub vitals: String,
    pub runtime: Runtime,
    pub system: System,
    pub route: String,
    pub route_hash: String,
    /// Who timed the frames: `present-hook` (VItals) or `runtime`.
    pub timing: String,
    pub overall: Stats,
    pub scenes: Vec<SceneRun>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Runtime {
    pub name: String,
    pub version: String,
    /// A hash of the program, because two builds can share a version number.
    pub build: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct System {
    pub cpu: String,
    pub gpu: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SceneRun {
    pub name: String,
    /// Counts real frames only, like `frames` and `hitches`.
    pub stats: Stats,
    /// From the game's own frame counter, as a check on `stats`.
    pub game_fps: Option<f32>,
    /// Includes frames made by frame generation.
    pub presents: usize,
    pub frames: Vec<f32>,
    pub hitches: Vec<Hitch>,
    pub microstutters: Vec<Microstutter>,
    /// How many real frames Windows gave a screen time for.
    pub on_screen: usize,
    /// Frames in which VItals couldn't move the camera, because no script ran.
    pub camera_held: usize,
    /// The screen's refresh rate, when Windows gave enough to work it out.
    pub refresh_hz: Option<f32>,
    /// The screen refreshed when frames arrived, as with G-Sync or FreeSync.
    #[serde(default)]
    pub variable_refresh: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Microstutter {
    /// Seconds into the scene.
    pub at: f32,
    pub ms: f32,
    pub late_ms: f32,
    /// True when it was late on screen, false when it was only handed over late.
    pub on_screen: bool,
}

/// A moment the player can select and replay.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub at: f32,
    pub ms: f32,
    pub words: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hitch {
    /// Seconds into the scene.
    pub at: f32,
    pub ms: f32,
    pub pos: [f32; 3],
    pub cause: Cause,
}

/// Everything known about one present, or about one real frame after `real::join`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Detail {
    pub ms: f32,
    /// The time of the real frame this present completed. `None` for the others.
    pub real_ms: Option<f32>,
    /// The same, measured on screen.
    pub screen_ms: Option<f32>,
    pub at: f32,
    /// When it reached the screen. Seconds into the scene, like `at`.
    pub shown_at: Option<f32>,
    pub present_ms: f32,
    pub pos: [f32; 3],
    pub generated: Option<bool>,
    pub cpu_ms: Option<f32>,
    pub gpu_ms: Option<f32>,
    pub copy_ms: Option<f32>,
    pub draws: Option<u32>,
    pub shader_misses: Option<u32>,
}

/// `None` without frame generation. A few extra presents are normal and don't count as that.
fn shown_fps(presents: usize, real: &Stats) -> Option<f32> {
    (presents as f32 > real.frames as f32 * 1.1 && real.seconds > 0.0).then(|| presents as f32 / real.seconds)
}

impl SceneRun {
    pub fn new(name: &str, presents: &mut [Detail], counts: &[Count]) -> Self {
        let details = join(presents, counts);
        let game_fps = counts
            .first()
            .zip(counts.last())
            .filter(|(first, last)| last.at - first.at > 1.0)
            .map(|(first, last)| last.frames.wrapping_sub(first.frames) as f32 / (last.at - first.at));
        let frames: Vec<f32> = details.iter().map(|d| d.ms).collect();
        let hitches = hitches(&frames)
            .into_iter()
            .map(|i| Hitch {
                at: details[i].at,
                ms: details[i].ms,
                pos: details[i].pos,
                cause: Cause::of(&details[i]),
            })
            .collect();
        let screen: Vec<Option<f32>> = details.iter().map(|d| d.screen_ms).collect();
        let microstutters = microstutters(&frames, &screen)
            .into_iter()
            .map(|(i, late_ms)| Microstutter {
                at: details[i].at,
                ms: details[i].ms,
                late_ms,
                on_screen: screen[i].is_some(),
            })
            .collect();
        let on_screen = screen.iter().flatten().count();
        // A larger jump means the counter was reset.
        const MOST_HELD: u32 = 1000;
        let camera_held = counts
            .windows(2)
            .map(|w| w[1].frames.wrapping_sub(w[0].frames).saturating_sub(1))
            .filter(|&held| held < MOST_HELD)
            .sum::<u32>() as usize;
        Self {
            name: name.into(),
            stats: Stats::of(&[&frames]),
            game_fps,
            presents: presents.len(),
            frames,
            hitches,
            microstutters,
            on_screen,
            camera_held,
            refresh_hz: None,
            variable_refresh: false,
        }
    }

    /// Frames that were joined or split wrongly show up as hitches that never happened.
    pub fn miscounted(&self) -> bool {
        self.game_fps
            .is_some_and(|game| (self.stats.fps - game).abs() > game * 0.05)
    }

    /// Every hitch but only the worst microstutters, because there can be hundreds. In order of time.
    pub fn marks(&self) -> Vec<Mark> {
        const MOST_MICROSTUTTERS: usize = 5;
        let mut worst: Vec<&Microstutter> = self.microstutters.iter().collect();
        worst.sort_by(|a, b| b.late_ms.total_cmp(&a.late_ms));
        let micro = worst.into_iter().take(MOST_MICROSTUTTERS).map(|m| Mark {
            at: m.at,
            ms: m.ms,
            words: format!("Microstutter, {:.0} ms late", m.late_ms),
        });
        let hitches = self.hitches.iter().map(|h| Mark {
            at: h.at,
            ms: h.ms,
            words: format!("{:.0} ms, {}", h.ms, h.cause.words()),
        });
        let mut marks: Vec<Mark> = hitches.chain(micro).collect();
        marks.sort_by(|a, b| a.at.total_cmp(&b.at));
        marks
    }

    pub fn shown_fps(&self) -> Option<f32> {
        shown_fps(self.presents, &self.stats)
    }
}

impl Run {
    /// Call this once all scenes are in, or `overall` stays empty.
    pub fn finish(&mut self) {
        self.schema = SCHEMA;
        self.overall = Stats::of(&self.scenes.iter().map(|s| s.frames.as_slice()).collect::<Vec<_>>());
    }

    pub fn shown_fps(&self) -> Option<f32> {
        shown_fps(self.scenes.iter().map(|s| s.presents).sum(), &self.overall)
    }

    pub fn refresh_hz(&self) -> Option<f32> {
        let mut all: Vec<f32> = self.scenes.iter().filter_map(|s| s.refresh_hz).collect();
        all.sort_by(f32::total_cmp);
        all.get(all.len() / 2).copied()
    }

    pub fn microstutters(&self) -> usize {
        self.scenes.iter().map(|s| s.microstutters.len()).sum()
    }

    pub fn runtime_label(&self) -> String {
        format!("{} {}", self.runtime.name, self.runtime.version)
            .trim()
            .to_owned()
    }

    /// Why comparing the two would mislead, or `None` when it's fair.
    pub fn mismatch(&self, other: &Run) -> Option<&'static str> {
        if self.route_hash != other.route_hash {
            Some("a different route")
        } else if self.timing != other.timing {
            Some("a different way of timing frames")
        } else if (self.system.width, self.system.height) != (other.system.width, other.system.height) {
            Some("a different resolution")
        } else if (&self.system.gpu, &self.system.cpu) != (&other.system.gpu, &other.system.cpu) {
            Some("a different PC")
        } else {
            None
        }
    }
}

/// An empty cell means nobody measured it, which is not the same as 0.
pub fn csv(scenes: &[(String, Vec<Detail>)]) -> String {
    use std::fmt::Write;
    let mut out = String::from(
        "scene,frame,at_s,present_interval_ms,real_frame_ms,shown_at_s,real_frame_on_screen_ms,present_call_ms,x,y,z,generated,runtime_cpu_ms,runtime_gpu_ms,runtime_copy_ms,draws,shader_misses\n",
    );
    let cell = |v: Option<f32>| v.map(|v| format!("{v:.3}")).unwrap_or_default();
    let count = |v: Option<u32>| v.map(|v| v.to_string()).unwrap_or_default();
    for (name, details) in scenes {
        let name = name.replace('"', "\"\"");
        for (i, d) in details.iter().enumerate() {
            let generated = d.generated.map(|g| u8::from(g).to_string()).unwrap_or_default();
            let _ = writeln!(
                out,
                "\"{name}\",{i},{:.4},{:.3},{},{},{},{:.3},{:.2},{:.2},{:.2},{generated},{},{},{},{},{}",
                d.at,
                d.ms,
                cell(d.real_ms),
                d.shown_at.map(|v| format!("{v:.4}")).unwrap_or_default(),
                cell(d.screen_ms),
                d.present_ms,
                d.pos[0],
                d.pos[1],
                d.pos[2],
                cell(d.cpu_ms),
                cell(d.gpu_ms),
                cell(d.copy_ms),
                count(d.draws),
                count(d.shader_misses),
            );
        }
    }
    out
}

/// Shared by every runtime on this PC, so that they can be compared.
pub struct Store(PathBuf);

impl Store {
    pub fn new(root: &Path) -> Self {
        Self(root.join("results"))
    }

    pub fn folder(&self, id: &str) -> PathBuf {
        self.0.join(id)
    }

    pub fn save(&self, run: &Run, csv: &str, html: &str) -> std::io::Result<PathBuf> {
        let folder = self.folder(&run.id);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("frames.csv"), csv)?;
        std::fs::write(folder.join("report.html"), html)?;
        // Written last, so that an unfinished run has no `run.json` and is never listed.
        std::fs::write(folder.join("run.json"), serde_json::to_vec(run)?)?;
        Ok(folder)
    }

    /// Newest first. Leaves out runs that can't be read.
    pub fn latest(&self, limit: usize) -> Vec<Run> {
        let Ok(entries) = std::fs::read_dir(&self.0) else {
            return Vec::new();
        };
        let mut folders: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        folders.sort();
        let read = |folder: &PathBuf| serde_json::from_slice::<Run>(&std::fs::read(folder.join("run.json")).ok()?).ok();
        folders
            .iter()
            .rev()
            .filter_map(read)
            .filter(|r| r.schema == SCHEMA)
            .take(limit)
            .collect()
    }
}

/// Another runtime's newest run if there is one, because that comparison says the most. `runs` is newest first.
pub fn rival<'a>(runs: &'a [Run], runtime: &Runtime, route_hash: &str) -> Option<&'a Run> {
    let mut same = runs.iter().filter(|r| r.route_hash == route_hash);
    same.clone().find(|r| r.runtime != *runtime).or_else(|| same.next())
}
