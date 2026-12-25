//! Ties the screens, the player's input and the check-up together.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};

use serde::{Deserialize, Serialize};
use vitals_core::route::{Path, Route};
use vitals_core::run::{Detail, Mark, Run, SceneRun, Store, csv, rival};
use vitals_host::{Ring, frequency, now};

use crate::flight::{End, Flight, FrameReader, Glide, Moment, fly, frames_made, recover, seconds, survey};
use crate::game::Game;
use crate::ui::Ui;
use crate::vicehook::ViceHook;
use crate::{input_guard, present, system};

const BUILT_IN_ROUTE: &str = include_str!("../../../routes/leonida.json");
const VICEHOOK_TOO_OLD: &str = "VItals needs ViceHook 0.28.1 or newer. Update ViceHook, then restart the game.";
const STOPPED: &str = "Check-up stopped. Nothing was saved.";
const F11: u32 = 0x7A;
const RUNS_LISTED: usize = 12;

static KEYS: Mutex<VecDeque<u32>> = Mutex::new(VecDeque::new());
static OPEN_KEY: AtomicU32 = AtomicU32::new(F11);
static OPEN: AtomicBool = AtomicBool::new(false);
static LAST_PRESS_WAS_PAD: AtomicBool = AtomicBool::new(false);
static PAUSE_ROW_ADDED: AtomicBool = AtomicBool::new(false);

pub extern "C" fn on_key(key: u32, _: u16, _: u8, _: i32, _: i32, was_down: i32, is_up: i32) {
    const PAD_CODES: std::ops::RangeInclusive<u32> = 0xC3..=0xDA;
    const MOST_WAITING: usize = 32;
    if is_up == 0 && was_down == 0 {
        LAST_PRESS_WAS_PAD.store(PAD_CODES.contains(&key), Relaxed);
        let mut keys = waiting_keys();
        keys.truncate(MOST_WAITING - 1);
        keys.push_back(key);
    }
}

fn waiting_keys() -> std::sync::MutexGuard<'static, VecDeque<u32>> {
    KEYS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs on the game's UI thread while scripts are stopped, so it can only leave a note for them.
extern "C" fn on_pause_row(_: i32, _: *mut c_void) {
    OPEN.store(true, Release);
}

/// Safe to call again: the row is added once.
pub fn add_pause_row(hook: &ViceHook) {
    if !PAUSE_ROW_ADDED.swap(true, AcqRel) {
        let added = hook.pause_row("VItals", "VItals opens when you return to the game.", on_pause_row);
        hook.log(if added {
            "added to the pause menu"
        } else {
            "couldn't add VItals to the pause menu: ViceHook is too old. Use the shortcut key"
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Open,
    Up,
    Down,
    Left,
    Right,
    Choose,
    Back,
    Details,
}

fn next_input() -> Option<Input> {
    let mut keys = waiting_keys();
    while let Some(key) = keys.pop_front() {
        // Windows virtual-key codes: keyboard first, then gamepad.
        let input = match key {
            k if k == OPEN_KEY.load(Relaxed) => Input::Open,
            0x26 | 0xCB => Input::Up,
            0x28 | 0xCC => Input::Down,
            0x25 | 0xCD => Input::Left,
            0x27 | 0xCE => Input::Right,
            0x0D | 0xC3 => Input::Choose,
            0x08 | 0xC4 => Input::Back,
            0x09 | 0xC6 => Input::Details,
            _ => continue,
        };
        return Some(input);
    }
    None
}

/// `settings.json`, which players edit by hand.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    /// A Windows virtual-key code.
    open_key: u32,
    #[serde(alias = "live_strip")]
    live_graph: bool,
    /// A file name in `routes`, without `.json`. Empty means the built-in route.
    route: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            open_key: F11,
            live_graph: true,
            route: String::new(),
        }
    }
}

#[derive(Clone, PartialEq)]
enum CompareWith {
    BestMatch,
    Run(String),
    Nothing,
}

#[derive(Clone, Copy)]
enum MenuRow {
    Start,
    CompareWith,
    LiveGraph,
    History,
    Close,
}

impl MenuRow {
    const ALL: [Self; 5] = [
        Self::Start,
        Self::CompareWith,
        Self::LiveGraph,
        Self::History,
        Self::Close,
    ];
}

enum Screen {
    Closed,
    Menu {
        selected: usize,
        message: String,
    },
    Results {
        run: Box<Run>,
        scene: usize,
        mark: Option<usize>,
        details: bool,
    },
    History {
        selected: usize,
    },
}

impl Screen {
    fn menu(selected: MenuRow) -> Self {
        Self::Menu {
            selected: selected as usize,
            message: String::new(),
        }
    }

    fn results(run: Run) -> Self {
        Self::Results {
            run: Box::new(run),
            scene: 0,
            mark: None,
            details: false,
        }
    }
}

struct App<'a> {
    hook: &'a ViceHook,
    ui: Ui<'a>,
    dir: PathBuf,
    store: Store,
    settings: Settings,
    /// Newest first.
    runs: Vec<Run>,
    /// Only there when the runtime uses vitals-host.
    runtime_ring: Option<&'static Ring>,
    compare_with: CompareWith,
    /// ViceHook's saved drawing of the open page.
    layer: i32,
    redraw: bool,
    icons_settled: bool,
    hud_hidden: bool,
    ignore_input_until: u64,
}

/// The script's whole life. ViceHook runs it on a fiber and expects it never to return.
pub fn main(hook: &'static ViceHook) {
    hook.keys(on_key);
    hook.wait();
    if !hook.can_draw() {
        hook.log(&format!("ViceHook {:#08x} is too old", hook.version()));
        hook.notify(VICEHOOK_TOO_OLD);
        loop {
            hook.wait();
        }
    }
    add_pause_row(hook);
    start_timing(hook);

    let mut app = App::new(hook);
    let mut screen = Screen::Closed;
    loop {
        recover(&Game(hook), &app.flight_marker());
        // A panic must not take the game down with it.
        if catch_unwind(AssertUnwindSafe(|| app.step(&mut screen))).is_err() {
            hook.log("something went wrong, so the check-up was stopped");
            hook.notify("VItals ran into a problem and stopped the check-up. See ViceHook.log for details.");
            input_guard::release();
            screen = Screen::Closed;
        }
        app.hide_hud(!matches!(screen, Screen::Closed));
        hook.wait();
    }
}

fn start_timing(hook: &ViceHook) {
    // Direct3D needs more stack than a script fiber may have.
    let timing = std::thread::spawn(present::install);
    while !timing.is_finished() {
        hook.wait();
    }
    match timing.join() {
        Ok(Ok(())) => hook.log(&format!(
            "{} ready, made for game build {}",
            env!("CARGO_PKG_VERSION"),
            crate::game::KNOWN_BUILD
        )),
        Ok(Err(why)) => hook.log(&format!(
            "can't time frames ({why}). Only runtimes with vitals-host will work"
        )),
        Err(_) => hook.log("can't time frames. Only runtimes with vitals-host will work"),
    }
}

impl<'a> App<'a> {
    fn new(hook: &'a ViceHook) -> Self {
        let dir = system::data_dir();
        let settings: Settings = std::fs::read(dir.join("settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        OPEN_KEY.store(settings.open_key, Relaxed);
        let store = Store::new(&dir);
        Self {
            hook,
            ui: Ui::new(hook),
            runs: store.latest(RUNS_LISTED),
            store,
            settings,
            runtime_ring: None,
            compare_with: CompareWith::BestMatch,
            layer: 0,
            redraw: true,
            icons_settled: false,
            // Left behind when the mod was reloaded with its menu open.
            hud_hidden: hud_marker(&dir).exists(),
            ignore_input_until: 0,
            dir,
        }
    }

    fn flight_marker(&self) -> PathBuf {
        self.dir.join("flying")
    }

    /// Texts, calls and tips from the game would cover the graphs and get in the way of the menus.
    fn hide_hud(&mut self, hide: bool) {
        if self.hud_hidden == hide {
            return;
        }
        self.hud_hidden = hide;
        Game(self.hook).show_hud(!hide);
        let marker = hud_marker(&self.dir);
        if hide {
            let _ = std::fs::create_dir_all(&self.dir);
            let _ = std::fs::write(marker, "");
        } else {
            let _ = std::fs::remove_file(marker);
        }
    }

    fn route(&self) -> Result<Route, String> {
        if self.settings.route.is_empty() {
            return Route::parse(BUILT_IN_ROUTE);
        }
        let file = self
            .dir
            .join("routes")
            .join(&self.settings.route)
            .with_extension("json");
        let text =
            std::fs::read_to_string(&file).map_err(|e| format!("Can't open the route {}: {e}", file.display()))?;
        Route::parse(&text).map_err(|e| format!("Can't use the route {}: {e}", file.display()))
    }

    /// `None` until the one-time setup has measured the ground under this route.
    fn surveyed(&self, route: &Route) -> Option<Route> {
        if !route.needs_ground() {
            return Some(route.clone());
        }
        Route::parse(&std::fs::read_to_string(self.survey_file(route)).ok()?).ok()
    }

    fn survey_file(&self, route: &Route) -> PathBuf {
        self.dir.join("surveyed").join(format!("{}.json", route.hash()))
    }

    fn run_to_compare(&self, route: &Route) -> Option<&Run> {
        let hash = route.hash();
        let picked = match &self.compare_with {
            CompareWith::Nothing => return None,
            CompareWith::BestMatch => None,
            CompareWith::Run(id) => self.runs.iter().find(|r| r.id == *id && r.route_hash == hash),
        };
        picked.or_else(|| rival(&self.runs, &this_runtime(self.runtime_ring), &hash))
    }

    fn compare_with_next(&mut self) {
        let Some(route) = self.route().ok().and_then(|r| self.surveyed(&r)) else {
            return;
        };
        let hash = route.hash();
        let mut choices = vec![CompareWith::BestMatch];
        choices.extend(
            self.runs
                .iter()
                .filter(|r| r.route_hash == hash)
                .map(|r| CompareWith::Run(r.id.clone())),
        );
        choices.push(CompareWith::Nothing);
        let current = choices.iter().position(|c| *c == self.compare_with).unwrap_or(0);
        self.compare_with = choices[(current + 1) % choices.len()].clone();
    }

    fn save_settings(&self) {
        let _ = std::fs::create_dir_all(&self.dir);
        if let Ok(text) = serde_json::to_vec_pretty(&self.settings) {
            let _ = std::fs::write(self.dir.join("settings.json"), text);
        }
    }

    fn menu_rows(&self) -> Vec<(&'static str, String)> {
        let route = self.route();
        let row = |row: MenuRow| match row {
            MenuRow::Start => {
                let length = match &route {
                    Ok(r) => format!("{}:{:02}", r.seconds() as u32 / 60, r.seconds() as u32 % 60),
                    Err(_) => "Can't load the route".into(),
                };
                ("Start check-up", length)
            }
            MenuRow::CompareWith => {
                let surveyed = route.as_ref().ok().and_then(|r| self.surveyed(r));
                let value = match surveyed.as_ref().and_then(|r| self.run_to_compare(r)) {
                    Some(run) => format!("{}, {:.0} FPS", run.runtime_label(), run.overall.fps),
                    None if self.compare_with == CompareWith::Nothing => "Off".into(),
                    None => "No past check-up".into(),
                };
                ("Compare with", value)
            }
            MenuRow::LiveGraph => ("Live graph", if self.settings.live_graph { "On" } else { "Off" }.into()),
            MenuRow::History => ("Past check-ups", self.runs.len().to_string()),
            MenuRow::Close => ("Close", String::new()),
        };
        MenuRow::ALL.into_iter().map(row).collect()
    }

    fn show_page(&mut self, draw: impl FnOnce(&Ui)) {
        // Pages hold thousands of lines and only change on input, so ViceHook keeps the drawing.
        if std::mem::take(&mut self.redraw) {
            let ui = &self.ui;
            self.layer = self.hook.record(self.layer.max(0), || draw(ui));
        }
        self.hook.show(self.layer);
    }

    /// Asked every tick from the start, because ViceHook needs a few seconds to make the icons.
    fn fetch_icons(&mut self) {
        if self.icons_settled {
            return;
        }
        if let Some(icons) = self.hook.icons() {
            self.icons_settled = true;
            self.ui.icons = icons;
            self.redraw = true;
            if icons.is_none() {
                self.hook
                    .log("the game's button icons aren't available, so VItals shows letters");
            }
        }
    }

    fn step(&mut self, screen: &mut Screen) {
        self.fetch_icons();
        present::stay_loaded_if_chained();
        if self.runtime_ring.is_none() {
            self.runtime_ring = Ring::open_shared(std::process::id()).map(|r| &*Box::leak(Box::new(r)));
        }
        let picked_in_pause_menu = OPEN.swap(false, AcqRel);
        if picked_in_pause_menu {
            // The presses that led out of the pause menu must not also start a check-up.
            waiting_keys().clear();
            self.ignore_input_until = now() + frequency() / 5;
        }
        let input = next_input().filter(|_| now() >= self.ignore_input_until);
        let closed = matches!(screen, Screen::Closed);
        if picked_in_pause_menu || (closed && input == Some(Input::Open)) {
            self.ui.resize(present::size());
            self.redraw = true;
            *screen = Screen::menu(MenuRow::Start);
            return;
        }
        if closed {
            return;
        }

        input_guard::hold(self.hook);
        let device_changed = self.follow_input_device();
        self.redraw |= input.is_some() || device_changed;
        let next = match screen {
            _ if input == Some(Input::Open) => Some(Screen::Closed),
            Screen::Closed => None,
            Screen::Menu { selected, message } => self.menu(input, selected, message),
            Screen::History { selected } => self.history(input, selected),
            Screen::Results {
                run,
                scene,
                mark,
                details,
            } => self.results(input, run, scene, mark, details),
        };
        if let Some(next) = next {
            if matches!(next, Screen::Closed) {
                input_guard::release();
            }
            *screen = next;
        }
    }

    /// Each page returns the screen to go to, or `None` to stay.
    fn menu(&mut self, input: Option<Input>, selected: &mut usize, message: &str) -> Option<Screen> {
        let rows = MenuRow::ALL.len();
        match (input, MenuRow::ALL[*selected]) {
            (Some(Input::Up), _) => *selected = (*selected + rows - 1) % rows,
            (Some(Input::Down), _) => *selected = (*selected + 1) % rows,
            (Some(Input::Back), _) | (Some(Input::Choose), MenuRow::Close) => return Some(Screen::Closed),
            (Some(Input::Choose), MenuRow::Start) => {
                let result = self.check_up();
                self.redraw = true;
                return Some(match result {
                    Ok(run) => Screen::results(run),
                    Err(message) => Screen::Menu {
                        selected: MenuRow::Start as usize,
                        message,
                    },
                });
            }
            (Some(Input::Choose), MenuRow::History) => return Some(Screen::History { selected: 0 }),
            (Some(Input::Choose | Input::Left | Input::Right), MenuRow::CompareWith) => self.compare_with_next(),
            (Some(Input::Choose | Input::Left | Input::Right), MenuRow::LiveGraph) => {
                self.settings.live_graph ^= true;
                self.save_settings();
            }
            _ => {}
        }
        let (rows, latest) = (self.menu_rows(), self.runs.first().cloned());
        self.show_page(|ui| ui.menu(&rows, *selected, latest.as_ref(), message));
        None
    }

    fn history(&mut self, input: Option<Input>, selected: &mut usize) -> Option<Screen> {
        match input {
            Some(Input::Up) => *selected = selected.saturating_sub(1),
            Some(Input::Down) => *selected = (*selected + 1).min(self.runs.len().saturating_sub(1)),
            Some(Input::Back) => return Some(Screen::menu(MenuRow::History)),
            Some(Input::Choose) if *selected < self.runs.len() => {
                return Some(Screen::results(self.runs[*selected].clone()));
            }
            _ => {}
        }
        let runs = self.runs.clone();
        self.show_page(|ui| ui.history(&runs, *selected));
        None
    }

    fn results(
        &mut self,
        input: Option<Input>,
        run: &Run,
        scene: &mut usize,
        mark: &mut Option<usize>,
        details: &mut bool,
    ) -> Option<Screen> {
        let marks = run.scenes.get(*scene).map(SceneRun::marks).unwrap_or_default();
        let last_scene = run.scenes.len().saturating_sub(1);
        match input {
            Some(Input::Up) => (*scene, *mark) = (scene.saturating_sub(1), None),
            Some(Input::Down) => (*scene, *mark) = ((*scene + 1).min(last_scene), None),
            Some(Input::Right) if !marks.is_empty() => *mark = Some(mark.map_or(0, |m| (m + 1) % marks.len())),
            Some(Input::Left) if !marks.is_empty() => {
                *mark = Some(mark.map_or(marks.len() - 1, |m| (m + marks.len() - 1) % marks.len()));
            }
            Some(Input::Details) => *details ^= true,
            Some(Input::Back) => return Some(Screen::menu(MenuRow::Start)),
            Some(Input::Choose) => {
                if let Some(chosen) = mark.and_then(|m| marks.get(m))
                    && let Err(why) = self.replay(run, *scene, chosen)
                {
                    self.hook.notify(&why);
                }
            }
            _ => {}
        }
        let older = older_run(&self.runs, run).cloned();
        self.show_page(|ui| ui.results(run, older.as_ref(), *scene, *mark, *details));
        None
    }

    /// Returns whether the prompts have to change.
    fn follow_input_device(&mut self) -> bool {
        let pad = LAST_PRESS_WAS_PAD.load(Relaxed);
        std::mem::replace(&mut self.ui.pad, pad) != pad
    }

    fn keep_going(&self) -> bool {
        input_guard::hold(self.hook);
        !matches!(next_input(), Some(Input::Open | Input::Back))
    }

    /// The error is text for the player.
    fn check_up(&mut self) -> Result<Run, String> {
        let wanted = self.route()?;
        let flight = Flight::start(Game(self.hook), self.flight_marker())?;
        self.ui.resize(present::size());
        let mut notes = Vec::new();
        let route = match self.surveyed(&wanted) {
            Some(route) => route,
            None => self.one_time_setup(&flight, &wanted, &mut notes)?,
        };

        let older = self.run_to_compare(&route).cloned();
        let own_ring = present::ring();
        // Prefer our own timing, so that every runtime is measured the same way.
        let (mut frames, timing) = match self.runtime_ring {
            Some(ring) if own_ring.written() == 0 => (FrameReader::new(ring), "runtime"),
            _ => (FrameReader::new(own_ring), "present-hook"),
        };
        let mut runtime_frames = self.runtime_ring.map(FrameReader::new);

        let (mut scenes, mut csv_scenes): (Vec<SceneRun>, Vec<(String, Vec<Detail>)>) = Default::default();
        let mut camera_seen = false;
        let mut lost_focus = false;
        for (i, scene) in route.scenes.iter().enumerate() {
            let older_line = older
                .as_ref()
                .and_then(|r| Some((r.scenes.get(i)?.frames.as_slice(), r.runtime_label())));
            let path = Path::new(scene);
            let readers = (&mut frames, runtime_frames.as_mut());
            let end = fly(&flight, scene, i, route.settle_seconds, readers, |m: &Moment| {
                let measuring = m.at >= 0.0;
                if self.settings.live_graph || !measuring {
                    let older_line = older_line.as_ref().map(|(frames, name)| (*frames, name.as_str()));
                    self.ui.live_graph(m, route.scenes.len(), older_line);
                }
                if measuring {
                    let expected = path.view(m.at / scene.seconds).pos;
                    camera_seen = camera_seen || flight.game.is_showing(&flight.camera, expected);
                    lost_focus |= !game_has_focus();
                }
                self.keep_going()
            });
            match end {
                End::Done(run, details) => {
                    csv_scenes.push((scene.name.clone(), details));
                    scenes.push(run);
                }
                End::Cancelled => return Err(STOPPED.into()),
                End::Paused => return Err("Check-up stopped because the game was paused. Nothing was saved.".into()),
                End::NoFrames => {
                    return Err(
                        "VItals can't see any frames, so it can't measure them. Restart the game and try again.".into(),
                    );
                }
            }
            if !camera_seen {
                return Err("The game didn't switch to the VItals camera. Restart the game and try again.".into());
            }
        }
        // Gives control back to the player before the slower work of saving.
        drop(flight);

        notes.extend(self.notes_about(&scenes, lost_focus, frames.lost));
        let mut run = Run {
            id: system::stamp(),
            vitals: env!("CARGO_PKG_VERSION").into(),
            runtime: this_runtime(self.runtime_ring),
            system: system::system(),
            route: route.name.clone(),
            route_hash: route.hash(),
            timing: timing.into(),
            scenes,
            notes,
            ..Default::default()
        };
        run.finish();
        self.save(&run, &csv_scenes, older.as_ref());
        self.runs.insert(0, run.clone());
        self.runs.truncate(RUNS_LISTED);
        Ok(run)
    }

    fn one_time_setup(&self, flight: &Flight, wanted: &Route, notes: &mut Vec<String>) -> Result<Route, String> {
        let mut route = wanted.clone();
        flight.game.show(&flight.camera);
        let missing = survey(flight, &mut route, |part| {
            self.ui.setup(part);
            self.keep_going()
        })
        .ok_or(STOPPED)?;
        if missing > 0 {
            // Not kept, so that the next check-up tries again.
            notes.push(format!(
                "{missing} camera points had no ground below them, so this check-up can't be compared with others."
            ));
            return Ok(route);
        }
        let file = self.survey_file(wanted);
        let _ = std::fs::create_dir_all(file.parent().unwrap());
        let _ = std::fs::write(file, serde_json::to_vec_pretty(&route).unwrap_or_default());
        Ok(route)
    }

    /// Everything that could make the score mislead.
    fn notes_about(&self, scenes: &[SceneRun], lost_focus: bool, lost_frames: u64) -> Vec<String> {
        let mut notes = Vec::new();
        if lost_focus {
            notes.push("The game wasn't the active window the whole time. That can lower the score.".into());
        }
        if lost_frames > 0 {
            notes.push(format!(
                "VItals missed {lost_frames} frames because they came too fast."
            ));
        }
        if scenes.iter().any(|s| s.shown_fps().is_some()) {
            notes.push("Frame generation was on. The score counts only real frames.".into());
        }
        if scenes.iter().any(SceneRun::miscounted) {
            notes.push("VItals and the game counted different numbers of frames. Don't trust this score.".into());
        }
        if scenes.iter().any(|s| s.variable_refresh) {
            notes.push("Your screen seems to use G-Sync or FreeSync, so VItals knows fewer exact screen times.".into());
        }
        let held: usize = scenes.iter().map(|s| s.camera_held).sum();
        if held > 0 {
            notes.push(format!(
                "The camera stood still for {held} frames. VItals caused that, not your PC."
            ));
        }
        notes.push(format!(
            "The live graph was {}.",
            if self.settings.live_graph { "on" } else { "off" }
        ));
        notes
    }

    fn save(&self, run: &Run, scenes: &[(String, Vec<Detail>)], older: Option<&Run>) {
        match self
            .store
            .save(run, &csv(scenes), &vitals_core::report::html(run, older))
        {
            Ok(folder) => self.hook.log(&format!("check-up saved in {}", folder.display())),
            Err(e) => {
                self.hook.log(&format!("couldn't save the check-up: {e}"));
                self.hook
                    .notify("VItals couldn't save this check-up. Make sure your disk has free space.");
            }
        }
    }

    /// Flies past a marked moment again, without measuring. The error is text for the player.
    fn replay(&mut self, run: &Run, scene: usize, mark: &Mark) -> Result<(), String> {
        const LEAD_IN: f32 = 3.0;
        // The world needs a moment to load before the camera may move.
        const LOADING: f32 = 3.0;
        let route = self
            .route()
            .ok()
            .and_then(|r| self.surveyed(&r))
            .filter(|r| r.hash() == run.route_hash);
        let route = route.ok_or("This check-up used a different route, so VItals can't replay it.")?;
        let scene = route
            .scenes
            .get(scene)
            .ok_or("This check-up doesn't have that scene.")?;
        let path = Path::new(scene);
        let flight = Flight::start(Game(self.hook), self.flight_marker())?;
        flight.game.set_clock(scene.hour, scene.minute, true);
        flight.game.set_weather(&scene.weather);
        flight.game.show(&flight.camera);

        let from = (mark.at - LEAD_IN).max(0.0);
        let until = (mark.at + LEAD_IN).min(scene.seconds);
        let (start, mut glide, mut last_count) = (now(), Glide::default(), None);
        loop {
            let elapsed = seconds(now() - start);
            let time = from + (elapsed - LOADING).max(0.0);
            if time > until || !self.keep_going() {
                return Ok(());
            }
            let count = flight.game.frame_count();
            let smooth = from + (glide.to(elapsed, frames_made(last_count, count)) - LOADING).max(0.0);
            last_count = count;
            flight
                .game
                .aim(&flight.camera, &path.view((smooth / scene.seconds).min(1.0)));
            let body = if time < mark.at {
                format!("In {:.1} s: {}", mark.at - time, mark.words)
            } else {
                format!("Just now: {}", mark.words)
            };
            self.ui.status(&scene.name, &body);
            self.hook.wait();
        }
    }
}

/// Another runtime's run says more than an older one of the same, so it goes first.
fn older_run<'a>(runs: &'a [Run], run: &Run) -> Option<&'a Run> {
    let older: Vec<&Run> = runs
        .iter()
        .filter(|r| r.id < run.id && run.mismatch(r).is_none())
        .collect();
    older
        .iter()
        .find(|r| r.runtime != run.runtime)
        .or(older.first())
        .copied()
}

/// Kept after the first call, because it reads the whole program file.
fn this_runtime(ring: Option<&Ring>) -> vitals_core::run::Runtime {
    static KNOWN: std::sync::OnceLock<vitals_core::run::Runtime> = std::sync::OnceLock::new();
    KNOWN.get_or_init(|| system::runtime(ring)).clone()
}

fn hud_marker(dir: &std::path::Path) -> PathBuf {
    dir.join("hud-hidden")
}

fn game_has_focus() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    // SAFETY: the pointer is to a local, and any window handle is allowed.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}
