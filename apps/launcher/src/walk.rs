//! Walk mode: a soldier driven by `respawn-sim` at the fixed 30 Hz tick.
//!
//! F toggles between the free camera and walking. While walking: WASD move, mouse
//! looks (cursor locked; Esc releases, click re-locks), Space jumps, C crouches,
//! Z goes prone, hold Left Alt to walk slowly. Left mouse fires, R reloads, 1-5 pick a
//! weapon (see `combat`). E near a vehicle gets in (see `drive`).

use bevy::camera_controller::free_camera::FreeCameraState;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions};
use respawn_sim::clock::TickClock;
use respawn_sim::collision::CollisionWorld;
use respawn_sim::soldier::{Soldier, SoldierInput, Stance};

use crate::combat::{draw_combat, spawn_soldier_models, sync_targets, Combat};

/// Mouse sensitivity, radians per pixel.
const LOOK_SENSITIVITY: f32 = 0.0022;

#[derive(Resource)]
pub struct Walk {
    pub world: CollisionWorld,
    pub soldier: Soldier,
    pub clock: TickClock,
    pub walking: bool,
    /// Eye position before the last tick, for interpolation.
    prev_eye: Vec3,
    stance: Stance,
    jump_latched: bool,
    reload_latched: bool,
}

impl Walk {
    pub fn new(world: CollisionWorld) -> Walk {
        Walk {
            world,
            soldier: Soldier::default(),
            clock: TickClock::new(),
            walking: false,
            prev_eye: Vec3::ZERO,
            stance: Stance::Standing,
            jump_latched: false,
            reload_latched: false,
        }
    }

    /// Put the soldier on the ground under `eye`, facing like `rotation`.
    fn enter(&mut self, eye: Vec3, rotation: Quat) {
        let fwd = rotation * Vec3::NEG_Z;
        let yaw = fwd.x.atan2(-fwd.z);
        let ground = self.world.ground_below(eye.x, eye.z, eye.y + 1.0).unwrap_or(eye.y - 1.65);
        self.soldier = Soldier::spawn(Vec3::new(eye.x, ground + 0.05, eye.z), yaw);
        self.soldier.pitch = fwd.y.clamp(-1.0, 1.0).asin();
        self.stance = Stance::Standing;
        self.prev_eye = self.soldier.eye();
        self.clock = TickClock::new();
        self.walking = true;
    }

    /// Stand the soldier at `feet`, facing `yaw` (getting out of a vehicle).
    pub fn place(&mut self, feet: Vec3, yaw: f32) {
        self.soldier = Soldier::spawn(feet, yaw);
        self.stance = Stance::Standing;
        self.prev_eye = self.soldier.eye();
    }
}

pub struct WalkPlugin {
    pub start_walking: bool,
    /// Hold the trigger without input (testing aid, `--autofire`).
    pub autofire: bool,
}

#[derive(Resource)]
struct AutoFire(bool);

#[derive(Resource)]
struct StartWalking(bool);

impl Plugin for WalkPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(StartWalking(self.start_walking))
            .insert_resource(AutoFire(self.autofire))
            .add_systems(PostStartup, (start_mode, spawn_soldier_models))
            .add_systems(Update, (toggle_mode, walk_update, sync_targets, draw_combat).chain().after(crate::drive::DriveSet));
    }
}

fn set_cursor(windows: &mut Query<&mut CursorOptions>, locked: bool) {
    for mut c in windows.iter_mut() {
        c.grab_mode = if locked { CursorGrabMode::Locked } else { CursorGrabMode::None };
        c.visible = !locked;
    }
}

fn start_mode(
    start: Res<StartWalking>,
    mut walk: ResMut<Walk>,
    mut cams: Query<(&Transform, &mut FreeCameraState), With<Camera3d>>,
    mut windows: Query<&mut CursorOptions>,
) {
    if !start.0 {
        return;
    }
    if let Ok((t, mut state)) = cams.single_mut() {
        walk.enter(t.translation, t.rotation);
        state.enabled = false;
        set_cursor(&mut windows, true);
    }
}

fn toggle_mode(
    keys: Res<ButtonInput<KeyCode>>,
    mut walk: ResMut<Walk>,
    mut cams: Query<(&Transform, &mut FreeCameraState), With<Camera3d>>,
    mut windows: Query<&mut CursorOptions>,
) {
    if !keys.just_pressed(KeyCode::KeyF) {
        return;
    }
    let Ok((t, mut state)) = cams.single_mut() else { return };
    if walk.walking {
        walk.walking = false;
        // Hand the view back to the free camera without a jump in direction.
        let (yaw, pitch, _) = t.rotation.to_euler(EulerRot::YXZ);
        state.yaw = yaw;
        state.pitch = pitch;
        state.velocity = Vec3::ZERO;
        state.enabled = true;
        set_cursor(&mut windows, false);
    } else {
        walk.enter(t.translation, t.rotation);
        state.enabled = false;
        set_cursor(&mut windows, true);
    }
}

fn walk_update(
    garage: Res<crate::drive::Garage>,
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    mouse: Res<AccumulatedMouseMotion>,
    mut walk: ResMut<Walk>,
    mut combat: ResMut<Combat>,
    autofire: Res<AutoFire>,
    mut cams: Query<&mut Transform, With<Camera3d>>,
    mut windows: Query<&mut CursorOptions>,
) {
    if !walk.walking {
        return;
    }
    let locked = windows.iter().any(|c| c.grab_mode != CursorGrabMode::None);
    if keys.just_pressed(KeyCode::Escape) {
        set_cursor(&mut windows, false);
    } else if !locked && buttons.just_pressed(MouseButton::Left) {
        set_cursor(&mut windows, true);
    }
    // In a vehicle: `drive` moves the soldier and the camera.
    if garage.driving.is_some() {
        walk.clock = TickClock::new();
        return;
    }

    let walk = &mut *walk;
    // Look is applied every frame for responsiveness; movement runs on the tick.
    // Scripted tests (--autofire) keep the aim they started with.
    if locked && !autofire.0 {
        walk.soldier.yaw = (walk.soldier.yaw + mouse.delta.x * LOOK_SENSITIVITY).rem_euclid(std::f32::consts::TAU);
        walk.soldier.pitch = (walk.soldier.pitch - mouse.delta.y * LOOK_SENSITIVITY).clamp(-1.5, 1.5);
    }
    if keys.just_pressed(KeyCode::KeyC) || keys.just_pressed(KeyCode::ControlLeft) {
        walk.stance = if walk.stance == Stance::Crouching { Stance::Standing } else { Stance::Crouching };
    }
    if keys.just_pressed(KeyCode::KeyZ) {
        walk.stance = if walk.stance == Stance::Prone { Stance::Standing } else { Stance::Prone };
    }
    if keys.just_pressed(KeyCode::Space) {
        walk.jump_latched = true;
    }
    if keys.just_pressed(KeyCode::KeyR) {
        walk.reload_latched = true;
    }
    for (i, key) in [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5].into_iter().enumerate() {
        if keys.just_pressed(key) {
            combat.select(i);
        }
    }
    // The click that locks the cursor does not fire.
    let fire = (locked && buttons.pressed(MouseButton::Left)) || autofire.0;
    let axis = |pos: KeyCode, neg: KeyCode| f32::from(u8::from(keys.pressed(pos))) - f32::from(u8::from(keys.pressed(neg)));
    let mut input = SoldierInput {
        forward: axis(KeyCode::KeyW, KeyCode::KeyS),
        strafe: axis(KeyCode::KeyD, KeyCode::KeyA),
        walk: keys.pressed(KeyCode::AltLeft),
        stance: walk.stance,
        ..default()
    };

    if autofire.0 {
        // Scripted tests: no player input reaches the soldier (the window may have focus).
        input = SoldierInput { stance: walk.stance, ..default() };
        walk.jump_latched = false;
        walk.reload_latched = false;
    }
    let ticks = walk.clock.advance(f64::from(time.delta_secs()));
    for _ in 0..ticks {
        input.jump = std::mem::take(&mut walk.jump_latched);
        walk.prev_eye = walk.soldier.eye();
        walk.soldier.tick(&input, &walk.world);
        let reload = std::mem::take(&mut walk.reload_latched);
        let (eye, view) = (walk.soldier.eye(), walk.soldier.view_rotation());
        combat.tick(fire, reload, eye, view, &mut walk.world);
    }
    // The tick may have refused a stance change (no head room): keep the toggle in sync.
    walk.stance = walk.soldier.stance;

    if let Ok(mut t) = cams.single_mut() {
        t.translation = walk.prev_eye.lerp(walk.soldier.eye(), walk.clock.alpha());
        t.rotation = walk.soldier.view_rotation();
    }
}
