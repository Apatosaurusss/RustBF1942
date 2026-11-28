//! Driving: walk up to a parked land vehicle and press E to get in; WASD drives
//! (W/S throttle, A/D steer), the mouse swings the chase camera, E gets out.
//!
//! The vehicles are `respawn_sim::vehicle::Vehicle`s ticked at 30 Hz. Every rendered
//! part of a vehicle (all entities with its `Placement`) and its collision mesh
//! follow the simulated body.

use std::collections::HashMap;

use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions};
use respawn::Vfs;
use respawn_level::level::mesh_candidates_of;
use respawn_level::LoadedLevel;
use respawn_render::Placement;
use respawn_sim::clock::TickClock;
use respawn_sim::collision::{CollisionWorld, VEHICLE};
use respawn_sim::vehicle::{Vehicle, VehicleDef, VehicleInput};

use crate::combat::Combat;
use crate::walk::Walk;

/// Mouse sensitivity of the chase camera, radians per pixel.
const LOOK_SENSITIVITY: f32 = 0.003;

#[derive(Resource)]
pub struct Garage {
    pub vehicles: Vec<Vehicle>,
    /// Vehicle space to world as each vehicle was built (its meshes and collision).
    rest: Vec<Affine3A>,
    /// Transform before the last tick, for interpolation.
    prev: Vec<Affine3A>,
    by_placement: HashMap<u32, usize>,
    /// The vehicle being driven.
    pub driving: Option<usize>,
    clock: TickClock,
    /// Chase camera offsets from behind the vehicle (mouse), radians.
    cam_yaw: f32,
    cam_pitch: f32,
    /// Vehicles whose parts need moving this frame.
    moved: Vec<bool>,
    /// Testing aid (`--drive t/s`): enter the nearest vehicle at start and hold this input.
    pub autopilot: Option<VehicleInput>,
}

/// A rendered part of a vehicle: its transform in vehicle space.
#[derive(Component)]
pub struct VehiclePart(Affine3A);

impl Garage {
    /// Every spawned car and tank of the level. `lifts` is how far `settle_vehicles`
    /// raised each placement.
    pub fn build(vfs: &Vfs, level: &LoadedLevel, world: &CollisionWorld, lifts: &HashMap<u32, f32>) -> Garage {
        let objects = level.templates["objecttemplate"].borrow();
        let geoms = level.templates["geometrytemplate"].borrow();
        let radius = |geometry: &str| -> Option<f32> {
            let g = geoms.get(geometry)?;
            let file = g.find("file").and_then(|p| p.args.first()).map_or(geometry, |f| f.as_str());
            let path = mesh_candidates_of(file, &level.dir, "standardmesh", "sm").into_iter().find(|p| vfs.exists(p))?;
            let sm = respawn::model::sm::StandardMesh::load(vfs, &path).ok()?;
            Some((sm.bounds_max.y - sm.bounds_min.y) * 0.5)
        };
        let mut roots: Vec<(u32, String)> = level
            .instances
            .iter()
            .filter(|i| i.root != i.object && world.movers.contains_key(&i.placement))
            .map(|i| (i.placement, i.root.clone()))
            .collect();
        roots.sort();
        roots.dedup_by_key(|r| r.0);
        let mut defs: HashMap<String, Option<VehicleDef>> = HashMap::new();
        let mut g = Garage {
            vehicles: Vec::new(),
            rest: Vec::new(),
            prev: Vec::new(),
            by_placement: HashMap::new(),
            driving: None,
            clock: TickClock::new(),
            cam_yaw: 0.0,
            cam_pitch: 0.0,
            moved: Vec::new(),
            autopilot: None,
        };
        for (placement, root) in roots {
            let Some(def) = defs.entry(root.clone()).or_insert_with(|| VehicleDef::from_templates(&objects, &root, &radius)).clone() else {
                continue;
            };
            let Some(placed) = level.placed.get(placement as usize) else { continue };
            let one = respawn::world::Vec3 { x: 1.0, y: 1.0, z: 1.0 };
            let mut frame = respawn_level::coords::transform(placed.position, placed.rotation, one);
            frame.translation.y += lifts.get(&placement).copied().unwrap_or(0.0);
            let mut def = def;
            // The hull box from the coarse collision block, in vehicle space.
            let inv = frame.inverse();
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for t in world.movers[&placement].rest.iter().filter(|t| t.flags & VEHICLE != 0) {
                for p in [t.a, t.b, t.c] {
                    let q = inv.transform_point3(p);
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
            }
            if lo.x.is_finite() {
                def.hull_lo = lo;
                def.hull_hi = hi;
            }
            let (_, rotation, position) = frame.to_scale_rotation_translation();
            g.by_placement.insert(placement, g.vehicles.len());
            g.vehicles.push(Vehicle::new(def, placement, position, rotation));
            g.rest.push(frame);
            g.prev.push(frame);
            g.moved.push(false);
        }
        g
    }

    /// The vehicle a soldier at `p` (feet) can get into, if any.
    fn reachable(&self, p: Vec3) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (i, v) in self.vehicles.iter().enumerate() {
            let near = [p + Vec3::Y, p + Vec3::Y * 0.2].iter().filter_map(|q| v.entry_distance(*q)).fold(f32::INFINITY, f32::min);
            if near.is_finite() && best.is_none_or(|(_, d)| near < d) {
                best = Some((i, near));
            }
        }
        best.map(|(i, _)| i)
    }

    pub fn driven(&self) -> Option<&Vehicle> {
        self.driving.map(|i| &self.vehicles[i])
    }
}

pub struct DrivePlugin;

/// Driving runs before walking each frame (walking stands by while in a vehicle).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DriveSet;

impl Plugin for DrivePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (enter_exit, drive_update, move_parts).chain().in_set(DriveSet));
    }
}

/// E gets in (walking, near an entry point) and out.
fn enter_exit(keys: Res<ButtonInput<KeyCode>>, mut garage: ResMut<Garage>, mut walk: ResMut<Walk>, mut started: Local<u32>) {
    // Testing aid: get into the nearest vehicle once the level runs.
    if garage.autopilot.is_some() && garage.driving.is_none() && walk.walking && *started < 2 {
        *started += 1;
        if *started == 2 {
            let p = walk.soldier.position;
            let nearest = (0..garage.vehicles.len()).min_by(|&a, &b| {
                let d = |i: usize| garage.vehicles[i].position.distance(p);
                d(a).total_cmp(&d(b))
            });
            if let Some(i) = nearest {
                garage.driving = Some(i);
                garage.vehicles[i].wake();
            }
        }
        return;
    }
    let leave = garage.driving.is_some() && (keys.just_pressed(KeyCode::KeyE) || !walk.walking);
    if leave {
        let i = garage.driving.take().unwrap();
        let v = &garage.vehicles[i];
        let p = v.exit_point();
        let heading = v.heading();
        let world = &walk.world;
        let ground = world.ground_below(p.x, p.z, p.y + 1.5).unwrap_or(p.y - 0.5);
        if walk.walking {
            walk.place(Vec3::new(p.x, ground + 0.05, p.z), heading);
        }
        return;
    }
    if walk.walking && garage.driving.is_none() && keys.just_pressed(KeyCode::KeyE) {
        if let Some(i) = garage.reachable(walk.soldier.position) {
            garage.driving = Some(i);
            garage.vehicles[i].wake();
            garage.cam_yaw = 0.0;
            garage.cam_pitch = 0.0;
        }
    }
}

fn drive_update(
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<AccumulatedMouseMotion>,
    windows: Query<&CursorOptions>,
    mut garage: ResMut<Garage>,
    mut walk: ResMut<Walk>,
    mut combat: ResMut<Combat>,
    mut cams: Query<&mut Transform, With<Camera3d>>,
) {
    let g = &mut *garage;
    let axis = |pos: KeyCode, neg: KeyCode| f32::from(u8::from(keys.pressed(pos))) - f32::from(u8::from(keys.pressed(neg)));
    let input = g.autopilot.unwrap_or(VehicleInput { throttle: axis(KeyCode::KeyW, KeyCode::KeyS), steer: axis(KeyCode::KeyD, KeyCode::KeyA) });
    let locked = windows.iter().any(|c| c.grab_mode != CursorGrabMode::None);
    if g.driving.is_some() && locked && g.autopilot.is_none() {
        g.cam_yaw = (g.cam_yaw + mouse.delta.x * LOOK_SENSITIVITY).rem_euclid(std::f32::consts::TAU);
        g.cam_pitch = (g.cam_pitch - mouse.delta.y * LOOK_SENSITIVITY).clamp(-0.6, 1.0);
    }

    let ticks = g.clock.advance(f64::from(time.delta_secs()));
    let walk = &mut *walk;
    for _ in 0..ticks {
        for i in 0..g.vehicles.len() {
            let driven = g.driving == Some(i);
            let v = &mut g.vehicles[i];
            if v.asleep && !driven {
                continue;
            }
            g.prev[i] = v.transform();
            let inp = if driven { input } else { VehicleInput::default() };
            v.tick(&inp, &walk.world);
            if driven && std::env::var_os("RESPAWN_DRIVE_DEBUG").is_some() {
                let c: Vec<String> = v.wheels.iter().map(|w| format!("{:.2}", w.compression)).collect();
                eprintln!("y {:.2} v {:.2?} w {:.2?} wheels {}", v.position.y, v.velocity, v.angular, c.join(" "));
            }
            let delta = v.transform() * g.rest[i].inverse();
            walk.world.move_object(v.placement, &delta);
            if let Some(o) = combat.objects.get_mut(&v.placement) {
                o.position = v.transform().transform_point3((v.def.hull_lo + v.def.hull_hi) * 0.5);
            }
            g.moved[i] = true;
            if !driven && v.at_rest() {
                v.asleep = true;
            }
        }
    }

    // The driver rides along; the chase camera looks over the vehicle.
    let Some(i) = g.driving else { return };
    let alpha = g.clock.alpha();
    let t = lerp_affine(&g.prev[i], &g.vehicles[i].transform(), alpha);
    let v = &g.vehicles[i];
    walk.soldier.position = Vec3::from(t.translation);
    walk.soldier.velocity = v.velocity;
    let e = v.def.extents();
    let target = Vec3::from(t.transform_point3(Vec3::new(0.0, v.def.hull_hi.y + 0.6, (v.def.hull_lo.z + v.def.hull_hi.z) * 0.5)));
    let fwd = t.transform_vector3(Vec3::NEG_Z);
    let heading = fwd.x.atan2(-fwd.z) + g.cam_yaw;
    let pitch = -0.22 - g.cam_pitch;
    let dir = Vec3::new(heading.sin() * pitch.cos(), pitch.sin(), -heading.cos() * pitch.cos());
    let dist = e.z * 0.8 + 4.0;
    let mut eye = target - dir * dist;
    // Pull in in front of walls and hills between the vehicle and the camera.
    let flags = respawn_sim::collision::WALK | VEHICLE;
    if let Some(h) = walk.world.segment_hit_with(target, eye, false, flags, v.placement) {
        eye = target + (eye - target) * (h.t - 0.3 / dist).max(0.05);
    }
    let ground = walk.world.ground_below(eye.x, eye.z, eye.y + 50.0).unwrap_or(f32::NEG_INFINITY);
    eye.y = eye.y.max(ground + 0.8);
    // Testing aid: RESPAWN_DRIVE_WATCH=x/y/z (Refractor) watches the vehicle from a fixed point.
    if let Some(p) = std::env::var("RESPAWN_DRIVE_WATCH").ok().and_then(|v| respawn::world::parse_vec3(&v)) {
        eye = respawn_level::coords::position(p);
    }
    if let Ok(mut cam) = cams.single_mut() {
        *cam = Transform::from_translation(eye).looking_at(target, Vec3::Y);
    }
}

fn lerp_affine(a: &Affine3A, b: &Affine3A, t: f32) -> Affine3A {
    let (_, ra, ta) = a.to_scale_rotation_translation();
    let (_, rb, tb) = b.to_scale_rotation_translation();
    Affine3A::from_rotation_translation(ra.slerp(rb, t), ta.lerp(tb, t))
}

/// Move every rendered part of the vehicles that moved.
fn move_parts(
    mut commands: Commands,
    mut garage: ResMut<Garage>,
    mut parts: Query<(Entity, &Placement, &mut Transform, Option<&VehiclePart>)>,
) {
    if !garage.moved.iter().any(|m| *m) {
        return;
    }
    let alpha = garage.clock.alpha();
    let now: Vec<Option<Affine3A>> = (0..garage.vehicles.len())
        .map(|i| garage.moved[i].then(|| lerp_affine(&garage.prev[i], &garage.vehicles[i].transform(), alpha)))
        .collect();
    for (e, p, mut t, part) in &mut parts {
        let Some(&i) = garage.by_placement.get(&p.0) else { continue };
        let Some(frame) = now[i] else { continue };
        let local = match part {
            Some(VehiclePart(l)) => *l,
            None => {
                let l = garage.rest[i].inverse() * Affine3A::from_mat4(t.to_matrix());
                commands.entity(e).insert(VehiclePart(l));
                l
            }
        };
        *t = Transform::from_matrix((frame * local).into());
    }
    // Asleep vehicles stop moving after this frame.
    for i in 0..garage.vehicles.len() {
        let keep = garage.driving == Some(i) || !garage.vehicles[i].asleep;
        garage.moved[i] = keep;
    }
}

/// HUD line while driving.
pub fn hud_line(g: &Garage) -> Option<String> {
    let v = g.driven()?;
    Some(format!(
        "driving {}: {:.0} km/h, gear {}, rpm {:.2}{}\nW/S throttle, A/D steer, mouse looks around, E get out",
        v.def.name,
        v.forward_speed() * 3.6,
        v.engine.gear,
        v.engine.rpm,
        if v.engine.braking { ", braking" } else { "" },
    ))
}
