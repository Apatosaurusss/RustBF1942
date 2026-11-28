//! Soldier movement, from docs/spec/simulation-and-movement.md section 2.
//!
//! From the spec (retail behaviour):
//! - stance speed table: standing 6 forward / 4 backward / 4 strafe m/s, crouching 2,
//!   prone 1; the walk key scales standing speeds by 1/3;
//! - inputs are shaped quadratically with sign, digital inputs are ±1;
//! - the desired velocity is clamped to the stance's forward speed (no faster diagonals);
//! - no air control; gravity 14.73 m/s²;
//! - a contact counts as ground when its normal has `y > 0.65`;
//! - jump: vertical velocity change `6 * k * n_y`, `k = min(1, dot(v_desired, n) + 1)`,
//!   and no other self-propulsion that tick.
//!
//! Respawn choices (marked "tuning" below): retail drives the body through contact
//! friction, which the spec says to measure in-game. Until then the ground velocity
//! approaches the desired velocity at a fixed rate, which gives the table speeds.

use glam::{Quat, Vec3};

use crate::collision::{CollisionWorld, Contact};
use crate::{DT, GRAVITY};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stance {
    #[default]
    Standing,
    Crouching,
    Prone,
}

impl Stance {
    /// (forward, backward, strafe) speeds in m/s.
    pub fn speeds(self) -> (f32, f32, f32) {
        match self {
            Stance::Standing => (6.0, 4.0, 4.0),
            Stance::Crouching => (2.0, 2.0, 2.0),
            Stance::Prone => (1.0, 1.0, 1.0),
        }
    }

    /// Eye height above the feet, metres (from the per-stance camera offsets).
    pub fn eye_height(self) -> f32 {
        match self {
            Stance::Standing => 1.65,
            Stance::Crouching => 1.12,
            Stance::Prone => 0.30,
        }
    }

    /// Sphere centres above the feet that approximate the body for world collision.
    fn body_spheres(self) -> &'static [f32] {
        match self {
            Stance::Standing => &[0.3, 0.9, 1.5],
            Stance::Crouching => &[0.3, 0.9],
            Stance::Prone => &[0.3],
        }
    }
}

/// Radius of the body spheres, metres.
pub const BODY_RADIUS: f32 = 0.3;
/// Contacts with a normal steeper than this count as ground (spec 2.5).
pub const GROUND_NORMAL_Y: f32 = 0.65;
/// Jump vertical speed on flat ground, m/s (spec 2.3).
pub const JUMP_SPEED: f32 = 6.0;
/// Walk key factor on standing speeds.
pub const WALK_FACTOR: f32 = 1.0 / 3.0;
/// Tuning: rate (1/s) at which ground velocity approaches the desired velocity.
pub const GROUND_ACCEL: f32 = 12.0;
/// Tuning: highest ledge a soldier walks up without jumping, metres.
pub const STEP_HEIGHT: f32 = 0.5;
/// Tuning: how far below the feet the ground is still "under" the soldier (snaps down slopes).
pub const GROUND_SNAP: f32 = 0.35;
/// Tuning: sink below the water surface before swimming (eye stays above water).
pub const SWIM_DEPTH: f32 = 1.3;

/// One tick of control input. Axes are -1..1; angles are radians this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoldierInput {
    pub forward: f32,
    pub strafe: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub jump: bool,
    pub walk: bool,
    pub stance: Stance,
}

#[derive(Clone, Debug, Default)]
pub struct Soldier {
    /// Feet position, right-handed world coordinates.
    pub position: Vec3,
    pub velocity: Vec3,
    /// Heading in radians; 0 looks along -z (north), positive turns toward east.
    pub yaw: f32,
    /// Look pitch in radians, positive up.
    pub pitch: f32,
    pub stance: Stance,
    pub on_ground: bool,
    pub ground_normal: Vec3,
    pub swimming: bool,
    /// Peak downward speed of the current fall (m/s), for fall damage later.
    pub fall_speed: f32,
    contacts: Vec<Contact>,
}

/// Input shaping: sign-preserving square (spec 2.2); tiny values are dropped.
fn shape(x: f32) -> f32 {
    let x = x.clamp(-1.0, 1.0);
    if x.abs() < 0.1 {
        0.0
    } else {
        x * x.abs()
    }
}

impl Soldier {
    pub fn spawn(position: Vec3, yaw: f32) -> Soldier {
        Soldier { position, yaw, ground_normal: Vec3::Y, ..Default::default() }
    }

    pub fn eye(&self) -> Vec3 {
        self.position + Vec3::Y * self.stance.eye_height()
    }

    /// Camera rotation for the current view (Bevy cameras look along -z).
    pub fn view_rotation(&self) -> Quat {
        Quat::from_rotation_y(-self.yaw) * Quat::from_rotation_x(self.pitch)
    }

    /// Horizontal forward and right unit vectors.
    fn axes(&self) -> (Vec3, Vec3) {
        let f = Vec3::new(self.yaw.sin(), 0.0, -self.yaw.cos());
        (f, Vec3::new(-f.z, 0.0, f.x))
    }

    /// Desired horizontal velocity for an input (spec 2.2).
    pub fn desired_velocity(&self, input: &SoldierInput) -> Vec3 {
        let (fwd, back, strafe) = self.stance.speeds();
        let walk = if input.walk && self.stance == Stance::Standing { WALK_FACTOR } else { 1.0 };
        let throttle = shape(input.forward);
        let side = shape(input.strafe);
        let forward_speed = throttle * if throttle >= 0.0 { fwd } else { back } * walk;
        let strafe_speed = side * strafe * walk;
        let (f, r) = self.axes();
        let v = f * forward_speed + r * strafe_speed;
        let cap = fwd * walk;
        if v.length() > cap {
            v.normalize() * cap
        } else {
            v
        }
    }

    /// Advance one fixed tick.
    pub fn tick(&mut self, input: &SoldierInput, world: &CollisionWorld) {
        let dt = DT;
        // Look. Pitch limited to straight up/down.
        self.yaw = (self.yaw + input.yaw).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + input.pitch).clamp(-1.5, 1.5);
        if input.stance != self.stance && self.can_change_stance(input.stance, world) {
            self.stance = input.stance;
        }

        let desired = self.desired_velocity(input);
        let water = world.water_level();
        self.swimming = water.is_some_and(|w| self.position.y < w - SWIM_DEPTH);

        if self.swimming {
            // Buoyant and heavily dragged: drift to the swim depth, move at the table speed.
            let w = water.unwrap_or(0.0);
            let target_y = w - SWIM_DEPTH;
            self.velocity.y += ((target_y - self.position.y) * 4.0 - self.velocity.y) * (6.0 * dt).min(1.0);
            let h = Vec3::new(self.velocity.x, 0.0, self.velocity.z);
            let h = h + (desired * 0.5 - h) * (GROUND_ACCEL * dt).min(1.0);
            self.velocity.x = h.x;
            self.velocity.z = h.z;
        } else if self.on_ground {
            if input.jump && self.stance == Stance::Standing {
                let n = self.ground_normal;
                let k = (desired.dot(n) + 1.0).min(1.0);
                self.velocity.y = JUMP_SPEED * k * n.y;
                self.on_ground = false;
            } else {
                // Tuning: approach the desired ground velocity, following the slope.
                let h = Vec3::new(self.velocity.x, 0.0, self.velocity.z);
                let h = h + (desired - h) * (GROUND_ACCEL * dt).min(1.0);
                self.velocity.x = h.x;
                self.velocity.z = h.z;
                self.velocity.y = self.velocity.y.min(0.0);
            }
        }
        // No air control: airborne soldiers keep their momentum.
        if !self.swimming {
            self.velocity.y -= GRAVITY * dt;
        }
        if self.velocity.y < 0.0 && !self.on_ground {
            self.fall_speed = self.fall_speed.max(-self.velocity.y);
        }

        let before = self.clone();
        self.integrate(world, dt);
        self.try_step_up(&before, world, dt);
    }

    /// Walking into a low ledge (a bunker sill, a kerb, a stair): if the ground move was
    /// mostly blocked, retry it from up to [`STEP_HEIGHT`] higher and settle back down.
    /// Retail has no step constant (its contact friction carries soldiers up); this is a
    /// Respawn tuning so doorways and stairs can be walked through.
    fn try_step_up(&mut self, before: &Soldier, world: &CollisionWorld, dt: f32) {
        if !before.on_ground || before.swimming {
            return;
        }
        let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
        let wanted = flat(before.velocity) * dt;
        let got = flat(self.position - before.position);
        if wanted.length() < 0.01 || got.length() > wanted.length() * 0.6 {
            return;
        }
        let mut lifted = before.clone();
        lifted.position.y += STEP_HEIGHT;
        // Head room at the raised height.
        let mut contacts = Vec::new();
        let top = *lifted.stance.body_spheres().last().unwrap_or(&0.3);
        world.push_sphere(lifted.position + Vec3::Y * top, BODY_RADIUS * 0.9, &mut contacts);
        if contacts.iter().any(|c| c.normal.y < -0.2) {
            return;
        }
        lifted.velocity.y = 0.0;
        lifted.integrate(world, dt);
        // Settle on the highest ground under the body: its centre and its leading edge
        // (which is over the step first).
        let dir = wanted.normalize_or_zero();
        let probe_y = lifted.position.y + 0.05;
        let ground = [lifted.position, lifted.position + dir * BODY_RADIUS]
            .iter()
            .filter_map(|p| world.ground_below(p.x, p.z, probe_y))
            .fold(None, |m: Option<f32>, g| Some(m.map_or(g, |m| m.max(g))));
        let Some(ground) = ground else { return };
        if lifted.position.y - ground > STEP_HEIGHT + 0.05 {
            return;
        }
        lifted.position.y = ground;
        lifted.on_ground = true;
        lifted.velocity.y = 0.0;
        if flat(lifted.position - before.position).length() > got.length() + 0.02 {
            *self = lifted;
        }
    }

    /// Move by velocity * dt in sub-steps no longer than a third of the body radius,
    /// resolving contacts after each one.
    fn integrate(&mut self, world: &CollisionWorld, dt: f32) {
        let travel = self.velocity.length() * dt;
        let steps = ((travel / (BODY_RADIUS / 3.0)).ceil() as usize).clamp(1, 16);
        let sub = dt / steps as f32;
        let was_on_ground = self.on_ground;
        let mut grounded = false;
        let mut ground_n = Vec3::ZERO;
        for _ in 0..steps {
            self.position += self.velocity * sub;
            for _ in 0..3 {
                let mut moved = false;
                for &h in self.stance.body_spheres() {
                    let centre = self.position + Vec3::Y * h;
                    let mut contacts = std::mem::take(&mut self.contacts);
                    world.push_sphere(centre, BODY_RADIUS, &mut contacts);
                    for c in &contacts {
                        if c.depth <= 1e-4 {
                            continue;
                        }
                        // Ground contacts push straight up so soldiers don't slide down walkable slopes.
                        let push = if c.normal.y > GROUND_NORMAL_Y { Vec3::Y * (c.depth / c.normal.y) } else { c.normal * c.depth };
                        self.position += push;
                        if c.normal.y > GROUND_NORMAL_Y {
                            // Walkable ground only stops the fall; projecting gravity onto the
                            // slope would make standing soldiers creep downhill.
                            self.velocity.y = self.velocity.y.max(0.0);
                        } else {
                            let into = self.velocity.dot(c.normal);
                            if into < 0.0 {
                                self.velocity -= c.normal * into;
                            }
                        }
                        if c.normal.y > GROUND_NORMAL_Y {
                            grounded = true;
                            ground_n += c.normal;
                        }
                        moved = true;
                    }
                    self.contacts = contacts;
                }
                if !moved {
                    break;
                }
            }
        }

        // Stay on the ground when walking down slopes and off small ledges.
        if !grounded && was_on_ground && self.velocity.y <= 0.0 {
            if let Some(g) = world.ground_below(self.position.x, self.position.z, self.position.y + 0.05) {
                if self.position.y - g < GROUND_SNAP {
                    self.position.y = g;
                    grounded = true;
                    ground_n += Vec3::Y;
                }
            }
        }

        if grounded && !self.on_ground {
            self.fall_speed = 0.0;
        }
        self.on_ground = grounded;
        self.ground_normal = if grounded { ground_n.normalize_or(Vec3::Y) } else { Vec3::Y };
        if grounded {
            self.velocity.y = self.velocity.y.max(0.0).min(JUMP_SPEED);
        }
    }

    /// Standing up needs head room; going down is always allowed.
    fn can_change_stance(&self, to: Stance, world: &CollisionWorld) -> bool {
        let mut contacts = Vec::new();
        to.body_spheres().iter().all(|&h| {
            if self.stance.body_spheres().contains(&h) {
                return true;
            }
            world.push_sphere(self.position + Vec3::Y * h, BODY_RADIUS * 0.9, &mut contacts);
            contacts.iter().all(|c| c.normal.y > GROUND_NORMAL_Y)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::Tri;

    fn flat() -> CollisionWorld {
        let mut w = CollisionWorld::default();
        let s = 200.0;
        let (a, b, c, d) = (Vec3::new(-s, 0.0, -s), Vec3::new(s, 0.0, -s), Vec3::new(s, 0.0, s), Vec3::new(-s, 0.0, s));
        w.push_tri(Tri { a, b, c, material: 1, flags: crate::collision::WALK | crate::collision::BULLET, object: crate::collision::NO_OBJECT });
        w.push_tri(Tri { a, b: c, c: d, material: 1, flags: crate::collision::WALK | crate::collision::BULLET, object: crate::collision::NO_OBJECT });
        w
    }

    fn run(s: &mut Soldier, w: &CollisionWorld, input: SoldierInput, ticks: usize) {
        for _ in 0..ticks {
            s.tick(&input, w);
        }
    }

    #[test]
    fn falls_and_lands() {
        let w = flat();
        let mut s = Soldier::spawn(Vec3::new(0.0, 5.0, 0.0), 0.0);
        run(&mut s, &w, SoldierInput::default(), 60);
        assert!(s.on_ground);
        assert!(s.position.y.abs() < 0.05, "{}", s.position.y);
    }

    #[test]
    fn runs_at_table_speed_and_diagonals_are_clamped() {
        let w = flat();
        let mut s = Soldier::spawn(Vec3::ZERO, 0.0);
        run(&mut s, &w, SoldierInput::default(), 5);
        run(&mut s, &w, SoldierInput { forward: 1.0, ..Default::default() }, 60);
        let h = Vec3::new(s.velocity.x, 0.0, s.velocity.z).length();
        assert!((h - 6.0).abs() < 0.05, "{h}");
        assert!(s.position.z < -8.0, "north is -z: {}", s.position.z);
        run(&mut s, &w, SoldierInput { forward: 1.0, strafe: 1.0, ..Default::default() }, 60);
        let h = Vec3::new(s.velocity.x, 0.0, s.velocity.z).length();
        assert!((h - 6.0).abs() < 0.05, "diagonal {h}");
        run(&mut s, &w, SoldierInput { forward: 1.0, stance: Stance::Prone, ..Default::default() }, 60);
        let h = Vec3::new(s.velocity.x, 0.0, s.velocity.z).length();
        assert!((h - 1.0).abs() < 0.05, "prone {h}");
    }

    #[test]
    fn standing_still_on_a_slope_does_not_creep() {
        let mut w = CollisionWorld::default();
        // A 20 degree slope rising toward -z.
        let rise = 20f32.to_radians().tan() * 200.0;
        let (a, b, c, d) =
            (Vec3::new(-100.0, 0.0, 100.0), Vec3::new(100.0, 0.0, 100.0), Vec3::new(100.0, rise, -100.0), Vec3::new(-100.0, rise, -100.0));
        w.push_tri(Tri { a, b, c, material: 1, flags: crate::collision::WALK | crate::collision::BULLET, object: crate::collision::NO_OBJECT });
        w.push_tri(Tri { a, b: c, c: d, material: 1, flags: crate::collision::WALK | crate::collision::BULLET, object: crate::collision::NO_OBJECT });
        let mut s = Soldier::spawn(Vec3::new(0.0, rise / 2.0 + 0.5, 0.0), 0.0);
        run(&mut s, &w, SoldierInput::default(), 30);
        let p0 = s.position;
        run(&mut s, &w, SoldierInput::default(), 90);
        assert!(s.on_ground);
        assert!((s.position - p0).length() < 0.02, "moved {}", (s.position - p0).length());
    }

    #[test]
    fn walks_up_a_low_step_but_not_a_wall() {
        let mut w = flat();
        let box_at = |w: &mut CollisionWorld, z0: f32, h: f32| {
            // A block from z0 northwards (-z), h high, wide in x: front face and top.
            let fl = crate::collision::WALK | crate::collision::BULLET;
            let o = crate::collision::NO_OBJECT;
            let (a, b, c, d) = (Vec3::new(-10.0, 0.0, z0), Vec3::new(10.0, 0.0, z0), Vec3::new(10.0, h, z0), Vec3::new(-10.0, h, z0));
            w.push_tri(Tri { a, b, c, material: 2, flags: fl, object: o });
            w.push_tri(Tri { a, b: c, c: d, material: 2, flags: fl, object: o });
            let (e, f) = (Vec3::new(10.0, h, z0 - 20.0), Vec3::new(-10.0, h, z0 - 20.0));
            w.push_tri(Tri { a: d, b: c, c: e, material: 2, flags: fl, object: o });
            w.push_tri(Tri { a: d, b: e, c: f, material: 2, flags: fl, object: o });
        };
        box_at(&mut w, -3.0, 0.35);
        let mut s = Soldier::spawn(Vec3::ZERO, 0.0);
        run(&mut s, &w, SoldierInput::default(), 5);
        run(&mut s, &w, SoldierInput { forward: 1.0, ..Default::default() }, 60);
        assert!(s.position.z < -5.0 && (s.position.y - 0.35).abs() < 0.05, "step: {}", s.position);

        let mut w2 = flat();
        box_at(&mut w2, -3.0, 1.2);
        let mut s = Soldier::spawn(Vec3::ZERO, 0.0);
        run(&mut s, &w2, SoldierInput::default(), 5);
        run(&mut s, &w2, SoldierInput { forward: 1.0, ..Default::default() }, 60);
        assert!(s.position.z > -3.0 && s.position.y < 0.1, "wall: {}", s.position);
    }

    #[test]
    fn jump_reaches_about_1_2_metres() {
        let w = flat();
        let mut s = Soldier::spawn(Vec3::ZERO, 0.0);
        run(&mut s, &w, SoldierInput::default(), 5);
        assert!(s.on_ground);
        s.tick(&SoldierInput { jump: true, ..Default::default() }, &w);
        let mut peak: f32 = 0.0;
        for _ in 0..60 {
            s.tick(&SoldierInput::default(), &w);
            peak = peak.max(s.position.y);
        }
        // 6^2 / (2 * 14.73) = 1.22 m (discrete integration lands a little under).
        assert!(peak > 1.0 && peak < 1.3, "{peak}");
        assert!(s.on_ground);
    }

    #[test]
    fn walls_stop_the_soldier() {
        let mut w = flat();
        // A wall across z = -3, facing +z.
        let (a, b, c, d) = (Vec3::new(-10.0, 0.0, -3.0), Vec3::new(10.0, 0.0, -3.0), Vec3::new(10.0, 4.0, -3.0), Vec3::new(-10.0, 4.0, -3.0));
        w.push_tri(Tri { a, b, c, material: 2, flags: crate::collision::WALK | crate::collision::BULLET, object: crate::collision::NO_OBJECT });
        w.push_tri(Tri { a, b: c, c: d, material: 2, flags: crate::collision::WALK | crate::collision::BULLET, object: crate::collision::NO_OBJECT });
        let mut s = Soldier::spawn(Vec3::ZERO, 0.0);
        run(&mut s, &w, SoldierInput { forward: 1.0, ..Default::default() }, 90);
        assert!(s.position.z > -3.0 + BODY_RADIUS - 0.05, "{}", s.position.z);
    }
}
