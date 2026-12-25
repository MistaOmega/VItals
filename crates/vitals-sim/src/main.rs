//! Runs `VItals.asi` against a pretend game with a real Direct3D 12 window.
//!
//! `vitals-sim <runtime name> <ms per frame> <folder for pictures> [--host] [--framegen] [--pad]`

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    sim::run()
}

#[cfg(windows)]
mod sim {
    use std::ffi::{CString, c_char};
    use std::time::{Duration, Instant};

    use vitals_host::{Frame, Kind};
    use windows::Win32::Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, PCSTR, w};

    unsafe extern "system" fn window(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, message, w, l) }
    }

    fn chain() -> windows::core::Result<IDXGISwapChain3> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window),
                hInstance: GetModuleHandleW(None)?.into(),
                lpszClassName: w!("vitals-sim"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("vitals-sim"),
                w!("VItals simulator"),
                WS_OVERLAPPEDWINDOW,
                40,
                40,
                480,
                300,
                None,
                None,
                Some(class.hInstance),
                None,
            )?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device)?;
            let queue: ID3D12CommandQueue = device
                .unwrap()
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1920,
                Height: 1080,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            windows::core::Interface::cast(&factory.CreateSwapChainForHwnd(&queue, hwnd, &desc, None, None)?)
        }
    }

    struct Hook(HMODULE);

    impl Hook {
        fn get<T: Copy>(&self, name: &str) -> T {
            let name = CString::new(name).unwrap();
            let f =
                unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr().cast())) }.expect("the simulator's ViceHook.dll");
            unsafe { std::mem::transmute_copy(&f) }
        }
        fn sees(&self, text: &str) -> bool {
            self.get::<extern "C" fn(*const c_char) -> bool>("sim_sees")(CString::new(text).unwrap().as_ptr())
        }
        fn world(&self, key: &str) -> u64 {
            self.get::<extern "C" fn(*const c_char) -> u64>("sim_world")(CString::new(key).unwrap().as_ptr())
        }
        fn save(&self, path: String) {
            self.get::<extern "C" fn(*const c_char)>("sim_save")(CString::new(path).unwrap().as_ptr());
        }
    }

    struct Game {
        hook: Hook,
        chain: IDXGISwapChain3,
        pace: f32,
        host: bool,
        framegen: bool,
        frame: u64,
        measuring: Option<Instant>,
        most_draws: usize,
        expect_block: bool,
    }

    impl Game {
        fn frame(&mut self) {
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            let begin = Instant::now();
            self.frame += 1;
            // The real game skips its scripts on some frames too.
            if !self.frame.is_multiple_of(9) {
                self.hook.get::<extern "C" fn(u64)>("sim_tick")(self.frame);
            }
            self.most_draws = self
                .most_draws
                .max(self.hook.get::<extern "C" fn() -> usize>("sim_draws")());
            // Uneven, slower in the rain, with a hitch planted there every 2.5 seconds.
            let rain = self.hook.sees("Bayside in the rain") && self.hook.sees("s left");
            let wobble = (self.frame.wrapping_mul(2654435761) >> 7) % 100;
            let mut ms = self.pace + wobble as f32 * 0.02 + if rain { 4.0 } else { 0.0 };
            if self.framegen {
                // An uncapped game: some real frames take half as long as others.
                ms = self.pace * (0.6 + wobble as f32 * 0.008);
            }
            let mut misses = 0;
            if rain {
                let since = self.measuring.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_millis(2500) {
                    *since = Instant::now();
                    (ms, misses) = (85.0, 6);
                }
            } else {
                self.measuring = None;
            }
            std::thread::sleep(Duration::from_secs_f32(ms / 1000.0).saturating_sub(begin.elapsed()));
            if self.framegen {
                // As DLSS does on this layer: the generated frame goes out just before the real one.
                assert_eq!(unsafe { self.chain.Present(0, DXGI_PRESENT(0)) }.0, 0);
            }
            let start = vitals_host::now();
            let result = unsafe { self.chain.Present(0, DXGI_PRESENT(0)) };
            assert_eq!(result.0, 0, "Present: {result:?}");
            let blocked = self.hook.get::<extern "C" fn() -> bool>("sim_take_block")();
            assert!(blocked || !self.expect_block, "the game got the player's input");
            if self.host {
                vitals_host::frame(&Frame {
                    begin: start,
                    end: vitals_host::now(),
                    id: self.frame,
                    kind: Kind::Rendered,
                    cpu_us: Some((ms * 300.0) as u32),
                    gpu_us: Some((ms * 500.0) as u32),
                    shader_misses: Some(misses),
                    ..Default::default()
                });
            }
        }

        fn run(&mut self, seconds: f32) {
            let start = Instant::now();
            while start.elapsed().as_secs_f32() < seconds {
                self.frame();
            }
        }

        fn until(&mut self, text: &str) {
            let start = Instant::now();
            while !self.hook.sees(text) {
                assert!(start.elapsed().as_secs() < 180, "never saw \"{text}\"");
                self.frame();
            }
        }

        fn key(&mut self, key: u32) {
            self.hook.get::<extern "C" fn(u32)>("sim_key")(key);
            self.run(0.15);
        }

        fn expect_world_restored(&self) {
            assert_eq!(
                self.hook.world("fell"),
                u64::MAX,
                "the player was let go before the ground was back"
            );
            for (key, value) in [
                ("camera", 0),
                ("focus", 0),
                ("frozen", 0),
                ("visible", 1),
                ("invincible", 0),
                ("weather held", 0),
                ("clock stopped", 0),
                ("hour", 15),
            ] {
                assert_eq!(self.hook.world(key), value, "{key} wasn't put back");
            }
        }
    }

    pub fn run() -> windows::core::Result<()> {
        let args: Vec<String> = std::env::args().collect();
        let (name, pace, out) = (&args[1], args[2].parse().expect("ms per frame"), &args[3]);
        let host = args.iter().any(|a| a == "--host");
        if host {
            assert!(vitals_host::init(name, "1.0"));
        }
        let beside = std::env::current_exe().unwrap().parent().unwrap().to_owned();
        let chain = chain()?;
        let hook = Hook(unsafe { LoadLibraryW(&HSTRING::from(beside.join("ViceHook.dll").as_path()))? });
        let asi = unsafe { LoadLibraryW(&HSTRING::from(beside.join("VItals.dll").as_path()))? };
        Hook(asi).get::<extern "C" fn()>("ViceHookOnLoad")();
        let mut game = Game {
            hook,
            chain,
            pace,
            host,
            framegen: args.iter().any(|a| a == "--framegen"),
            frame: 0,
            measuring: None,
            most_draws: 0,
            expect_block: false,
        };
        let shot = |game: &Game, what: &str| game.hook.save(format!("{out}/{name}-{what}.html"));
        const F11: u32 = 0x7A;
        let pad = args.iter().any(|a| a == "--pad");
        let [enter, back, tab, right, down] = if pad {
            [0xC3, 0xC4, 0xC6, 0xCE, 0xCC]
        } else {
            [0x0D, 0x08, 0x09, 0x27, 0x28]
        };

        game.run(1.5);
        game.hook.get::<extern "C" fn()>("sim_pause_row")();
        // The press that picked the row must not start anything in VItals.
        game.hook.get::<extern "C" fn(u32)>("sim_key")(enter);
        game.run(1.0);
        assert_eq!(game.hook.get::<extern "C" fn() -> u32>("sim_alerts")(), 1);
        assert!(
            game.hook.get::<extern "C" fn() -> bool>("sim_paused")(),
            "VItals leaves the pause menu alone"
        );
        game.hook.get::<extern "C" fn()>("sim_resume")();
        game.run(0.4);
        assert!(game.hook.sees("Start check-up"), "the pause menu entry opens VItals");

        game.hook.get::<extern "C" fn()>("sim_pause_row")();
        game.run(0.6);
        game.hook.get::<extern "C" fn() -> bool>("sim_take_block")();
        game.run(0.2);
        let blocked = game.hook.get::<extern "C" fn() -> bool>("sim_take_block")();
        assert!(!blocked, "the pause menu works while VItals is open behind it");
        game.hook.get::<extern "C" fn()>("sim_resume")();
        game.run(0.4);
        game.expect_block = true;
        assert_eq!(
            game.hook.world("hud"),
            0,
            "the game's texts stay hidden while VItals is open"
        );

        game.key(enter);
        game.run(0.5);
        assert_eq!(game.hook.world("frozen"), 1);
        game.key(F11);
        game.until("Check-up stopped. Nothing was saved.");
        game.expect_world_restored();

        game.key(enter);
        game.run(0.3);
        shot(&game, "1-learning");
        game.until("Bayside in the rain");
        game.until("s left");
        game.run(9.5);
        shot(&game, "2-strip");
        game.until("0.1% low");
        game.expect_world_restored();
        shot(&game, "3-results");
        game.key(down);
        game.key(right);
        shot(&game, "4-hitch");
        game.key(tab);
        shot(&game, "5-figures");
        game.key(enter);
        game.run(4.0);
        shot(&game, "6-fly-back");
        game.until("0.1% low");
        game.expect_world_restored();
        game.key(back);
        shot(&game, "7-menu");
        [down, down, down, enter].iter().for_each(|&k| game.key(k));
        shot(&game, "8-history");
        game.expect_block = false;
        game.key(F11);
        assert!(!game.hook.sees("Past check-ups"));
        assert_eq!(game.hook.world("hud"), 1, "the game's HUD comes back");

        // ViceHook can reload the mod while the game keeps presenting.
        unsafe { FreeLibrary(asi)? };
        assert!(
            unsafe { GetModuleHandleW(w!("VItals.dll")) }.is_err(),
            "the mod unloads"
        );
        for _ in 0..50 {
            assert_eq!(unsafe { game.chain.Present(0, DXGI_PRESENT(0)) }.0, 0);
        }
        println!("ok: at most {} drawing calls in a frame", game.most_draws);
        Ok(())
    }
}
