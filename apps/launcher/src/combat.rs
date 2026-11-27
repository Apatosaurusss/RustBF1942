//! Shooting in walk mode: weapons, projectiles and hits from `respawn-sim`, drawn with gizmos.
//!
//! Left mouse fires, R reloads, 1-5 switch weapons. Bullets fly as real projectiles at the
//! 30 Hz tick; each hit shows a marker and the HUD shows the damage it would do to the
//! struck surface's material (hit points and destruction come later).

use bevy::prelude::*;
use respawn_sim::collision::{CollisionWorld, HitKind};
use respawn_sim::damage::{direct_hit, DamageBreakdown};
use respawn_sim::materials::MaterialTable;
use respawn_sim::projectile::{Outcome, Projectile};
use respawn_sim::weapons::{Firearm, WeaponDef};

/// Hand weapons offered on keys 1-5, if the mod has them.
pub const LOADOUT: [&str; 5] = ["K98", "Thompson", "BAR1918", "Bazooka", "Colt"];

/// Seconds an impact marker stays visible.
const MARKER_LIFE: f32 = 6.0;

pub struct Impact {
    pub point: Vec3,
    pub normal: Vec3,
    pub kind: HitKind,
    pub age: f32,
}

#[derive(Resource)]
pub struct Combat {
    pub table: MaterialTable,
    pub weapons: Vec<Firearm>,
    pub current: usize,
    pub projectiles: Vec<Projectile>,
    /// Segments flown last tick, for tracer drawing.
    pub trails: Vec<(Vec3, Vec3)>,
    pub impacts: Vec<Impact>,
    pub last_hit: Option<(String, DamageBreakdown, f32)>,
    ticks: u32,
}

impl Combat {
    pub fn new(table: MaterialTable, defs: Vec<WeaponDef>) -> Combat {
        Combat {
            table,
            weapons: defs.into_iter().map(Firearm::new).collect(),
            current: 0,
            projectiles: Vec::new(),
            trails: Vec::new(),
            impacts: Vec::new(),
            last_hit: None,
            ticks: 0,
        }
    }

    pub fn select(&mut self, i: usize) {
        if i < self.weapons.len() {
            self.current = i;
        }
    }

    pub fn weapon(&self) -> Option<&Firearm> {
        self.weapons.get(self.current)
    }

    /// One 30 Hz tick: the trigger, then every projectile in flight.
    pub fn tick(&mut self, fire: bool, reload: bool, eye: Vec3, view: Quat, world: &CollisionWorld) {
        self.ticks = self.ticks.wrapping_add(1);
        let frame = (eye, view * Vec3::NEG_Z, view * Vec3::X, view * Vec3::Y);
        let current = self.current;
        for (i, w) in self.weapons.iter_mut().enumerate() {
            // Only the weapon in hand sees the trigger; the others keep their timers running.
            let held = i == current;
            if held && reload {
                w.reload();
            }
            if let Some(shot) = w.tick(held && fire, frame, self.ticks) {
                let p = &w.def.projectile;
                self.projectiles.push(Projectile {
                    position: shot.origin,
                    velocity: shot.velocity,
                    origin: shot.origin,
                    weapon: i,
                    gravity_modifier: p.gravity_modifier,
                    detonate_on_water: p.detonate_on_water,
                    age: 0.0,
                    time_to_live: p.time_to_live,
                });
            }
        }

        self.trails.clear();
        let mut keep = Vec::with_capacity(self.projectiles.len());
        for mut p in std::mem::take(&mut self.projectiles) {
            let start = p.position;
            let outcome = p.tick(world);
            self.trails.push((start, p.position));
            match outcome {
                Outcome::Flying => keep.push(p),
                Outcome::Expired => {}
                Outcome::Hit(hit) => {
                    let def = &self.weapons[p.weapon].def;
                    let b = direct_hit(&self.table, &def.projectile, u32::from(hit.material), p.distance_from_origin(), p.velocity, hit.normal, 1.0);
                    self.last_hit = Some((def.name.clone(), b, p.distance_from_origin()));
                    self.impacts.push(Impact { point: hit.point, normal: hit.normal, kind: hit.kind, age: 0.0 });
                }
            }
        }
        self.projectiles = keep;
    }

    pub fn hud_line(&self) -> String {
        let Some(w) = self.weapon() else { return String::from("no weapons") };
        let mags = if w.mags < 0 { "inf".to_string() } else { w.mags.saturating_sub(1).max(0).to_string() };
        let state = if w.reloading() { "  RELOADING" } else { "" };
        let mut s = format!("{} [{}/{}] {}/{} spread {:.2}{state}", w.def.name, self.current + 1, self.weapons.len(), w.rounds, mags, w.deviation());
        if let Some((name, b, dist)) = &self.last_hit {
            s += &format!(
                "\nlast hit: {name} on material {} at {dist:.0} m: {:.2} dmg (base {} x range {:.2} x mod {} x angle {:.2})",
                b.defender_material, b.damage, b.base, b.range_factor, b.damage_mod, b.angle_factor
            );
        }
        s
    }
}

/// Draw tracers and impact markers; age markers out.
pub fn draw_combat(time: Res<Time>, mut combat: ResMut<Combat>, mut gizmos: Gizmos) {
    let dt = time.delta_secs();
    for &(a, b) in &combat.trails {
        gizmos.line(a, b, Color::srgb(1.0, 0.85, 0.4));
    }
    for imp in combat.impacts.iter_mut() {
        imp.age += dt;
        let fade = (1.0 - imp.age / MARKER_LIFE).clamp(0.0, 1.0);
        let c = match imp.kind {
            HitKind::Object => Color::srgba(1.0, 0.2, 0.1, fade),
            HitKind::Terrain => Color::srgba(0.9, 0.8, 0.3, fade),
            HitKind::Water => Color::srgba(0.3, 0.6, 1.0, fade),
        };
        let s = 0.15;
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            gizmos.line(imp.point - axis * s, imp.point + axis * s, c);
        }
        gizmos.line(imp.point, imp.point + imp.normal * 0.5, c);
    }
    combat.impacts.retain(|i| i.age < MARKER_LIFE);
}
