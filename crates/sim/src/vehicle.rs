//! Land vehicles (cars and tanks), from docs/spec/vehicles.md.
//!
//! - [`VehicleDef::from_templates`] reads a vehicle's template tree: the root's mass,
//!   drag and inertia, the Engine (type, torque, differential, gears, input axes),
//!   every Spring (wheel position, radius, grip, strength, damping, steering) and the
//!   entry points.
//! - [`Vehicle::tick`] advances one 30 Hz tick: input axes, the engine's rpm and
//!   gear (spec 2.4), raycast wheels with suspension and grip (spec 3), hull contacts,
//!   drag and integration (simulation spec 4).
//!
//! Positions are in right-handed vehicle space (x right, y up, -z forward), the
//! same frame `respawn_level` uses for the template tree.

use glam::{Affine3A, Quat, Vec3};
use respawn::script::{ObjectTemplate, TemplateRegistry};
use respawn::world::parse_vec3;

use crate::collision::{CollisionWorld, VEHICLE};
use crate::{DT, GRAVITY};

// ---- Grip flags (spec 3.1)
pub const GRIP_CONTACT: u8 = 1;
pub const GRIP_ROLL: u8 = 2;
pub const GRIP_ENGINE: u8 = 4;
pub const GRIP_ROLL_WHEN_OCCUPIED: u8 = 8;
pub const GRIP_DUMMY: u8 = 0x20;
pub const GRIP_STATIC_FRICTION: u8 = 0x80;

/// Wheel friction per tick (simulation spec 5.2): sticking 4.8 g, sliding 3.2 g.
const WHEEL_STATIC: f32 = 70.704;
const WHEEL_KINETIC: f32 = 47.136;
/// Ordinary contact friction (hull on the ground): 1.5 g and 1 g.
const BODY_STATIC: f32 = 22.095;

/// Respawn choice: how far above the wheel centre the suspension ray starts, metres
/// (so a wheel pushed into a bump still finds the ground).
const RAY_ABOVE: f32 = 0.6;
/// Respawn choice: how far the wheel may drop below its rest position, metres.
const DROOP: f32 = 0.35;
/// Sanity cap on angular speed, rad/s.
const MAX_SPIN: f32 = 4.0;

/// Engine kinds this module drives (spec 2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    /// `c_ETCar` (flag 2): wheeled drive.
    Car,
    /// `c_ETTank` (flags 2 | 4): tracks with differential steering.
    Tank,
}

/// One axis of a rotational part (simulation spec 6.1): limits, speed, acceleration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisDef {
    pub min: f32,
    pub max: f32,
    pub speed: f32,
    pub accel: f32,
    pub auto_reset: bool,
}

impl AxisDef {
    pub const fn new(min: f32, max: f32, speed: f32, accel: f32) -> AxisDef {
        AxisDef { min, max, speed, accel, auto_reset: true }
    }
}

/// State of one input axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Axis {
    pub pos: f32,
    pub vel: f32,
}

impl Axis {
    /// Spec 2.3: velocity toward `input * speed` (accel-limited), integrate, clamp;
    /// automatic reset heads back to 0 when there is no input.
    pub fn step(&mut self, d: &AxisDef, input: f32) {
        if input.abs() <= 1e-3 && d.auto_reset {
            // Back to rest at the axis speed.
            let step = d.speed * DT;
            self.pos -= self.pos.clamp(-step, step);
            self.vel = 0.0;
            return;
        }
        let target = if input.abs() > 1e-3 { input.clamp(-1.0, 1.0) * d.speed } else { 0.0 };
        let a = d.accel * DT;
        self.vel += (target - self.vel).clamp(-a, a);
        let p = self.pos + self.vel * DT;
        self.pos = p.clamp(d.min, d.max);
        if self.pos != p {
            self.vel = 0.0;
        }
    }

    /// Position as a fraction of the limit on its side (-1..1).
    pub fn value(&self, d: &AxisDef) -> f32 {
        if self.pos >= 0.0 {
            if d.max > 0.0 { self.pos / d.max } else { 0.0 }
        } else if d.min < 0.0 {
            -self.pos / d.min
        } else {
            0.0
        }
    }
}

/// The torque curve (spec 2.1), read at `|rpm| * 100`.
pub fn torque_curve(rpm: f32) -> f32 {
    const P: [(f32, f32); 6] = [(0.0, 0.7), (10.0, 0.8), (30.0, 0.9), (60.0, 1.0), (85.0, 0.85), (100.0, 0.7)];
    piecewise(&P, (rpm.abs() * 100.0).clamp(0.0, 100.0))
}

/// The gear ratio curve (spec 2.1), read at `gear * 100 / gears`.
pub fn gear_ratio(gear: u32, gears: u32) -> f32 {
    const P: [(f32, f32); 5] = [(20.0, 3.5), (40.0, 2.2), (60.0, 1.5), (80.0, 1.1), (100.0, 0.94)];
    piecewise(&P, gear as f32 * 100.0 / gears.max(1) as f32)
}

fn piecewise(p: &[(f32, f32)], x: f32) -> f32 {
    if x <= p[0].0 {
        return p[0].1;
    }
    for w in p.windows(2) {
        if x <= w[1].0 {
            return w[0].1 + (w[1].1 - w[0].1) * (x - w[0].0) / (w[1].0 - w[0].0);
        }
    }
    p[p.len() - 1].1
}

#[derive(Clone, Debug, PartialEq)]
pub struct EngineDef {
    pub kind: EngineKind,
    pub torque: f32,
    pub differential: f32,
    pub gears: u32,
    pub gear_up: f32,
    pub gear_down: f32,
    pub gear_change_time: f32,
    /// Throttle: the engine's roll axis.
    pub throttle: AxisDef,
    /// Tank steering: the engine's yaw axis.
    pub steer: Option<AxisDef>,
    /// Engine position in vehicle space (tracks are left/right of it).
    pub position: Vec3,
}

impl EngineDef {
    /// Spec 2.5: ground speed (m/s) the driven wheels aim for at rpm 1 in `gear`.
    pub fn speed_factor(&self, gear: u32) -> f32 {
        self.differential * 3.5 / gear_ratio(gear, self.gears)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WheelDef {
    /// Wheel centre in vehicle space.
    pub position: Vec3,
    pub radius: f32,
    pub grip: u8,
    pub strength: f32,
    pub damping: f32,
    /// Steering (the parent RotationalBundle's yaw axis, degrees).
    pub steer: Option<AxisDef>,
}

impl WheelDef {
    /// Touches the ground (dummy wheels only spin for show).
    pub fn physical(&self) -> bool {
        self.grip & GRIP_DUMMY == 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VehicleDef {
    pub name: String,
    pub mass: f32,
    pub drag: f32,
    pub inertia_modifier: Vec3,
    pub centre_of_mass: Vec3,
    pub engine: EngineDef,
    pub wheels: Vec<WheelDef>,
    /// Entry points: position in vehicle space and radius.
    pub entries: Vec<(Vec3, f32)>,
    /// Where the driver gets out, vehicle space.
    pub exit: Option<Vec3>,
    /// Hull bounds in vehicle space (from its collision mesh or meshes).
    pub hull_lo: Vec3,
    pub hull_hi: Vec3,
}

fn prop<'a>(t: &'a ObjectTemplate, name: &str) -> Option<&'a str> {
    t.find(name).and_then(|p| p.args.first()).map(String::as_str)
}
fn num(t: &ObjectTemplate, name: &str) -> Option<f32> {
    prop(t, name).and_then(|v| v.parse().ok())
}
fn vec(t: &ObjectTemplate, name: &str) -> Option<[f32; 3]> {
    prop(t, name).and_then(parse_vec3).map(|v| [v.x, v.y, v.z])
}

/// Axis `i` (0 yaw, 1 pitch, 2 roll) of a rotational template.
fn axis_of(t: &ObjectTemplate, i: usize) -> AxisDef {
    let g = |n: &str| vec(t, n).map_or(0.0, |v| v[i]);
    AxisDef {
        min: g("setminrotation"),
        max: g("setmaxrotation"),
        speed: g("setmaxspeed").abs(),
        accel: g("setacceleration").abs(),
        auto_reset: num(t, "setautomaticreset").is_some_and(|v| v != 0.0),
    }
}

fn grip_of(s: &str) -> u8 {
    match s.to_ascii_lowercase().as_str() {
        "c_pgfcontactgrip" => GRIP_CONTACT,
        "c_pgfrollgrip" => GRIP_ROLL,
        "c_pgfenginegrip" => GRIP_ENGINE,
        "c_pgfrollgripwhenoccupied" => GRIP_ROLL_WHEN_OCCUPIED,
        "c_pgfdummygrip" => GRIP_DUMMY,
        "c_pgfenginedummygrip" => GRIP_ENGINE | GRIP_DUMMY,
        "c_pgfstaticfriction" => GRIP_STATIC_FRICTION,
        _ => 0,
    }
}

fn is(t: &ObjectTemplate, prop_name: &str, value: &str) -> bool {
    prop(t, prop_name).is_some_and(|v| v.eq_ignore_ascii_case(value))
}

impl VehicleDef {
    /// Read a land vehicle from its templates. `wheel_radius` gives a wheel's radius
    /// from its geometry template name. `None` if it has no car or tank engine.
    pub fn from_templates(objects: &TemplateRegistry, name: &str, wheel_radius: &dyn Fn(&str) -> Option<f32>) -> Option<VehicleDef> {
        let root = objects.get(name)?;
        let mut b = Builder { engine: None, wheels: Vec::new(), entries: Vec::new() };
        b.walk(objects, root, Affine3A::IDENTITY, None, wheel_radius, 0);
        let engine = b.engine?;
        let wheels: Vec<WheelDef> = b.wheels;
        if !wheels.iter().any(WheelDef::physical) {
            return None;
        }
        let im = vec(root, "inertiamodifier").unwrap_or([1.0; 3]);
        // Until a hull is known: a box around the wheels.
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for w in &wheels {
            lo = lo.min(w.position - Vec3::splat(w.radius));
            hi = hi.max(w.position + Vec3::splat(w.radius) + Vec3::Y);
        }
        Some(VehicleDef {
            name: root.name.clone(),
            mass: num(root, "mass").unwrap_or(1.0).max(1.0),
            drag: num(root, "drag").unwrap_or(0.1),
            inertia_modifier: Vec3::from(im).max(Vec3::splat(0.05)),
            centre_of_mass: vec(root, "centerofmassoffset").map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], -v[2])),
            engine,
            wheels,
            entries: b.entries,
            exit: vec(root, "setsoldierexitlocation").map(|v| Vec3::new(v[0], v[1], -v[2])),
            hull_lo: lo,
            hull_hi: hi,
        })
    }

    /// Hull box size.
    pub fn extents(&self) -> Vec3 {
        (self.hull_hi - self.hull_lo).max(Vec3::splat(0.2))
    }

    /// Inertia per unit mass about each body axis (spec 4, [inferred]: the hull box).
    pub fn inertia(&self) -> Vec3 {
        let e = self.extents();
        Vec3::new(e.y * e.y + e.z * e.z, e.x * e.x + e.z * e.z, e.x * e.x + e.y * e.y) / 12.0 * self.inertia_modifier
    }
}

struct Builder {
    engine: Option<EngineDef>,
    wheels: Vec<WheelDef>,
    entries: Vec<(Vec3, f32)>,
}

impl Builder {
    fn walk(
        &mut self,
        objects: &TemplateRegistry,
        t: &ObjectTemplate,
        at: Affine3A,
        steer: Option<AxisDef>,
        wheel_radius: &dyn Fn(&str) -> Option<f32>,
        depth: usize,
    ) {
        if depth > 16 {
            return;
        }
        let kind = t.kind.to_ascii_lowercase();
        let here = Vec3::from(at.translation);
        match kind.as_str() {
            // Passenger seats are their own control objects.
            "playercontrolobject" if depth > 0 => return,
            "engine" if self.engine.is_none() => {
                let kind = match prop(t, "setenginetype").map(str::to_ascii_lowercase).as_deref() {
                    Some("c_etcar") => Some(EngineKind::Car),
                    Some("c_ettank") => Some(EngineKind::Tank),
                    _ => None,
                };
                if let Some(kind) = kind {
                    // Spec 2.1 defaults.
                    self.engine = Some(EngineDef {
                        kind,
                        torque: num(t, "settorque").unwrap_or(60.0),
                        differential: num(t, "setdifferential").unwrap_or(10.0),
                        gears: num(t, "setnumberofgears").map_or(1, |g| g.clamp(1.0, 5.0) as u32),
                        gear_up: num(t, "setgearup").unwrap_or(0.7),
                        gear_down: num(t, "setgeardown").unwrap_or(0.3),
                        gear_change_time: num(t, "setgearchangetime").unwrap_or(1.0),
                        throttle: if is(t, "setinputtoroll", "c_PIThrottle") { axis_of(t, 2) } else { axis_of(t, 0) },
                        steer: (kind == EngineKind::Tank && is(t, "setinputtoyaw", "c_PIYaw")).then(|| axis_of(t, 0)),
                        position: here,
                    });
                }
            }
            "spring" => {
                let radius = t.find("geometry").and_then(|p| p.args.first()).and_then(|g| wheel_radius(g)).unwrap_or(0.4);
                self.wheels.push(WheelDef {
                    position: here,
                    radius: radius.max(0.1),
                    grip: prop(t, "grip").map_or(GRIP_CONTACT, grip_of),
                    strength: num(t, "setstrength").unwrap_or(0.0),
                    damping: num(t, "setdamping").unwrap_or(0.0),
                    steer,
                });
            }
            "entrypoint" => self.entries.push((here, num(t, "setentryradius").unwrap_or(2.0))),
            _ => {}
        }
        // A RotationalBundle on the yaw input steers the wheels under it.
        let steer = if kind == "rotationalbundle" && is(t, "setinputtoyaw", "c_PIYaw") { Some(axis_of(t, 0)) } else { steer };
        let kids = respawn_level::level::children(t);
        let n = if kind == "lodobject" { kids.len().min(1) } else { kids.len() };
        for (child, local) in kids.iter().take(n) {
            if let Some(c) = objects.get(child) {
                self.walk(objects, c, at * *local, steer, wheel_radius, depth + 1);
            }
        }
    }
}

/// Engine state (spec 2.4).
#[derive(Clone, Debug, PartialEq)]
pub struct Engine {
    pub rpm: f32,
    pub gear: u32,
    /// Gear-change timer, 1 right after a shift, 0 when done.
    pub tau: f32,
    pub braking: bool,
    /// Wheel feedback gathered this tick (used next tick).
    feedback: f32,
    count: u32,
    pub throttle: Axis,
    pub steer: Axis,
}

impl Default for Engine {
    fn default() -> Self {
        Engine { rpm: 0.0, gear: 1, tau: 1.0, braking: false, feedback: 0.0, count: 0, throttle: Axis::default(), steer: Axis::default() }
    }
}

impl Engine {
    /// One engine tick with throttle `t` and tank steering `s` (both -1..1).
    pub fn tick(&mut self, d: &EngineDef, t: f32, s: f32) {
        // [inferred] A tank fed only steering still gets rpm for a pivot turn.
        let t = if d.kind == EngineKind::Tank {
            let m = t.abs().max(s.abs());
            if t < -0.05 { -m } else { m }
        } else {
            t
        };
        self.tau = (self.tau - DT / d.gear_change_time.max(1e-3)).max(0.0);
        self.braking = (t < -0.1 && self.rpm > 0.0) || (t > 0.1 && self.rpm < 0.0);
        let f = std::mem::take(&mut self.feedback);
        self.count = 0;
        self.rpm = (self.rpm + 0.05 * (t - f - 0.5 * self.rpm)).clamp(-1.0, 1.2);
        if self.rpm > d.gear_up && self.tau == 0.0 && self.gear < d.gears {
            self.gear += 1;
            self.tau = 1.0;
        } else if self.rpm < d.gear_down && self.gear > 1 {
            self.gear -= 1;
            self.tau = 1.0;
        }
    }

    /// Spec 2.5 drive fraction for a driven wheel `x` metres right of the engine.
    pub fn drive(&self, d: &EngineDef, x: f32) -> f32 {
        match d.kind {
            EngineKind::Car => self.rpm,
            EngineKind::Tank => {
                let s = self.steer.value(d.steer.as_ref().unwrap_or(&AxisDef::new(-1.0, 1.0, 1.0, 1.0)));
                let k = if x > 1e-3 {
                    1.0 - 1.5 * s
                } else if x < -1e-3 {
                    1.0 + 1.5 * s
                } else {
                    1.0
                };
                (self.rpm * k).clamp(-1.0, 1.0)
            }
        }
    }

    /// Spec 2.5 feedback from one driven wheel's applied velocity change along it.
    fn add_feedback(&mut self, d: &EngineDef, dv_forward: f32) {
        let f = d.speed_factor(self.gear) * dv_forward / (torque_curve(self.rpm) * d.torque).max(1e-3);
        match d.kind {
            EngineKind::Car => {
                let f = f.clamp(-1.0, 1.0);
                let n = self.count as f32;
                self.feedback = 0.99 * (n * self.feedback + f) / (n + 1.0);
                self.count += 1;
            }
            EngineKind::Tank => {
                self.feedback = if self.rpm >= 0.0 { self.feedback.max(f) } else { self.feedback.min(f) };
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WheelState {
    pub steer: Axis,
    /// Suspension compression, metres (0 in the air).
    pub compression: f32,
    pub contact: bool,
    pub sliding: bool,
}

/// One tick of driver input: throttle forward/back and steering right/left, -1..1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VehicleInput {
    pub throttle: f32,
    pub steer: f32,
}

/// A simulated vehicle.
#[derive(Clone, Debug)]
pub struct Vehicle {
    pub def: VehicleDef,
    /// Placement index of the placed object (its collision is ignored by its own queries).
    pub placement: u32,
    /// Origin of vehicle space in the world.
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    /// World-space angular velocity, rad/s.
    pub angular: Vec3,
    pub engine: Engine,
    pub wheels: Vec<WheelState>,
    /// Asleep: not simulated until woken (simulation spec 4.5).
    pub asleep: bool,
    rest_ticks: u32,
}

/// The friction sample of one contact: requested velocity change at a point.
struct Friction {
    dv: Vec3,
    r: Vec3,
    /// Contact normal: the sample only turns the body about this axis.
    n: Vec3,
}

impl Vehicle {
    pub fn new(def: VehicleDef, placement: u32, position: Vec3, rotation: Quat) -> Vehicle {
        let wheels = vec![WheelState::default(); def.wheels.len()];
        Vehicle {
            def,
            placement,
            position,
            rotation,
            velocity: Vec3::ZERO,
            angular: Vec3::ZERO,
            engine: Engine::default(),
            wheels,
            asleep: true,
            rest_ticks: 0,
        }
    }

    /// Vehicle space to world.
    pub fn transform(&self) -> Affine3A {
        Affine3A::from_rotation_translation(self.rotation, self.position)
    }

    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// Ground speed along the vehicle's forward axis, m/s.
    pub fn forward_speed(&self) -> f32 {
        self.velocity.dot(self.forward())
    }

    fn com(&self) -> Vec3 {
        self.position + self.rotation * self.def.centre_of_mass
    }

    /// Inverse inertia (per unit mass) applied to a world vector.
    fn inv_inertia(&self, inv_i: Vec3, x: Vec3) -> Vec3 {
        self.rotation * (inv_i * (self.rotation.inverse() * x))
    }

    /// Spheres that stand for the hull against the world: vehicle-space centres, radius.
    /// The bottom row sits clear of the wheels so the suspension carries the body.
    fn hull_spheres(&self) -> (Vec<Vec3>, f32) {
        let (lo, hi) = (self.def.hull_lo, self.def.hull_hi);
        let e = self.def.extents();
        let r = (e.x.min(e.y) * 0.35).clamp(0.25, 0.7);
        let wheel_bottom =
            self.def.wheels.iter().filter(|w| w.physical()).map(|w| w.position.y - w.radius).fold(f32::INFINITY, f32::min);
        let y0 = (lo.y + r).max(wheel_bottom + 0.3 + r).min(hi.y - r);
        let y1 = (hi.y - r).max(y0);
        let (x0, x1) = (lo.x + r, (hi.x - r).max(lo.x + r));
        let (z0, z1) = (lo.z + r, (hi.z - r).max(lo.z + r));
        let mut out = Vec::new();
        for &y in &[y0, y1] {
            for &x in &[x0, x1] {
                for i in 0..3 {
                    out.push(Vec3::new(x, y, z0 + (z1 - z0) * i as f32 / 2.0));
                }
            }
        }
        (out, r)
    }

    /// One 30 Hz tick.
    pub fn tick(&mut self, input: &VehicleInput, world: &CollisionWorld) {
        let def = &self.def;
        // ---- Inputs and engine (spec 2.3, 2.4)
        let mut engine = std::mem::take(&mut self.engine);
        engine.throttle.step(&def.engine.throttle, input.throttle);
        if let Some(a) = &def.engine.steer {
            engine.steer.step(a, input.steer);
        }
        for (w, s) in def.wheels.iter().zip(self.wheels.iter_mut()) {
            if let Some(a) = &w.steer {
                s.steer.step(a, input.steer);
            }
        }
        let steer = def.engine.steer.as_ref().map_or(0.0, |a| engine.steer.value(a));
        engine.tick(&def.engine, engine.throttle.value(&def.engine.throttle), steer);
        let k = def.engine.speed_factor(engine.gear);

        let inertia = def.inertia();
        let inv_i = Vec3::ONE / inertia.max(Vec3::splat(1e-3));
        let com = self.com();
        let up = self.rotation * Vec3::Y;
        let mut acc = Vec3::new(0.0, -GRAVITY, 0.0);
        let mut ang = Vec3::ZERO; // r x a, per unit mass
        let mut friction: Vec<Friction> = Vec::new();

        // ---- Drag (simulation spec 4.3): quadratic, per body-axis face.
        if def.drag > 0.0 {
            let e = def.extents();
            let area = Vec3::new(e.y * e.z, e.x * e.z, e.x * e.y) * 0.785;
            let local = self.rotation.inverse() * self.velocity;
            acc -= self.rotation * (area * local) * (def.drag / def.mass) * self.velocity.length();
            let wl = self.rotation.inverse() * self.angular;
            ang -= self.rotation * (area * wl) * (def.drag / def.mass) * self.angular.length();
        }

        // ---- Wheels (spec 3)
        for (i, w) in def.wheels.iter().enumerate() {
            let state = &mut self.wheels[i];
            if !w.physical() {
                state.contact = false;
                continue;
            }
            let centre = self.position + self.rotation * w.position;
            let top = centre + up * (w.radius + RAY_ABOVE);
            let bottom = centre - up * (w.radius + DROOP);
            let hit = world.segment_hit_with(top, bottom, false, VEHICLE, self.placement).filter(|h| h.front && h.normal.dot(up) > 0.3);
            let Some(hit) = hit else {
                state.contact = false;
                state.compression = 0.0;
                state.sliding = false;
                continue;
            };
            let below = hit.t * (w.radius * 2.0 + RAY_ABOVE + DROOP) - (w.radius + RAY_ABOVE);
            let x = w.radius - below;
            if x <= 0.0 {
                state.contact = false;
                state.compression = 0.0;
                continue;
            }
            let rate = if state.contact { (x - state.compression) / DT } else { 0.0 };
            state.contact = true;
            state.compression = x;
            let n = hit.normal;
            let r = hit.point - com;

            // Suspension (spec 3.2): pushes only.
            let push = (w.strength * x + w.damping * rate).max(0.0);
            acc += n * push;
            ang += r.cross(n * push);

            // Grip (spec 3.1): what tangential velocity this wheel wants.
            let vp = self.velocity + self.angular.cross(r);
            let vt = vp - n * vp.dot(n);
            let yaw = w.steer.map_or(0.0, |_| state.steer.pos.to_radians());
            let fwd_local = Vec3::new(yaw.sin(), 0.0, -yaw.cos());
            let fw = self.rotation * fwd_local;
            let f = (fw - n * fw.dot(n)).normalize_or(fw);
            let v_f = vt.dot(f);
            let driven = w.grip & GRIP_ENGINE != 0;
            let desired = if driven {
                if engine.braking {
                    Vec3::ZERO
                } else {
                    let u = engine.drive(&def.engine, w.position.x - def.engine.position.x) * k;
                    f * ((1.0 - engine.tau * 0.5) * u + engine.tau * 0.5 * v_f)
                }
            } else if w.grip & (GRIP_ROLL | GRIP_ROLL_WHEN_OCCUPIED) != 0 {
                f * v_f
            } else {
                Vec3::ZERO
            };
            let mut dv = desired - vt;
            // Friction limit with stick/slip hysteresis (spec 3.3); mu 1 [inferred].
            let ny5 = n.y.max(0.0).powi(5);
            let (stat, kin) = (ny5 * WHEEL_STATIC * DT, ny5 * WHEEL_KINETIC * DT);
            let need = dv.length();
            if !state.sliding && need > stat {
                state.sliding = true;
            } else if state.sliding && need < kin {
                state.sliding = false;
            }
            let limit = if state.sliding { kin } else { stat };
            if need > limit {
                dv *= limit / need;
            }
            if driven {
                engine.add_feedback(&def.engine, dv.dot(f));
            }
            friction.push(Friction { dv, r, n });
        }

        // ---- Hull against the world (simulation spec 5.1-5.3)
        let (spheres, radius) = self.hull_spheres();
        let mut contacts = Vec::new();
        let mut push_out = Vec3::ZERO;
        let mut bumps: Vec<(Vec3, Vec3)> = Vec::new();
        for c in spheres {
            let p = self.position + self.rotation * c;
            world.push_sphere_with(p, radius, VEHICLE, self.placement, &mut contacts);
            let mut push = Vec3::ZERO;
            let mut deepest = 0.0f32;
            // A centre inside a hull (spawned overlapping a wall) is left alone, so the
            // vehicle can drive out instead of being squeezed through the object.
            for ct in contacts.iter().filter(|c| !c.inside) {
                push += ct.normal * ct.depth;
                deepest = deepest.max(ct.depth);
                let r = (p - ct.normal * radius) - com;
                let vp = self.velocity + self.angular.cross(r);
                let vn = vp.dot(ct.normal);
                if vn < 0.0 {
                    // Remove half the closing speed this tick (e = 0), as an impulse at
                    // the point scaled by its effective mass [inferred].
                    let n = ct.normal;
                    let k_eff = 1.0 + self.inv_inertia(inv_i, r.cross(n)).cross(r).dot(n);
                    bumps.push((n * (-vn * 0.5 / k_eff.max(1.0)), r));
                }
                let vt = vp - ct.normal * vn;
                let limit = ct.normal.y.max(0.0) * BODY_STATIC * DT;
                let dv = -vt.clamp_length_max(limit);
                friction.push(Friction { dv, r, n: ct.normal });
            }
            if push.length() > deepest && push.length() > 0.0 {
                push = push.normalize() * deepest;
            }
            if push.length_squared() > push_out.length_squared() {
                push_out = push;
            }
        }

        // ---- Integrate (simulation spec 4.4)
        acc = acc.clamp_length_max(1000.0);
        let mut dv_avg = Vec3::ZERO;
        let mut dw_avg = Vec3::ZERO;
        if !friction.is_empty() {
            let n = friction.len() as f32;
            for fr in &friction {
                // [inferred] Friction turns the body only about the contact normal (yaw on
                // flat ground): pitch and roll are left to the springs and contacts, which
                // at 30 Hz cannot hold a rigid contact against them. Each sample is scaled
                // so that, alone, it gives its point exactly the requested change.
                let len = fr.dv.length();
                if len < 1e-6 {
                    continue;
                }
                let d = fr.dv / len;
                let about_n = |x: Vec3| fr.n * fr.n.dot(self.inv_inertia(inv_i, x));
                let k_eff = 1.0 + about_n(fr.r.cross(d)).cross(fr.r).dot(d);
                let j = fr.dv / k_eff.max(1.0);
                dv_avg += j / n;
                dw_avg += about_n(fr.r.cross(j)) / n;
            }
        }
        // Normal impulses share the work when several points touch at once.
        let nb = bumps.len().max(1) as f32;
        for (j, r) in &bumps {
            dv_avg += *j / nb;
            dw_avg += self.inv_inertia(inv_i, r.cross(*j)) / nb;
        }
        self.velocity += acc * DT + dv_avg;
        self.angular += self.inv_inertia(inv_i, ang) * DT + dw_avg;
        self.angular = self.angular.clamp_length_max(MAX_SPIN);
        // Rotate about the centre of mass.
        let com_before = self.com();
        let turn = Quat::from_scaled_axis(self.angular * DT);
        self.rotation = (turn * self.rotation).normalize();
        self.position = com_before + self.velocity * DT - self.rotation * def.centre_of_mass + push_out;
        self.engine = engine;

        // ---- Sleep test (simulation spec 4.5), counting ticks at rest.
        let resting = self.velocity.length_squared() < 0.25 && self.angular.length_squared() < 0.25 && input.throttle == 0.0;
        self.rest_ticks = if resting { self.rest_ticks + 1 } else { 0 };
    }

    /// Asleep after a second at rest without input (the launcher stops ticking it).
    pub fn at_rest(&self) -> bool {
        self.rest_ticks > 30
    }

    /// Wake up (a driver got in).
    pub fn wake(&mut self) {
        self.asleep = false;
        self.rest_ticks = 0;
    }

    /// The closest entry point within reach of `p`, as a distance, if any.
    pub fn entry_distance(&self, p: Vec3) -> Option<f32> {
        let t = self.transform();
        let mut best: Option<f32> = None;
        for (e, r) in &self.def.entries {
            let d = t.transform_point3(*e).distance(p);
            if d <= *r && best.is_none_or(|b| d < b) {
                best = Some(d);
            }
        }
        if self.def.entries.is_empty() {
            let c = t.transform_point3((self.def.hull_lo + self.def.hull_hi) * 0.5);
            let d = c.distance(p);
            if d < self.def.extents().max_element() * 0.5 + 1.5 {
                best = Some(d);
            }
        }
        best
    }

    /// Where the driver gets out (world).
    pub fn exit_point(&self) -> Vec3 {
        let local = self.def.exit.unwrap_or(Vec3::new(self.def.hull_lo.x - 1.0, 0.5, (self.def.hull_lo.z + self.def.hull_hi.z) * 0.5));
        self.transform().transform_point3(local)
    }

    /// Rotation matrix helper for tests and tools: heading in radians (0 = -z, + = right).
    pub fn heading(&self) -> f32 {
        let f = self.forward();
        f.x.atan2(-f.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::{Tri, NO_OBJECT, WALK};

    /// A flat or sloped plane `y = slope * (-z)` (rising toward -z), `size` metres across.
    fn ground(slope: f32, size: f32) -> CollisionWorld {
        let mut w = CollisionWorld::default();
        let y = |z: f32| -z * slope;
        let s = size;
        let p = |x: f32, z: f32| Vec3::new(x, y(z), z);
        let (a, b, c, d) = (p(-s, -s), p(s, -s), p(s, s), p(-s, s));
        let flags = WALK | VEHICLE;
        // Wound so the normal points up.
        w.push_tri(Tri { a, b: d, c, material: 0, flags, object: NO_OBJECT });
        w.push_tri(Tri { a, b: c, c: b, material: 0, flags, object: NO_OBJECT });
        w
    }

    /// The Willys as its retail scripts set it up (objects.con / physics.con).
    fn willys() -> VehicleDef {
        let wheel = |x: f32, y: f32, z: f32, grip: u8, steer: bool| WheelDef {
            position: Vec3::new(x, y, z),
            radius: 0.36,
            grip,
            strength: 25.0,
            damping: 5.0,
            steer: steer.then(|| AxisDef::new(-30.0, 30.0, 200.0, 200.0)),
        };
        VehicleDef {
            name: "Willy".into(),
            mass: 2500.0,
            drag: 1.5,
            inertia_modifier: Vec3::ONE,
            centre_of_mass: Vec3::ZERO,
            engine: EngineDef {
                kind: EngineKind::Car,
                torque: 10.5,
                differential: 7.0,
                gears: 5,
                gear_up: 0.95,
                gear_down: 0.4,
                gear_change_time: 1.0,
                throttle: AxisDef::new(-5000.0, 5000.0, 55000.0, 55000.0),
                steer: None,
                position: Vec3::new(0.0, 0.35, 0.25),
            },
            wheels: vec![
                wheel(0.6, -0.14, -0.75, GRIP_ROLL, true),
                wheel(-0.6, -0.14, -0.75, GRIP_ROLL, true),
                wheel(0.6, -0.12, 1.46, GRIP_ENGINE, false),
                wheel(-0.6, -0.12, 1.46, GRIP_ENGINE, false),
            ],
            entries: vec![(Vec3::new(0.0, 0.0, -1.0), 2.3)],
            exit: None,
            hull_lo: Vec3::new(-0.8, -0.3, -1.8),
            hull_hi: Vec3::new(0.8, 1.2, 1.9),
        }
    }

    /// The Sherman: 2 sprung road wheels per track, tank engine.
    fn sherman() -> VehicleDef {
        let wheel = |x: f32, z: f32| WheelDef {
            position: Vec3::new(x, -0.68, z),
            radius: 0.3,
            grip: GRIP_ENGINE,
            strength: 18.0,
            damping: 4.0,
            steer: None,
        };
        VehicleDef {
            name: "Sherman".into(),
            mass: 25000.0,
            drag: 2.0,
            inertia_modifier: Vec3::ONE,
            centre_of_mass: Vec3::ZERO,
            engine: EngineDef {
                kind: EngineKind::Tank,
                torque: 4.0,
                differential: 4.0,
                gears: 5,
                gear_up: 0.95,
                gear_down: 0.45,
                gear_change_time: 0.05,
                throttle: AxisDef::new(-1.0, 1.0, 10.0, 10.0),
                steer: Some(AxisDef::new(-1.0, 1.0, 4.0, 4.0)),
                position: Vec3::ZERO,
            },
            wheels: vec![wheel(-1.0, -1.2), wheel(-1.0, 1.25), wheel(1.0, -1.2), wheel(1.0, 1.25)],
            entries: vec![],
            exit: None,
            hull_lo: Vec3::new(-1.4, -0.5, -2.9),
            hull_hi: Vec3::new(1.4, 1.8, 2.9),
        }
    }

    fn flat(v: Vec3) -> f32 {
        Vec3::new(v.x, 0.0, v.z).length()
    }

    fn run(v: &mut Vehicle, world: &CollisionWorld, input: VehicleInput, seconds: f32) {
        for _ in 0..(seconds / DT) as usize {
            v.tick(&input, world);
        }
    }

    #[test]
    fn curves_match_the_spec() {
        assert_eq!(gear_ratio(1, 5), 3.5);
        assert_eq!(gear_ratio(5, 5), 0.94);
        assert_eq!(gear_ratio(1, 1), 0.94);
        assert!((torque_curve(0.6) - 1.0).abs() < 1e-6);
        assert!((torque_curve(0.2) - 0.85).abs() < 1e-6);
        // Willys first gear: k = differential.
        assert!((willys().engine.speed_factor(1) - 7.0).abs() < 1e-5);
    }

    #[test]
    fn axis_ramps_and_resets() {
        let d = AxisDef::new(-1.0, 1.0, 10.0, 10.0);
        let mut a = Axis::default();
        let mut ticks = 0;
        while a.value(&d) < 1.0 {
            a.step(&d, 1.0);
            ticks += 1;
            assert!(ticks < 100);
        }
        // About 0.45 s (spec 2.3).
        assert!((12..=16).contains(&ticks), "{ticks}");
        for _ in 0..30 {
            a.step(&d, 0.0);
        }
        assert!(a.pos.abs() < 1e-3);
    }

    #[test]
    fn parked_jeep_settles_on_its_springs() {
        let world = ground(0.0, 200.0);
        let mut v = Vehicle::new(willys(), 1, Vec3::new(0.0, 0.6, 0.0), Quat::IDENTITY);
        run(&mut v, &world, VehicleInput::default(), 4.0);
        // Wheels 0.5 m below the origin with 0.15 m sag (spec 3.2).
        assert!((v.position.y - (0.48 - 0.15)).abs() < 0.08, "{}", v.position.y);
        assert!(v.velocity.length() < 0.05 && v.angular.length() < 0.05, "{:?} {:?}", v.velocity, v.angular);
        assert!(flat(v.position) < 0.1, "drifted {}", v.position);
    }

    #[test]
    fn jeep_reaches_top_speed_in_top_gear() {
        let world = ground(0.0, 2000.0);
        let mut v = Vehicle::new(willys(), 1, Vec3::new(0.0, 0.4, 900.0), Quat::IDENTITY);
        run(&mut v, &world, VehicleInput::default(), 1.0);
        let mut t = 0.0;
        let mut at_20 = None;
        while t < 40.0 {
            run(&mut v, &world, VehicleInput { throttle: 1.0, steer: 0.0 }, 0.5);
            t += 0.5;
            if at_20.is_none() && v.forward_speed() > 20.0 {
                at_20 = Some(t);
            }
        }
        let speed = v.forward_speed();
        eprintln!("jeep top speed {speed:.2} m/s, 0-20 m/s in {at_20:?} s");
        // Spec 6.1: wheels aim for 31 m/s; drag keeps it a little lower.
        assert_eq!(v.engine.gear, 5);
        assert!((24.0..31.5).contains(&speed), "top speed {speed}");
        assert!(at_20.is_some_and(|t| t < 15.0), "0-72 km/h took {at_20:?}");
        // Straight line.
        assert!(v.position.x.abs() < 1.0, "x {}", v.position.x);
    }

    #[test]
    fn jeep_climbs_a_20_degree_slope() {
        let slope = 20f32.to_radians().tan();
        let world = ground(slope, 600.0);
        let mut v = Vehicle::new(willys(), 1, Vec3::new(0.0, 0.6, 0.0), Quat::from_rotation_x(20f32.to_radians()));
        run(&mut v, &world, VehicleInput::default(), 2.0);
        let start = v.position;
        run(&mut v, &world, VehicleInput { throttle: 1.0, steer: 0.0 }, 10.0);
        let climbed = v.position.y - start.y;
        assert!(climbed > 15.0, "climbed {climbed} m");
        assert!(v.forward_speed() > 5.0, "speed {}", v.forward_speed());
    }

    #[test]
    fn jeep_steers_right() {
        let world = ground(0.0, 1000.0);
        let mut v = Vehicle::new(willys(), 1, Vec3::new(0.0, 0.4, 0.0), Quat::IDENTITY);
        run(&mut v, &world, VehicleInput { throttle: 1.0, steer: 0.0 }, 3.0);
        run(&mut v, &world, VehicleInput { throttle: 0.6, steer: 1.0 }, 2.0);
        assert!(v.heading() > 0.5, "heading {}", v.heading());
        assert!(v.position.x > 0.0);
    }

    #[test]
    fn tank_turns_in_place() {
        let world = ground(0.0, 500.0);
        let mut v = Vehicle::new(sherman(), 1, Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY);
        run(&mut v, &world, VehicleInput::default(), 3.0);
        let start = v.position;
        let mut turned = 0.0f32;
        let mut last = v.heading();
        for _ in 0..(4.0 / DT) as usize {
            v.tick(&VehicleInput { throttle: 0.0, steer: 1.0 }, &world);
            let h = v.heading();
            let mut d = h - last;
            if d > std::f32::consts::PI {
                d -= std::f32::consts::TAU;
            } else if d < -std::f32::consts::PI {
                d += std::f32::consts::TAU;
            }
            turned += d;
            last = h;
        }
        assert!(turned > std::f32::consts::FRAC_PI_2, "turned {} deg", turned.to_degrees());
        let moved = flat(v.position - start);
        assert!(moved < 3.0, "moved {moved} m while pivoting");
    }

    #[test]
    fn tank_stops_at_a_wall_and_stays_upright() {
        let mut world = ground(0.0, 500.0);
        // A wall 20 m ahead (facing the tank, wound outward toward +z).
        let (a, b, c, d) = (Vec3::new(-20.0, -1.0, -20.0), Vec3::new(20.0, -1.0, -20.0), Vec3::new(20.0, 5.0, -20.0), Vec3::new(-20.0, 5.0, -20.0));
        world.push_tri(Tri { a, b, c, material: 0, flags: WALK | VEHICLE, object: 9 });
        world.push_tri(Tri { a, b: c, c: d, material: 0, flags: WALK | VEHICLE, object: 9 });
        let mut v = Vehicle::new(sherman(), 1, Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY);
        run(&mut v, &world, VehicleInput { throttle: 1.0, steer: 0.0 }, 15.0);
        let up = v.rotation * Vec3::Y;
        assert!(up.y > 0.95, "tipped: up {up}");
        assert!(v.position.z > -20.0 + 2.0 && v.position.z < -12.0, "z {}", v.position.z);
        assert!(v.angular.length() < 0.5, "spinning {}", v.angular);
    }

    #[test]
    fn tank_top_speed() {
        let world = ground(0.0, 2000.0);
        let mut v = Vehicle::new(sherman(), 1, Vec3::new(0.0, 1.0, 900.0), Quat::IDENTITY);
        run(&mut v, &world, VehicleInput::default(), 2.0);
        run(&mut v, &world, VehicleInput { throttle: 1.0, steer: 0.0 }, 40.0);
        let speed = v.forward_speed();
        // Spec 6.3: the load holds the rpm under the shift point in fourth gear.
        eprintln!("tank top speed {speed:.2} m/s, gear {}", v.engine.gear);
        assert!((9.0..15.5).contains(&speed), "tank speed {speed}, gear {}", v.engine.gear);
    }

    #[test]
    fn braking_stops_the_jeep() {
        let world = ground(0.0, 2000.0);
        let mut v = Vehicle::new(willys(), 1, Vec3::new(0.0, 0.4, 900.0), Quat::IDENTITY);
        run(&mut v, &world, VehicleInput { throttle: 1.0, steer: 0.0 }, 8.0);
        assert!(v.forward_speed() > 10.0);
        let mut ticks = 0;
        while v.forward_speed() > 0.5 && ticks < 300 {
            v.tick(&VehicleInput { throttle: -1.0, steer: 0.0 }, &world);
            ticks += 1;
        }
        assert!(ticks < 150, "took {ticks} ticks to stop");
    }
}
