//! A stand-in for `ViceHook.dll`: the exports VItals uses, a pretend game
//! behind the natives, and a drawing list that can be saved as an SVG.
//! Everything runs on the simulator's one main thread.
#![cfg(windows)]
#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::fmt::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};

use windows::Win32::System::Threading::{ConvertThreadToFiber, CreateFiber, SwitchToFiber};

type KeyHandler = extern "C" fn(u32, u16, u8, i32, i32, i32, i32);

#[derive(Clone, PartialEq)]
enum Draw {
    Rect([f32; 4], u32),
    Line([f32; 5], u32),
    Icon(i32, [f32; 4]),
    Text(String, [f32; 3], u32, i32, i32),
}

#[derive(Default)]
struct Sim {
    list: Vec<Draw>,
    shown: Vec<Draw>,
    layers: Vec<Vec<Draw>>,
    recording: Option<usize>,
    id: u64,
    args: Vec<u64>,
    world: HashMap<&'static str, u64>,
    frames: u64,
    focus_cleared: Option<std::time::Instant>,
}

static SIM: Mutex<Option<Sim>> = Mutex::new(None);
static MAIN: AtomicUsize = AtomicUsize::new(0);
static HOST: AtomicUsize = AtomicUsize::new(0);
static SCRIPT: AtomicUsize = AtomicUsize::new(0);
static KEYS: AtomicUsize = AtomicUsize::new(0);
static INPUT_BLOCKED: AtomicBool = AtomicBool::new(false);
static ROW: AtomicUsize = AtomicUsize::new(0);
static mut RESULT: [u64; 16] = [0; 16];

fn sim<T>(f: impl FnOnce(&mut Sim) -> T) -> T {
    f(SIM.lock().unwrap().get_or_insert_default())
}

fn draw(d: Draw) {
    sim(|s| match s.recording {
        Some(i) => s.layers[i].push(d),
        None => s.list.push(d),
    });
}

unsafe fn string(p: *const c_char) -> String {
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

#[unsafe(no_mangle)]
pub extern "C" fn scriptRegister(_: *mut c_void, main: usize) {
    MAIN.store(main, Release);
}
#[unsafe(no_mangle)]
pub extern "C" fn scriptUnregister(_: *mut c_void) {
    MAIN.store(0, Release);
}
#[unsafe(no_mangle)]
pub extern "C" fn scriptWait(_: u32) {
    unsafe { SwitchToFiber(HOST.load(Acquire) as *const c_void) }
}
#[unsafe(no_mangle)]
pub extern "C" fn nativeInit(id: u64) {
    sim(|s| (s.id, s.args) = (id, Vec::new()));
}
#[unsafe(no_mangle)]
pub extern "C" fn nativePush64(cell: u64) {
    sim(|s| s.args.push(cell));
}
#[unsafe(no_mangle)]
pub extern "C" fn nativeExists(_: u64) -> i32 {
    1
}
#[unsafe(no_mangle)]
pub extern "C" fn nativeCall() -> *mut u64 {
    let out = &raw mut RESULT;
    let result: [u64; 2] = sim(|s| {
        let a = s.args.clone();
        let world = &mut s.world;
        let mut set = |k, v| {
            world.insert(k, v);
            [0, 0]
        };
        match s.id {
            0x6471F11FF69D8A77 => [7, 9],
            0x15B993B9A8320786 => [3, 0],
            0x3AC92C60BBEA0759 => [*s.world.get("camera").unwrap_or(&0), 0],
            0x1B6BD1B0CCD7EE98 => set("camera", a[0]),
            0x294E68AB82610485 => {
                let settled = s.focus_cleared.is_none_or(|t| t.elapsed().as_secs_f32() > 1.5);
                if a[2] == 0 && !settled {
                    s.world.insert("fell", 1);
                }
                s.world.insert("frozen", a[2]);
                [0, 0]
            }
            0x37B27ED0E86B4B03 => set("visible", a[2]),
            0x3BD903475A3C78C9 => set("invincible", a[2]),
            0x247EEB5028B53208 => set("weather held", a[0]),
            0x6D40C881B2E5A6F3 => set("clock stopped", a[0]),
            0x04D21127C5AD3A60 => set("hour", a[0]),
            0xE51744387071BD00 => set("hud", a[0]),
            0x99BABF1DDA091077 => set("focus", 1),
            0x1B6C104179335083 => {
                s.focus_cleared = Some(std::time::Instant::now());
                s.world.insert("focus", 0);
                [0, 0]
            }
            0x3D4E6E6637D30DF7 => [15, 0],
            0x030EFF3E882056A7 => [s.frames, 0],
            0x9CE61954D5D63565 => {
                unsafe { *(a[2] as *mut f32) = 4.0 };
                [1, 0]
            }
            _ => [0, 0],
        }
    });
    unsafe {
        out.cast::<[u64; 2]>().write(result);
        out.cast()
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn keyboardHandlerRegister(handler: usize) {
    KEYS.store(handler, Release);
}
#[unsafe(no_mangle)]
pub extern "C" fn keyboardHandlerUnregister(_: usize) {
    KEYS.store(0, Release);
}
#[unsafe(no_mangle)]
pub extern "C" fn blockGameInput(_: u32) {
    INPUT_BLOCKED.store(true, Release);
}
/// Whether input was blocked since the last call. The real block lasts one frame too.
#[unsafe(no_mangle)]
pub extern "C" fn sim_take_block() -> bool {
    INPUT_BLOCKED.swap(false, AcqRel)
}
#[unsafe(no_mangle)]
pub extern "C" fn drawRect(x: f32, y: f32, w: f32, h: f32, c: u32) {
    draw(Draw::Rect([x, y, w, h], c));
}
#[unsafe(no_mangle)]
pub extern "C" fn drawLine(x1: f32, y1: f32, x2: f32, y2: f32, w: f32, c: u32) {
    draw(Draw::Line([x1, y1, x2, y2, w], c));
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drawTextFont(s: *const c_char, x: f32, y: f32, size: f32, c: u32, align: i32, font: i32) {
    draw(Draw::Text(unsafe { string(s) }, [x, y, size], c, align, font));
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gameAtlasAt(_: *const c_char, _: f32, texture: *mut i32, _: *mut i32, _: *mut i32) -> i32 {
    unsafe { *texture = 1 };
    1
}
/// There is no real picture here, so the number in the icon's name stands in for its place.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gameAtlasAtIcon(_: f32, name: *const c_char, place: *mut [i32; 7]) -> i32 {
    let n = unsafe { string(name) }
        .rsplit('_')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    unsafe { *place = [n, 0, 64, 64, 0, 0, 0] };
    1
}
#[unsafe(no_mangle)]
pub extern "C" fn drawImagePart(_: i32, n: f32, _: f32, _: f32, _: f32, x: f32, y: f32, w: f32, h: f32, _: f32) {
    draw(Draw::Icon(n as i32, [x, y, w, h]));
}
/// A rough average for Bahnschrift, which is close enough for layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getTextWidthFont(s: *const c_char, size: f32, _: i32) -> f32 {
    unsafe { string(s) }.chars().count() as f32 * size * 0.47 * 9.0 / 16.0
}
#[unsafe(no_mangle)]
pub extern "C" fn createFont(_: *const c_char, _: i32, _: i32) -> i32 {
    64
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn showNotification(s: *const c_char) {
    println!("notice: {}", unsafe { string(s) });
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn logLine(s: *const c_char) {
    println!("log: {}", unsafe { string(s) });
}
#[unsafe(no_mangle)]
pub extern "C" fn getHookVersion() -> u32 {
    0x002100
}
#[unsafe(no_mangle)]
pub extern "C" fn layerBegin(layer: i32) -> i32 {
    sim(|s| {
        if layer == 0 {
            s.layers.push(Vec::new());
        }
        let i = if layer == 0 {
            s.layers.len() - 1
        } else {
            layer as usize - 1
        };
        s.layers[i].clear();
        s.recording = Some(i);
        i as i32 + 1
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn layerEnd() {
    sim(|s| s.recording = None);
}
#[unsafe(no_mangle)]
pub extern "C" fn layerDraw(layer: i32, _: f32, _: f32) {
    sim(|s| s.list.extend_from_slice(&s.layers[layer as usize - 1]));
}
#[unsafe(no_mangle)]
pub extern "C" fn pauseRowAdd(_: *const c_char, _: *const c_char, handler: usize, _: *mut c_void) -> i32 {
    ROW.store(handler, Release);
    1
}

unsafe extern "system" fn enter(_: *mut c_void) {
    let main: extern "C" fn() = unsafe { std::mem::transmute(MAIN.load(Acquire)) };
    main();
    unreachable!("a script never returns");
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_tick(game_frame: u64) {
    unsafe {
        if HOST.load(Acquire) == 0 {
            HOST.store(ConvertThreadToFiber(None) as usize, Release);
        }
        if MAIN.load(Acquire) == 0 {
            return;
        }
        if SCRIPT.load(Acquire) == 0 {
            SCRIPT.store(CreateFiber(256 * 1024, Some(enter), None) as usize, Release);
        }
        sim(|s| s.frames = game_frame);
        if PAUSED.load(Acquire) {
            return sim(|s| s.shown.clear());
        }
        SwitchToFiber(SCRIPT.load(Acquire) as *const c_void);
        sim(|s| s.shown = std::mem::take(&mut s.list));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_key(key: u32) {
    let handler = KEYS.load(Acquire);
    if handler != 0 {
        let handler: KeyHandler = unsafe { std::mem::transmute(handler) };
        handler(key, 1, 0, 0, 0, 0, 0);
        handler(key, 1, 0, 0, 0, 1, 1);
    }
}

static PAUSED: AtomicBool = AtomicBool::new(false);
static ALERTS: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn sim_resume() {
    PAUSED.store(false, Release);
}
#[unsafe(no_mangle)]
pub extern "C" fn sim_paused() -> bool {
    PAUSED.load(Acquire)
}
#[unsafe(no_mangle)]
pub extern "C" fn sim_alerts() -> u32 {
    ALERTS.load(Acquire)
}

/// Picks VItals in the pause menu.
#[unsafe(no_mangle)]
pub extern "C" fn sim_pause_row() {
    let handler: extern "C" fn(i32, *mut c_void) = unsafe { std::mem::transmute(ROW.load(Acquire)) };
    PAUSED.store(true, Release);
    handler(1, std::ptr::null_mut());
    ALERTS.fetch_add(1, AcqRel);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sim_sees(text: *const c_char) -> bool {
    let text = unsafe { string(text) };
    sim(|s| {
        s.shown
            .iter()
            .any(|d| matches!(d, Draw::Text(t, ..) if t.contains(&text)))
    })
}

/// `u64::MAX` when the script never set it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sim_world(key: *const c_char) -> u64 {
    let key = unsafe { string(key) };
    sim(|s| s.world.get(key.as_str()).copied().unwrap_or(u64::MAX))
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_draws() -> usize {
    sim(|s| s.shown.len())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sim_save(path: *const c_char) {
    const W: f32 = 1920.0;
    const H: f32 = 1080.0;
    let colour = |c: u32| format!("#{:06x}\" {}-opacity=\"{:.3}", c >> 8, "PART", (c & 255) as f32 / 255.0);
    let mut out = format!(
        "<!doctype html><meta charset=\"utf-8\"><body style=\"margin:0\"><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{W}\" height=\"{H}\"><defs><linearGradient id=\"sky\" x2=\"0\" y2=\"1\"><stop stop-color=\"#28305e\"/><stop offset=\".6\" stop-color=\"#c0688a\"/><stop offset=\"1\" stop-color=\"#e8a27c\"/></linearGradient></defs><rect width=\"{W}\" height=\"{H}\" fill=\"url(#sky)\"/>"
    );
    sim(|s| {
        for d in &s.shown {
            let _ = match d {
                Draw::Rect([x, y, w, h], c) => {
                    write!(
                        out,
                        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{}\"/>",
                        x * W,
                        y * H,
                        w * W,
                        h * H,
                        colour(*c).replace("PART", "fill")
                    )
                }
                Draw::Icon(n, [x, y, w, h]) => {
                    let (x, y, r) = ((x + w / 2.0) * W, (y + h / 2.0) * H, h * H / 2.0);
                    let label = match n {
                        10 => "\u{2195}",
                        11 => "\u{2194}",
                        30 => "A",
                        31 => "B",
                        33 => "Y",
                        _ => "?",
                    };
                    write!(
                        out,
                        "<circle cx=\"{x}\" cy=\"{y}\" r=\"{r}\" fill=\"#fff\"/><text x=\"{x}\" y=\"{}\" text-anchor=\"middle\" style=\"font:700 {}px Bahnschrift\">{label}</text>",
                        y + r * 0.42,
                        r * 1.2
                    )
                }
                Draw::Line([a, b, c2, d2, w], c) => write!(
                    out,
                    "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke-width=\"{}\" stroke=\"{}\"/>",
                    a * W,
                    b * H,
                    c2 * W,
                    d2 * H,
                    (w * H).max(0.5),
                    colour(*c).replace("PART", "stroke")
                ),
                Draw::Text(t, [x, y, size], c, align, font) => {
                    let face = match font {
                        2 => "font-family:Bahnschrift;font-weight:700;font-stretch:75%",
                        3 => "font-family:Bahnschrift;font-weight:600;font-stretch:87%",
                        _ => "font-family:'Ink Free';font-weight:700",
                    };
                    let anchor = ["start", "middle", "end"][*align as usize];
                    let t = t.replace('&', "&amp;").replace('<', "&lt;");
                    write!(
                        out,
                        "<text x=\"{}\" y=\"{}\" text-anchor=\"{anchor}\" style=\"font-size:{}px;{face}\" fill=\"{}\">{t}</text>",
                        x * W,
                        y * H + size * H,
                        size * H,
                        colour(*c).replace("PART", "fill")
                    )
                }
            };
        }
    });
    out.push_str("</svg>");
    std::fs::write(unsafe { string(path) }, out).unwrap();
}
