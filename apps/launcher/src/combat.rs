//! Shooting in walk mode: weapons, projectiles, hit points and explosions from
//! `respawn-sim`, drawn with gizmos and simple target models.
//!
//! Left mouse fires, R reloads, 1-5 switch weapons. Bullets fly as real projectiles at the
//! 30 Hz tick. Vehicles with armour lose hit points and disappear when destroyed; soldier
//! targets stand at the level's spawn points, die and stand up again after a while.

use std::collections::HashMap;

use bevy::prelude::*;
use respawn_render::Placement;
use respawn_sim::collision::{CollisionWorld, HitKind, NO_OBJECT};
use respawn_sim::damage::{direct_hit, DamageBreakdown};
use respawn_sim::health::{Armor, ArmorEvent, Explosion, SoldierTarget, SOLDIER_MATERIAL};
use respawn_sim::materials::MaterialTable;
use respawn_sim::projectile::{Outcome, Projectile};
use respawn_sim::weapons::{Firearm, WeaponDef};
use respawn_sim::DT;

/// Hand weapons offered on keys 1-5, if the mod has them.
pub const LOADOUT: [&str; 5] = ["K98", "Thompson", "BAR1918", "Bazooka", "Colt"];

/// Seconds an impact marker stays visible.
const MARKER_LIFE: f32 = 6.0;
/// Seconds before a dead soldier target stands up again.
const SOLDIER_RESPAWN: f32 = 8.0;

pub struct Impact {
    pub point: Vec3,
    pub normal: Vec3,
    pub kind: HitKind,
    pub age: f32,
    /// Explosion radius (0 for plain hits).
    pub radius: f32,
}

/// Something visible happened in combat; `effects.rs` turns these into BF1942 effects.
#[derive(Clone, Debug)]
pub enum FxEvent {
    /// The weapon at this index fired a round.
    Fire { weapon: usize },
    /// A projectile hit something: the material cell `[attacker][defender]` names the effect.
    Impact { point: Vec3, normal: Vec3, direction: Vec3, attacker: u32, defender: u32, kind: HitKind },
    /// An armoured object was destroyed (its template's `addArmorEffect 0` effects start).
    Destroyed { template: String, position: Vec3 },
}

/// A placed object with armour (vehicles, some fixed guns).
pub struct ArmoredObject {
    pub name: String,
    pub armor: Armor,
    pub position: Vec3,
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
    pub objects: HashMap<u32, ArmoredObject>,
    pub soldiers: Vec<SoldierTarget>,
    /// Placements destroyed this frame, for the renderer to hide.
    pub destroyed: Vec<u32>,
    pub last_hit: Option<String>,
    pub kills: u32,
    /// Visual events since the effects system last drained them.
    pub fx: Vec<FxEvent>,
    /// Draw tracers and impact markers as gizmos (`RESPAWN_COMBAT_GIZMOS=1`).
    pub debug_gizmos: bool,
    ticks: u32,
}

/// Describe a damage breakdown for the HUD.
fn breakdown(b: &DamageBreakdown) -> String {
    format!(
        "{:.1} dmg (base {} x range {:.2} x mod {} x angle {:.2}, material {})",
        b.damage, b.base, b.range_factor, b.damage_mod, b.angle_factor, b.defender_material
    )
}

fn zone_name(material: u32) -> &'static str {
    match material {
        40 => "head",
        41 => "torso",
        42 => "limb",
        _ => "body",
    }
}

impl Combat {
    pub fn new(table: MaterialTable, defs: Vec<WeaponDef>, objects: HashMap<u32, ArmoredObject>, soldiers: Vec<SoldierTarget>) -> Combat {
        Combat {
            table,
            weapons: defs.into_iter().map(Firearm::new).collect(),
            current: 0,
            projectiles: Vec::new(),
            trails: Vec::new(),
            impacts: Vec::new(),
            objects,
            soldiers,
            destroyed: Vec::new(),
            last_hit: None,
            kills: 0,
            fx: Vec::new(),
            debug_gizmos: std::env::var_os("RESPAWN_COMBAT_GIZMOS").is_some_and(|v| v != "0"),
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

    fn damage_object(&mut self, placement: u32, amount: f32, world: &mut CollisionWorld, explosions: &mut Vec<Explosion>) -> Option<String> {
        let o = self.objects.get_mut(&placement)?;
        let event = o.armor.damage(amount);
        let mut text = format!("{} {:.0}/{:.0} HP", o.name, o.armor.hit_points, o.armor.max_hit_points);
        match event {
            ArmorEvent::Critical => text += " (critical)",
            ArmorEvent::Destroyed => {
                text += " DESTROYED";
                self.on_destroyed(placement, world, explosions);
            }
            ArmorEvent::None => {}
        }
        Some(text)
    }

    fn on_destroyed(&mut self, placement: u32, world: &mut CollisionWorld, explosions: &mut Vec<Explosion>) {
        world.disabled.insert(placement);
        self.destroyed.push(placement);
        self.kills += 1;
        if let Some(o) = self.objects.get(&placement) {
            self.fx.push(FxEvent::Destroyed { template: o.name.clone(), position: o.position });
            let a = &o.armor;
            // Death explosion (spec 4.4).
            if a.explosion_damage > 0.001 {
                explosions.push(Explosion {
                    centre: o.position,
                    radius: a.explosion_radius,
                    material: a.explosion_material,
                    base: a.explosion_damage,
                    y_mod: 1.0,
                });
            }
        }
    }

    fn damage_soldier(&mut self, i: usize, amount: f32) -> String {
        let s = &mut self.soldiers[i];
        if s.armor.damage(amount) == ArmorEvent::Destroyed {
            s.respawn_in = SOLDIER_RESPAWN;
            self.kills += 1;
            return "soldier KILLED".to_string();
        }
        format!("soldier {:.0}/30 HP", s.armor.hit_points)
    }

    /// Apply an explosion to every armoured object and soldier in range (spec 5).
    fn explode(&mut self, e: Explosion, world: &mut CollisionWorld, explosions: &mut Vec<Explosion>) -> Vec<String> {
        let mut notes = Vec::new();
        let hits: Vec<(u32, f32)> = self
            .objects
            .iter()
            .filter(|(_, o)| !o.armor.dead())
            .map(|(&p, o)| (p, e.damage_to(&self.table, o.armor.material, o.position)))
            .filter(|(_, d)| *d > 0.01)
            .collect();
        for (p, d) in hits {
            if let Some(t) = self.damage_object(p, d, world, explosions) {
                notes.push(format!("splash {d:.1} on {t}"));
            }
        }
        for i in 0..self.soldiers.len() {
            let s = &self.soldiers[i];
            if s.armor.dead() || e.radial(s.chest()) <= 0.0 || e.covered(world, s.chest()) {
                continue;
            }
            let d = e.damage_to(&self.table, SOLDIER_MATERIAL, s.chest());
            if d > 0.01 {
                let t = self.damage_soldier(i, d);
                notes.push(format!("splash {d:.1} on {t}"));
            }
        }
        self.impacts.push(Impact { point: e.centre, normal: Vec3::Y, kind: HitKind::Object, age: 0.0, radius: e.radius });
        notes
    }

    /// One 30 Hz tick: the trigger, every projectile in flight, armour timers.
    pub fn tick(&mut self, fire: bool, reload: bool, eye: Vec3, view: Quat, world: &mut CollisionWorld) {
        self.ticks = self.ticks.wrapping_add(1);
        let frame = (eye, view * Vec3::NEG_Z, view * Vec3::X, view * Vec3::Y);
        let current = self.current;
        for (i, w) in self.weapons.iter_mut().enumerate() {
            // Only the weapon in hand sees the trigger; the others keep their timers running.
            let held = i == current;
            if held && reload {
                w.request_reload();
            }
            if let Some(shot) = w.tick(held && fire, frame, self.ticks) {
                self.fx.push(FxEvent::Fire { weapon: i });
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
        let mut explosions: Vec<Explosion> = Vec::new();
        let mut keep = Vec::with_capacity(self.projectiles.len());
        for mut p in std::mem::take(&mut self.projectiles) {
            let start = p.position;
            let outcome = p.tick(world);
            let end = p.position;
            self.trails.push((start, end));
            // Soldiers are tested along the same segment, up to the world hit if any.
            let soldier_hit = self
                .soldiers
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.segment_hit(start, end).map(|(t, m, at)| (t, i, m, at)))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let def = self.weapons[p.weapon].def.clone();
            let proj = &def.projectile;
            let (point, normal, notes) = if let Some((_, i, zone, at)) = soldier_hit {
                p.position = at;
                let b = direct_hit(&self.table, proj, zone, p.distance_from_origin(), p.velocity, -p.velocity, 1.0);
                let t = self.damage_soldier(i, b.damage);
                let direction = p.velocity.normalize_or_zero();
                self.fx.push(FxEvent::Impact { point: at, normal: -direction, direction, attacker: proj.material, defender: zone, kind: HitKind::Object });
                (at, -p.velocity.normalize_or_zero(), vec![format!("{} on {} ({}): {}", def.name, t, zone_name(zone), breakdown(&b))])
            } else {
                match outcome {
                    Outcome::Flying => {
                        keep.push(p);
                        continue;
                    }
                    Outcome::Expired => continue,
                    Outcome::Hit(hit) => {
                        let b = direct_hit(&self.table, proj, u32::from(hit.material), p.distance_from_origin(), p.velocity, hit.normal, 1.0);
                        let what = if hit.object != NO_OBJECT && b.damage > 0.0 {
                            self.damage_object(hit.object, b.damage, world, &mut explosions)
                        } else {
                            None
                        };
                        let target = what.unwrap_or_else(|| format!("{:?}", hit.kind).to_lowercase());
                        self.impacts.push(Impact { point: hit.point, normal: hit.normal, kind: hit.kind, age: 0.0, radius: 0.0 });
                        self.fx.push(FxEvent::Impact {
                            point: hit.point,
                            normal: hit.normal,
                            direction: p.velocity.normalize_or_zero(),
                            attacker: proj.material,
                            defender: u32::from(hit.material),
                            kind: hit.kind,
                        });
                        (hit.point, hit.normal, vec![format!("{} on {}: {}", def.name, target, breakdown(&b))])
                    }
                }
            };
            let mut notes = notes;
            if proj.explodes_on_contact() {
                explosions.push(Explosion {
                    // Pulled back 0.1 along the travel direction (spec 3.5).
                    centre: point + normal * 0.1,
                    radius: proj.radius,
                    material: proj.material2,
                    base: self.table.material(proj.material2).damage,
                    y_mod: proj.y_mod,
                });
            }
            // Death explosions can chain; cap the chain.
            let mut guard = 0;
            while let Some(e) = explosions.pop() {
                notes.extend(self.explode(e, world, &mut explosions));
                guard += 1;
                if guard > 32 {
                    break;
                }
            }
            self.last_hit = Some(notes.join("\n"));
        }
        self.projectiles = keep;

        // Armour timers: critical vehicles burn down; dead soldiers stand up again.
        let mut burned: Vec<u32> = Vec::new();
        for (&p, o) in self.objects.iter_mut() {
            if o.armor.tick(DT, true) == ArmorEvent::Destroyed {
                burned.push(p);
            }
        }
        for p in burned {
            self.on_destroyed(p, world, &mut explosions);
        }
        while let Some(e) = explosions.pop() {
            self.explode(e, world, &mut explosions);
        }
        for s in &mut self.soldiers {
            if s.armor.dead() {
                s.respawn_in -= DT;
                if s.respawn_in <= 0.0 {
                    s.armor.reset();
                }
            }
        }
    }

    pub fn hud_line(&self) -> String {
        let Some(w) = self.weapon() else { return String::from("no weapons") };
        let mags = if w.mags < 0 { "inf".to_string() } else { w.mags.saturating_sub(1).max(0).to_string() };
        let state = if w.reloading() { "  RELOADING" } else { "" };
        let mut s = format!(
            "{} [{}/{}] {}/{} spread {:.2}{state}   kills {}",
            w.def.name,
            self.current + 1,
            self.weapons.len(),
            w.rounds,
            mags,
            w.deviation(),
            self.kills
        );
        if let Some(last) = &self.last_hit {
            s += "\n";
            s += last;
        }
        s
    }
}

/// A soldier target's model; the index is into `Combat::soldiers`.
#[derive(Component)]
pub struct SoldierModel(pub usize);

/// Soldier target models: BF1942's soldiers, animated (see `soldiers`).
pub use crate::soldiers::spawn_soldier_models;

/// Show or hide soldier models; despawn destroyed objects' meshes.
pub fn sync_targets(
    mut commands: Commands,
    mut combat: ResMut<Combat>,
    mut soldiers: Query<(&SoldierModel, &mut Visibility)>,
    placed: Query<(Entity, &Placement)>,
) {
    for (m, mut v) in &mut soldiers {
        let alive = combat.soldiers.get(m.0).is_some_and(|s| !s.armor.dead());
        *v = if alive { Visibility::Inherited } else { Visibility::Hidden };
    }
    if !combat.destroyed.is_empty() {
        let gone: Vec<u32> = std::mem::take(&mut combat.destroyed);
        for (e, p) in &placed {
            if gone.contains(&p.0) {
                commands.entity(e).despawn();
            }
        }
    }
}

/// Draw tracers, impact markers and explosion spheres when `debug_gizmos` is on; age
/// markers out. Real effects come from `effects.rs`.
pub fn draw_combat(time: Res<Time>, mut combat: ResMut<Combat>, mut gizmos: Gizmos) {
    let dt = time.delta_secs();
    if !combat.debug_gizmos {
        combat.impacts.clear();
        return;
    }
    for &(a, b) in &combat.trails {
        gizmos.line(a, b, Color::srgb(1.0, 0.85, 0.4));
    }
    for imp in combat.impacts.iter_mut() {
        imp.age += dt;
        let fade = (1.0 - imp.age / MARKER_LIFE).clamp(0.0, 1.0);
        if imp.radius > 0.0 {
            // Explosion: an expanding ring set for the first second.
            let r = imp.radius * (imp.age.min(1.0));
            let c = Color::srgba(1.0, 0.5, 0.1, fade);
            gizmos.circle(Isometry3d::new(imp.point, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)), r, c);
            gizmos.circle(Isometry3d::from_translation(imp.point), r, c);
            continue;
        }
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
