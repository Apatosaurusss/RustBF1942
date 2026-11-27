//! Projectile flight and hits (docs/spec/weapons-and-projectiles.md sections 10-11).
//!
//! Point projectiles: each 30 Hz tick integrates with 4 sub-steps under
//! `g = -10 * gravityModifier` (projectiles use -10, not the soldier's -14.73), then
//! tests the swept segment from the previous to the new position against terrain,
//! water and object collision meshes; the earliest hit wins. No penetration, no
//! ricochet. Lifetime is `timeToLive` seconds.

use glam::Vec3;

use crate::collision::{CollisionWorld, SegmentHit};
use crate::DT;

/// Gravity for projectiles, m/s² (downward).
pub const PROJECTILE_GRAVITY: f32 = 10.0;

#[derive(Clone, Debug)]
pub struct Projectile {
    pub position: Vec3,
    pub velocity: Vec3,
    /// Where it was fired from (damage falloff uses the straight distance to this point).
    pub origin: Vec3,
    /// Index of its definition in the caller's weapon list.
    pub weapon: usize,
    pub gravity_modifier: f32,
    pub detonate_on_water: bool,
    pub age: f32,
    pub time_to_live: f32,
}

/// What happened to a projectile this tick.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Flying,
    Expired,
    Hit(SegmentHit),
}

impl Projectile {
    /// Advance one tick and test the swept segment. The caller removes it unless `Flying`.
    pub fn tick(&mut self, world: &CollisionWorld) -> Outcome {
        let start = self.position;
        let a = Vec3::new(0.0, -PROJECTILE_GRAVITY * self.gravity_modifier, 0.0);
        let h = DT / 4.0;
        for _ in 0..4 {
            self.velocity += a * h;
            self.position += self.velocity * h;
        }
        self.age += DT;
        if let Some(hit) = world.segment_hit(start, self.position, self.detonate_on_water) {
            self.position = hit.point;
            return Outcome::Hit(hit);
        }
        if self.age >= self.time_to_live {
            return Outcome::Expired;
        }
        Outcome::Flying
    }

    /// Straight-line distance from the firing point (spec 11.3).
    pub fn distance_from_origin(&self) -> f32 {
        self.position.distance(self.origin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::{HitKind, Tri, BULLET, WALK};

    fn wall_at(z: f32) -> CollisionWorld {
        let mut w = CollisionWorld::default();
        let (a, b, c, d) =
            (Vec3::new(-50.0, -50.0, z), Vec3::new(50.0, -50.0, z), Vec3::new(50.0, 50.0, z), Vec3::new(-50.0, 50.0, z));
        w.push_tri(Tri { a, b, c, material: 52, flags: WALK | BULLET, object: crate::collision::NO_OBJECT });
        w.push_tri(Tri { a, b: c, c: d, material: 52, flags: WALK | BULLET, object: crate::collision::NO_OBJECT });
        w
    }

    fn bullet(v: Vec3, g: f32) -> Projectile {
        Projectile {
            position: Vec3::ZERO,
            velocity: v,
            origin: Vec3::ZERO,
            weapon: 0,
            gravity_modifier: g,
            detonate_on_water: true,
            age: 0.0,
            time_to_live: 1.0,
        }
    }

    #[test]
    fn fast_bullet_hits_a_wall_it_would_tunnel_through() {
        let w = wall_at(-100.0);
        let mut p = bullet(Vec3::new(0.0, 0.0, -1000.0), 0.0); // 33 m per tick
        let mut outcome = Outcome::Flying;
        for _ in 0..10 {
            outcome = p.tick(&w);
            if outcome != Outcome::Flying {
                break;
            }
        }
        match outcome {
            Outcome::Hit(h) => {
                assert_eq!(h.kind, HitKind::Object);
                assert_eq!(h.material, 52);
                assert!((p.distance_from_origin() - 100.0).abs() < 0.01);
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn gravity_and_lifetime() {
        let w = CollisionWorld::default();
        let mut p = bullet(Vec3::new(0.0, 0.0, -100.0), 1.0);
        let mut ticks = 0;
        while p.tick(&w) == Outcome::Flying {
            ticks += 1;
        }
        assert_eq!(ticks, 29); // expires on the 30th tick (1 s)
        // Per tick: v' = v + a dt, x' = x + v dt + 0.625 a dt² (spec 10.2); after 1 s ≈ -5.2 m.
        assert!(p.position.y < -5.0 && p.position.y > -5.5, "{}", p.position.y);
    }
}
