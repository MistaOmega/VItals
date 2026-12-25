//! The game's natives that VItals needs, behind plain names.

use vitals_core::route::{Vec3, View};

use crate::vicehook::ViceHook;

pub type Entity = [u64; 2];

mod id {
    pub const CREATE_CAMERA: u64 = 0x15B993B9A8320786;
    pub const DESTROY_CAM: u64 = 0x2802AEBAB1981F49;
    pub const SET_CAM_ACTIVE: u64 = 0x9EC7FF3778D6A435;
    pub const SET_CAM_COORD: u64 = 0x611B6219061182BE;
    pub const SET_CAM_ROT: u64 = 0xF52878E69C20597E;
    pub const SET_CAM_FOV: u64 = 0x77262BD6D89991A6;
    pub const RENDER_SCRIPT_CAMS: u64 = 0x1B6BD1B0CCD7EE98;
    pub const IS_CAM_RENDERING: u64 = 0x3AC92C60BBEA0759;
    pub const FINAL_CAM_COORD: u64 = 0x13D4BE90ACAD1FDA;
    pub const SET_FOCUS: u64 = 0x99BABF1DDA091077;
    pub const CLEAR_FOCUS: u64 = 0x1B6C104179335083;
    pub const REQUEST_COLLISION: u64 = 0x9D5FCC36F5C8DF0E;
    pub const CLOCK_HOURS: u64 = 0x3D4E6E6637D30DF7;
    pub const CLOCK_MINUTES: u64 = 0x47DC2440B1E9DDCE;
    pub const SET_CLOCK: u64 = 0x04D21127C5AD3A60;
    pub const PAUSE_CLOCK: u64 = 0x6D40C881B2E5A6F3;
    pub const SET_WEATHER: u64 = 0x01F6A4A5A6E8B0E5;
    pub const FREEZE_WEATHER: u64 = 0x247EEB5028B53208;
    pub const CLEAR_WEATHER: u64 = 0x9001C33C7F5C670E;
    pub const CLEAR_WEATHER_PERSIST: u64 = 0xECE1B51627A201A3;
    pub const SET_HUD_ENABLED: u64 = 0xE51744387071BD00;
    pub const FRAME_COUNT: u64 = 0x030EFF3E882056A7;
    pub const GROUND_Z: u64 = 0x9CE61954D5D63565;
    pub const WATER_HEIGHT: u64 = 0x5D9D3FC0230C96F5;
    pub const PLAYER_PED: u64 = 0x6471F11FF69D8A77;
    pub const ENTITY_COORDS: u64 = 0x6C660BB25792A0F9;
    pub const IS_DEAD: u64 = 0x18AFB44582A4E077;
    pub const IN_VEHICLE: u64 = 0xE2DA35F466854298;
    pub const FREEZE_ENTITY: u64 = 0x294E68AB82610485;
    pub const SET_VISIBLE: u64 = 0x37B27ED0E86B4B03;
    pub const SET_INVINCIBLE: u64 = 0x3BD903475A3C78C9;
}

/// The only build these native ids were checked on.
pub const KNOWN_BUILD: &str = "1.0.2.1";

pub struct Game<'a>(pub &'a ViceHook);

/// The game's own name hash.
fn joaat(name: &str) -> u64 {
    let mut h = name.bytes().fold(0u32, |h, b| {
        let h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        let h = h.wrapping_add(h << 10);
        h ^ (h >> 6)
    });
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    u64::from(h.wrapping_add(h << 15))
}

/// Natives take arguments as 8-byte cells.
fn cell(v: f32) -> u64 {
    u64::from(v.to_bits())
}

fn cells(v: Vec3) -> [u64; 2] {
    [cell(v[0]) | cell(v[1]) << 32, cell(v[2])]
}

fn to_vec3(r: [u64; 2]) -> Vec3 {
    [
        f32::from_bits(r[0] as u32),
        f32::from_bits((r[0] >> 32) as u32),
        f32::from_bits(r[1] as u32),
    ]
}

pub fn distance(a: Vec3, b: Vec3) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// The game writes whole vectors here, which need this alignment.
#[repr(align(16))]
struct Out([f32; 4]);

impl Game<'_> {
    fn call(&self, id: u64, cells: &[u64]) -> Option<[u64; 2]> {
        self.0.native(id, cells)
    }

    fn call_bool(&self, id: u64, cells: &[u64]) -> bool {
        self.call(id, cells).is_some_and(|r| r[0] & 0xFF != 0)
    }

    pub fn player(&self) -> Option<Entity> {
        self.call(id::PLAYER_PED, &[]).filter(|e| *e != [0, 0])
    }

    pub fn is_dead(&self, e: Entity) -> bool {
        self.call_bool(id::IS_DEAD, &e)
    }

    pub fn in_vehicle(&self, e: Entity) -> bool {
        self.call_bool(id::IN_VEHICLE, &[e[0], e[1], 0, 0, 0])
    }

    pub fn position(&self, e: Entity) -> Option<Vec3> {
        self.call(id::ENTITY_COORDS, &[e[0], e[1], 1]).map(to_vec3)
    }

    /// Keeps the player safe and out of view while the camera is away.
    pub fn park(&self, e: Entity, on: bool) {
        let on = u64::from(on);
        self.call(id::SET_INVINCIBLE, &[e[0], e[1], on]);
        self.call(id::SET_VISIBLE, &[e[0], e[1], 1 - on]);
        self.call(id::FREEZE_ENTITY, &[e[0], e[1], on]);
    }

    pub fn load_ground(&self, at: Vec3) {
        self.call(id::REQUEST_COLLISION, &cells(at));
    }

    pub fn clock(&self) -> (u8, u8) {
        let get = |id| self.call(id, &[]).map_or(12, |r| r[0] as u8);
        (get(id::CLOCK_HOURS) % 24, get(id::CLOCK_MINUTES) % 60)
    }

    pub fn set_clock(&self, hour: u8, minute: u8, stopped: bool) {
        self.call(id::SET_CLOCK, &[hour.into(), minute.into(), 0, 0]);
        self.call(id::PAUSE_CLOCK, &[stopped.into(), 0]);
    }

    pub fn set_weather(&self, name: &str) {
        self.call(id::SET_WEATHER, &[joaat(name), 1, 1, 0, 0, 2, 0]);
        self.call(id::FREEZE_WEATHER, &[1]);
    }

    pub fn release_weather(&self) {
        self.call(id::FREEZE_WEATHER, &[0]);
        self.call(id::CLEAR_WEATHER, &[]);
        self.call(id::CLEAR_WEATHER_PERSIST, &[]);
    }

    /// The game never turns it back on by itself.
    pub fn show_hud(&self, on: bool) {
        self.call(id::SET_HUD_ENABLED, &[on.into()]);
    }

    /// Leaves out frames made by frame generation.
    pub fn frame_count(&self) -> Option<u32> {
        self.call(id::FRAME_COUNT, &[]).map(|r| r[0] as u32).filter(|&n| n != 0)
    }

    /// `None` until the ground there has loaded.
    pub fn ground(&self, at: Vec3) -> Option<f32> {
        let (mut z, mut normal) = (Out([0.0; 4]), Out([0.0; 4]));
        let [a, b] = cells([at[0], at[1], 1000.0]);
        let found = self.call_bool(id::GROUND_Z, &[a, b, &raw mut z as u64, &raw mut normal as u64]);
        // SAFETY: a live local. Volatile, because the compiler can't see the game write to it.
        let z = unsafe { std::ptr::read_volatile(&z.0[0]) };
        (found && z.is_finite()).then_some(z)
    }

    pub fn water(&self, at: Vec3) -> Option<f32> {
        let mut z = Out([0.0; 4]);
        let [a, b] = cells([at[0], at[1], 200.0]);
        let found = self.call_bool(id::WATER_HEIGHT, &[a, b, &raw mut z as u64]);
        // SAFETY: as in `ground`.
        let z = unsafe { std::ptr::read_volatile(&z.0[0]) };
        (found && z.is_finite()).then_some(z)
    }

    pub fn camera(&self) -> Option<Camera> {
        // GTA VI's own name for this type isn't public. Kerosene's tests show that GTA V's works.
        let handle = self.call(id::CREATE_CAMERA, &[joaat("DEFAULT_SCRIPTED_CAMERA"), 0])?[0] as i32;
        (handle >= 0).then_some(Camera(handle as u64))
    }

    pub fn aim(&self, camera: &Camera, v: &View) {
        let at = cells(v.pos);
        self.call(id::SET_CAM_COORD, &[camera.0, at[0], at[1], 0]);
        let turn = cells([v.pitch.to_radians(), 0.0, v.yaw.to_radians()]);
        self.call(id::SET_CAM_ROT, &[camera.0, turn[0], turn[1], 2, 0]);
        self.call(id::SET_CAM_FOV, &[camera.0, cell(v.fov)]);
        self.call(id::SET_FOCUS, &[at[0], at[1], 0, 0]);
    }

    pub fn show(&self, camera: &Camera) {
        self.call(id::SET_CAM_ACTIVE, &[camera.0, 1]);
        self.call(id::RENDER_SCRIPT_CAMS, &[1, 0, 0, 1, 0, 0]);
    }

    pub fn is_showing(&self, camera: &Camera, at: Vec3) -> bool {
        self.call_bool(id::IS_CAM_RENDERING, &[camera.0])
            || self
                .call(id::FINAL_CAM_COORD, &[])
                .is_some_and(|r| distance(to_vec3(r), at) < 2.0)
    }

    pub fn release_camera(&self, camera: Option<&Camera>) {
        if let Some(c) = camera {
            self.call(id::SET_CAM_ACTIVE, &[c.0, 0]);
            self.call(id::DESTROY_CAM, &[c.0, 0]);
        }
        self.call(id::RENDER_SCRIPT_CAMS, &[0, 0, 0, 1, 0, 0]);
        self.call(id::CLEAR_FOCUS, &[]);
    }
}

pub struct Camera(u64);

#[cfg(test)]
mod tests {
    #[test]
    fn hashes_as_the_game_does() {
        assert_eq!(super::joaat("adder"), 0xB779A091);
        assert_eq!(super::joaat("PAUSE_MENU"), 0x01C46AD2);
    }
}
