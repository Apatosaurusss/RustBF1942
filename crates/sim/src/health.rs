//! Hit points, destruction, soldier hit zones and explosions
//! (docs/spec/hit-detection.md sections 4-6).

use glam::Vec3;
use respawn::script::ObjectTemplate;

use crate::collision::CollisionWorld;
use crate::materials::MaterialTable;
use crate::weapons::crd_mean;

/// HP below this counts as dead (spec 4.1).
pub const DEAD_HP: f32 = 0.001;

/// Armour settings and state of one object.
#[derive(Clone, Debug, PartialEq)]
pub struct Armor {
    pub hit_points: f32,
    pub max_hit_points: f32,
    /// HP at or below which the object is critical (e.g. burning).
    pub critical_damage: f32,
    /// HP lost per second while critical (vehicles).
    pub hp_lost_while_critical: f32,
    /// `ObjectTemplate.material`: used for explosions (spec 5, step 3).
    pub material: u32,
    pub explosion_radius: f32,
    pub explosion_damage: f32,
    pub explosion_material: u32,
    /// Seconds accumulated toward the next once-per-second HP loss.
    bleed_timer: f32,
}

/// What an HP change did (spec 4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmorEvent {
    None,
    Critical,
    Destroyed,
}

impl Armor {
    pub fn new(hit_points: f32) -> Armor {
        Armor {
            hit_points,
            max_hit_points: hit_points,
            critical_damage: 0.0,
            hp_lost_while_critical: 0.0,
            material: 0,
            explosion_radius: 0.0,
            explosion_damage: 0.0,
            explosion_material: 0,
            bleed_timer: 0.0,
        }
    }

    /// Armour from a template with `hasArmor 1` (or hit points set); `None` otherwise.
    pub fn from_template(t: &ObjectTemplate) -> Option<Armor> {
        let num = |n: &str| t.find(n).and_then(|p| p.args.first()).and_then(|v| crd_mean(v));
        let has_armor = num("hasarmor").is_some_and(|v| v != 0.0);
        let hp = num("hitpoints");
        if !has_armor && hp.is_none() {
            return None;
        }
        let hp = hp.unwrap_or(100.0);
        Some(Armor {
            hit_points: hp,
            max_hit_points: num("maxhitpoints").unwrap_or(hp),
            critical_damage: num("criticaldamage").unwrap_or(0.0),
            hp_lost_while_critical: num("hplostwhilecriticaldamage").unwrap_or(1.0),
            material: num("material").map_or(0, |v| v.max(0.0) as u32),
            explosion_radius: num("explosionradius").unwrap_or(0.0),
            explosion_damage: num("explosiondamage").unwrap_or(0.0),
            explosion_material: num("explosionmaterial").map_or(0, |v| v.max(0.0) as u32),
            bleed_timer: 0.0,
        })
    }

    pub fn dead(&self) -> bool {
        self.hit_points < DEAD_HP
    }

    /// Apply damage (spec 4.1 step 6 and 4.2 transitions).
    pub fn damage(&mut self, amount: f32) -> ArmorEvent {
        if self.dead() || amount <= 0.0 {
            return ArmorEvent::None;
        }
        let before = self.hit_points;
        self.hit_points -= amount;
        if self.hit_points < DEAD_HP {
            self.hit_points = 0.0;
            return ArmorEvent::Destroyed;
        }
        if before > self.critical_damage && self.hit_points <= self.critical_damage {
            return ArmorEvent::Critical;
        }
        ArmorEvent::None
    }

    /// Over-time loss while critical, applied once per accumulated second (spec 4.5).
    /// `vehicle` selects the vehicles-only rule.
    pub fn tick(&mut self, dt: f32, vehicle: bool) -> ArmorEvent {
        if !vehicle || self.dead() || self.hp_lost_while_critical == 0.0 || self.hit_points > self.critical_damage {
            self.bleed_timer = 0.0;
            return ArmorEvent::None;
        }
        self.bleed_timer += dt;
        if self.bleed_timer < 1.0 {
            return ArmorEvent::None;
        }
        let elapsed = self.bleed_timer;
        self.bleed_timer = 0.0;
        self.damage(self.hp_lost_while_critical * elapsed)
    }

    pub fn reset(&mut self) {
        self.hit_points = self.max_hit_points;
        self.bleed_timer = 0.0;
    }
}

/// Soldier hit zones as spheres above the feet: (x right, y up, radius, material).
/// Retail uses skeleton bones (spec 6); a target whose model is animated gets
/// [`SoldierTarget::zones`] from its skeleton instead. These spheres approximate a
/// standing soldier for targets without one: head 40, torso 41, limbs 42.
pub const SOLDIER_ZONES: [(f32, f32, f32, u32); 10] = [
    (0.0, 1.62, 0.13, 40),
    (0.0, 1.38, 0.20, 41),
    (0.0, 1.12, 0.21, 41),
    (0.0, 0.92, 0.19, 41),
    (-0.30, 1.15, 0.08, 42),
    (0.30, 1.15, 0.08, 42),
    (-0.11, 0.60, 0.11, 42),
    (0.11, 0.60, 0.11, 42),
    (-0.11, 0.20, 0.10, 42),
    (0.11, 0.20, 0.10, 42),
];

/// Soldier hit points (`HitPoints 30` in CommonSoldierData).
pub const SOLDIER_HP: f32 = 30.0;
/// `ObjectTemplate.material` of soldiers: splash damage uses the head row (spec 5).
pub const SOLDIER_MATERIAL: u32 = 40;

/// A standing soldier used as a target (no AI yet).
#[derive(Clone, Debug)]
pub struct SoldierTarget {
    /// Feet position.
    pub position: Vec3,
    /// Heading (radians, 0 = north/-z, positive toward east).
    pub yaw: f32,
    pub team: i32,
    pub armor: Armor,
    /// Seconds until a dead target stands up again.
    pub respawn_in: f32,
    /// Stance the target holds (its model animates to match).
    pub stance: crate::soldier::Stance,
    /// Hit zones from the animated skeleton, world space: (centre, radius, material).
    /// Empty: [`SOLDIER_ZONES`] around a standing soldier.
    pub zones: Vec<(Vec3, f32, u32)>,
}

impl SoldierTarget {
    pub fn new(position: Vec3, yaw: f32, team: i32) -> SoldierTarget {
        SoldierTarget {
            position,
            yaw,
            team,
            armor: Armor::new(SOLDIER_HP),
            respawn_in: 0.0,
            stance: crate::soldier::Stance::Standing,
            zones: Vec::new(),
        }
    }

    fn zone_centre(&self, z: &(f32, f32, f32, u32)) -> Vec3 {
        let right = Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin());
        self.position + right * z.0 + Vec3::Y * z.1
    }

    /// Earliest zone the segment start..end passes through: (t, material, point).
    pub fn segment_hit(&self, start: Vec3, end: Vec3) -> Option<(f32, u32, Vec3)> {
        if self.armor.dead() {
            return None;
        }
        // Cheap reject against a bounding sphere around the body (a prone soldier
        // reaches about 1.8 m from his feet).
        let mid = self.position + Vec3::Y * 0.9;
        if point_segment_distance(mid, start, end) > 2.0 {
            return None;
        }
        let zones: Vec<(Vec3, f32, u32)> = if self.zones.is_empty() {
            SOLDIER_ZONES.iter().map(|z| (self.zone_centre(z), z.2, z.3)).collect()
        } else {
            self.zones.clone()
        };
        let mut best: Option<(f32, u32, Vec3)> = None;
        for (c, r, m) in zones {
            if let Some(t) = segment_sphere(start, end, c, r) {
                if best.is_none_or(|b| t < b.0) {
                    best = Some((t, m, start + (end - start) * t));
                }
            }
        }
        best
    }

    /// Chest position (cover test target for explosions): the highest torso zone of the
    /// animated skeleton, else 1.2 m above the feet.
    pub fn chest(&self) -> Vec3 {
        self.zones
            .iter()
            .filter(|z| z.2 == 41)
            .map(|z| z.0)
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap_or(self.position + Vec3::Y * 1.2)
    }
}

/// Fraction t in [0, 1] where the segment first enters the sphere.
pub fn segment_sphere(start: Vec3, end: Vec3, centre: Vec3, radius: f32) -> Option<f32> {
    let d = end - start;
    let f = start - centre;
    let a = d.dot(d);
    if a < 1e-12 {
        return None;
    }
    let b = 2.0 * f.dot(d);
    let c = f.dot(f) - radius * radius;
    if c <= 0.0 {
        return Some(0.0); // starts inside
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - disc.sqrt()) / (2.0 * a);
    (0.0..=1.0).contains(&t).then_some(t)
}

fn point_segment_distance(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// One explosion (spec 5): centre, radius, splash material, base damage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Explosion {
    pub centre: Vec3,
    pub radius: f32,
    pub material: u32,
    pub base: f32,
    pub y_mod: f32,
}

impl Explosion {
    /// Linear falloff: 1 at the centre, 0 at the radius, vertical distance scaled by `y_mod`.
    pub fn radial(&self, at: Vec3) -> f32 {
        let d = at - self.centre;
        let d = Vec3::new(d.x, d.y * self.y_mod, d.z).length();
        if self.radius <= 0.0 || d >= self.radius {
            0.0
        } else {
            ((self.radius - d) / self.radius).clamp(0.0, 1.0)
        }
    }

    /// Splash damage to an object of material `target_material` at `at`.
    pub fn damage_to(&self, table: &MaterialTable, target_material: u32, at: Vec3) -> f32 {
        let r = self.radial(at);
        if r <= 0.0 {
            return 0.0;
        }
        r * table.damage_mod(self.material, target_material) * self.base
    }

    /// Soldier cover test: is the line from the blast to the soldier's chest blocked?
    pub fn covered(&self, world: &CollisionWorld, chest: Vec3) -> bool {
        // Start just off the impact point so the surface that was hit doesn't count.
        let start = self.centre + (chest - self.centre).normalize_or_zero() * 0.3;
        world.segment_hit(start, chest, false).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hp_transitions() {
        let mut a = Armor::new(100.0);
        a.critical_damage = 12.0;
        a.hp_lost_while_critical = 1.5;
        assert_eq!(a.damage(50.0), ArmorEvent::None);
        assert_eq!(a.damage(40.0), ArmorEvent::Critical);
        // A burning Sherman at 10 HP loses 1.5/s: dead after 7 s.
        let mut events = Vec::new();
        for _ in 0..(30 * 8) {
            events.push(a.tick(1.0 / 30.0, true));
        }
        assert!(events.contains(&ArmorEvent::Destroyed));
        assert!(a.dead());
        assert_eq!(a.damage(10.0), ArmorEvent::None);
    }

    #[test]
    fn soldier_zones_headshot_vs_legs() {
        let s = SoldierTarget::new(Vec3::ZERO, 0.0, 1);
        // A shot at head height along -z.
        let head = s.segment_hit(Vec3::new(0.0, 1.62, 10.0), Vec3::new(0.0, 1.62, -10.0)).unwrap();
        assert_eq!(head.1, 40);
        let legs = s.segment_hit(Vec3::new(0.11, 0.6, 10.0), Vec3::new(0.11, 0.6, -10.0)).unwrap();
        assert_eq!(legs.1, 42);
        assert!(s.segment_hit(Vec3::new(3.0, 1.0, 10.0), Vec3::new(3.0, 1.0, -10.0)).is_none());
        // Zones from a skeleton replace the standing spheres: a prone soldier's head lies
        // forward on the ground.
        let mut prone = SoldierTarget::new(Vec3::ZERO, 0.0, 1);
        prone.zones = vec![(Vec3::new(0.0, 0.25, -1.5), 0.12, 40), (Vec3::new(0.0, 0.2, -0.8), 0.2, 41)];
        assert!(prone.segment_hit(Vec3::new(0.0, 1.62, 10.0), Vec3::new(0.0, 1.62, -10.0)).is_none());
        let h = prone.segment_hit(Vec3::new(5.0, 0.25, -1.5), Vec3::new(-5.0, 0.25, -1.5)).unwrap();
        assert_eq!(h.1, 40);
        assert!((prone.chest() - Vec3::new(0.0, 0.2, -0.8)).length() < 1e-6);
    }

    #[test]
    fn explosion_falloff() {
        let e = Explosion { centre: Vec3::ZERO, radius: 10.0, material: 205, base: 10.0, y_mod: 1.0 };
        assert_eq!(e.radial(Vec3::ZERO), 1.0);
        assert!((e.radial(Vec3::new(5.0, 0.0, 0.0)) - 0.5).abs() < 1e-6);
        assert_eq!(e.radial(Vec3::new(11.0, 0.0, 0.0)), 0.0);
    }
}
