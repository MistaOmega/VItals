//! Flies the camera along a route and records the frames.

use std::collections::{HashMap, VecDeque};

use vitals_core::real::{Count, join};
use vitals_core::route::{Height, Path, Route, Scene, Vec3};
use vitals_core::run::{Detail, SceneRun};
use vitals_host::{Frame, Kind, Ring, frequency, now};

use crate::game::{Camera, Entity, Game};
use crate::{input_guard, present};

pub fn seconds(ticks: u64) -> f32 {
    (ticks as f64 / frequency() as f64) as f32
}

/// Dropping it puts the world back as the player left it, whatever ended the flight.
pub struct Flight<'a> {
    pub game: Game<'a>,
    pub camera: Camera,
    player: Entity,
    home: Option<Vec3>,
    clock: (u8, u8),
    marker: std::path::PathBuf,
}

impl<'a> Flight<'a> {
    /// The error is text for the player.
    pub fn start(game: Game<'a>, marker: std::path::PathBuf) -> Result<Self, &'static str> {
        const LOADING: u32 = 1;
        const FADED_OUT: u32 = 2;
        const FADING: u32 = 4;
        const SWITCHING_CHARACTER: u32 = 64;
        const CUTSCENE: u32 = 128;
        const DEAD: u32 = 256;
        const NOT_READY: u32 = 0x8000_0000;
        const BUSY: u32 = LOADING | FADED_OUT | FADING | SWITCHING_CHARACTER | CUTSCENE | DEAD | NOT_READY;
        let player = game.player().ok_or("Load your game first, then start the check-up.")?;
        if game.is_dead(player) || game.0.state() & BUSY != 0 {
            return Err("Wait until you can move, then start the check-up.");
        }
        if game.in_vehicle(player) {
            return Err("Get out of the vehicle, then start the check-up.");
        }
        let camera = game
            .camera()
            .ok_or("VItals couldn't create a camera. Restart the game and try again.")?;
        if let Some(dir) = marker.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // If the mod is reloaded mid-flight, this file tells the new copy to clean up.
        let _ = std::fs::write(&marker, "");
        let (home, clock) = (game.position(player), game.clock());
        game.park(player, true);
        Ok(Self {
            game,
            camera,
            player,
            home,
            clock,
            marker,
        })
    }
}

/// Smooth time for the camera. Scripts run at slightly uneven moments, so a camera
/// placed by the clock alone would judder even at a steady frame rate.
#[derive(Default)]
pub struct Glide {
    calls: u32,
    step: f32,
    last: f32,
    shown: f32,
}

impl Glide {
    /// Takes seconds since the start, and how many frames the game made since the last call.
    /// Never goes backwards.
    pub fn to(&mut self, at: f32, frames: u32) -> f32 {
        if frames == 0 {
            return self.shown;
        }
        let frames = frames as f32;
        self.calls += 1;
        // Learns the frame rate quickly at first, then hardly reacts to single frames.
        let follow = (1.0 / self.calls as f32).max(0.05);
        let raw = (at - self.last) / frames;
        self.last = at;
        if self.step <= 0.0 || raw > self.step * 2.5 {
            // After a hitch the camera must catch up at once, or every PC would fly a different path.
            if self.step <= 0.0 {
                self.step = raw;
            }
            self.shown = self.shown.max(at);
        } else {
            self.step += (raw - self.step) * follow;
            let ahead = self.step * frames;
            self.shown += (ahead + (at - self.shown - ahead) * follow).max(0.0);
        }
        self.shown
    }
}

/// Without this wait the player falls through ground that hasn't loaded yet.
fn wait_for_ground(game: &Game, home: Option<Vec3>) {
    let start = now();
    while seconds(now() - start) < 2.0 {
        if let Some(home) = home {
            game.load_ground(home);
        }
        input_guard::hold(game.0);
        game.0.wait();
    }
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        self.game.release_camera(Some(&self.camera));
        self.game.release_weather();
        self.game.set_clock(self.clock.0, self.clock.1, false);
        // Waiting would switch fibers in the middle of a panic. `recover` does the rest later.
        if std::thread::panicking() {
            return;
        }
        wait_for_ground(&self.game, self.home);
        self.game.park(self.game.player().unwrap_or(self.player), false);
        let _ = std::fs::remove_file(&self.marker);
    }
}

/// Cleans up after a flight that a panic or a plugin reload cut short.
pub fn recover(game: &Game, marker: &std::path::Path) {
    if !marker.exists() {
        return;
    }
    if let Some(player) = game.player() {
        game.release_camera(None);
        game.release_weather();
        game.set_clock(game.clock().0, game.clock().1, false);
        wait_for_ground(game, game.position(player));
        game.park(player, false);
        let _ = std::fs::remove_file(marker);
    }
}

/// Fills in the route's ground heights. Returns how many keys had no ground below them,
/// or `None` when `keep_going` said to stop. `keep_going` gets the part done, from 0 to 1.
pub fn survey(flight: &Flight, route: &mut Route, mut keep_going: impl FnMut(f32) -> bool) -> Option<usize> {
    const GIVE_UP_AFTER: f32 = 6.0;
    // Until then the game may still answer for the last place.
    const TRUST_AFTER: f32 = 0.5;
    let total = route.scenes.iter().map(|s| s.keys.len()).sum::<usize>() as f32;
    let (mut done, mut missing) = (0.0, 0);
    for key in route
        .scenes
        .iter_mut()
        .flat_map(|s| &mut s.keys)
        .filter(|k| k.height == Height::Ground)
    {
        let view = vitals_core::route::View {
            pos: [key.pos[0], key.pos[1], 250.0],
            yaw: 0.0,
            pitch: -60.0,
            fov: 60.0,
        };
        let start = now();
        let ground = loop {
            flight.game.aim(&flight.camera, &view);
            flight.game.load_ground(key.pos);
            if !keep_going(done / total) {
                return None;
            }
            flight.game.0.wait();
            let waited = seconds(now() - start);
            if let Some(z) = flight.game.ground(key.pos).filter(|_| waited > TRUST_AFTER) {
                break Some(z.max(flight.game.water(key.pos).unwrap_or(z)));
            }
            if waited > GIVE_UP_AFTER {
                break flight.game.water(key.pos);
            }
        };
        missing += usize::from(ground.is_none());
        key.settle_on(ground.unwrap_or(0.0));
        done += 1.0;
    }
    Some(missing)
}

pub struct FrameReader {
    ring: &'static Ring,
    cursor: u64,
    /// Frames that were overwritten before they were read.
    pub lost: u64,
}

impl FrameReader {
    pub fn new(ring: &'static Ring) -> Self {
        Self {
            ring,
            cursor: ring.written(),
            lost: 0,
        }
    }

    pub fn read(&mut self, into: &mut Vec<Frame>) {
        self.lost += self.ring.read(&mut self.cursor, into);
    }

    pub fn skip(&mut self) {
        self.cursor = self.ring.written();
    }
}

/// Knows when each present reached the screen. Windows only reports some of them, and gives
/// their time in screen refreshes, so the refresh rate has to be worked out first.
#[derive(Default)]
pub struct ScreenTimes {
    times: HashMap<u32, u64>,
    last_refresh: Option<(u32, u64)>,
    /// The median of `recent_refreshes`, because single readings can be far off.
    ticks_per_refresh: f64,
    recent_refreshes: VecDeque<f64>,
    /// What the monitor is set to, to compare with what is measured.
    monitor_hz: Option<f32>,
}

impl ScreenTimes {
    fn new(monitor_hz: Option<f32>) -> Self {
        Self {
            monitor_hz,
            ..Default::default()
        }
    }

    /// With G-Sync or FreeSync the screen refreshes when a frame arrives, so it runs slower than
    /// its setting and refreshes aren't evenly spaced.
    fn refresh_varies(&self) -> bool {
        let slower = |(measured, set): (f32, f32)| measured < set * 0.97;
        self.hz().zip(self.monitor_hz).is_some_and(slower)
    }

    pub fn read(&mut self) {
        present::take_screen_reports().into_iter().for_each(|s| self.add(s));
    }

    fn add(&mut self, s: present::ScreenReport) {
        if let Some((refresh, time)) = self.last_refresh {
            let (refreshes, ticks) = (
                s.latest_refresh.wrapping_sub(refresh),
                s.latest_time.saturating_sub(time),
            );
            if (1..1000).contains(&refreshes) && ticks > 0 {
                // Fewer than this and the result wobbles by several Hz.
                const KEEP: usize = 101;
                if self.recent_refreshes.len() == KEEP {
                    self.recent_refreshes.pop_front();
                }
                self.recent_refreshes.push_back(ticks as f64 / f64::from(refreshes));
                let mut sorted: Vec<f64> = self.recent_refreshes.iter().copied().collect();
                sorted.sort_by(f64::total_cmp);
                self.ticks_per_refresh = sorted[sorted.len() / 2];
            }
        }
        self.last_refresh = Some((s.latest_refresh, s.latest_time));
        let ago = s.latest_refresh.wrapping_sub(s.refresh);
        // Counting back from a later refresh only works when they are evenly spaced.
        let can_count_back = ago < 100 && self.ticks_per_refresh > 0.0 && !self.refresh_varies();
        if ago == 0 || can_count_back {
            self.times.entry(s.present).or_insert(
                s.latest_time
                    .saturating_sub((f64::from(ago) * self.ticks_per_refresh) as u64),
            );
        }
    }

    fn hz(&self) -> Option<f32> {
        (self.ticks_per_refresh > 0.0).then(|| (frequency() as f64 / self.ticks_per_refresh) as f32)
    }

    /// Seconds after `start`, or `None` when Windows didn't report this frame.
    fn shown_at(&self, frame: &Frame, start: u64) -> Option<f32> {
        let time = *self.times.get(&(frame.id as u32)).filter(|_| frame.id != 0)?;
        (time >= start && time - start < frequency() * 3600).then(|| seconds(time - start))
    }
}

/// The real frames from `from` seconds into the scene, and the times of all presents since then.
pub fn recent(m: &Moment, from: f32) -> (Vec<Detail>, Vec<f32>) {
    // Without earlier presents, the first frame would be joined wrongly and jump about.
    const LEAD: f32 = 1.5;
    let first = m
        .frames
        .partition_point(|f| f.begin < m.start || seconds(f.begin - m.start) < from - LEAD);
    let mut presents: Vec<Detail> = m.frames[first..]
        .windows(2)
        .map(|w| Detail {
            at: seconds(w[1].begin - m.start),
            ms: seconds(w[1].begin.saturating_sub(w[0].begin)) * 1000.0,
            shown_at: m.screens.shown_at(&w[1], m.start),
            ..Default::default()
        })
        .collect();
    let mut real = join(&mut presents, m.counts);
    real.retain(|d| d.at >= from);
    (
        real,
        presents.into_iter().map(|d| d.at).filter(|at| *at >= from).collect(),
    )
}

/// Adds what the runtime knows about each present, when it uses vitals-host. Its records carry
/// their own timestamps, so each one goes to the present closest in time.
pub fn details(
    frames: &[Frame],
    runtime: &[Frame],
    screens: &ScreenTimes,
    start: u64,
    path: &Path,
    length: f32,
) -> Vec<Detail> {
    let same_present = frequency() / 500;
    let ms = |us: Option<u32>| us.map(|us| us as f32 / 1000.0);
    let mut nearest = 0;
    frames
        .windows(2)
        .filter(|w| w[0].begin >= start && w[1].begin > w[0].begin)
        .map(|w| {
            let frame = &w[1];
            while nearest + 1 < runtime.len()
                && runtime[nearest + 1].begin.abs_diff(frame.begin) <= runtime[nearest].begin.abs_diff(frame.begin)
            {
                nearest += 1;
            }
            let known = runtime
                .get(nearest)
                .filter(|k| k.begin.abs_diff(frame.begin) < same_present)
                .copied()
                .unwrap_or_default();
            let at = seconds(frame.begin - start);
            Detail {
                ms: seconds(frame.begin - w[0].begin) * 1000.0,
                real_ms: None,
                screen_ms: None,
                shown_at: screens.shown_at(frame, start),
                at,
                present_ms: seconds(frame.end.saturating_sub(frame.begin)) * 1000.0,
                pos: path.view(at / length).pos,
                generated: match known.kind {
                    Kind::Unknown => None,
                    kind => Some(kind == Kind::Generated),
                },
                cpu_ms: ms(known.cpu_us),
                gpu_ms: ms(known.gpu_us),
                copy_ms: ms(known.copy_us),
                draws: known.draws,
                shader_misses: known.shader_misses,
            }
        })
        .collect()
}

/// How many frames the game made between two readings of its counter. 1 when it can't be read.
pub fn frames_made(last: Option<u32>, now: Option<u32>) -> u32 {
    // Loading a save resets the counter, which would look like billions of frames.
    const MOST: u32 = 1000;
    last.zip(now).map_or(1, |(last, now)| now.wrapping_sub(last).min(MOST))
}

pub enum End {
    Done(SceneRun, Vec<Detail>),
    Cancelled,
    Paused,
    NoFrames,
}

/// What there is to show while a scene runs.
pub struct Moment<'a> {
    pub scene: &'a Scene,
    pub index: usize,
    /// Seconds into the scene. Below 0 while the world loads.
    pub at: f32,
    pub start: u64,
    pub frames: &'a [Frame],
    pub counts: &'a [Count],
    pub screens: &'a ScreenTimes,
}

/// Flies one scene. `readers` are our own frames and, if there is one, the runtime's.
/// `each` runs once a frame and returns whether to go on.
pub fn fly(
    flight: &Flight,
    scene: &Scene,
    index: usize,
    settle: f32,
    readers: (&mut FrameReader, Option<&mut FrameReader>),
    mut each: impl FnMut(&Moment) -> bool,
) -> End {
    let (own, mut runtime) = readers;
    let game = &flight.game;
    let path = Path::new(scene);
    game.set_clock(scene.hour, scene.minute, true);
    game.set_weather(&scene.weather);
    game.aim(&flight.camera, &path.view(0.0));
    game.show(&flight.camera);

    let (mut frames, mut runtime_frames, mut screens) =
        (Vec::new(), Vec::new(), ScreenTimes::new(present::monitor_hz()));
    let begun = now();
    while seconds(now() - begun) < settle {
        game.aim(&flight.camera, &path.view(0.0));
        own.read(&mut frames);
        screens.read();
        if !each(&Moment {
            scene,
            index,
            at: seconds(now() - begun) - settle,
            start: begun,
            frames: &frames,
            counts: &[],
            screens: &screens,
        }) {
            return End::Cancelled;
        }
        game.0.wait();
    }
    if settle > 1.0 && frames.is_empty() {
        return End::NoFrames;
    }

    frames.clear();
    own.skip();
    if let Some(reader) = &mut runtime {
        reader.skip();
    }
    let (mut counts, mut glide): (Vec<Count>, _) = (Vec::new(), Glide::default());
    let (start, mut last) = (now(), now());
    loop {
        let time = now();
        let before = frames.len();
        own.read(&mut frames);
        screens.read();
        if let Some(reader) = &mut runtime {
            reader.read(&mut runtime_frames);
        }
        // Scripts stop in the pause menu while frames keep coming. In a freeze both stop.
        if seconds(time - last) > 1.5 && frames.len() - before > 15 {
            return End::Paused;
        }
        last = time;
        let at = seconds(time - start);
        let count = game.frame_count();
        let made = frames_made(counts.last().map(|c| c.frames), count);
        counts.extend(count.map(|frames| Count { at, frames }));
        if at >= scene.seconds {
            break;
        }
        game.aim(
            &flight.camera,
            &path.view((glide.to(at, made) / scene.seconds).min(1.0)),
        );
        if !each(&Moment {
            scene,
            index,
            at,
            start,
            frames: &frames,
            counts: &counts,
            screens: &screens,
        }) {
            return End::Cancelled;
        }
        game.0.wait();
    }
    let mut details = details(&frames, &runtime_frames, &screens, start, &path, scene.seconds);
    if details.is_empty() {
        return End::NoFrames;
    }
    let mut run = SceneRun::new(&scene.name, &mut details, &counts);
    run.variable_refresh = screens.refresh_varies();
    run.refresh_hz = screens.hz().filter(|_| !run.variable_refresh);
    End::Done(run, details)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_times_come_from_refreshes() {
        let ms = frequency() / 1000;
        let mut s = ScreenTimes::default();
        let seen = |present, refresh, latest_refresh, at: u64| present::ScreenReport {
            present,
            refresh,
            latest_refresh,
            latest_time: at * ms,
        };
        s.add(seen(1, 10, 10, 1000));
        s.add(seen(2, 12, 14, 1040));
        let of = |id| {
            s.shown_at(
                &Frame {
                    id,
                    ..Default::default()
                },
                1000 * ms,
            )
        };
        assert!(of(1).unwrap().abs() < 1e-4 && (of(2).unwrap() - 0.02).abs() < 1e-3);
        assert_eq!((of(3), of(0)), (None, None));
    }

    #[test]
    fn times_are_not_worked_out_when_the_refresh_rate_varies() {
        let sixtieth = frequency() / 60;
        let mut s = ScreenTimes::new(Some(165.0));
        let seen = |present, refresh, latest_refresh| present::ScreenReport {
            present,
            refresh,
            latest_refresh,
            latest_time: u64::from(latest_refresh) * sixtieth,
        };
        (1..20).for_each(|n| s.add(seen(n, n, n)));
        assert!(s.refresh_varies());
        s.add(seen(20, 20, 21));
        let known = |id| {
            s.shown_at(
                &Frame {
                    id,
                    ..Default::default()
                },
                0,
            )
            .is_some()
        };
        assert_eq!((known(19), known(20)), (true, false));
    }

    #[test]
    fn one_odd_refresh_reading_changes_nothing() {
        let one = frequency() / 100;
        let mut s = ScreenTimes::default();
        for n in 1..60u32 {
            let late = if n == 57 { one * 3 } else { 0 };
            s.add(present::ScreenReport {
                present: n,
                refresh: n,
                latest_refresh: n,
                latest_time: u64::from(n) * one + late,
            });
        }
        assert!((s.hz().unwrap() - 100.0).abs() < 0.1);
    }

    #[test]
    fn glide_evens_out_steps_and_catches_up_after_a_hitch() {
        let mut glide = Glide::default();
        let (mut last, mut most, mut least) = (0.0, 0.0f32, 1.0f32);
        for i in 1..900 {
            let wobble = if i % 2 == 0 { 0.006 } else { -0.006 };
            let at = i as f32 / 30.0 + wobble;
            let shown = glide.to(at, 1);
            assert!((shown - at).abs() < 0.03 && shown >= last);
            if i > 200 {
                (most, least) = (most.max(shown - last), least.min(shown - last));
            }
            last = shown;
        }
        assert!(
            most - least < 0.003,
            "steps from {least} to {most}, where the clock alone gives 0.024 apart"
        );
        assert!(
            (glide.to(31.0, 1) - 31.0).abs() < 0.001,
            "after a hitch it is where it should be"
        );
    }

    #[test]
    fn runtime_records_go_to_the_nearest_present() {
        let ms = frequency() / 1000;
        let frame = |at: u64| Frame {
            begin: 1000 * ms + at * ms,
            end: 1001 * ms + at * ms,
            ..Default::default()
        };
        let frames = [frame(0), frame(10), frame(20), frame(50)];
        let host = [Frame {
            shader_misses: Some(4),
            kind: Kind::Rendered,
            ..frame(50)
        }];
        let scene = &Route::parse(include_str!("../../../routes/leonida.json"))
            .unwrap()
            .scenes[0];
        let got = details(
            &frames,
            &host,
            &ScreenTimes::default(),
            1000 * ms,
            &Path::new(scene),
            25.0,
        );
        assert_eq!(got.len(), 3);
        assert!((got[2].ms - 30.0).abs() < 0.01);
        assert_eq!((got[1].shader_misses, got[2].shader_misses), (None, Some(4)));
        assert_eq!(got[2].generated, Some(false));
    }
}
