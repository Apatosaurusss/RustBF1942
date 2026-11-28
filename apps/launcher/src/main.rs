//! `respawn`: run Battlefield 1942 levels from your own install.
//!
//! ```text
//! respawn map <level> [options]     fly around a level
//! respawn levels                    list the levels in the install
//! respawn info <level>              load a level and print statistics (no window)
//! ```

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use bevy::camera_controller::free_camera::{FreeCamera, FreeCameraPlugin};
use bevy::prelude::*;
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use bevy::window::{PresentMode, WindowResolution};
use respawn::{log, Vfs};
use respawn_level::{Install, LoadOptions, LoadedLevel};
use respawn_render::{prepare, sky_far, LevelPlugin, Prepared};
use respawn_sim::collision::CollisionWorld;

mod combat;
mod effects;
mod drive;
mod soldiers;
mod walk;
use combat::{ArmoredObject, Combat, LOADOUT};
use respawn_sim::health::{Armor, SoldierTarget};
use respawn_sim::materials::MaterialTable;
use respawn_sim::weapons::WeaponDef;
use walk::{Walk, WalkPlugin};

const USAGE: &str = "usage:
  respawn map <level> [options]   fly around a level (e.g. marshall_island)
  respawn levels [options]        list the levels in the install
  respawn info <level> [options]  load a level and print statistics, no window

options:
  --game <dir>          BF1942 install or folder of .rfa archives
                        (default: $RESPAWN_GAME, .env, registry, usual paths, ./gamedata)
  --mod <name>          mod to load, repeatable, first wins (default: bf1942)
  --mode <mode>         conquest | ctf | tdm | coop (default: conquest)
  --no-vehicles         don't place the vehicles spawners create
  --walk                start on foot instead of the free camera (F toggles)
  --camera x/y/z        start position in Refractor coordinates (x east, y up, z north)
  --look yaw/pitch      start direction in degrees (yaw 0 = north, 90 = east; pitch up)
  --size WxH            window size (default 1600x900)
  --screenshot <png>    save a screenshot after loading, then exit
  --frames <n>          frames to wait before the screenshot (default 90)
  --verbose             debug logging

controls: F toggles flying and walking, F1 hides the HUD
  flying:  WASD move, E/Q up/down, Shift fast, scroll wheel speed,
           hold right mouse (or toggle with M) to look
  walking: WASD move, mouse look (Esc frees the cursor, click locks it), Space jump,
           C crouch, Z prone, hold Left Alt to walk slowly, E get into a vehicle
  driving: W/S throttle, A/D steer, mouse turns the camera, E get out";

#[derive(Default)]
struct Args {
    command: String,
    level: String,
    game: Option<PathBuf>,
    mods: Vec<String>,
    mode: String,
    vehicles: bool,
    walk: bool,
    autofire: bool,
    drive: Option<(f32, f32)>,
    weapon: Option<String>,
    camera: Option<Vec3>,
    look: Option<(f32, f32)>,
    size: (u32, u32),
    screenshot: Option<PathBuf>,
    frames: u32,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args { mode: "conquest".into(), vehicles: true, size: (1600, 900), frames: 90, ..Default::default() };
    let mut it = std::env::args().skip(1);
    let mut positional = Vec::new();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--game" => a.game = Some(PathBuf::from(value("--game")?)),
            "--mod" => a.mods.push(value("--mod")?),
            "--mode" => a.mode = value("--mode")?,
            "--no-vehicles" => a.vehicles = false,
            "--walk" => a.walk = true,
            // Testing aid: hold the trigger while walking (for scripted screenshots).
            "--autofire" => a.autofire = true,
            // Testing aid: get into the nearest vehicle and hold throttle/steer (e.g. 1/0).
            "--drive" => {
                let v = value("--drive")?;
                let mut parts = v.split('/').map(|s| s.parse::<f32>());
                match (parts.next(), parts.next()) {
                    (Some(Ok(t)), s) => a.drive = Some((t, s.and_then(Result::ok).unwrap_or(0.0))),
                    _ => return Err(format!("bad --drive {v}")),
                }
                a.walk = true;
            }
            // Testing aid: start with this weapon in hand (e.g. Bazooka).
            "--weapon" => a.weapon = Some(value("--weapon")?),
            "--camera" => {
                let v = value("--camera")?;
                let p = respawn::world::parse_vec3(&v).ok_or(format!("bad --camera {v}"))?;
                a.camera = Some(respawn_level::coords::position(p));
            }
            "--look" => {
                let v = value("--look")?;
                let mut parts = v.split('/').map(|s| s.parse::<f32>());
                match (parts.next(), parts.next()) {
                    (Some(Ok(y)), Some(Ok(p))) => a.look = Some((y, p)),
                    (Some(Ok(y)), None) => a.look = Some((y, 0.0)),
                    _ => return Err(format!("bad --look {v}")),
                }
            }
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once('x').ok_or(format!("bad --size {v}"))?;
                a.size = (w.parse().map_err(|_| "bad --size")?, h.parse().map_err(|_| "bad --size")?);
            }
            "--screenshot" => a.screenshot = Some(PathBuf::from(value("--screenshot")?)),
            "--frames" => a.frames = value("--frames")?.parse().map_err(|_| "bad --frames")?,
            "--verbose" => log::set_level(log::Level::Debug),
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => positional.push(arg),
        }
    }
    if a.mods.is_empty() {
        a.mods.push("bf1942".into());
    }
    a.command = positional.first().cloned().unwrap_or_default();
    a.level = positional.get(1).cloned().unwrap_or_default();
    match a.command.as_str() {
        "levels" => Ok(a),
        "map" | "info" if !a.level.is_empty() => Ok(a),
        "map" | "info" => Err(format!("{} needs a level name", a.command)),
        "" => Err(String::new()),
        c => Err(format!("unknown command {c}")),
    }
}

fn main() -> ExitCode {
    // Library info logs are noise here (and `levels` output is meant for pipes); --verbose restores them.
    log::set_level(log::Level::Warn);
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("error: {e}\n");
            }
            println!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let install = match Install::discover(args.game.as_deref()) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    // One --mod expands to its own mod path stack (XPack2 -> xpack2, bf1942), like the game.
    let mut args = args;
    if args.mods.len() == 1 {
        args.mods = install.mod_paths(&args.mods[0]);
    }

    if args.command == "levels" {
        for l in install.levels(&args.mods) {
            println!("{l}");
        }
        return ExitCode::SUCCESS;
    }

    // ---- Load
    let t0 = Instant::now();
    let mut vfs = Vfs::new();
    let report = install.mount(&mut vfs, &args.mods, Some(&args.level));
    for f in &report.failed {
        eprintln!("warning: cannot open {}", f.display());
    }
    let vfs = Rc::new(RefCell::new(vfs));
    let opt = LoadOptions { mode: args.mode.clone(), spawn_vehicles: args.vehicles };
    let mut level = match LoadedLevel::load(vfs.clone(), &args.level, &opt) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: {e}\n(try `respawn levels` for the list)");
            return ExitCode::from(1);
        }
    };
    let before: std::collections::HashMap<u32, f32> = level.instances.iter().map(|i| (i.placement, i.transform.translation.y)).collect();
    let settled = level.settle_vehicles(&vfs.borrow());
    // How far each vehicle was lifted, so the driving sim starts where it is drawn.
    let lifts: std::collections::HashMap<u32, f32> = level
        .instances
        .iter()
        .filter_map(|i| before.get(&i.placement).map(|b| (i.placement, i.transform.translation.y - b)))
        .filter(|(_, d)| d.abs() > 1e-4)
        .collect();
    // Soldier, kit and hand weapon models are prepared with the level (shared textures,
    // the level's lighting); they take no part in collision.
    let level_instances = level.instances.len();
    let mut soldier_models = soldiers::SoldierLibrary::load(&mut level, &vfs.borrow(), &LOADOUT);
    let prepared = prepare(&vfs.borrow(), &level);
    soldier_models.take_meshes(&prepared);
    level.instances.truncate(level_instances);
    let t_col = Instant::now();
    let collision = CollisionWorld::build(&vfs.borrow(), level.terrain.take(), &level.instances);
    let (weapons, armored, soldier_targets) = {
        let objects = level.templates["objecttemplate"].borrow();
        let weapons: Vec<WeaponDef> = LOADOUT.iter().filter_map(|w| WeaponDef::from_templates(&objects, w)).collect();
        // Placed objects whose root template has armour (vehicles, destructible objects).
        let mut armored: std::collections::HashMap<u32, (ArmoredObject, u32)> = std::collections::HashMap::new();
        for inst in &level.instances {
            let Some(t) = objects.get(&inst.root) else { continue };
            let Some(armor) = Armor::from_template(t) else { continue };
            let e = armored.entry(inst.placement).or_insert_with(|| {
                (ArmoredObject { name: t.name.clone(), armor, position: Vec3::ZERO }, 0)
            });
            e.0.position += Vec3::from(inst.transform.translation);
            e.1 += 1;
        }
        let armored: std::collections::HashMap<u32, ArmoredObject> = armored
            .into_iter()
            .map(|(p, (mut o, n))| {
                o.position /= n.max(1) as f32;
                (p, o)
            })
            .collect();
        // Soldier targets at the game mode's soldier spawn points.
        let soldiers: Vec<SoldierTarget> = level
            .placed
            .iter()
            .filter(|o| objects.get(&o.template_name).is_some_and(|t| t.kind.eq_ignore_ascii_case("spawnpoint")))
            .map(|o| {
                let p = respawn_level::coords::position(o.position);
                let ground = collision.ground_below(p.x, p.z, p.y + 3.0).unwrap_or(p.y);
                SoldierTarget::new(Vec3::new(p.x, ground, p.z), o.rotation.x.to_radians(), soldiers::spawn_team(&objects, &o.template_name, o.team))
            })
            // Spawn points come in pairs (one per team) at the same spot: keep one.
            .fold(Vec::<SoldierTarget>::new(), |mut acc, s| {
                if !acc.iter().any(|o| o.position.distance(s.position) < 2.0) {
                    acc.push(s);
                }
                acc
            })
            .into_iter()
            .take(64)
            .collect();
        (weapons, armored, soldiers)
    };
    // The retail settings script `run`s a few damage files the game never shipped; the
    // game skips them too, so keep those warnings out of the launcher's output.
    let level_before = if log::enabled(log::Level::Debug) { log::Level::Debug } else { log::Level::Warn };
    log::set_level(log::Level::Error);
    let materials = MaterialTable::load(vfs.clone());
    log::set_level(level_before);
    let s = &level.stats;
    let p = &prepared.stats;
    println!(
        "{} ({}): {} archives, {} placed objects -> {} mesh instances ({} unique meshes), {} textures, {} materials; loaded in {:.2}s ({:.2}s preparing)",
        level.name,
        level.mode,
        report.archives.len(),
        s.placed_objects,
        prepared.objects.len(),
        s.unique_meshes,
        p.textures,
        p.materials,
        t0.elapsed().as_secs_f32(),
        p.seconds
    );
    if !s.skipped_geometry.is_empty() {
        println!("  not drawn yet: {:?}", s.skipped_geometry);
    }
    for (what, map) in [("missing templates", &s.missing_templates), ("missing meshes", &s.missing_meshes)] {
        if !map.is_empty() {
            println!("  {what}: {}", map.keys().take(12).cloned().collect::<Vec<_>>().join(", "));
        }
    }
    println!("  vertex-lit objects {} ({} in baked shadow)", p.shaded.0, p.shaded.1);
    if !p.missing_textures.is_empty() {
        println!("  missing textures ({}): {}", p.missing_textures.len(), p.missing_textures.keys().take(12).cloned().collect::<Vec<_>>().join(", "));
    }
    if !p.bad_meshes.is_empty() {
        println!("  meshes that failed to parse: {:?}", p.bad_meshes);
    }
    println!(
        "  collision: {} triangles from static objects, built in {:.2}s; {settled} vehicles rested on the terrain",
        collision.tris.len(),
        t_col.elapsed().as_secs_f32()
    );
    println!(
        "  combat: {} materials, {} damage cells, {} armoured objects, {} soldier targets, weapons {}",
        materials.materials.len(),
        materials.cells.len(),
        armored.len(),
        soldier_targets.len(),
        weapons.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", ")
    );
    if args.command == "info" {
        if log::enabled(log::Level::Debug) {
            // Refractor coordinates (z north), for --camera.
            let mut list: Vec<(&u32, &ArmoredObject)> = armored.iter().collect();
            list.sort_by_key(|(p, _)| **p);
            for (p, o) in list {
                println!("  armour #{p} {} {:.0} HP at {:.0}/{:.0}/{:.0}", o.name, o.armor.hit_points, o.position.x, o.position.y, -o.position.z);
            }
            for s in &soldier_targets {
                println!("  soldier team {} at {:.0}/{:.0}/{:.0}", s.team, s.position.x, s.position.y, -s.position.z);
            }
        }
        if std::env::var_os("RESPAWN_LIST_PROPS").is_some() {
            // Vertex-lit static props (no lightmap, not trees, not vehicles), Refractor
            // coordinates, with their radius, for lighting checks.
            let s = prepared.settings.sun_direction;
            println!("sun {:.3} {:.3}", s.x, -s.z);
            for o in &prepared.objects {
                if o.dynamic || o.lightmap.is_some() || o.parts.iter().any(|&(_, m)| prepared.materials[m].flat_light) {
                    continue;
                }
                let mut r = 0.0f32;
                for &(m, _) in &o.parts {
                    if let Some(bevy::mesh::VertexAttributeValues::Float32x3(v)) =
                        prepared.meshes[m].attribute(bevy::mesh::Mesh::ATTRIBUTE_POSITION)
                    {
                        for q in v {
                            r = r.max(Vec3::from(*q).length());
                        }
                    }
                }
                let t = o.transform.translation;
                println!("prop {} {:.1} {:.1} {:.1} {:.1} {:.2}", o.name.replace(' ', "_"), t.x, t.y, -t.z, r, o.sun);
            }
            for s in &soldier_targets {
                println!("spawn {:.1} {:.1} {:.1}", s.position.x, s.position.y, -s.position.z);
            }
        }
        return ExitCode::SUCCESS;
    }
    let effects = effects::prepare(&vfs.borrow(), &level);
    let mut garage = drive::Garage::build(&vfs.borrow(), &level, &collision, &lifts);
    garage.autopilot = args.drive.map(|(throttle, steer)| respawn_sim::vehicle::VehicleInput { throttle, steer });
    println!("  driving: {} drivable vehicles", garage.vehicles.len());
    drop(level);

    let mut combat = Combat::new(materials, weapons, armored, soldier_targets);
    if let Some(w) = &args.weapon {
        if let Some(i) = combat.weapons.iter().position(|f| f.def.name.eq_ignore_ascii_case(w)) {
            combat.select(i);
        }
    }
    run_viewer(args, prepared, collision, combat, effects, garage, soldier_models)
}

#[derive(Resource)]
struct Launch {
    camera: Option<Vec3>,
    look: Option<(f32, f32)>,
    screenshot: Option<PathBuf>,
    frames: u32,
}

fn run_viewer(
    args: Args,
    prepared: Prepared,
    collision: CollisionWorld,
    combat: Combat,
    effects: respawn_render::PreparedEffects,
    garage: drive::Garage,
    soldier_models: soldiers::SoldierLibrary,
) -> ExitCode {
    let title = format!("Respawn: {}", prepared.name);
    let exit = App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title,
                resolution: WindowResolution::new(args.size.0, args.size.1),
                present_mode: PresentMode::AutoNoVsync,
                ..default()
            }),
            ..default()
        }))
        .add_plugins((FreeCameraPlugin, LevelPlugin, WalkPlugin { start_walking: args.walk, autofire: args.autofire }))
        .insert_resource(Walk::new(collision))
        .insert_resource(garage)
        .add_plugins(drive::DrivePlugin)
        .insert_resource(combat)
        .insert_resource(effects)
        .add_plugins(effects::CombatEffectsPlugin)
        .insert_resource(soldier_models)
        .add_plugins(soldiers::SoldierPlugin)
        .insert_resource(prepared)
        .insert_resource(Launch { camera: args.camera, look: args.look, screenshot: args.screenshot, frames: args.frames })
        .add_systems(Startup, (spawn_camera, spawn_hud))
        .add_systems(Update, (update_hud, toggle_hud, auto_screenshot))
        .run();
    if exit.is_success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Compass yaw (0 = north, 90 = east) and pitch (up positive) as a camera rotation.
fn look_rotation(yaw: f32, pitch: f32) -> Quat {
    Quat::from_rotation_y(-yaw.to_radians()) * Quat::from_rotation_x(pitch.to_radians())
}

fn spawn_camera(mut commands: Commands, prepared: Res<Prepared>, launch: Res<Launch>) {
    let start = launch.camera.unwrap_or(prepared.start);
    let rotation = match launch.look {
        Some((y, p)) => look_rotation(y, p),
        None => {
            // Face the middle of the map, slightly down.
            let c = prepared.world_size / 2.0;
            let to = Vec3::new(c, start.y - 40.0, -c) - start;
            Transform::from_translation(start).looking_to(if to.length() > 1.0 { to } else { Vec3::NEG_Z }, Vec3::Y).rotation
        }
    };
    let s = &prepared.settings;
    // Preserve the vertical coverage of an 80-degree horizontal view at 4:3.
    let fov = 2.0 * (40.0_f32.to_radians().tan() * 0.75).atan();
    commands.spawn((
        Camera3d::default(),
        // Direct draws avoid costly indirect instance preparation in this viewer.
        bevy::render::view::NoIndirectDrawing,
        Msaa::Off,
        // Keep the near plane in front of the camera-mounted arms and weapon.
        Projection::Perspective(PerspectiveProjection { fov, near: 0.05, far: sky_far(&prepared), ..default() }),
        Transform { translation: start, rotation, ..default() },
        DistanceFog {
            color: Color::srgb(s.fog_color[0], s.fog_color[1], s.fog_color[2]),
            // Fog thickens from close in and is total at the view distance, like the original.
            falloff: FogFalloff::Linear { start: s.view_distance * 0.1, end: s.view_distance },
            ..default()
        },
        FreeCamera { walk_speed: 25.0, run_speed: 120.0, friction: 20.0, sensitivity: 0.2, ..default() },
    ));
}

#[derive(Component)]
struct Hud;

fn spawn_hud(mut commands: Commands) {
    commands.spawn((
        Text::new(""),
        TextFont { font_size: bevy::text::FontSize::Px(15.0), ..default() },
        TextColor(Color::WHITE),
        Node { position_type: PositionType::Absolute, top: px(10), left: px(12), ..default() },
        Hud,
    ));
}

fn update_hud(
    time: Res<Time<Real>>,
    prepared: Res<Prepared>,
    walk: Res<Walk>,
    combat: Res<Combat>,
    garage: Res<drive::Garage>,
    cam: Query<&Transform, With<Camera3d>>,
    mut hud: Query<&mut Text, With<Hud>>,
    mut frame_time: Local<f32>,
) {
    let dt = time.delta_secs().max(1e-4);
    *frame_time = if *frame_time == 0.0 { dt } else { *frame_time * 0.95 + 0.05 * dt };
    let (Ok(t), Ok(mut text)) = (cam.single(), hud.single_mut()) else { return };
    let p = t.translation;
    let fwd = t.forward();
    let yaw = fwd.x.atan2(-fwd.z).to_degrees().rem_euclid(360.0);
    let mode = if let Some(line) = drive::hud_line(&garage) {
        line
    } else if walk.walking {
        let s = &walk.soldier;
        let speed = Vec3::new(s.velocity.x, 0.0, s.velocity.z).length();
        format!(
            "on foot: {:?}{}{}, {speed:.1} m/s\nWASD move, mouse look, Space jump, C crouch, Z prone, Alt walk, \
             LMB fire, R reload, 1-5 weapon, F fly, F1 hide\n{}",
            s.stance,
            if s.on_ground { "" } else { ", airborne" },
            if s.swimming { ", swimming" } else { "" },
            combat.hud_line(),
        )
    } else {
        "flying\nWASD move, E/Q up/down, Shift fast, scroll speed, hold right mouse (or M) to look, F walk, F1 hide".to_string()
    };
    text.set_if_neq(Text::new(format!(
        "Respawn | {} | {:.0} fps\npos {:.0}/{:.0}/{:.0}  heading {:.0}  {mode}",
        prepared.name, frame_time.recip(), p.x, p.y, -p.z, yaw
    )));
}

fn toggle_hud(keys: Res<ButtonInput<KeyCode>>, mut hud: Query<&mut Visibility, With<Hud>>) {
    if keys.just_pressed(KeyCode::F1) {
        for mut v in &mut hud {
            *v = match *v {
                Visibility::Hidden => Visibility::Visible,
                _ => Visibility::Hidden,
            };
        }
    }
}

/// `--screenshot`: wait for pipelines and textures, capture, give the file a moment to save, exit.
fn auto_screenshot(mut commands: Commands, launch: Res<Launch>, mut frame: Local<u32>) {
    let Some(path) = &launch.screenshot else { return };
    *frame += 1;
    if *frame == launch.frames {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path.clone()));
    }
    if *frame == launch.frames + 30 {
        commands.write_message(AppExit::Success);
    }
}
