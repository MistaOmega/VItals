//! Access to ViceHook. Its functions are looked up at run time, so that an old
//! version leads to a message instead of a plugin that won't load.

use std::ffi::{CString, c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering::*};

use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{PCSTR, w};

pub type KeyHandler = extern "C" fn(u32, u16, u8, i32, i32, i32, i32);
pub type RowHandler = extern "C" fn(i32, *mut c_void);
type Proc = unsafe extern "system" fn() -> isize;

macro_rules! exports {
    (required { $($name:ident: ($($arg:ty),*) $(-> $ret:ty)?;)* } optional { $($opt:ident: ($($oarg:ty),*) $(-> $oret:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct Exports {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            $($opt: Option<unsafe extern "C" fn($($oarg),*) $(-> $oret)?>,)*
        }

        impl Exports {
            fn load(get: impl Fn(PCSTR) -> Option<Proc>) -> Option<Self> {
                // SAFETY: the signatures are those of ViceHook's public SDK.
                unsafe {
                    Some(Self {
                        $($name: std::mem::transmute::<Proc, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(get(PCSTR(concat!(stringify!($name), "\0").as_ptr()))?),)*
                        $($opt: get(PCSTR(concat!(stringify!($opt), "\0").as_ptr())).map(|f| std::mem::transmute::<Proc, unsafe extern "C" fn($($oarg),*) $(-> $oret)?>(f)),)*
                    })
                }
            }
        }
    };
}

exports! {
    required {
        scriptRegister: (*mut c_void, extern "C" fn());
        scriptUnregister: (*mut c_void);
        scriptWait: (u32);
        nativeInit: (u64);
        nativePush64: (u64);
        nativeCall: () -> *mut u64;
        nativeExists: (u64) -> i32;
        keyboardHandlerRegister: (KeyHandler);
        blockGameInput: (u32);
        drawRect: (f32, f32, f32, f32, u32);
        showNotification: (*const c_char);
        logLine: (*const c_char);
        getHookVersion: () -> u32;
    }
    optional {
        keyboardHandlerUnregister: (KeyHandler);
        drawTextFont: (*const c_char, f32, f32, f32, u32, i32, i32);
        drawLine: (f32, f32, f32, f32, f32, u32);
        createFont: (*const c_char, i32, i32) -> i32;
        getTextWidthFont: (*const c_char, f32, i32) -> f32;
        gameAtlasAt: (*const c_char, f32, *mut i32, *mut i32, *mut i32) -> i32;
        gameAtlasAtIcon: (f32, *const c_char, *mut Place) -> i32;
        drawImagePart: (i32, f32, f32, f32, f32, f32, f32, f32, f32, f32);
        layerBegin: (i32) -> i32;
        layerEnd: ();
        layerDraw: (i32, f32, f32);
        pauseRowAdd: (*const c_char, *const c_char, RowHandler, *mut c_void) -> i32;
        gameState: (*mut u32) -> u32;
        holdGamePad: (*mut c_void, *const c_char, u32) -> i32;
    }
}

pub struct ViceHook(Exports);

/// ViceHook wants to know which plugin holds the pad.
static MODULE: AtomicUsize = AtomicUsize::new(0);

/// ViceHook's `VhAtlasPlace`, field for field. In pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Place {
    x: i32,
    y: i32,
    pub w: i32,
    pub h: i32,
    origin: [f32; 2],
    advance: f32,
}

/// Twice the icons' own size, so they stay sharp on large screens.
const ICON_EM: f32 = 64.0;

fn text(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

impl ViceHook {
    pub fn find() -> Option<Self> {
        // SAFETY: ViceHook is never unloaded, so the addresses stay valid.
        let module = unsafe { GetModuleHandleW(w!("ViceHook.dll")) }.ok()?;
        Exports::load(|name| unsafe { GetProcAddress(module, name) }).map(Self)
    }

    pub fn can_draw(&self) -> bool {
        let e = &self.0;
        e.drawTextFont.is_some()
            && e.drawLine.is_some()
            && e.createFont.is_some()
            && e.layerBegin.is_some()
            && e.layerEnd.is_some()
            && e.layerDraw.is_some()
    }

    pub fn version(&self) -> u32 {
        unsafe { (self.0.getHookVersion)() }
    }

    pub fn register(&self, module: *mut c_void, main: extern "C" fn()) {
        MODULE.store(module as usize, Release);
        unsafe { (self.0.scriptRegister)(module, main) }
    }

    pub fn unregister(&self, module: *mut c_void) {
        unsafe {
            if let Some(f) = self.0.keyboardHandlerUnregister {
                f(crate::app::on_key);
            }
            (self.0.scriptUnregister)(module);
        }
    }

    pub fn keys(&self, handler: KeyHandler) {
        unsafe { (self.0.keyboardHandlerRegister)(handler) }
    }

    /// Returns on the game's next frame. Script fiber only.
    pub fn wait(&self) {
        unsafe { (self.0.scriptWait)(0) }
    }

    /// `None` when this game build doesn't have the native. Script fiber only.
    pub fn native(&self, id: u64, cells: &[u64]) -> Option<[u64; 2]> {
        unsafe {
            if (self.0.nativeExists)(id) == 0 {
                return None;
            }
            (self.0.nativeInit)(id);
            cells.iter().for_each(|&c| (self.0.nativePush64)(c));
            let result = (self.0.nativeCall)();
            (!result.is_null()).then(|| [*result, *result.add(1)])
        }
    }

    /// Lasts for one frame. Any thread. The pause button always gets through.
    pub fn block_input(&self) {
        const KEYBOARD: u32 = 1;
        const PAD_DIRECTIONS_A_AND_B: u32 = 2;
        const MOUSE: u32 = 8;
        const ALL_BUTTONS_BUT_START: u32 = 0xF3EF;
        const TRIGGERS_AND_STICKS: u32 = 0xF0000;
        unsafe { (self.0.blockGameInput)(KEYBOARD | PAD_DIRECTIONS_A_AND_B | MOUSE) }
        if let Some(hold) = self.0.holdGamePad {
            let module = MODULE.load(Acquire) as *mut c_void;
            unsafe { hold(module, c"VItals".as_ptr(), ALL_BUTTONS_BUT_START | TRIGGERS_AND_STICKS) };
        }
    }

    pub fn notify(&self, message: &str) {
        unsafe { (self.0.showNotification)(text(message).as_ptr()) }
    }

    pub fn log(&self, message: &str) {
        unsafe { (self.0.logLine)(text(&format!("[VItals] {message}")).as_ptr()) }
    }

    pub fn pause_row(&self, label: &str, body: &str, handler: RowHandler) -> bool {
        self.0.pauseRowAdd.is_some_and(
            |f| unsafe { f(text(label).as_ptr(), text(body).as_ptr(), handler, std::ptr::null_mut()) } != 0,
        )
    }

    /// `VH_STATE_*` bits, or 0 when ViceHook can't tell.
    pub fn state(&self) -> u32 {
        self.0.gameState.map_or(0, |f| unsafe { f(std::ptr::null_mut()) })
    }

    pub fn font(&self, family: &str, weight: i32) -> Option<i32> {
        self.0
            .createFont
            .map(|f| unsafe { f(text(family).as_ptr(), weight, 0) })
            .filter(|&f| f >= 0)
    }

    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32, rgba: u32) {
        unsafe { (self.0.drawRect)(x, y, w, h, rgba) }
    }

    pub fn line(&self, from: (f32, f32), to: (f32, f32), width: f32, rgba: u32) {
        if let Some(f) = self.0.drawLine {
            unsafe { f(from.0, from.1, to.0, to.1, width, rgba) }
        }
    }

    pub fn text(&self, s: &str, x: f32, y: f32, size: f32, rgba: u32, align: i32, font: i32) {
        if let Some(f) = self.0.drawTextFont {
            unsafe { f(text(s).as_ptr(), x, y, size, rgba, align, font) }
        }
    }

    /// As a fraction of the window's width.
    pub fn text_width(&self, s: &str, size: f32, font: i32) -> f32 {
        self.0
            .getTextWidthFont
            .map_or(0.0, |f| unsafe { f(text(s).as_ptr(), size, font) })
    }

    /// The image that holds the game's button icons. `None` means not ready yet,
    /// `Some(None)` means there won't be one.
    pub fn icons(&self) -> Option<Option<i32>> {
        let Some(f) = self.0.gameAtlasAt else { return Some(None) };
        let (mut picture, mut w, mut h) = (-1, 0, 0);
        match unsafe { f(c"".as_ptr(), ICON_EM, &mut picture, &mut w, &mut h) } {
            0 => None,
            1 => Some(Some(picture)),
            _ => Some(None),
        }
    }

    pub fn icon(&self, name: &str) -> Option<Place> {
        let mut place = Place::default();
        let found = self
            .0
            .gameAtlasAtIcon
            .is_some_and(|f| unsafe { f(ICON_EM, text(name).as_ptr(), &mut place) } != 0);
        (found && place.w > 0 && place.h > 0).then_some(place)
    }

    pub fn image_part(&self, picture: i32, p: &Place, x: f32, y: f32, w: f32, h: f32) {
        if let Some(f) = self.0.drawImagePart {
            unsafe { f(picture, p.x as f32, p.y as f32, p.w as f32, p.h as f32, x, y, w, h, 1.0) }
        }
    }

    /// Returns the layer to pass to `show`. Pass 0 to make a new one.
    pub fn record(&self, layer: i32, draw: impl FnOnce()) -> i32 {
        let (Some(begin), Some(end)) = (self.0.layerBegin, self.0.layerEnd) else {
            return -1;
        };
        let made = unsafe { begin(layer) };
        if made > 0 {
            draw();
            unsafe { end() };
        }
        made
    }

    pub fn show(&self, layer: i32) {
        if let Some(f) = self.0.layerDraw.filter(|_| layer > 0) {
            unsafe { f(layer, 0.0, 0.0) }
        }
    }
}
