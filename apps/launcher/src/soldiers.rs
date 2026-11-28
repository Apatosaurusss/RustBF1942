//! Soldiers drawn with BF1942's skinned models and skeletal animations: the soldier
//! targets (third person, one soldier template per team, kit helmet and weapon) and the
//! walking player's arms and weapon (first person).
//!
//! Before the app starts, [`SoldierLibrary::load`] reads the level's team setup
//! (`game.setTeamSkin`, `game.setKit` in `init.con`), the soldier, kit and hand weapon
//! templates, skeletons, skins and animations, and adds every part mesh to the level as
//! an instance named [`PART_PREFIX`]`<key>` so the renderer prepares it with the level's
//! textures. At startup those prepared parts are hidden and copied into each soldier;
//! skinned parts get their own mesh, deformed on the CPU every frame.
//!
//! Animation follows the original's split: a lower-body cycle (legs, pelvis, root) and an
//! upper-body cycle for the weapon in hand, picked by stance and speed. Speeds are the
//! `AnimationStateMachine.addAnimation` values from `animations/AnimationStates*.con`.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::camera::primitives::{Frustum, Sphere};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::NotShadowCaster;
use bevy::math::Affine3A;
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use respawn::model::baf::Animation;
use respawn::model::skin::{Skeleton, Skin};
use respawn::script::{ObjectTemplate, TemplateRegistry};
use respawn::Vfs;
use respawn_level::LoadedLevel;
use respawn_render::skinned::{attached_transform, Clip, Pose, Rig, SkinnedPart, FROM_SKELETON};
use respawn_render::{HeldWeapon, ShadowTinted, VertexLighting, VertexLitMaterial};
use respawn_sim::health::SoldierTarget;
use respawn_sim::soldier::Stance;

use crate::combat::{Combat, SoldierModel};
use crate::walk::Walk;

/// Level instances named with this prefix are soldier and weapon parts (see the module doc).
pub const PART_PREFIX: &str = "@soldier:";

/// Third-person animations are skipped beyond this distance (the pose freezes).
const ANIMATE_DISTANCE: f32 = 250.0;
/// Seconds to cross-fade between animation states (`setMorphFactor` is not decoded).
const BLEND_TIME: f32 = 0.2;
/// Seconds to blend the arms and weapon into and out of a reload.
const RELOAD_BLEND_TIME: f32 = 0.12;

/// Where the weapon's main bone (its grip) sits in camera space (x right, y up, -z
/// forward) in the idle pose, its barrel along the view [Respawn's choice: the game's
/// placement from `center1pHands` and the camera bones is not decoded].
const GRIP_1P: Vec3 = Vec3::new(0.13, -0.25, -0.32);
/// The view model's root without a weapon: `center1pHands` (Refractor axes) below the eye.
const DEFAULT_1P_ROOT: Vec3 = Vec3::new(-0.12, -1.56, -0.1);

/// Lower- and upper-body cycles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Loco {
    Stand,
    Walk,
    Run,
    RunBack,
    Crouch,
    CrouchMove,
    Prone,
    ProneMove,
}

const LOCOS: [Loco; 8] =
    [Loco::Stand, Loco::Walk, Loco::Run, Loco::RunBack, Loco::Crouch, Loco::CrouchMove, Loco::Prone, Loco::ProneMove];

impl Loco {
    /// (lower-body file, upper-body file pattern with `{w}` for the weapon folder, speed).
    fn files(self) -> (&'static str, &'static str, f32) {
        match self {
            Loco::Stand => ("standwalkrun/lowerbody/3pstandlower", "standwalkrun/3p/{w}/3pstandaimupper{w}", 0.8),
            Loco::Walk => ("standwalkrun/lowerbody/3pwalklower", "standwalkrun/3p/{w}/3pwalkupper{w}", 0.7),
            Loco::Run => ("standwalkrun/lowerbody/3prunlower", "standwalkrun/3p/{w}/3prunupper{w}", 1.6),
            Loco::RunBack => ("standwalkrun/lowerbody/3prunbacklower", "standwalkrun/3p/{w}/3prunbackupper{w}", -1.6),
            Loco::Crouch => ("crouch/lowerbody/3pcrouchbreathlower", "crouch/3p/{w}/3pcrouchbreathupper{w}", 1.0),
            Loco::CrouchMove => ("crouch/lowerbody/3pcrouchforwardlower", "crouch/3p/{w}/3pcrouchforwardupper{w}", 1.0),
            Loco::Prone => ("lie/lowerbody/3pliebreathlower", "lie/3p/{w}/3pliebreathupper{w}", 1.0),
            Loco::ProneMove => ("lie/lowerbody/3plieforwardlower", "lie/3p/{w}/3plieforwardupper{w}", 1.0),
        }
    }

    /// The cycle for a stance and a ground velocity (`forward` along the facing).
    pub fn of(stance: Stance, speed: f32, forward: f32) -> Loco {
        let moving = speed > 0.3;
        match stance {
            Stance::Prone if moving => Loco::ProneMove,
            Stance::Prone => Loco::Prone,
            Stance::Crouching if moving => Loco::CrouchMove,
            Stance::Crouching => Loco::Crouch,
            Stance::Standing if !moving => Loco::Stand,
            Stance::Standing if forward < -0.3 => Loco::RunBack,
            Stance::Standing if speed < 3.0 => Loco::Walk,
            Stance::Standing => Loco::Run,
        }
    }

    fn parse(s: &str) -> Option<Loco> {
        Some(match s {
            "stand" => Loco::Stand,
            "walk" => Loco::Walk,
            "run" => Loco::Run,
            "runback" => Loco::RunBack,
            "crouch" => Loco::Crouch,
            "crouchwalk" => Loco::CrouchMove,
            "prone" => Loco::Prone,
            "crawl" => Loco::ProneMove,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
enum PartSrc {
    /// Skinned to the soldier skeleton.
    Skinned(Arc<Skin>),
    /// Rigid, on a bone (kit parts: helmet on "A", packs).
    Bone(String),
}

#[derive(Clone, Debug)]
struct PartDef {
    key: String,
    src: PartSrc,
}

/// A soldier template (e.g. USSoldier): skeleton and part meshes.
struct Kind {
    name: String,
    rig: Rig,
    third: Vec<PartDef>,
    first: Vec<PartDef>,
}

/// A kit (e.g. Us_Assault): rigid parts and the weapon the target holds.
#[derive(Clone, Debug, Default)]
struct Kit {
    parts: Vec<PartDef>,
    weapon: Option<String>,
}

/// A hand weapon's skeleton (root = the hand) and parts on its bones.
struct WeaponModel {
    rig: Rig,
    parts: Vec<(String, usize)>,
    /// Folder under `animations/.../3p/` and `.../1p/`.
    third: String,
    first: String,
    /// The weapon's own animations (bolt, magazine), on its rig.
    own_reload: Option<Clip>,
    own_fire: Option<Clip>,
}

/// Lower and upper cycles for one soldier kind and weapon folder, with speeds.
struct LocoClips {
    clips: HashMap<Loco, (Option<Clip>, Option<Clip>, f32)>,
}

/// First-person clips for one soldier kind and weapon.
#[derive(Default)]
struct FirstClips {
    idle: Option<Clip>,
    run: Option<Clip>,
    lie: Option<Clip>,
    crawl: Option<Clip>,
    fire: Option<Clip>,
    reload: Option<Clip>,
    prone_fire: Option<Clip>,
    prone_reload: Option<Clip>,
}

#[derive(Resource)]
pub struct SoldierLibrary {
    kinds: Vec<Kind>,
    /// Team -> (kind, kits by index).
    teams: HashMap<i32, (usize, Vec<Kit>)>,
    weapons: HashMap<String, WeaponModel>,
    loco: HashMap<(usize, String), LocoClips>,
    first: HashMap<(usize, String), FirstClips>,
    /// The kind whose arms the player sees.
    player_kind: Option<usize>,
    /// Main-world copies of the prepared part meshes, by part key ([`Self::take_meshes`]).
    meshes: HashMap<String, Vec<Mesh>>,
    /// `renderer.animatedMeshAmbientColor` / `animatedMeshDiffuseFactor`.
    ambient: Option<f32>,
    diffuse_factor: Option<f32>,
    /// `RESPAWN_TARGET_ANIM`: force the targets' cycle (testing aid; "cycle" gives each
    /// target a different one).
    override_anim: Option<String>,
}

/// Lower-cased `addTemplate` children with the properties that follow each, in order.
fn children_with(t: &ObjectTemplate, prop: &str) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for p in &t.properties {
        if p.name == "addtemplate" {
            if let Some(a) = p.args.first() {
                out.push((a.to_ascii_lowercase(), None));
            }
        } else if p.name == prop {
            if let (Some(last), Some(a)) = (out.last_mut(), p.args.first()) {
                last.1 = Some(a.clone());
            }
        }
    }
    out
}

fn arg<'a>(t: &'a ObjectTemplate, prop: &str) -> Option<&'a str> {
    t.find(prop).and_then(|p| p.args.first()).map(String::as_str)
}

/// `game.setTeamSkin <team> <soldier>`, `game.setKit <team> <i> <kit>`, and the animated
/// mesh light from a level's `init.con`.
struct TeamSetup {
    skins: HashMap<i32, String>,
    kits: HashMap<i32, Vec<(usize, String)>>,
    ambient: Option<f32>,
    diffuse_factor: Option<f32>,
}

fn team_setup(text: &str) -> TeamSetup {
    let mut s = TeamSetup { skins: HashMap::new(), kits: HashMap::new(), ambient: None, diffuse_factor: None };
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        let Some(cmd) = w.first().map(|c| c.to_ascii_lowercase()) else { continue };
        match (cmd.as_str(), &w[1..]) {
            ("game.setteamskin", [team, soldier, ..]) => {
                if let Ok(t) = team.parse() {
                    s.skins.insert(t, soldier.to_string());
                }
            }
            ("game.setkit", [team, i, kit, ..]) => {
                if let (Ok(t), Ok(i)) = (team.parse(), i.parse()) {
                    s.kits.entry(t).or_default().push((i, kit.to_string()));
                }
            }
            ("renderer.animatedmeshambientcolor", [v, ..]) => {
                s.ambient = v.split('/').next().and_then(|v| v.parse().ok());
            }
            ("renderer.animatedmeshdiffusefactor", [v, ..]) => s.diffuse_factor = v.parse().ok(),
            _ => {}
        }
    }
    s
}

fn load_anim(vfs: &Vfs, cache: &mut HashMap<String, Option<Animation>>, path: &str) -> Option<Animation> {
    cache
        .entry(path.to_string())
        .or_insert_with(|| {
            let a = Animation::load(vfs, path);
            if let Err(e) = &a {
                if vfs.exists(path) {
                    respawn::log_warn!("{path}: {e}");
                }
            }
            a.ok()
        })
        .clone()
}

impl SoldierLibrary {
    /// Read the soldier setup and add every part mesh to `level` (see the module doc).
    /// `loadout` are the player's weapons (their first-person models).
    pub fn load(level: &mut LoadedLevel, vfs: &Vfs, loadout: &[&str]) -> SoldierLibrary {
        let setup = team_setup(&vfs.read_text(&format!("{}/init.con", level.dir)).unwrap_or_default());
        let mut lib = SoldierLibrary {
            kinds: Vec::new(),
            teams: HashMap::new(),
            weapons: HashMap::new(),
            loco: HashMap::new(),
            first: HashMap::new(),
            player_kind: None,
            meshes: HashMap::new(),
            ambient: setup.ambient,
            diffuse_factor: setup.diffuse_factor,
            override_anim: std::env::var("RESPAWN_TARGET_ANIM").ok().map(|s| s.to_ascii_lowercase()),
        };
        let Some(objects) = level.templates.get("objecttemplate").cloned() else { return lib };
        let Some(geoms) = level.templates.get("geometrytemplate").cloned() else { return lib };
        let (objects, geoms) = (objects.borrow(), geoms.borrow());
        let mut added: Vec<respawn_level::MeshInstance> = Vec::new();
        let mut keys: HashMap<String, bool> = HashMap::new();
        // Prepare a template's own geometry (not its children) under `key`.
        let mut add = |level: &LoadedLevel, template: &str, key: &str, first_only: bool| -> bool {
            if let Some(&ok) = keys.get(key) {
                return ok;
            }
            let mut meshes = level.template_meshes(vfs, template);
            if first_only {
                meshes.truncate(1);
            }
            let ok = !meshes.is_empty();
            for mut m in meshes {
                m.object = format!("{PART_PREFIX}{key}");
                added.push(m);
            }
            keys.insert(key.to_string(), ok);
            ok
        };

        let mut teams: Vec<(i32, String)> = setup.skins.iter().map(|(t, s)| (*t, s.clone())).collect();
        if teams.is_empty() {
            teams = vec![(1, "GermanSoldier".into()), (2, "USSoldier".into())];
        }
        teams.sort();
        let mut anims: HashMap<String, Option<Animation>> = HashMap::new();
        let mut kit_weapons: Vec<String> = loadout.iter().map(|w| w.to_ascii_lowercase()).collect();
        for (team, soldier) in &teams {
            let kind = match lib.kinds.iter().position(|k| k.name.eq_ignore_ascii_case(soldier)) {
                Some(k) => k,
                None => match load_kind(level, vfs, &objects, &geoms, soldier, &mut add) {
                    Some(k) => {
                        lib.kinds.push(k);
                        lib.kinds.len() - 1
                    }
                    None => {
                        respawn::log_warn!("soldier template {soldier}: no model");
                        continue;
                    }
                },
            };
            let mut kits: Vec<(usize, String)> = setup.kits.get(team).cloned().unwrap_or_default();
            kits.sort();
            let kits: Vec<Kit> = kits.iter().map(|(_, k)| load_kit(level, &objects, k, &mut add)).collect();
            for k in &kits {
                if let Some(w) = &k.weapon {
                    if !kit_weapons.contains(w) {
                        kit_weapons.push(w.clone());
                    }
                }
            }
            lib.teams.insert(*team, (kind, kits));
        }
        // The player's arms: the allied (team 2) soldier when there is one.
        lib.player_kind = lib.teams.get(&2).or_else(|| lib.teams.values().next()).map(|t| t.0);

        for w in &kit_weapons {
            if let Some(m) = load_weapon(level, vfs, &objects, w, &mut anims, &mut add) {
                lib.weapons.insert(w.clone(), m);
            }
        }
        // Clips per kind and weapon folder.
        let folders: Vec<(String, String)> = lib.weapons.values().map(|w| (w.third.clone(), w.first.clone())).collect();
        for (ki, kind) in lib.kinds.iter().enumerate() {
            for (third, first) in &folders {
                lib.loco.entry((ki, third.clone())).or_insert_with(|| {
                    let mut clips = HashMap::new();
                    for l in LOCOS {
                        let (lower, upper, speed) = l.files();
                        let lp = format!("animations/{lower}.baf");
                        let up = format!("animations/{}.baf", upper.replace("{w}", third));
                        let lower = load_anim(vfs, &mut anims, &lp).map(|a| Clip::new(a, &kind.rig));
                        let upper = load_anim(vfs, &mut anims, &up).map(|a| Clip::new(a, &kind.rig));
                        clips.insert(l, (lower, upper, speed));
                    }
                    LocoClips { clips }
                });
                lib.first.entry((ki, first.clone())).or_insert_with(|| {
                    let mut clip = |p: String| load_anim(vfs, &mut anims, &p).map(|a| Clip::new(a, &kind.rig));
                    let w = first;
                    FirstClips {
                        idle: clip(format!("animations/standwalkrun/1p/{w}/1pstand{w}.baf"))
                            .or_else(|| clip(format!("animations/standwalkrun/1p/{w}/1pstandaim{w}.baf"))),
                        run: clip(format!("animations/standwalkrun/1p/{w}/1prun{w}.baf")),
                        lie: clip(format!("animations/standwalkrun/1p/{w}/1plieaim{w}.baf")),
                        crawl: clip(format!("animations/standwalkrun/1p/{w}/1pcrawl{w}.baf")),
                        fire: clip(format!("animations/weaponhandling/1p/{w}/1pfire{w}.baf")),
                        reload: clip(format!("animations/weaponhandling/1p/{w}/1preload{w}.baf")),
                        prone_fire: clip(format!("animations/weaponhandling/1p/{w}/1pliefire{w}.baf")),
                        prone_reload: clip(format!("animations/weaponhandling/1p/{w}/1pliereload{w}.baf")),
                    }
                });
            }
        }
        respawn::log_debug!(
            "soldiers: {} kinds, {} teams, {} weapons, {} part meshes",
            lib.kinds.len(),
            lib.teams.len(),
            lib.weapons.len(),
            added.len()
        );
        level.instances.extend(added);
        lib
    }
}

/// The team a soldier spawn point belongs to: its own team when set, else the team of
/// the control point whose `spawnGroupId` is the spawn point's `setGroup`, else its name
/// ("AxisSpawnPoint_beach1", "alliesSpawnPoint_1").
pub fn spawn_team(objects: &TemplateRegistry, template: &str, team: i32) -> i32 {
    if team != 0 {
        return team;
    }
    let lower = template.to_ascii_lowercase();
    if lower.contains("axis") {
        return 1;
    }
    if lower.contains("allie") {
        return 2;
    }
    let Some(group) = objects.get(template).and_then(|t| arg(t, "setgroup")).map(str::to_string) else { return 0 };
    objects
        .all()
        .values()
        .filter(|t| t.kind.eq_ignore_ascii_case("controlpoint"))
        .find(|t| arg(t, "spawngroupid") == Some(group.as_str()))
        .and_then(|t| arg(t, "team"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

impl SoldierLibrary {
    /// Keep copies of the prepared part meshes that stay readable in the main world:
    /// the renderer's own copies are uploaded and dropped from the CPU, and skinned parts
    /// are rewritten every frame.
    pub fn take_meshes(&mut self, prepared: &respawn_render::Prepared) {
        use bevy::asset::RenderAssetUsages;
        for o in &prepared.objects {
            let Some(key) = o.name.strip_prefix(PART_PREFIX) else { continue };
            let list = self.meshes.entry(key.to_string()).or_default();
            if !list.is_empty() {
                continue;
            }
            for &(m, _) in &o.parts {
                let mut mesh = prepared.meshes[m].clone();
                mesh.asset_usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
                list.push(mesh);
            }
        }
    }
}

fn load_kind(
    level: &LoadedLevel,
    vfs: &Vfs,
    objects: &TemplateRegistry,
    geoms: &TemplateRegistry,
    soldier: &str,
    add: &mut impl FnMut(&LoadedLevel, &str, &str, bool) -> bool,
) -> Option<Kind> {
    let t = objects.get(soldier)?;
    let skeleton = Skeleton::load(vfs, &respawn::path::normalize(arg(t, "createskeleton")?)).ok()?;
    let rig = Rig::new(&skeleton);
    let (mut third, mut first) = (Vec::new(), Vec::new());
    for (child, fp) in children_with(t, "setisfirstpersonpart") {
        let Some(c) = objects.get(&child) else { continue };
        // Close-up faces are bundles with their own face skeleton: the plain head is used.
        if !c.kind.eq_ignore_ascii_case("simpleobject") {
            continue;
        }
        let Some(g) = arg(c, "geometry").and_then(|g| geoms.get(g)) else { continue };
        let Some(skin) = arg(g, "setskin") else { continue };
        let mut path = respawn::path::normalize(skin);
        if !path.ends_with(".skn") {
            path.push_str(".skn");
        }
        let Ok(skin) = Skin::load(vfs, &path) else { continue };
        if !add(level, &child, &child, true) {
            continue;
        }
        let part = PartDef { key: child, src: PartSrc::Skinned(Arc::new(skin)) };
        if fp.as_deref() == Some("1") {
            first.push(part);
        } else {
            third.push(part);
        }
    }
    (!third.is_empty()).then(|| Kind { name: soldier.to_string(), rig, third, first })
}

fn load_kit(
    level: &LoadedLevel,
    objects: &TemplateRegistry,
    kit: &str,
    add: &mut impl FnMut(&LoadedLevel, &str, &str, bool) -> bool,
) -> Kit {
    let mut out = Kit::default();
    let Some(t) = objects.get(kit) else { return out };
    for c in &t.children {
        let Some(ct) = objects.get(c) else { continue };
        let kind = ct.kind.to_ascii_lowercase();
        if kind == "kitpart" {
            if let Some(bone) = arg(ct, "setbonename") {
                if add(level, c, c, true) {
                    out.parts.push(PartDef { key: c.clone(), src: PartSrc::Bone(bone.to_string()) });
                }
            }
        } else if kind == "handfirearms" && out.weapon.is_none() {
            out.weapon = Some(c.clone());
        }
    }
    out
}

/// Animation folder names for a weapon: (3p, 1p). K98s copy the No4's third-person
/// states (`copyState K98 ... No4` in SingleShotWeapons.inc); sniper variants use the
/// plain weapon's.
fn anim_folders(vfs: &Vfs, weapon: &str) -> (String, String) {
    let base = weapon.strip_suffix("sniper").unwrap_or(weapon).to_string();
    let has3 = |w: &str| vfs.exists(&format!("animations/standwalkrun/3p/{w}/3pstandaimupper{w}.baf"));
    let third = [base.as_str(), if base == "k98" { "no4" } else { "" }, "m1garand"]
        .into_iter()
        .find(|w| !w.is_empty() && has3(w))
        .unwrap_or("m1garand")
        .to_string();
    (third, base)
}

fn load_weapon(
    level: &LoadedLevel,
    vfs: &Vfs,
    objects: &TemplateRegistry,
    weapon: &str,
    anims: &mut HashMap<String, Option<Animation>>,
    add: &mut impl FnMut(&LoadedLevel, &str, &str, bool) -> bool,
) -> Option<WeaponModel> {
    let t = objects.get(weapon)?;
    let skeleton = Skeleton::load(vfs, &respawn::path::normalize(arg(t, "createskeleton")?)).ok()?;
    let rig = Rig::new(&skeleton);
    // The main geometry sits on the root's first child (BaseK98, Thompson, base...).
    let main_bone = rig.parents.iter().position(|p| *p == Some(0)).unwrap_or(0);
    let mut parts = Vec::new();
    let lod = t.children.iter().find(|c| objects.get(c).is_some_and(|ct| ct.kind.eq_ignore_ascii_case("lodobject")));
    let complex = lod.and_then(|l| objects.get(l)).and_then(|l| l.children.first().cloned());
    match complex.as_deref().and_then(|c| objects.get(c).map(|ct| (c, ct))) {
        Some((c, ct)) => {
            let key = format!("{weapon}:{c}");
            if add(level, c, &key, true) {
                parts.push((key, main_bone));
            }
            for (child, bone) in children_with(ct, "bindtoskeletonpart") {
                let bone = bone.and_then(|b| rig.index(&b)).unwrap_or(main_bone);
                let key = format!("{weapon}:{child}");
                if add(level, &child, &key, false) {
                    parts.push((key, bone));
                }
            }
        }
        None => {
            if add(level, weapon, weapon, true) {
                parts.push((weapon.to_string(), main_bone));
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    let (third, first) = anim_folders(vfs, weapon);
    let own = |anims: &mut HashMap<String, Option<Animation>>, what: &str| {
        load_anim(vfs, anims, &format!("animations/weapons/{first}/{first}{what}.baf")).map(|a| Clip::new(a, &rig))
    };
    let own_reload = own(anims, "reload");
    let own_fire = own(anims, "fire");
    Some(WeaponModel { rig, parts, third, first, own_reload, own_fire })
}

// ---------------------------------------------------------------- ECS

/// A prepared part mesh: its asset handles and bind vertices.
#[derive(Clone)]
struct SrcMesh {
    mesh: Handle<Mesh>,
    /// Index and key into [`SoldierLibrary::meshes`] (the main-world copy).
    copy: (usize, String),
    material: Option<Handle<VertexLitMaterial>>,
    rest: Arc<Vec<[f32; 3]>>,
    normals: Arc<Vec<[f32; 3]>>,
}

enum PartRef {
    Skinned { part: Arc<SkinnedPart>, mesh: Handle<Mesh>, rest: Arc<Vec<[f32; 3]>> },
    Bone(usize),
    Weapon { weapon: String, bone: usize },
}

/// An animated soldier model (third or first person).
#[derive(Component)]
pub struct SoldierRig {
    kind: usize,
    weapon: Option<String>,
    pose: Pose,
    weapon_pose: Pose,
    loco: Loco,
    time: f32,
    /// The previous cycle and its time, fading out.
    prev: Option<(Loco, f32)>,
    blend: f32,
    parts: Vec<(Entity, PartRef)>,
    /// Scratch buffers for deformed vertices.
    scratch: (Vec<[f32; 3]>, Vec<[f32; 3]>),
}

/// The first-person view model: arms and weapons, following the camera.
#[derive(Component)]
pub struct FirstPerson {
    kind: usize,
    pose: Pose,
    weapon_poses: HashMap<String, Pose>,
    /// Weapon in hand and the time of its current action clip.
    current: Option<String>,
    action: Option<(Action, f32)>,
    loco: Loco,
    cycle_time: f32,
    base_pose: Pose,
    transition_from: Vec<(Quat, Vec3)>,
    transition_time: f32,
    rounds: i32,
    /// Per weapon: camera space from the view model's root ([`first_person_alignment`]).
    align: HashMap<String, Affine3A>,
    parts: Vec<(Entity, PartRef)>,
    scratch: (Vec<[f32; 3]>, Vec<[f32; 3]>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Fire,
    Reload,
}

pub struct SoldierPlugin;

impl Plugin for SoldierPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, animate_targets.after(crate::combat::sync_targets));
        if std::env::var_os("RESPAWN_SHOW_ZONES").is_some() {
            app.add_systems(Update, draw_zones.after(animate_targets));
        }
        app
            .add_systems(PostUpdate, animate_first_person.before(TransformSystems::Propagate));
    }
}

/// Resolve the prepared part meshes (hiding the originals).
fn collect_sources(
    commands: &mut Commands,
    lib: &SoldierLibrary,
    named: &Query<(Entity, &Name, Option<&Children>)>,
    parts: &Query<(&Mesh3d, Option<&MeshMaterial3d<VertexLitMaterial>>)>,
) -> HashMap<String, Vec<SrcMesh>> {
    let mut out: HashMap<String, Vec<SrcMesh>> = HashMap::new();
    for (e, name, children) in named.iter() {
        let Some(key) = name.as_str().strip_prefix(PART_PREFIX) else { continue };
        commands.entity(e).insert(Visibility::Hidden);
        let Some(copies) = lib.meshes.get(key) else { continue };
        let list = out.entry(key.to_string()).or_default();
        if !list.is_empty() {
            continue;
        }
        // The scene spawns one child per prepared part, in order.
        for (i, c) in children.into_iter().flat_map(|c| c.iter()).enumerate() {
            let (Ok((m, mat)), Some(mesh)) = (parts.get(c), copies.get(i)) else { continue };
            let attr = |a| match mesh.attribute(a) {
                Some(VertexAttributeValues::Float32x3(v)) => v.clone(),
                _ => Vec::new(),
            };
            list.push(SrcMesh {
                mesh: m.0.clone(),
                copy: (i, key.to_string()),
                material: mat.map(|m| m.0.clone()),
                rest: Arc::new(attr(Mesh::ATTRIBUTE_POSITION)),
                normals: Arc::new(attr(Mesh::ATTRIBUTE_NORMAL)),
            });
        }
    }
    out
}

/// Materials for animated meshes: the level's vertex lighting with
/// `renderer.animatedMeshAmbientColor` and `animatedMeshDiffuseFactor` when set.
fn soldier_material(
    lib: &SoldierLibrary,
    lighting: &VertexLighting,
    src: Option<&Handle<VertexLitMaterial>>,
    materials: &mut Assets<VertexLitMaterial>,
) -> Handle<VertexLitMaterial> {
    let mut m = src.and_then(|h| materials.get(h)).cloned().unwrap_or_else(|| lighting.material(StandardMaterial::default(), 1.0));
    if let Some(a) = lib.ambient {
        m.extension.ambient = Vec3::splat(a).extend(m.extension.ambient.w);
    }
    if let Some(f) = lib.diffuse_factor {
        m.extension.diffuse = (lighting.diffuse * f).extend(m.extension.diffuse.w);
    }
    materials.add(m)
}

struct Spawner<'a, 'w, 's> {
    commands: &'a mut Commands<'w, 's>,
    lib: &'a SoldierLibrary,
    sources: &'a HashMap<String, Vec<SrcMesh>>,
    skinned: HashMap<(usize, String, usize), Option<Arc<SkinnedPart>>>,
    meshes: &'a mut Assets<Mesh>,
    materials: &'a mut Assets<VertexLitMaterial>,
    lighting: VertexLighting,
}

impl Spawner<'_, '_, '_> {
    /// Spawn the meshes of `def` under `root`.
    fn part(&mut self, root: Entity, kind: usize, def: &PartDef, first_person: bool, out: &mut Vec<(Entity, PartRef)>, tint: &mut Vec<Handle<VertexLitMaterial>>) {
        let Some(list) = self.sources.get(&def.key) else { return };
        let rig = &self.lib.kinds[kind].rig;
        for (i, src) in list.iter().enumerate() {
            let pref = match &def.src {
                PartSrc::Skinned(skin) => {
                    let sp = self
                        .skinned
                        .entry((kind, def.key.clone(), i))
                        .or_insert_with(|| match SkinnedPart::new(&src.rest, &src.normals, skin, rig) {
                            Ok(p) => Some(Arc::new(p)),
                            Err(e) => {
                                respawn::log_warn!("{}: {e}", def.key);
                                None
                            }
                        })
                        .clone();
                    let Some(part) = sp else { continue };
                    let Some(mesh) = self.lib.meshes.get(&src.copy.1).and_then(|l| l.get(src.copy.0)).cloned() else { continue };
                    PartRef::Skinned { part, mesh: self.meshes.add(mesh), rest: src.rest.clone() }
                }
                PartSrc::Bone(b) => match rig.index(b) {
                    Some(b) => PartRef::Bone(b),
                    None => continue,
                },
            };
            let mat = soldier_material(self.lib, &self.lighting, src.material.as_ref(), self.materials);
            tint.push(mat.clone());
            let mesh = match &pref {
                PartRef::Skinned { mesh, .. } => mesh.clone(),
                _ => src.mesh.clone(),
            };
            let mut e = self.commands.spawn((Mesh3d(mesh), MeshMaterial3d(mat), Transform::IDENTITY, NoFrustumCulling, ChildOf(root)));
            if first_person {
                e.insert(NotShadowCaster);
            }
            out.push((e.id(), pref));
        }
    }

    fn weapon(&mut self, root: Entity, weapon: &str, out: &mut Vec<(Entity, PartRef)>, tint: &mut Vec<Handle<VertexLitMaterial>>, hidden: bool) {
        let Some(w) = self.lib.weapons.get(weapon) else { return };
        let mut marked = false;
        for (key, bone) in &w.parts {
            let Some(list) = self.sources.get(key) else { continue };
            for src in list {
                let mat = soldier_material(self.lib, &self.lighting, src.material.as_ref(), self.materials);
                tint.push(mat.clone());
                let mut e = self.commands.spawn((Mesh3d(src.mesh.clone()), MeshMaterial3d(mat), Transform::IDENTITY, NoFrustumCulling, ChildOf(root)));
                if hidden {
                    e.insert((Visibility::Hidden, NotShadowCaster));
                    // The first-person model's frame is the weapon template's frame: muzzle
                    // flashes and shells are placed from it (`effects`).
                    if *bone == w.rig.parents.iter().position(|p| *p == Some(0)).unwrap_or(0) && !marked {
                        e.insert(HeldWeapon(weapon.to_string()));
                        marked = true;
                    }
                }
                out.push((e.id(), PartRef::Weapon { weapon: weapon.to_string(), bone: *bone }));
            }
        }
    }
}

/// Spawn the soldier targets' models and the first-person view model. Falls back to
/// nothing for targets whose team has no soldier model.
#[allow(clippy::too_many_arguments)]
pub fn spawn_soldier_models(
    mut commands: Commands,
    lib: Option<Res<SoldierLibrary>>,
    combat: Res<Combat>,
    lighting: Res<VertexLighting>,
    named: Query<(Entity, &Name, Option<&Children>)>,
    parts: Query<(&Mesh3d, Option<&MeshMaterial3d<VertexLitMaterial>>)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<VertexLitMaterial>>,
) {
    let Some(lib) = lib else { return };
    let sources = collect_sources(&mut commands, &lib, &named, &parts);
    let mut sp = Spawner {
        commands: &mut commands,
        lib: &lib,
        sources: &sources,
        skinned: HashMap::new(),
        meshes: &mut meshes,
        materials: &mut materials,
        lighting: *lighting,
    };
    let mut spawned = 0;
    for (i, s) in combat.soldiers.iter().enumerate() {
        let Some((kind, kits)) = lib.teams.get(&s.team).or_else(|| lib.teams.values().next()) else { continue };
        let kit = (!kits.is_empty()).then(|| kits[i % kits.len()].clone()).unwrap_or_default();
        let weapon = kit.weapon.clone().filter(|w| lib.weapons.contains_key(w));
        let root = sp
            .commands
            .spawn((Transform::from_translation(s.position).with_rotation(Quat::from_rotation_y(-s.yaw)), Visibility::default(), SoldierModel(i)))
            .id();
        let (mut out, mut tint) = (Vec::new(), Vec::new());
        for def in lib.kinds[*kind].third.iter().chain(kit.parts.iter()) {
            sp.part(root, *kind, def, false, &mut out, &mut tint);
        }
        if let Some(w) = &weapon {
            sp.weapon(root, w, &mut out, &mut tint, false);
        }
        let rig = &lib.kinds[*kind].rig;
        let wrig = weapon.as_ref().and_then(|w| lib.weapons.get(w)).map(|w| &w.rig);
        // Stagger the cycles so the targets don't breathe in step.
        let time = (i as f32 * 0.37).fract() * 3.0;
        sp.commands.entity(root).insert((
            SoldierRig {
                kind: *kind,
                weapon,
                pose: Pose::new(rig),
                weapon_pose: wrig.map(Pose::new).unwrap_or_default(),
                loco: Loco::Stand,
                time,
                prev: None,
                blend: 1.0,
                parts: out,
                scratch: (Vec::new(), Vec::new()),
            },
            ShadowTinted::new(tint),
        ));
        spawned += 1;
    }

    // First person: the player's arms and every loadout weapon (shown when in hand).
    if let Some(kind) = lib.player_kind {
        let root = sp.commands.spawn((Transform::IDENTITY, Visibility::Hidden, NotShadowCaster)).id();
        let (mut out, mut tint) = (Vec::new(), Vec::new());
        for def in &lib.kinds[kind].first {
            sp.part(root, kind, def, true, &mut out, &mut tint);
        }
        let mut weapon_poses = HashMap::new();
        for w in &combat.weapons {
            let name = w.def.name.to_ascii_lowercase();
            if let Some(m) = lib.weapons.get(&name) {
                weapon_poses.insert(name.clone(), Pose::new(&m.rig));
                sp.weapon(root, &name, &mut out, &mut tint, true);
            }
        }
        let rig = &lib.kinds[kind].rig;
        sp.commands.entity(root).insert((
            FirstPerson {
                kind,
                pose: Pose::new(rig),
                weapon_poses,
                current: None,
                action: None,
                loco: Loco::Stand,
                cycle_time: 0.0,
                base_pose: Pose::new(rig),
                transition_from: Vec::new(),
                transition_time: BLEND_TIME,
                rounds: 0,
                align: HashMap::new(),
                parts: out,
                scratch: (Vec::new(), Vec::new()),
            },
            ShadowTinted::new(tint),
        ));
    }
    respawn::log_debug!("spawned {spawned} soldier models");
}

/// Set the weapon rig's pose: its root bone is the soldier's hand.
fn pose_weapon(rig: &Rig, pose: &mut Pose, hand: Affine3A, own: Option<(&Clip, f32, f32)>) {
    pose.reset(rig);
    if let Some(l) = pose.local.first_mut() {
        *l = (Quat::IDENTITY, Vec3::ZERO);
    }
    if let Some((clip, t, weight)) = own {
        pose.apply(clip, t, false, weight);
    }
    pose.update(rig, hand);
}

/// Write deformed skinned meshes and rigid part transforms for a posed soldier.
fn write_parts<F: bevy::ecs::query::QueryFilter>(
    parts: &[(Entity, PartRef)],
    pose: &Pose,
    weapon_pose: &Pose,
    weapon_name: Option<&str>,
    scratch: &mut (Vec<[f32; 3]>, Vec<[f32; 3]>),
    meshes: &mut Assets<Mesh>,
    transforms: &mut Query<(&mut Transform, &mut Visibility), F>,
) {
    for (e, p) in parts {
        match p {
            PartRef::Skinned { part, mesh, rest } => {
                part.deform(pose, rest, &mut scratch.0, &mut scratch.1);
                if let Some(mut m) = meshes.get_mut(mesh) {
                    if let Some(VertexAttributeValues::Float32x3(positions)) = m.attribute_mut(Mesh::ATTRIBUTE_POSITION) {
                        std::mem::swap(positions, &mut scratch.0);
                    }
                    if let Some(VertexAttributeValues::Float32x3(normals)) = m.attribute_mut(Mesh::ATTRIBUTE_NORMAL) {
                        std::mem::swap(normals, &mut scratch.1);
                    }
                }
            }
            PartRef::Bone(b) => {
                if let (Ok((mut t, _)), Some(m)) = (transforms.get_mut(*e), pose.model.get(*b)) {
                    *t = Transform::from_matrix(Mat4::from(attached_transform(Affine3A::IDENTITY, *m)));
                }
            }
            PartRef::Weapon { weapon, bone } => {
                let Ok((mut t, mut v)) = transforms.get_mut(*e) else { continue };
                let show = weapon_name == Some(weapon.as_str());
                v.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
                if let (true, Some(m)) = (show, weapon_pose.model.get(*bone)) {
                    *t = Transform::from_matrix(Mat4::from(attached_transform(Affine3A::IDENTITY, *m)));
                }
            }
        }
    }
}

/// Hit zones from a posed skeleton (world space), as `setSkeletonCollisionBone` uses the
/// head, spine, forearms, calves and feet: spheres along the bones [radii are Respawn's].
fn zones(rig: &Rig, pose: &Pose, root: &Transform) -> Vec<(Vec3, f32, u32)> {
    let world = root.to_matrix() * Mat4::from_mat3(FROM_SKELETON);
    let at = |name: &str| rig.index(name).and_then(|i| pose.model.get(i)).map(|m| world.transform_point3(Vec3::from(m.translation)));
    let mut out = Vec::new();
    if let (Some(h), Some(a)) = (at("Bip01 Head"), at("A")) {
        out.push((h.lerp(a, 0.5), 0.13, 40));
    } else if let Some(h) = at("Bip01 Head") {
        out.push((h, 0.13, 40));
    }
    for (b, r) in [("Bip01 Pelvis", 0.18), ("Bip01 Spine1", 0.19), ("Bip01 Spine2", 0.2), ("Bip01 Spine3", 0.19)] {
        if let Some(p) = at(b) {
            out.push((p, r, 41));
        }
    }
    for (a, b, r) in [
        ("Bip01 L UpperArm", "Bip01 L Forearm", 0.075),
        ("Bip01 R UpperArm", "Bip01 R Forearm", 0.075),
        ("Bip01 L Forearm", "Bip01 L Hand", 0.06),
        ("Bip01 R Forearm", "Bip01 R Hand", 0.06),
        ("Bip01 L Thigh", "Bip01 L Calf", 0.1),
        ("Bip01 R Thigh", "Bip01 R Calf", 0.1),
        ("Bip01 L Calf", "Bip01 L Foot", 0.08),
        ("Bip01 R Calf", "Bip01 R Foot", 0.08),
    ] {
        if let (Some(a), Some(b)) = (at(a), at(b)) {
            for k in [0.25, 0.75] {
                out.push((a.lerp(b, k), r, 42));
            }
        }
    }
    out
}

/// `RESPAWN_SHOW_ZONES`: draw the targets' hit zones (testing aid).
fn draw_zones(combat: Res<Combat>, mut gizmos: Gizmos) {
    for s in combat.soldiers.iter().filter(|s| !s.armor.dead()) {
        for (c, r, m) in &s.zones {
            let colour = match m {
                40 => Color::srgb(1.0, 0.2, 0.2),
                41 => Color::srgb(1.0, 0.9, 0.2),
                _ => Color::srgb(0.2, 0.6, 1.0),
            };
            gizmos.sphere(Isometry3d::from_translation(*c), *r, colour);
        }
    }
}

fn target_loco(lib: &SoldierLibrary, i: usize, s: &SoldierTarget) -> Loco {
    match lib.override_anim.as_deref() {
        Some("cycle") => LOCOS[i % LOCOS.len()],
        Some(a) => Loco::parse(a).unwrap_or(Loco::Stand),
        None => Loco::of(s.stance, 0.0, 0.0),
    }
}

/// Pose a third-person soldier: lower and upper cycles, cross-faded from the previous ones.
/// The lower-body cycle sets the stride phase. Upper tracks can have a different
/// frame count, so sample each at the same fraction of its own loop.
fn apply_loco_layers(pose: &mut Pose, lower: Option<&Clip>, upper: Option<&Clip>, time: f32, weight: f32) {
    if let Some(lower) = lower {
        pose.apply(lower, time, true, weight);
    }
    if let Some(upper) = upper {
        let reference = lower.unwrap_or(upper);
        pose.apply(upper, time / reference.duration() * upper.duration(), true, weight);
    }
}

fn pose_third(lib: &SoldierLibrary, r: &mut SoldierRig, dt: f32) {
    let kind = &lib.kinds[r.kind];
    let folder = r.weapon.as_ref().and_then(|w| lib.weapons.get(w)).map_or("m1garand", |w| w.third.as_str());
    let clips = lib.loco.get(&(r.kind, folder.to_string())).or_else(|| lib.loco.iter().find(|((k, _), _)| *k == r.kind).map(|(_, v)| v));
    r.pose.reset(&kind.rig);
    let Some(clips) = clips else {
        r.pose.update(&kind.rig, Affine3A::IDENTITY);
        return;
    };
    r.time += dt;
    r.blend = (r.blend + dt / BLEND_TIME).min(1.0);
    if let Some((l, t)) = r.prev.as_mut() {
        *t += dt;
        if r.blend >= 1.0 {
            r.prev = None;
        } else if let Some((lower, upper, speed)) = clips.clips.get(l) {
            apply_loco_layers(&mut r.pose, lower.as_ref(), upper.as_ref(), *t * speed, 1.0);
        }
    }
    if let Some((lower, upper, speed)) = clips.clips.get(&r.loco) {
        let w = if r.prev.is_some() { r.blend } else { 1.0 };
        apply_loco_layers(&mut r.pose, lower.as_ref(), upper.as_ref(), r.time * speed, w);
    }
    r.pose.update(&kind.rig, Affine3A::IDENTITY);
    if let Some(w) = r.weapon.as_ref().and_then(|w| lib.weapons.get(w)) {
        if let Some(hand) = kind.rig.index("Bip01 R Hand").map(|h| r.pose.model[h]) {
            pose_weapon(&w.rig, &mut r.weapon_pose, hand, None);
        }
    }
}

#[allow(clippy::type_complexity)]
fn animate_targets(
    time: Res<Time>,
    lib: Option<Res<SoldierLibrary>>,
    mut combat: ResMut<Combat>,
    cams: Query<(&GlobalTransform, &Frustum), With<Camera3d>>,
    mut rigs: Query<(&SoldierModel, &mut SoldierRig, &Transform, &Visibility)>,
    mut parts: Query<(&mut Transform, &mut Visibility), Without<SoldierRig>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let Some(lib) = lib else { return };
    let dt = time.delta_secs();
    let camera = cams.iter().next();
    let cam = camera.map_or(Vec3::ZERO, |(t, _)| t.translation());
    for (m, mut r, root, vis) in &mut rigs {
        let Some(s) = combat.soldiers.get(m.0) else { continue };
        let first = r.pose.model.iter().all(|m| *m == Affine3A::IDENTITY);
        let near = root.translation.distance(cam) < ANIMATE_DISTANCE;
        if *vis == Visibility::Hidden || (!near && !first) {
            continue;
        }
        let loco = target_loco(&lib, m.0, s);
        let r = &mut *r;
        if loco != r.loco {
            r.prev = Some((r.loco, r.time));
            r.loco = loco;
            r.time = 0.0;
            r.blend = 0.0;
        }
        pose_third(&lib, r, dt);
        let kind = &lib.kinds[r.kind];
        let z = zones(&kind.rig, &r.pose, root);
        if let Some(s) = combat.soldiers.get_mut(m.0) {
            s.zones = z;
        }
        // Allow for limbs and attached gear, and use a generous margin against the
        // previous frame's camera frustum so turning reveals an up-to-date mesh.
        let bounds = Sphere { center: root.translation.into(), radius: 4.0 };
        if first || camera.is_none_or(|(_, frustum)| frustum.intersects_sphere(&bounds, true)) {
            write_parts(&r.parts, &r.pose, &r.weapon_pose, r.weapon.as_deref(), &mut r.scratch, &mut meshes, &mut parts);
        }
    }
}

/// Camera-space transform of the first-person skeleton's root that puts the weapon's
/// main bone, in the first frame of the idle cycle, at [`GRIP_1P`] with its barrel
/// along the view.
fn first_person_alignment(kind: &Kind, m: &WeaponModel, clips: &FirstClips) -> Option<Affine3A> {
    let mut pose = Pose::new(&kind.rig);
    if let Some(idle) = &clips.idle {
        pose.apply(idle, 0.0, true, 1.0);
    }
    pose.update(&kind.rig, Affine3A::IDENTITY);
    let hand = pose.model[kind.rig.index("Bip01 R Hand")?];
    let mut wp = Pose::new(&m.rig);
    pose_weapon(&m.rig, &mut wp, hand, None);
    let main = m.parts.first()?.1;
    // The weapon mesh frame in root space; barrel = -z, up = +y (prepared Bevy axes).
    let frame = attached_transform(Affine3A::IDENTITY, *wp.model.get(main)?);
    let target = Affine3A::from_translation(GRIP_1P);
    Some(target * frame.inverse())
}

fn action_blend_weight(elapsed: f32, duration: f32, blend_time: f32) -> f32 {
    let fade = blend_time.min(duration * 0.5);
    let x = (elapsed.min(duration - elapsed) / fade).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The first-person view model: follows the camera while walking; idle, run, prone and
/// crawl cycles from the player's stance and speed; fire and reload when they happen.
#[allow(clippy::type_complexity)]
fn animate_first_person(
    time: Res<Time>,
    lib: Option<Res<SoldierLibrary>>,
    walk: Res<Walk>,
    combat: Res<Combat>,
    cams: Query<&Transform, (With<Camera3d>, Without<FirstPerson>, Without<SoldierRig>)>,
    mut fps: Query<(&mut FirstPerson, &mut Transform, &mut Visibility), Without<SoldierRig>>,
    mut parts: Query<(&mut Transform, &mut Visibility), (Without<SoldierRig>, Without<FirstPerson>, Without<Camera3d>)>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let Some(lib) = lib else { return };
    let Ok(cam) = cams.single() else { return };
    let dt = time.delta_secs();
    for (mut fp, mut t, mut v) in &mut fps {
        v.set_if_neq(if walk.walking { Visibility::Inherited } else { Visibility::Hidden });
        if !walk.walking {
            continue;
        }
        let fp = &mut *fp;

        let held = combat.weapon();
        let name = held.map(|w| w.def.name.to_ascii_lowercase());
        let changed_weapon = name != fp.current;
        if changed_weapon {
            fp.current = name.clone();
            fp.action = None;
            fp.rounds = held.map_or(0, |w| w.rounds);
        }
        let model = name.as_ref().and_then(|n| lib.weapons.get(n));
        // Fire when a round leaves the magazine; reload while the weapon reloads.
        if let Some(w) = held {
            if w.reloading() {
                if fp.action.is_none_or(|(a, _)| a != Action::Reload) {
                    fp.action = Some((Action::Reload, 0.0));
                }
            } else if w.rounds < fp.rounds {
                fp.action = Some((Action::Fire, 0.0));
            } else if fp.action.is_some_and(|(a, _)| a == Action::Reload) {
                fp.action = None;
            }
            fp.rounds = w.rounds;
        }
        let kind = &lib.kinds[fp.kind];
        let clips = model.and_then(|m| lib.first.get(&(fp.kind, m.first.clone())));
        let s = &walk.soldier;
        let planar_velocity = Vec3::new(s.velocity.x, 0.0, s.velocity.z);
        let forward = Quat::from_rotation_y(-s.yaw) * Vec3::NEG_Z;
        let loco = Loco::of(s.stance, planar_velocity.length(), planar_velocity.dot(forward));
        if changed_weapon {
            fp.transition_from.clear();
            fp.cycle_time = 0.0;
        } else if loco != fp.loco {
            fp.transition_from.clone_from(&fp.base_pose.local);
            fp.transition_time = 0.0;
            fp.cycle_time = 0.0;
        }
        fp.loco = loco;
        fp.base_pose.reset(&kind.rig);
        if let Some(c) = clips {
            let (cycle, rate) = match loco {
                Loco::ProneMove => (c.crawl.as_ref(), 1.0),
                Loco::Prone => (c.lie.as_ref(), 0.2),
                Loco::Run => (c.run.as_ref(), 1.54),
                Loco::RunBack => (c.run.as_ref(), -1.54),
                Loco::Walk | Loco::CrouchMove => (c.run.as_ref(), 0.5),
                _ => (c.idle.as_ref(), 0.1),
            };
            // Some clips omit the spine or individual fingers. Seed those tracks
            // with the weapon's idle grip before applying the selected cycle.
            if let Some(idle) = &c.idle {
                fp.base_pose.apply(idle, 0.0, true, 1.0);
            }
            if let Some(cycle) = cycle.or(c.idle.as_ref()) {
                fp.base_pose.apply(cycle, fp.cycle_time * rate, true, 1.0);
            }
        }
        if !fp.transition_from.is_empty() {
            let weight = (fp.transition_time / BLEND_TIME).min(1.0);
            for (from, to) in fp.transition_from.iter().zip(&mut fp.base_pose.local) {
                *to = (from.0.slerp(to.0, weight), from.1.lerp(to.1, weight));
            }
            fp.transition_time += dt;
            if weight >= 1.0 {
                fp.transition_from.clear();
            }
        }
        fp.cycle_time += dt;
        fp.pose.local.clone_from(&fp.base_pose.local);
        let mut own = None;
        if let Some(c) = clips {
            let prone = s.stance == Stance::Prone;
            if let Some((a, at)) = fp.action.as_mut() {
                let elapsed = *at;
                *at += dt;
                match *a {
                    Action::Reload => {
                        let duration = held.map_or(2.0, |w| w.def.reload_time).max(0.001);
                        let phase = (elapsed / duration).clamp(0.0, 1.0);
                        let weight = action_blend_weight(elapsed, duration, RELOAD_BLEND_TIME);
                        if let Some(clip) = c.prone_reload.as_ref().filter(|_| prone).or(c.reload.as_ref()) {
                            fp.pose.apply(clip, phase * clip.duration(), false, weight);
                        }
                        own = model.and_then(|m| m.own_reload.as_ref()).map(|clip| (clip, phase * clip.duration(), weight));
                    }
                    Action::Fire => match c.prone_fire.as_ref().filter(|_| prone).or(c.fire.as_ref()) {
                        Some(clip) if elapsed < clip.duration() => {
                            // Sample recoil promptly while blending across the clip boundaries.
                            let sample = (elapsed + dt * 0.5).min(clip.duration());
                            let weight = action_blend_weight(sample, clip.duration(), 0.035);
                            fp.pose.apply(clip, sample, false, weight);
                            own = model.and_then(|m| m.own_fire.as_ref()).map(|clip| (clip, sample, weight));
                        }
                        _ => fp.action = None,
                    },
                }
            }
        }
        fp.pose.update(&kind.rig, Affine3A::IDENTITY);
        if let (Some(m), Some(n)) = (model, name.as_ref()) {
            if let (Some(hand), Some(wp)) = (kind.rig.index("Bip01 R Hand").map(|h| fp.pose.model[h]), fp.weapon_poses.get_mut(n)) {
                pose_weapon(&m.rig, wp, hand, own);
            }
        }
        // Root: the weapon's idle frame held at the grip point, barrel along the view.
        let align = name.as_ref().and_then(|n| fp.align.get(n).copied()).or_else(|| {
            let (m, n) = (model?, name.as_ref()?);
            let a = first_person_alignment(kind, m, clips?)?;
            fp.align.insert(n.clone(), a);
            Some(a)
        });
        let root = Affine3A::from_rotation_translation(cam.rotation, cam.translation) * align.unwrap_or(Affine3A::from_translation(DEFAULT_1P_ROOT));
        *t = Transform::from_matrix(Mat4::from(root));
        let empty = Pose::default();
        let wp = name.as_ref().and_then(|n| fp.weapon_poses.get(n)).unwrap_or(&empty);
        write_parts(&fp.parts, &fp.pose, wp, name.as_deref(), &mut fp.scratch, &mut meshes, &mut parts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unequal_locomotion_clips_keep_the_same_stride_phase() {
        use respawn::model::baf::BoneTrack;
        use respawn::model::skin::SkeletonBone;

        let rig = Rig::new(&Skeleton {
            bones: ["lower", "upper"].map(|name| SkeletonBone {
                name: name.into(),
                parent: -1,
                matrix: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            }).into(),
        });
        let make_clip = |name: &str, frames: usize| Clip::new(Animation {
            frames,
            precision: 0,
            bones: vec![BoneTrack {
                name: name.into(),
                rotations: vec![[0.0, 0.0, 0.0, 1.0]; frames],
                positions: (0..frames).map(|i| respawn::world::Vec3 {
                    x: i as f32 / frames as f32,
                    y: 0.0,
                    z: 0.0,
                }).collect(),
            }],
        }, &rig);
        let lower = make_clip("lower", 13);
        let upper = make_clip("upper", 14);
        let mut pose = Pose::new(&rig);
        for phase in [0.5, 7.5, -2.5] {
            apply_loco_layers(&mut pose, Some(&lower), Some(&upper), phase * lower.duration(), 1.0);
            assert!((pose.local[0].1.x - 0.5).abs() < 1e-5);
            assert!((pose.local[1].1.x - pose.local[0].1.x).abs() < 1e-5);
        }
    }

    #[test]
    fn reload_blends_at_both_clip_boundaries() {
        let weight = |elapsed, duration| action_blend_weight(elapsed, duration, RELOAD_BLEND_TIME);
        assert_eq!(weight(0.0, 1.0), 0.0);
        assert!((weight(0.06, 1.0) - 0.5).abs() < 1e-5);
        assert_eq!(weight(0.5, 1.0), 1.0);
        assert!((weight(0.94, 1.0) - 0.5).abs() < 1e-5);
        assert_eq!(weight(1.0, 1.0), 0.0);
        assert_eq!(weight(0.02, 0.04), 1.0);
    }

    #[test]
    fn team_setup_from_init_con() {
        let s = team_setup(
            "game.setTeamSkin 1 JapaneseSoldier\ngame.setKit 1 0 Jap_Scout\nGame.setKit 1 1 Jap_Assault\n\
             renderer.animatedMeshAmbientColor 0.25\nrenderer.animatedMeshDiffuseFactor 0.8\n",
        );
        assert_eq!(s.skins[&1], "JapaneseSoldier");
        assert_eq!(s.kits[&1], vec![(0, "Jap_Scout".to_string()), (1, "Jap_Assault".to_string())]);
        assert_eq!((s.ambient, s.diffuse_factor), (Some(0.25), Some(0.8)));
    }

    #[test]
    fn loco_from_state() {
        assert_eq!(Loco::of(Stance::Standing, 0.0, 0.0), Loco::Stand);
        assert_eq!(Loco::of(Stance::Standing, 2.0, 2.0), Loco::Walk);
        assert_eq!(Loco::of(Stance::Standing, 6.0, 6.0), Loco::Run);
        assert_eq!(Loco::of(Stance::Standing, 4.0, -4.0), Loco::RunBack);
        assert_eq!(Loco::of(Stance::Crouching, 2.0, 2.0), Loco::CrouchMove);
        assert_eq!(Loco::of(Stance::Prone, 0.0, 0.0), Loco::Prone);
    }
}
