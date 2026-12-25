//! Draws every screen, in the style of an ECG printout. Sizes are in 1/1080 of the window's
//! height, so that everything looks the same at any resolution.

use vitals_core::diagnosis::{Health, diagnose, playback, suggestion};
use vitals_core::run::Run;

use crate::flight::{Moment, recent};
use crate::vicehook::ViceHook;

const PAPER: u32 = 0xF8DFE3FF;
const GRID: u32 = 0xEFB9C5FF;
const LINE: u32 = 0xDD8FA3FF;
const INK: u32 = 0x1C2150FF;
const PENCIL: u32 = 0x8A7FA3FF;
const PEN: u32 = 0xC4143AFF;

/// Where the middle of a capital letter sits, as a part of the text size. Measured in the game,
/// because ViceHook only places text by its top.
const CAPITAL_MIDDLE: f32 = 0.66;
const PROMPT_BAR: f32 = 56.0;
const BOLD: i32 = 2;
const PLAIN: i32 = 3;

#[derive(Clone, Copy)]
enum Button {
    UpDown,
    LeftRight,
    Choose,
    Back,
    Details,
}

pub struct Ui<'a> {
    pub hook: &'a ViceHook,
    /// The window's width, in the same units as everything else.
    pub width: f32,
    /// Whether to show gamepad buttons instead of keys.
    pub pad: bool,
    /// ViceHook's image of the game's button icons, once it is ready.
    pub icons: Option<i32>,
    handwriting: i32,
}

#[derive(Clone, Copy)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// The frame time at the top of a graph. Limited both ways, so that a smooth run looks flat and
/// one long freeze doesn't flatten everything else.
fn graph_top_ms(p99: f32) -> f32 {
    (p99 * 2.2).clamp(40.0, 120.0)
}

impl<'a> Ui<'a> {
    pub fn new(hook: &'a ViceHook) -> Self {
        let handwriting = hook.font("Ink Free", 700).unwrap_or(PLAIN);
        Self {
            hook,
            width: 1920.0,
            pad: false,
            icons: None,
            handwriting,
        }
    }

    pub fn resize(&mut self, (w, h): (u32, u32)) {
        if h > 0 {
            self.width = 1080.0 * w as f32 / h as f32;
        }
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32, c: u32) {
        self.hook
            .rect(x / self.width, y / 1080.0, w / self.width, h / 1080.0, c);
    }

    fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, c: u32) {
        self.hook.line(
            (a.0 / self.width, a.1 / 1080.0),
            (b.0 / self.width, b.1 / 1080.0),
            width / 1080.0,
            c,
        );
    }

    fn write(&self, s: &str, x: f32, y: f32, size: f32, c: u32, font: i32) {
        self.hook.text(s, x / self.width, y / 1080.0, size / 1080.0, c, 0, font);
    }

    fn write_right(&self, s: &str, x: f32, y: f32, size: f32, c: u32, font: i32) {
        self.hook.text(s, x / self.width, y / 1080.0, size / 1080.0, c, 2, font);
    }

    fn circle(&self, (x, y): (f32, f32), r: f32, width: f32) {
        // Slightly open and uneven, so that it looks drawn by hand.
        let point = |i: usize| {
            let t = i as f32 / 16.0 * 6.6 - 1.2;
            (x + t.cos() * r * (1.0 + i as f32 * 0.008), y + t.sin() * r * 1.2)
        };
        (0..16).for_each(|i| self.line(point(i), point(i + 1), width, PEN));
    }

    fn fps_lines(&self, a: Area, top: f32, labels: bool) {
        for fps in [60.0, 30.0] {
            let y = a.y + a.h - 1000.0 / fps / top * a.h;
            if y > a.y {
                self.rect(a.x, y, a.w, 1.5, LINE);
                if labels {
                    self.write_right(&format!("{fps} FPS"), a.x - 8.0, y - 10.0, 17.0, INK, PLAIN);
                }
            }
        }
    }

    /// Points are (0 to 1 across, ms), in order. When frames are closer together than the line can
    /// show, only the slowest is drawn, so that no hitch gets lost.
    ///
    /// `offset` is how far a scrolling graph has moved. Without it, frames would keep changing
    /// places between steps and the line would shimmer.
    fn trace(&self, a: Area, top: f32, offset: f32, points: impl Iterator<Item = (f32, f32)>, width: f32, c: u32) {
        let step = 4.0 / a.w;
        let mut last: Option<(f32, f32)> = None;
        let mut slot: Option<(i32, f32)> = None;
        let mut put = |(i, ms): (i32, f32)| {
            let p = (
                a.x + ((i as f32 + 0.5) * step - offset).clamp(0.0, 1.0) * a.w,
                a.y + a.h - (ms / top).min(1.0) * a.h,
            );
            if let Some(l) = last {
                self.line(l, p, width, c);
            }
            last = Some(p);
        };
        for (at, ms) in points {
            let i = ((at + offset) / step).floor() as i32;
            slot = match slot {
                Some((j, worst)) if j == i => Some((j, worst.max(ms))),
                other => {
                    if let Some(done) = other {
                        put(done);
                    }
                    Some((i, ms))
                }
            };
        }
        if let Some(done) = slot {
            put(done);
        }
    }

    /// `older` is another run's frame times for this scene, and its name.
    pub fn live_graph(&self, m: &Moment, scenes: usize, older: Option<(&[f32], &str)>) {
        const WINDOW: f32 = 8.0;
        const HEIGHT: f32 = 156.0;
        let top = 1080.0 - HEIGHT;
        self.rect(0.0, top, self.width, HEIGHT, PAPER);
        self.rect(0.0, top, self.width, 3.0, LINE);
        let a = Area {
            x: 440.0,
            y: top + 14.0,
            w: self.width - 440.0 - 200.0,
            h: HEIGHT - 26.0,
        };
        let time = m.at.max(0.0);
        let from = time - WINDOW;
        for s in 0..=WINDOW as i32 {
            let x = (s as f32 - time.fract()) / WINDOW;
            if x >= 0.0 {
                self.rect(a.x + x * a.w, a.y, 1.0, a.h, GRID);
            }
        }
        const TOP_MS: f32 = 60.0;
        let offset = from / WINDOW;
        self.fps_lines(a, TOP_MS, true);
        self.write(&m.scene.name, 40.0, top + 26.0, 34.0, INK, BOLD);

        if m.at < 0.0 {
            self.write(
                &format!("Scene {} of {scenes}, starts in {:.0} s", m.index + 1, (-m.at).ceil()),
                40.0,
                top + 72.0,
                22.0,
                INK,
                PLAIN,
            );
            self.prompts(0.0, top - PROMPT_BAR, 310.0, &[(Button::Back, "Stop check-up")]);
            return;
        }
        self.write(
            &format!(
                "Scene {} of {scenes}, {:.0} s left",
                m.index + 1,
                (m.scene.seconds - m.at).max(0.0).ceil()
            ),
            40.0,
            top + 72.0,
            22.0,
            INK,
            PLAIN,
        );

        if let Some((frames, name)) = older {
            self.write(&format!("Pencil line: {name}"), 40.0, top + 104.0, 18.0, PENCIL, PLAIN);
            let mut t = 0.0;
            let points = frames.iter().map(|ms| {
                t += ms / 1000.0;
                (t, *ms)
            });
            let shown = points
                .skip_while(|(t, _)| *t < from)
                .take_while(|(t, _)| *t <= time)
                .map(|(t, ms)| ((t - from) / WINDOW, ms));
            self.trace(a, TOP_MS, offset, shown, 2.0, PENCIL);
        }

        let (real, presents) = recent(m, from);
        let across = |at: f32| (at - from) / WINDOW;
        self.trace(a, TOP_MS, offset, real.iter().map(|d| (across(d.at), d.ms)), 3.0, INK);

        let times: Vec<f32> = real.iter().map(|d| d.ms).collect();
        let screen: Vec<Option<f32>> = real.iter().map(|d| d.screen_ms).collect();
        let place = |i: usize| a.x + across(real[i].at).clamp(0.0, 1.0) * a.w;
        self.microstutter_marks(
            a,
            vitals_core::stats::microstutters(&times, &screen)
                .into_iter()
                .map(|(i, _)| place(i)),
        );
        let marks = vitals_core::stats::hitches(&times)
            .into_iter()
            .map(|i| (place(i), times[i]))
            .collect();
        let mut labelled: Vec<f32> = Vec::new();
        for (x, ms) in without_overlaps(marks, 30.0) {
            let y = a.y + a.h - (ms / TOP_MS).min(1.0) * a.h;
            self.circle((x, y + 8.0), 14.0, 3.0);
            if labelled.iter().all(|l| (l - x).abs() > 130.0) {
                self.write(&format!("{ms:.0} ms"), x + 22.0, y - 4.0, 26.0, PEN, self.handwriting);
                labelled.push(x);
            }
        }

        let right = self.width - 40.0;
        let second: Vec<f32> = real
            .iter()
            .rev()
            .take_while(|d| time - d.at < 1.0)
            .map(|d| d.ms)
            .collect();
        let total = second.iter().sum::<f32>().max(1.0) / 1000.0;
        let shown = presents.iter().rev().take_while(|at| time - **at < 1.0).count();
        self.write_right(
            &format!("{:.0}", second.len() as f32 / total),
            right,
            top + 2.0,
            88.0,
            INK,
            BOLD,
        );
        if shown as f32 > second.len() as f32 * 1.1 {
            self.write_right("Real FPS", right, top + 92.0, 22.0, INK, PLAIN);
            self.write_right(
                &format!("{:.0} with frame gen", shown as f32 / total),
                right,
                top + 120.0,
                19.0,
                INK,
                PLAIN,
            );
        } else {
            self.write_right("FPS", right, top + 96.0, 22.0, INK, PLAIN);
        }
    }

    /// Marks too close together to tell apart are drawn as one.
    fn microstutter_marks(&self, a: Area, places: impl Iterator<Item = f32>) {
        let mut last = f32::MIN;
        for x in places {
            if x - last >= 4.0 {
                self.rect(x - 1.25, a.y + a.h - 11.0, 2.5, 11.0, PEN);
                last = x;
            }
        }
    }

    /// Covers the whole screen, because the camera jumps around behind it. `part` goes from 0 to 1.
    pub fn setup(&self, part: f32) {
        self.grid(0.0, 0.0, self.width, 1080.0);
        let (x, w) = (self.width * 0.5 - 480.0, 960.0);
        self.write("Performing one-time setup", x, 380.0, 68.0, INK, BOLD);
        self.write(
            "Learning ground heights, so the camera flies the same path every time.",
            x,
            464.0,
            26.0,
            INK,
            PLAIN,
        );
        self.rect(x, 620.0, w, 2.0, LINE);
        // The progress bar is a heartbeat, one every 160 units.
        const BEAT: [(f32, f32); 8] = [
            (0.0, 0.0),
            (60.0, 0.0),
            (70.0, -14.0),
            (80.0, 0.0),
            (90.0, 12.0),
            (100.0, -72.0),
            (112.0, 22.0),
            (122.0, 0.0),
        ];
        let end = x + w * part.clamp(0.0, 1.0);
        let mut last = (x, 620.0);
        for next in (0..6)
            .flat_map(|b| BEAT.map(|(dx, dy)| (x + b as f32 * 160.0 + dx, 620.0 + dy)))
            .chain([(x + w, 620.0)])
        {
            if next.0 > end {
                let along = ((end - last.0) / (next.0 - last.0).max(0.01)).clamp(0.0, 1.0);
                self.line(last, (end, last.1 + (next.1 - last.1) * along), 4.0, INK);
                break;
            }
            self.line(last, next, 4.0, INK);
            last = next;
        }
        self.write(&format!("{:.0}%", part * 100.0), x, 680.0, 34.0, INK, BOLD);
        self.prompts(x, 750.0, 220.0, &[(Button::Back, "Stop")]);
    }

    pub fn status(&self, title: &str, body: &str) {
        self.rect(0.0, 924.0, self.width, 156.0, PAPER);
        self.rect(0.0, 924.0, self.width, 3.0, LINE);
        self.write(title, 40.0, 950.0, 34.0, INK, BOLD);
        self.write(body, 40.0, 998.0, 22.0, INK, PLAIN);
    }

    fn grid(&self, x: f32, y: f32, w: f32, h: f32) {
        self.rect(x, y, w, h, PAPER);
        let step = 36.0;
        (1..(w / step) as i32 + 1).for_each(|i| self.rect(x + i as f32 * step, y, 1.0, h, 0xEFB9C560));
        (1..(h / step) as i32 + 1).for_each(|i| self.rect(x, y + i as f32 * step, w, 1.0, 0xEFB9C560));
    }

    /// The bar is dark because the game's button icons are white.
    fn prompts(&self, x: f32, y: f32, w: f32, prompts: &[(Button, &str)]) {
        const SIZE: f32 = 21.0;
        const ICON: f32 = 34.0;
        self.rect(x, y, w, PROMPT_BAR, INK);
        let middle = y + PROMPT_BAR / 2.0;
        let line = |s: &str, x, c, font| self.write(s, x, middle - SIZE * CAPITAL_MIDDLE, SIZE, c, font);
        let width = |s: &str, font| self.hook.text_width(s, SIZE / 1080.0, font) * self.width;
        let mut x = x + 22.0;
        for &(button, label) in prompts {
            let (icon, letter, key) = match button {
                Button::UpDown => ("Main_Button_10", "Up / Down", "Up / Down"),
                Button::LeftRight => ("Main_Button_11", "Left / Right", "Left / Right"),
                Button::Choose => ("Main_Button_30", "A", "Enter"),
                Button::Back => ("Main_Button_31", "B", "Backspace"),
                Button::Details => ("Main_Button_33", "Y", "Tab"),
            };
            if let Some((picture, place)) = self
                .icons
                .filter(|_| self.pad)
                .and_then(|p| Some((p, self.hook.icon(icon)?)))
            {
                let w = ICON * place.w as f32 / place.h as f32;
                self.hook.image_part(
                    picture,
                    &place,
                    x / self.width,
                    (middle - ICON / 2.0) / 1080.0,
                    w / self.width,
                    ICON / 1080.0,
                );
                x += w + 10.0;
            } else {
                let name = if self.pad { letter } else { key };
                let w = width(name, BOLD) + 18.0;
                self.rect(x, middle - 15.0, w, 30.0, PAPER);
                line(name, x + 9.0, INK, BOLD);
                x += w + 10.0;
            }
            line(label, x, PAPER, PLAIN);
            x += width(label, PLAIN) + 34.0;
        }
    }

    fn row(&self, x: f32, y: f32, w: f32, label: &str, value: &str, selected: bool) {
        let (back, ink) = if selected { (INK, PAPER) } else { (0, INK) };
        if selected {
            self.rect(x, y, w, 54.0, back);
        }
        self.write(
            label,
            x + 18.0,
            y + 27.0 - 28.0 * CAPITAL_MIDDLE,
            28.0,
            ink,
            if selected { BOLD } else { PLAIN },
        );
        self.write_right(value, x + w - 18.0, y + 27.0 - 23.0 * CAPITAL_MIDDLE, 23.0, ink, PLAIN);
    }

    pub fn menu(&self, rows: &[(&str, String)], selected: usize, latest: Option<&Run>, message: &str) {
        const W: f32 = 660.0;
        self.grid(0.0, 0.0, W, 1080.0);
        self.rect(W, 0.0, 4.0, 1080.0, LINE);
        self.write("VItals", 56.0, 52.0, 104.0, INK, BOLD);
        self.write("See how smoothly GTA VI runs on this PC", 60.0, 164.0, 26.0, INK, PLAIN);
        for (i, (label, value)) in rows.iter().enumerate() {
            self.row(42.0, 236.0 + i as f32 * 60.0, W - 84.0, label, value, i == selected);
        }
        if !message.is_empty() {
            wrap(message, 46)
                .iter()
                .enumerate()
                .for_each(|(i, l)| self.write(l, 60.0, 570.0 + i as f32 * 30.0, 24.0, PEN, PLAIN));
        }
        if let Some(run) = latest {
            let d = diagnose(run);
            self.write("Last check-up", 60.0, 690.0, 22.0, INK, PLAIN);
            wrap(&d.headline, 34)
                .iter()
                .take(2)
                .enumerate()
                .for_each(|(i, l)| self.write(l, 60.0, 720.0 + i as f32 * 38.0, 34.0, INK, BOLD));
            let a = Area {
                x: 60.0,
                y: 812.0,
                w: W - 120.0,
                h: 120.0,
            };
            self.whole_run(a, run, graph_top_ms(run.overall.p99_ms));
            self.write(
                &format!("{:.0} FPS on {}", run.overall.fps, run.runtime_label()),
                60.0,
                944.0,
                24.0,
                INK,
                PLAIN,
            );
        }
        self.prompts(
            0.0,
            1080.0 - PROMPT_BAR,
            W,
            &[
                (Button::UpDown, "Move"),
                (Button::Choose, "Select"),
                (Button::Back, "Close"),
            ],
        );
    }

    fn whole_run(&self, a: Area, run: &Run, top: f32) {
        self.fps_lines(a, top, false);
        let total = run.overall.seconds.max(0.001) * 1000.0;
        let mut t = 0.0;
        let points = run.scenes.iter().flat_map(|s| &s.frames).map(|ms| {
            t += ms;
            (t / total, *ms)
        });
        self.trace(a, top, 0.0, points, 2.0, INK);
    }

    /// `mark` counts along the selected scene's [`marks`](vitals_core::run::SceneRun::marks).
    pub fn results(&self, run: &Run, older: Option<&Run>, selected: usize, mark: Option<usize>, details: bool) {
        const SCENES_TOP: f32 = 322.0;
        self.grid(0.0, 0.0, self.width, 1080.0);
        self.verdict(run);
        self.facts(run);
        if let Some(older) = older {
            self.comparison(run, older);
        }
        let space = if details { 384.0 } else { 690.0 };
        let row_height = (space / run.scenes.len().max(1) as f32).min(170.0);
        for i in 0..run.scenes.len() {
            let mark = mark.filter(|_| i == selected);
            self.scene_row(
                run,
                older,
                i,
                SCENES_TOP + i as f32 * row_height,
                row_height,
                i == selected,
                mark,
            );
        }
        if details {
            self.details(run, selected, SCENES_TOP + space + 10.0);
        }

        let mut prompts = vec![(Button::UpDown, "Scene")];
        if run.scenes.get(selected).is_some_and(|s| !s.marks().is_empty()) {
            prompts.push((Button::LeftRight, "Hitch or microstutter"));
        }
        if mark.is_some() {
            prompts.push((Button::Choose, "Replay this moment"));
        }
        prompts.push((Button::Details, if details { "Hide details" } else { "Show details" }));
        prompts.push((Button::Back, "Back"));
        self.prompts(0.0, 1080.0 - PROMPT_BAR, self.width, &prompts);
    }

    fn verdict(&self, run: &Run) {
        let diagnosis = diagnose(run);
        let colour = if diagnosis.health == Health::Poor { PEN } else { INK };
        self.write(&diagnosis.headline, 70.0, 44.0, 68.0, colour, BOLD);
        self.write(&diagnosis.advice, 72.0, 122.0, 25.0, INK, PLAIN);
        self.write(&playback(run), 72.0, 152.0, 25.0, INK, PLAIN);
        if let Some(suggestion) = suggestion(run) {
            self.write(&suggestion, 72.0, 182.0, 25.0, INK, PLAIN);
        }
    }

    fn facts(&self, run: &Run) {
        let all = &run.overall;
        let microstutters = run.microstutters();
        let shown = run.shown_fps();
        let mut facts = vec![(all.fps, if shown.is_some() { "Real FPS" } else { "Average FPS" })];
        facts.extend(shown.map(|fps| (fps, "FPS with frame gen")));
        facts.extend([
            (all.low_1, "1% low FPS"),
            (all.low_01, "0.1% low FPS"),
            (all.hitches as f32, if all.hitches == 1 { "Hitch" } else { "Hitches" }),
            (
                microstutters as f32,
                if microstutters == 1 {
                    "Microstutter"
                } else {
                    "Microstutters"
                },
            ),
        ]);
        for (i, (value, label)) in facts.iter().enumerate() {
            let x = 70.0 + i as f32 * 235.0;
            self.write(&format!("{value:.0}"), x, 214.0, 60.0, INK, BOLD);
            self.write(label, x, 278.0, 21.0, INK, PLAIN);
        }
    }

    fn comparison(&self, run: &Run, older: &Run) {
        let right = self.width - 70.0;
        let change = (run.overall.fps / older.overall.fps.max(0.001) - 1.0) * 100.0;
        let words = match change.round() as i32 {
            0 => "Same speed as".to_owned(),
            n if n > 0 => format!("{n}% faster than"),
            n => format!("{}% slower than", -n),
        };
        self.write_right(&words, right, 224.0, 36.0, INK, BOLD);
        self.write_right(
            &format!("{} (pencil line)", older.runtime_label()),
            right,
            268.0,
            21.0,
            PENCIL,
            PLAIN,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn scene_row(
        &self,
        run: &Run,
        older: Option<&Run>,
        i: usize,
        y: f32,
        height: f32,
        selected: bool,
        mark: Option<usize>,
    ) {
        let scene = &run.scenes[i];
        let right = self.width - 70.0;
        let roomy = height >= 100.0;
        if selected {
            self.rect(50.0, y + 4.0, 8.0, height - 8.0, INK);
        }
        self.rect(70.0, y, right - 70.0, 1.5, LINE);
        self.write(&scene.name, 72.0, y + 8.0, 28.0, INK, BOLD);
        let speed = format!("{:.0} FPS, 1% low {:.0}", scene.stats.fps, scene.stats.low_1);
        self.write(&speed, 72.0, y + 41.0, 21.0, INK, PLAIN);
        if let Some(shown) = scene.shown_fps().filter(|_| roomy) {
            self.write(
                &format!("{shown:.0} FPS with frame gen"),
                72.0,
                y + 68.0,
                21.0,
                INK,
                PLAIN,
            );
        }

        let a = Area {
            x: 420.0,
            y: y + 10.0,
            w: right - 420.0,
            h: height - 20.0,
        };
        // The same for every scene, so that their lines can be compared.
        let top_ms = graph_top_ms(run.overall.p99_ms);
        let seconds = scene.stats.seconds.max(0.001);
        self.fps_lines(a, top_ms, roomy);
        let line = |frames: &[f32], width, colour| {
            let mut elapsed = 0.0;
            let points = frames.iter().map(|ms| {
                elapsed += ms / 1000.0;
                (elapsed / seconds, *ms)
            });
            self.trace(
                a,
                top_ms,
                0.0,
                points.take_while(|(across, _)| *across <= 1.001),
                width,
                colour,
            );
        };
        if let Some(older) = older.and_then(|r| r.scenes.get(i)) {
            line(&older.frames, 1.5, PENCIL);
        }
        line(&scene.frames, 2.5, INK);

        let x_of = |at: f32| a.x + (at / seconds).min(1.0) * a.w;
        let y_of = |ms: f32| a.y + a.h - (ms / top_ms).min(1.0) * a.h;
        self.microstutter_marks(a, scene.microstutters.iter().map(|m| x_of(m.at)));
        let hitches: Vec<(f32, f32)> = scene.hitches.iter().map(|h| (x_of(h.at), h.ms)).collect();
        for (x, ms) in without_overlaps(hitches.clone(), 24.0) {
            self.circle((x, y_of(ms) + 8.0), 11.0, 2.5);
        }
        if let Some(mark) = mark.and_then(|n| scene.marks().into_iter().nth(n)) {
            let x = x_of(mark.at);
            self.circle((x, y_of(mark.ms) + 8.0), 17.0, 5.0);
            let others: Vec<f32> = hitches.iter().map(|h| h.0).filter(|h| (h - x).abs() > 1.0).collect();
            self.mark_label(a, x, &mark.words, &others);
        }
    }

    /// Goes to the side with fewer other circles, as long as it fits in the graph.
    fn mark_label(&self, a: Area, x: f32, words: &str, other_circles: &[f32]) {
        const SIZE: f32 = 30.0;
        const GAP: f32 = 28.0;
        let width = self.hook.text_width(words, SIZE / 1080.0, self.handwriting) * self.width + 46.0;
        let circles_between = |from: f32, to: f32| other_circles.iter().filter(|c| **c > from && **c < to).count();
        let on_left = (x - width >= a.x).then(|| circles_between(x - width, x));
        let on_right = (x + width <= a.x + a.w).then(|| circles_between(x, x + width));
        let go_left = on_left.is_some_and(|left| on_right.is_none_or(|right| left < right));
        let covers_circles = (if go_left { on_left } else { on_right }).is_some_and(|n| n > 0);
        if covers_circles {
            let paper_x = if go_left { x - width } else { x + 24.0 };
            self.rect(paper_x, a.y - 6.0, width - 24.0, 34.0, PAPER);
        }
        if go_left {
            self.write_right(words, x - GAP, a.y - 8.0, SIZE, PEN, self.handwriting);
        } else {
            self.write(words, x + GAP, a.y - 8.0, SIZE, PEN, self.handwriting);
        }
    }

    fn details(&self, run: &Run, scene: usize, y: f32) {
        const LINES: usize = 9;
        let Some(s) = run.scenes.get(scene) else { return };
        self.rect(70.0, y, self.width - 140.0, 2.0, INK);
        let column = |x: f32, title: &str, lines: &[String]| {
            self.write(title, x, y + 14.0, 26.0, INK, BOLD);
            for (i, line) in lines.iter().take(LINES).enumerate() {
                self.write(line, x, y + 52.0 + i as f32 * 27.0, 20.0, INK, PLAIN);
            }
        };

        let t = &s.stats;
        let game_fps = match s.game_fps {
            Some(fps) => format!("The game's own count: {fps:.1} FPS"),
            None => "The game didn't give its own count".into(),
        };
        column(
            72.0,
            &s.name,
            &[
                format!("50% of frames took up to {:.2} ms", t.p50_ms),
                format!("95% took up to {:.2} ms", t.p95_ms),
                format!("99% took up to {:.2} ms", t.p99_ms),
                format!("Slowest frame: {:.2} ms", t.worst_ms),
                format!("{} real frames in {:.2} s", t.frames, t.seconds),
                format!("{} frames with frame gen", s.presents),
                game_fps,
            ],
        );

        let position = |p: [f32; 3]| format!("{:.0}, {:.0}, {:.0}", p[0], p[1], p[2]);
        let mut late: Vec<String> = s
            .hitches
            .iter()
            .take(5)
            .map(|h| {
                format!(
                    "{:.1} s: {:.0} ms, {}, at {}",
                    h.at,
                    h.ms,
                    h.cause.words(),
                    position(h.pos)
                )
            })
            .collect();
        if late.is_empty() {
            late.push("No hitches in this scene".into());
        }
        let latest = s.microstutters.iter().map(|m| m.late_ms).fold(0.0, f32::max);
        late.push(match s.microstutters.len() {
            0 => "No microstutters".into(),
            1 => format!("1 microstutter, {latest:.1} ms late"),
            n => format!("{n} microstutters, at most {latest:.1} ms late"),
        });
        late.push(format!("Screen times known for {} of {} frames", s.on_screen, t.frames));
        column(500.0, "Hitches and microstutters", &late);

        const ABOUT_X: f32 = 1130.0;
        let screen = run.refresh_hz().map(|hz| format!(" at {hz:.0} Hz")).unwrap_or_default();
        let timed_by = if run.timing == "runtime" {
            "the runtime"
        } else {
            "VItals"
        };
        let mut about = vec![
            format!("{}, build {}", run.runtime_label(), run.runtime.build),
            format!(
                "{} x {}{screen}, {}",
                run.system.width, run.system.height, run.system.gpu
            ),
            run.system.cpu.clone(),
            format!("Route {}, frames timed by {timed_by}", run.route),
        ];
        let letters = ((self.width - 70.0 - ABOUT_X) / (20.0 * 0.5)) as usize;
        about.extend(run.notes.iter().flat_map(|note| wrap(note, letters)));
        column(ABOUT_X, "This check-up", &about);
    }

    pub fn history(&self, runs: &[Run], selected: usize) {
        const W: f32 = 1180.0;
        self.grid(0.0, 0.0, W, 1080.0);
        self.rect(W, 0.0, 4.0, 1080.0, LINE);
        self.write("Past check-ups", 56.0, 52.0, 68.0, INK, BOLD);
        if runs.is_empty() {
            self.write(
                "No check-ups yet. Start one from the menu, and it will be saved here.",
                60.0,
                170.0,
                26.0,
                INK,
                PLAIN,
            );
        }
        for (i, run) in runs.iter().enumerate() {
            let d = &run.id;
            let date = if d.len() >= 13 && d.is_ascii() {
                format!("{}-{}-{} {}:{}", &d[..4], &d[4..6], &d[6..8], &d[9..11], &d[11..13])
            } else {
                d.clone()
            };
            let shown = run
                .shown_fps()
                .map(|f| format!(" ({f:.0} with frame gen)"))
                .unwrap_or_default();
            let label = format!("{:.0} FPS{shown}, 1% low {:.0}", run.overall.fps, run.overall.low_1);
            self.row(
                42.0,
                160.0 + i as f32 * 60.0,
                W - 84.0,
                &label,
                &format!("{}, {date} UTC", run.runtime_label()),
                i == selected,
            );
        }
        self.prompts(
            0.0,
            1080.0 - PROMPT_BAR,
            W,
            &[
                (Button::UpDown, "Move"),
                (Button::Choose, "Open"),
                (Button::Back, "Back"),
            ],
        );
    }
}

/// Drops marks that would overlap a worse one. Marks are (x, ms).
fn without_overlaps(mut marks: Vec<(f32, f32)>, gap: f32) -> Vec<(f32, f32)> {
    marks.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut kept: Vec<(f32, f32)> = Vec::new();
    for m in marks {
        if kept.iter().all(|k| (k.0 - m.0).abs() >= gap) {
            kept.push(m);
        }
    }
    kept
}

/// `width` is in letters.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().unwrap();
        if !line.is_empty() && line.len() + word.len() >= width {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines
}
