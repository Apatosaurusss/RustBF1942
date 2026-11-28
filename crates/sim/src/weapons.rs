//! Weapons and their projectiles, read from the object templates
//! (docs/spec/weapons-and-projectiles.md sections 3-7).

use glam::Vec3;
use respawn::script::{ObjectTemplate, TemplateRegistry};
use respawn::world::parse_vec3;

use crate::DT;

/// A script value that may be a plain number or a `CRD_<TYPE>/a/b/mirror` random
/// description. Returns the expected value (CRD_NONE: a; uniform: (a+b)/2; others: a).
pub fn crd_mean(s: &str) -> Option<f32> {
    if let Some(rest) = s.strip_prefix("CRD_").or_else(|| s.strip_prefix("crd_")) {
        let parts: Vec<&str> = rest.split('/').collect();
        let a: f32 = parts.get(1)?.parse().ok()?;
        let b: f32 = parts.get(2).and_then(|v| v.parse().ok()).unwrap_or(a);
        return Some(if parts[0].eq_ignore_ascii_case("uniform") { (a + b) / 2.0 } else { a });
    }
    s.parse().ok()
}

fn prop<'a>(t: &'a ObjectTemplate, name: &str) -> Option<&'a [String]> {
    t.find(name).map(|p| p.args.as_slice())
}
fn num(t: &ObjectTemplate, name: &str) -> Option<f32> {
    prop(t, name).and_then(|a| a.first()).and_then(|v| crd_mean(v))
}
fn nums(t: &ObjectTemplate, name: &str) -> Vec<f32> {
    prop(t, name).map(|a| a.iter().filter_map(|v| v.parse().ok()).collect()).unwrap_or_default()
}

/// A projectile template (only the settings the simulation uses).
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectileDef {
    pub name: String,
    /// Attacker material (0 = unset: the struck surface's material is used).
    pub material: u32,
    pub gravity_modifier: f32,
    pub time_to_live: f32,
    /// Falloff: fraction of damage kept at `dist_to_min_damage` and beyond (1 = no falloff).
    pub min_damage: f32,
    pub dist_to_start_lose_damage: f32,
    pub dist_to_min_damage: f32,
    /// 1 or 4: explodes on death.
    pub damage_type: i32,
    /// Splash material (explosions).
    pub material2: u32,
    pub die_after_collision: bool,
    pub detonate_on_water: bool,
    /// Explodes where it hits (with `damage_type` 1).
    pub has_collision_effect: bool,
    /// Explosion radius, metres (template default 10).
    pub radius: f32,
    /// Vertical scale of explosion distance (`YModOnExplosion`, default 1).
    pub y_mod: f32,
}

impl ProjectileDef {
    pub fn from_template(t: &ObjectTemplate) -> ProjectileDef {
        let flag = |n: &str, default: bool| num(t, n).map_or(default, |v| v != 0.0);
        ProjectileDef {
            name: t.name.clone(),
            material: num(t, "material").map_or(0, |v| v.max(0.0) as u32),
            gravity_modifier: num(t, "gravitymodifier").unwrap_or(1.0),
            time_to_live: num(t, "timetolive").unwrap_or(3.0),
            min_damage: num(t, "mindamage").unwrap_or(1.0),
            dist_to_start_lose_damage: num(t, "disttostartlosedamage").unwrap_or(0.0),
            dist_to_min_damage: num(t, "disttomindamage").unwrap_or(0.0),
            damage_type: num(t, "damagetype").map_or(0, |v| v as i32),
            material2: num(t, "material2").map_or(0, |v| v.max(0.0) as u32),
            die_after_collision: flag("dieaftercoll", true),
            detonate_on_water: flag("detonateonwatercollision", true),
            has_collision_effect: flag("hascollisioneffect", false),
            radius: num(t, "radius").unwrap_or(10.0),
            y_mod: num(t, "ymodonexplosion").unwrap_or(1.0),
        }
    }

    /// Explodes on contact (hit-detection spec 3.5: `damageType 1` + `hasCollisionEffect 1`).
    pub fn explodes_on_contact(&self) -> bool {
        self.damage_type == 1 && self.has_collision_effect
    }
}

/// A firearm template (hand weapon or vehicle gun).
#[derive(Clone, Debug, PartialEq)]
pub struct WeaponDef {
    pub name: String,
    pub projectile: ProjectileDef,
    /// Muzzle speed, m/s.
    pub velocity: f32,
    /// Rounds per **second** (spec 3, step 7).
    pub round_of_fire: f32,
    pub mag_size: i32,
    pub num_of_mag: i32,
    pub reload_time: f32,
    /// Semi-automatic: one shot per trigger press.
    pub fire_once: bool,
    /// Launch offset in the launch frame (right, up, forward).
    pub projectile_position: Vec3,
    /// Deviation floor (percent of distance).
    pub min_dev: f32,
    /// Fire deviation: (max, add per shot, decay per tick).
    pub fire_dev: (f32, f32, f32),
}

impl WeaponDef {
    /// Build from a FireArms/HandFireArms template, looking its projectile up in `objects`.
    pub fn from_templates(objects: &TemplateRegistry, weapon: &str) -> Option<WeaponDef> {
        let t = objects.get(weapon)?;
        let proj_name = prop(t, "projectiletemplate")?.first()?.clone();
        let projectile = ProjectileDef::from_template(objects.get(&proj_name)?);
        let fd = nums(t, "setfiredev");
        let pos = prop(t, "projectileposition").and_then(|a| a.first()).and_then(|v| parse_vec3(v)).unwrap_or_default();
        Some(WeaponDef {
            name: t.name.clone(),
            projectile,
            velocity: num(t, "velocity").unwrap_or(100.0),
            round_of_fire: num(t, "roundoffire").unwrap_or(1.0),
            mag_size: num(t, "magsize").map_or(30, |v| v as i32),
            num_of_mag: num(t, "numofmag").map_or(3, |v| v as i32),
            reload_time: num(t, "reloadtime").unwrap_or(1.0),
            fire_once: num(t, "fireonce").is_some_and(|v| v != 0.0),
            projectile_position: Vec3::new(pos.x, pos.y, pos.z),
            min_dev: num(t, "setmindev").unwrap_or(0.0),
            fire_dev: (fd.first().copied().unwrap_or(0.0), fd.get(1).copied().unwrap_or(0.0), fd.get(2).copied().unwrap_or(0.0)),
        })
    }

    /// Ticks between shots: the rate-of-fire timer counts down by one tick at a time.
    pub fn fire_interval_ticks(&self) -> u32 {
        if self.round_of_fire <= 0.0 {
            return u32::MAX;
        }
        ((1.0 / self.round_of_fire) / DT).ceil().max(1.0) as u32
    }
}

/// Runtime state of one weapon (spec 3 and 7).
#[derive(Clone, Debug)]
pub struct Firearm {
    pub def: WeaponDef,
    /// Rounds in the current magazine (-1 = infinite).
    pub rounds: i32,
    /// Magazines left including the current one (-1 = infinite).
    pub mags: i32,
    rof_ticks: u32,
    reload_ticks: u32,
    /// A reload asked for while the rate-of-fire timer still ran: starts when it can.
    reload_wanted: bool,
    trigger_held: bool,
    /// Accumulated fire deviation.
    pub fire_accum: f32,
}

/// A shot the weapon wants to spawn this tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub velocity: Vec3,
    pub origin: Vec3,
}

impl Firearm {
    pub fn new(def: WeaponDef) -> Firearm {
        Firearm {
            rounds: def.mag_size,
            mags: def.num_of_mag,
            rof_ticks: 0,
            reload_ticks: 0,
            reload_wanted: false,
            trigger_held: false,
            fire_accum: 0.0,
            def,
        }
    }

    pub fn reloading(&self) -> bool {
        self.reload_ticks > 0
    }

    /// Current total deviation (percent of distance).
    pub fn deviation(&self) -> f32 {
        self.def.min_dev + self.fire_accum
    }

    /// The reload input. The original polls the held key every tick, so a press during
    /// the rate-of-fire timer still reloads once the timer ends; a tap is kept until then.
    /// Dropped when a reload can't happen at all (full magazine, no spare magazine).
    pub fn request_reload(&mut self) {
        if !self.reload() && self.reload_possible() {
            self.reload_wanted = true;
        }
    }

    /// Whether a reload is allowed apart from the running timers.
    fn reload_possible(&self) -> bool {
        self.def.mag_size > 0 && self.rounds != self.def.mag_size && !(self.mags >= 0 && self.mags < 2)
    }

    /// Start a reload if allowed (spec 7.4). Partial magazines are thrown away.
    pub fn reload(&mut self) -> bool {
        let finite = self.mags >= 0;
        if self.def.mag_size <= 0
            || self.rounds == self.def.mag_size
            || (finite && self.mags < 2)
            || self.rof_ticks > 0
            || self.reload_ticks > 0
        {
            return false;
        }
        self.reload_ticks = ((self.def.reload_time / DT).ceil() as u32).max(1);
        true
    }

    /// One tick. `fire` is the trigger state; `frame` = (origin, forward, right, up) of the
    /// launch frame; `seed` makes the spread deterministic (spec 4.3: tick + barrel).
    pub fn tick(&mut self, fire: bool, frame: (Vec3, Vec3, Vec3, Vec3), seed: u32) -> Option<Shot> {
        let pressed = fire && !(self.def.fire_once && self.trigger_held);
        self.trigger_held = fire;
        self.fire_accum = (self.fire_accum - self.def.fire_dev.2).max(0.0);

        if self.reload_ticks > 0 {
            self.reload_ticks -= 1;
            if self.reload_ticks == 0 {
                if self.mags > 0 {
                    self.mags -= 1;
                }
                self.rounds = self.def.mag_size;
            }
            return None;
        }
        if self.rof_ticks > 0 {
            self.rof_ticks -= 1;
        }
        if self.reload_wanted {
            if !self.reload_possible() {
                self.reload_wanted = false;
            } else if self.reload() {
                self.reload_wanted = false;
                return None;
            }
        }
        if !pressed || self.rof_ticks > 0 {
            return None;
        }
        if self.rounds == 0 {
            self.reload();
            return None;
        }

        let (origin, fwd, right, up) = frame;
        let p = self.def.projectile_position;
        let spawn = origin + right * p.x + up * p.y + fwd * p.z;
        let mut v = fwd * self.def.velocity;
        let d = self.deviation();
        if d > 0.01 {
            let (a, b) = (rand_signed(seed) * d, rand_signed(seed.wrapping_add(512)) * d);
            v += up * (self.def.velocity * 0.01 * a) + right * (self.def.velocity * 0.01 * b);
        }
        if self.rounds > 0 {
            self.rounds -= 1;
        }
        self.rof_ticks = self.def.fire_interval_ticks();
        self.fire_accum = (self.fire_accum + self.def.fire_dev.1).min(self.def.fire_dev.0);
        Some(Shot { velocity: v, origin: spawn })
    }
}

/// Deterministic uniform value in [-1, 1] from a seed (a Park-Miller step).
/// Respawn's own generator: the retail one uses a fixed 1024-entry table.
fn rand_signed(seed: u32) -> f32 {
    let x = (u64::from(seed % 1024 + 1) * 16807 * 48271) % 2_147_483_647;
    (x as f32 / 2_147_483_647.0) * 2.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(fire_once: bool, rof: f32) -> WeaponDef {
        WeaponDef {
            name: "test".into(),
            projectile: ProjectileDef {
                name: "p".into(),
                material: 219,
                gravity_modifier: 0.0,
                time_to_live: 1.0,
                min_damage: 1.0,
                dist_to_start_lose_damage: 0.0,
                dist_to_min_damage: 0.0,
                damage_type: 0,
                material2: 0,
                die_after_collision: true,
                detonate_on_water: true,
                has_collision_effect: true,
                radius: 10.0,
                y_mod: 1.0,
            },
            velocity: 1000.0,
            round_of_fire: rof,
            mag_size: 5,
            num_of_mag: 2,
            reload_time: 1.0,
            fire_once,
            projectile_position: Vec3::ZERO,
            min_dev: 0.0,
            fire_dev: (0.0, 0.0, 0.0),
        }
    }

    const FRAME: (Vec3, Vec3, Vec3, Vec3) = (Vec3::ZERO, Vec3::NEG_Z, Vec3::X, Vec3::Y);

    #[test]
    fn crd_values() {
        assert_eq!(crd_mean("CRD_NONE/1/0/0"), Some(1.0));
        assert_eq!(crd_mean("CRD_UNIFORM/-0.1/-0.3/0"), Some(-0.2));
        assert_eq!(crd_mean("2.5"), Some(2.5));
    }

    #[test]
    fn fire_interval_matches_the_spec_table() {
        assert_eq!(def(true, 10.0).fire_interval_ticks(), 3); // Thompson
        assert_eq!(def(true, 15.0).fire_interval_ticks(), 2); // MG42
        let k98 = def(true, 0.37).fire_interval_ticks();
        assert!((81..=82).contains(&k98), "{k98}");
    }

    #[test]
    fn semi_auto_needs_a_release_and_automatic_keeps_firing() {
        let mut semi = Firearm::new(def(true, 10.0));
        let shots = (0..30).filter(|i| semi.tick(true, FRAME, *i).is_some()).count();
        assert_eq!(shots, 1);
        let mut auto = Firearm::new(def(false, 10.0));
        let shots = (0..15).filter(|i| auto.tick(true, FRAME, *i).is_some()).count();
        assert_eq!(shots, 5); // every 3 ticks, magazine of 5
        assert_eq!(auto.rounds, 0);
    }

    #[test]
    fn reload_pressed_between_shots_starts_when_the_timer_ends() {
        let mut w = Firearm::new(def(true, 10.0));
        let frame = (Vec3::ZERO, Vec3::NEG_Z, Vec3::X, Vec3::Y);
        assert!(w.tick(true, frame, 0).is_some()); // fire: the rate-of-fire timer runs
        w.request_reload(); // refused now (timer), but kept
        assert!(!w.reloading());
        let mut started = false;
        for t in 1..10 {
            w.tick(false, frame, t);
            started |= w.reloading();
        }
        assert!(started, "a reload pressed between shots must still happen");
        // A full magazine drops the request.
        let mut full = Firearm::new(def(true, 10.0));
        full.request_reload();
        for t in 0..10 {
            full.tick(false, frame, t);
            assert!(!full.reloading());
        }
    }

    #[test]
    fn empty_magazine_reloads_and_drops_partial_magazines() {
        let mut w = Firearm::new(def(false, 10.0));
        for i in 0..20 {
            w.tick(true, FRAME, i);
        }
        assert!(w.reloading() || w.rounds == 5);
        for i in 0..40 {
            w.tick(false, FRAME, i);
        }
        assert_eq!((w.rounds, w.mags), (5, 1));
        // With one magazine left, a reload is refused.
        w.tick(true, FRAME, 0);
        assert!(!w.reload());
    }
}
