//! Camera routes. Every PC flies them at the same pace, so that runs can be compared.

use serde::{Deserialize, Serialize};

pub type Vec3 = [f32; 3];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Route {
    pub name: String,
    pub version: u32,
    /// Time for each scene to load before measuring starts.
    pub settle_seconds: f32,
    pub scenes: Vec<Scene>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Scene {
    pub name: String,
    pub seconds: f32,
    pub hour: u8,
    #[serde(default)]
    pub minute: u8,
    /// The game's own weather name, such as `am_clear`.
    pub weather: String,
    pub keys: Vec<Key>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Key {
    pub pos: Vec3,
    #[serde(default)]
    pub height: Height,
    pub look: Look,
    #[serde(default = "default_fov")]
    pub fov: f32,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Height {
    #[default]
    Absolute,
    /// Counts from whatever is under `pos`: ground, a roof or water.
    Ground,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Look {
    At {
        at: Vec3,
    },
    /// Degrees. Yaw 0 looks along +y and grows to the left.
    Angles {
        yaw: f32,
        pitch: f32,
    },
}

fn default_fov() -> f32 {
    50.0
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub fov: f32,
}

impl Route {
    pub fn parse(json: &str) -> Result<Self, String> {
        let route: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        route.check()?;
        Ok(route)
    }

    fn check(&self) -> Result<(), String> {
        if self.scenes.is_empty() {
            return Err("it has no scenes".into());
        }
        if !(0.0..=120.0).contains(&self.settle_seconds) {
            return Err("settle_seconds must be between 0 and 120".into());
        }
        for s in &self.scenes {
            if s.keys.len() < 2 {
                return Err(format!("scene \"{}\" needs at least 2 keys", s.name));
            }
            if !(1.0..=600.0).contains(&s.seconds) || s.hour > 23 || s.minute > 59 {
                return Err(format!(
                    "scene \"{}\" needs 1 to 600 seconds, an hour up to 23 and a minute up to 59",
                    s.name
                ));
            }
            let finite = |k: &Key| {
                let look = match k.look {
                    Look::At { at } => at.iter().all(|v| v.is_finite()),
                    Look::Angles { yaw, pitch } => yaw.is_finite() && pitch.is_finite(),
                };
                look && k.pos.iter().all(|v| v.is_finite()) && (5.0..=130.0).contains(&k.fov)
            };
            if !s.keys.iter().all(finite) {
                return Err(format!(
                    "scene \"{}\" has a key with a missing number, or a fov outside 5 to 130",
                    s.name
                ));
            }
        }
        Ok(())
    }

    pub fn needs_ground(&self) -> bool {
        self.scenes
            .iter()
            .flat_map(|s| &s.keys)
            .any(|k| k.height == Height::Ground)
    }

    /// Runs are only compared when this matches.
    pub fn hash(&self) -> String {
        crate::fingerprint(serde_json::to_string(self).unwrap_or_default().as_bytes())
    }

    pub fn seconds(&self) -> f32 {
        self.scenes.iter().map(|s| s.seconds + self.settle_seconds).sum()
    }
}

impl Key {
    /// Does nothing to a key whose height is already absolute.
    pub fn settle_on(&mut self, ground: f32) {
        if self.height == Height::Ground {
            self.pos[2] += ground;
            if let Look::At { at } = &mut self.look {
                at[2] += ground;
            }
            self.height = Height::Absolute;
        }
    }

    fn angles(&self) -> (f32, f32) {
        match self.look {
            Look::Angles { yaw, pitch } => (yaw, pitch),
            Look::At { at } => {
                let d: Vec3 = std::array::from_fn(|i| at[i] - self.pos[i]);
                (
                    (-d[0]).atan2(d[1]).to_degrees(),
                    d[2].atan2(d[0].hypot(d[1])).to_degrees(),
                )
            }
        }
    }
}

/// `x`, `y`, `z`, yaw, pitch and field of view of each key.
pub struct Path(Vec<[f32; 6]>);

impl Path {
    pub fn new(scene: &Scene) -> Self {
        let mut knots: Vec<[f32; 6]> = Vec::with_capacity(scene.keys.len());
        for key in &scene.keys {
            let (mut yaw, pitch) = key.angles();
            if let Some(last) = knots.last() {
                // Otherwise a turn from 170 to -170 degrees would spin the long way round.
                yaw = last[3] + (yaw - last[3] + 180.0).rem_euclid(360.0) - 180.0;
            }
            knots.push([key.pos[0], key.pos[1], key.pos[2], yaw, pitch, key.fov]);
        }
        Self(knots)
    }

    /// `part` goes from 0 to 1 through the scene.
    pub fn view(&self, part: f32) -> View {
        let last = self.0.len() - 1;
        let at = part.clamp(0.0, 1.0) * last as f32;
        let i = (at as usize).min(last - 1);
        let t = at - i as f32;
        let knot = |k: isize| self.0[k.clamp(0, last as isize) as usize];
        let i = i as isize;
        let (a, b, c, d) = (knot(i - 1), knot(i), knot(i + 1), knot(i + 2));
        let v: [f32; 6] = std::array::from_fn(|n| {
            // A Catmull-Rom curve, because it passes through every key without sharp turns.
            0.5 * (2.0 * b[n]
                + (c[n] - a[n]) * t
                + (2.0 * a[n] - 5.0 * b[n] + 4.0 * c[n] - d[n]) * t * t
                + (3.0 * b[n] - a[n] - 3.0 * c[n] + d[n]) * t * t * t)
        });
        View {
            pos: [v[0], v[1], v[2]],
            yaw: v[3],
            pitch: v[4].clamp(-89.0, 89.0),
            fov: v[5].clamp(5.0, 130.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_route_is_valid() {
        let route = Route::parse(include_str!("../../../routes/leonida.json")).unwrap();
        assert!(route.scenes.len() >= 5);
        assert!(route.needs_ground());
    }

    #[test]
    fn path_hits_its_keys_and_turns_the_short_way() {
        let key = |x, yaw| Key {
            pos: [x, 0.0, 5.0],
            height: Height::Absolute,
            look: Look::Angles { yaw, pitch: 0.0 },
            fov: 50.0,
        };
        let scene = Scene {
            name: "s".into(),
            seconds: 1.0,
            hour: 0,
            minute: 0,
            weather: String::new(),
            keys: vec![key(0.0, 170.0), key(10.0, -170.0)],
        };
        let path = Path::new(&scene);
        assert_eq!(path.view(0.0).pos[0], 0.0);
        assert!((path.view(1.0).pos[0] - 10.0).abs() < 1e-4);
        assert!((path.view(0.5).yaw - 180.0).abs() < 0.01);
    }

    #[test]
    fn look_at_and_ground() {
        let mut key = Key {
            pos: [0.0, 0.0, 10.0],
            height: Height::Ground,
            look: Look::At { at: [-10.0, 0.0, 10.0] },
            fov: 50.0,
        };
        key.settle_on(7.0);
        assert_eq!(key.pos[2], 17.0);
        let (yaw, pitch) = key.angles();
        assert!((yaw - 90.0).abs() < 1e-3 && pitch.abs() < 1e-3);
    }
}
