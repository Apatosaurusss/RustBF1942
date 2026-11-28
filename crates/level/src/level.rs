//! Loading a level the way BF1942 does: object library, then the level's
//! `init.con`, `staticObjects.con` and game-mode scripts, then expanding every
//! placed object's template tree into mesh instances.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use glam::{Affine3A, Vec3};
use respawn::script::{Args, ConInterpreter, ObjectTemplate, TemplateRegistry, TEMPLATE_NAMESPACES};
use respawn::world::{parse_vec3, ObjectInstance, Terrain, World};
use respawn::{path, Vfs};

use crate::coords;

#[derive(Clone, Debug)]
pub struct LoadOptions {
    /// Game mode scripts to run: conquest, ctf, tdm, coop.
    pub mode: String,
    /// Also place the vehicles that object spawners would create at match start.
    pub spawn_vehicles: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        LoadOptions { mode: "conquest".into(), spawn_vehicles: true }
    }
}

/// One `.sm` mesh to draw, in right-handed world coordinates.
#[derive(Clone, Debug)]
pub struct MeshInstance {
    /// VFS path of the mesh: a `.sm` StandardMesh (e.g. "standardmesh/hangar1_m1.sm")
    /// or a `.tm` TreeMesh (e.g. "treemesh/palmhigh_m1.tm").
    pub mesh: String,
    pub transform: Affine3A,
    /// The placed object this came from (lower-cased template name).
    pub object: String,
    /// Team for spawned vehicles and team-owned objects (0 = none).
    pub team: i32,
    /// Index into [`LoadedLevel::placed`] of the placed object this belongs to: all parts
    /// of one vehicle or building share it (hit points, destruction).
    pub placement: u32,
    /// Skinned meshes (AnimatedMesh): the skin and where its bones sit at rest.
    pub skin: Option<SkinRef>,
    /// The template at the root of this object, lower-cased: the vehicle for spawners
    /// (e.g. "sherman"), else the placed template. Its armour settings apply to the object.
    pub root: String,
}

/// An AnimatedMesh's skin with its bones posed from the template (tank tracks: each
/// bone follows a road wheel, at the wheel's position plus its `useAsBone` offset).
#[derive(Clone, Debug, PartialEq)]
pub struct SkinRef {
    /// VFS path of the `.skn` file.
    pub path: String,
    /// Posed bone translations in mesh space (Refractor axes), in skeleton bone order;
    /// `None` for bones no `useAsBone` child drives (they stay at their bind pose).
    pub bones: Vec<Option<[f32; 3]>>,
}

/// The children of an AnimatedBundle that drive bones: (child position, useAsBone offset).
fn bone_children(t: &ObjectTemplate) -> Vec<([f32; 3], [f32; 3])> {
    let mut out = Vec::new();
    let mut last = [0.0f32; 3];
    for p in &t.properties {
        let v = p.args.first().and_then(|a| parse_vec3(a));
        match p.name.as_str() {
            "addtemplate" => last = [0.0; 3],
            "setposition" => {
                if let Some(v) = v {
                    last = [v.x, v.y, v.z];
                }
            }
            "useasbone" => {
                let o = v.unwrap_or_default();
                out.push((last, [o.x, o.y, o.z]));
            }
            _ => {}
        }
    }
    out
}

/// Pose an AnimatedBundle's skeleton for a vehicle at rest: every bone at its skeleton
/// translation, which is the centre of the road wheel it follows. That puts the track's
/// bottom run along the bottoms of the wheels (Sherman, Panzer IV, Tiger); the skin's
/// bind pose sits higher. `useAsBone` offsets belong to the moving suspension and are
/// not applied at rest [inferred]. Without a skeleton, the `useAsBone` children's
/// positions are used as the bones, in order.
pub fn skin_bones(t: &ObjectTemplate, skeleton: Option<&respawn::model::skin::Skeleton>) -> Vec<Option<[f32; 3]>> {
    match skeleton {
        Some(skel) => skel
            .bones
            .iter()
            .map(|b| {
                let r = b.translation();
                Some([r.x, r.y, r.z])
            })
            .collect(),
        None => bone_children(t).iter().map(|(p, _)| Some(*p)).collect(),
    }
}

/// Rendering settings a level's scripts set. Colours are linear 0..1 as written.
#[derive(Clone, Debug)]
pub struct LevelSettings {
    pub fog_color: [f32; 3],
    /// `Game.setViewDistance`, metres.
    pub view_distance: f32,
    /// Direction toward the sun, right-handed.
    pub sun_direction: Vec3,
    pub ambient_color: [f32; 3],
    pub sun_color: [f32; 3],
    /// `textureManager.alternativePath`, e.g. "Texture/Pacific".
    pub texture_alternative_path: Option<String>,
    /// Sky dome mesh (VFS path), from the `SkyBox` geometry template.
    pub sky_mesh: Option<String>,
    /// `game.setBeforeSpawnCameraPosition`, right-handed, per team.
    pub camera_start: BTreeMap<i32, Vec3>,
    /// `Terrain.ShadowAmbient`, 0..255 per channel: light left in baked terrain shadow.
    pub shadow_ambient: [f32; 3],
    /// `renderer.globalAmbientColor`: ambient added on top of `ambient_color` for
    /// vertex-lit objects.
    pub global_ambient: [f32; 3],
}

impl Default for LevelSettings {
    fn default() -> Self {
        LevelSettings {
            fog_color: [0.7, 0.74, 0.79],
            view_distance: 600.0,
            sun_direction: Vec3::new(-0.3, 0.5, 0.8).normalize(),
            ambient_color: [0.1; 3],
            sun_color: [0.4; 3],
            texture_alternative_path: None,
            sky_mesh: None,
            camera_start: BTreeMap::new(),
            shadow_ambient: [70.0; 3],
            global_ambient: [0.0; 3],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct LoadStats {
    pub library_scripts: usize,
    pub placed_objects: usize,
    pub instances: usize,
    pub unique_meshes: usize,
    /// Placed or referenced templates that don't exist, with counts.
    pub missing_templates: BTreeMap<String, usize>,
    /// Geometry templates whose mesh file isn't in the VFS.
    pub missing_meshes: BTreeMap<String, usize>,
    /// Geometry kinds not drawn yet (TreeMesh, AnimatedMesh, ...), with counts.
    pub skipped_geometry: BTreeMap<String, usize>,
    pub script_errors: usize,
    pub unhandled_commands: usize,
}

pub struct LoadedLevel {
    pub name: String,
    /// The level's VFS folder, e.g. "bf1942/levels/berlin".
    pub dir: String,
    pub mode: String,
    pub terrain: Option<Terrain>,
    pub instances: Vec<MeshInstance>,
    pub placed: Vec<ObjectInstance>,
    pub settings: LevelSettings,
    pub stats: LoadStats,
    /// All template namespaces, keyed by lower-cased namespace name.
    pub templates: BTreeMap<String, Rc<RefCell<TemplateRegistry>>>,
}

fn floats(a: &[String]) -> Vec<f32> {
    a.first().map(|s| s.split('/').filter_map(|v| v.trim().parse().ok()).collect()).unwrap_or_default()
}

fn rgb(a: &[String]) -> Option<[f32; 3]> {
    match floats(a)[..] {
        [r, g, b, ..] => Some([r, g, b]),
        _ => None,
    }
}

impl LoadedLevel {
    pub fn load(vfs: Rc<RefCell<Vfs>>, level: &str, opt: &LoadOptions) -> Result<LoadedLevel, String> {
        let level = level.to_ascii_lowercase();
        let dir = format!("bf1942/levels/{level}");
        if !vfs.borrow().exists(&format!("{dir}/init.con")) {
            return Err(format!("level '{level}' not found in the mounted archives"));
        }

        let mut con = ConInterpreter::new(vfs.clone());
        let templates: BTreeMap<String, Rc<RefCell<TemplateRegistry>>> =
            TEMPLATE_NAMESPACES.iter().map(|ns| (ns.to_ascii_lowercase(), TemplateRegistry::bound(ns, &mut con))).collect();
        let world = World::bound(&mut con);
        let settings = Rc::new(RefCell::new(LevelSettings::default()));
        bind_settings(&mut con, &settings);

        // 1. Object library (every .con under objects/), as respawn-map does.
        //    Then the level's own objects (bf1942/levels/<name>/objects/), which can add or redefine templates.
        let local_objects = format!("{dir}/objects/");
        let (global, local): (Vec<String>, Vec<String>) = vfs
            .borrow()
            .list()
            .into_iter()
            .filter(|f| f.ends_with(".con") && (f.starts_with("objects/") || f.starts_with(&local_objects)))
            .partition(|f| f.starts_with("objects/"));
        let library: Vec<String> = global.into_iter().chain(local).collect();
        for f in &library {
            con.run_file(f, &[]);
        }
        let library_objects = world.borrow().objects().len();

        // 2. Level scripts, in game order.
        con.run_file(&format!("{dir}/init.con"), &[]);
        con.run_file(&format!("{dir}/staticobjects.con"), &[]);
        let mode_script = format!("{dir}/{}.con", opt.mode.to_ascii_lowercase());
        if vfs.borrow().exists(&mode_script) {
            con.run_file(&mode_script, &["host".to_string()]);
        }

        // 3. Terrain and sky.
        let geoms = templates["geometrytemplate"].clone();
        let terrain = geoms
            .borrow()
            .all()
            .values()
            .find(|t| t.kind.eq_ignore_ascii_case("patchterrain"))
            .and_then(|t| {
                let props: BTreeMap<String, Args> = t.properties.iter().map(|p| (p.name.clone(), p.args.clone())).collect();
                Terrain::load(&vfs.borrow(), &props)
            });
        if let Some(sky) = geoms.borrow().get("skybox") {
            if let Some(file) = sky.find("file").and_then(|p| p.args.first()) {
                let v = vfs.borrow();
                settings.borrow_mut().sky_mesh = mesh_candidates(file, &dir).into_iter().find(|p| v.exists(p));
            }
        }

        // 4. Expand placed objects into mesh instances.
        let placed: Vec<ObjectInstance> = world.borrow().objects()[library_objects..].to_vec();
        let mut stats = LoadStats {
            library_scripts: library.len(),
            placed_objects: placed.len(),
            script_errors: con.error_count(),
            unhandled_commands: con.unhandled_commands().len(),
            ..Default::default()
        };
        let objects = templates["objecttemplate"].borrow();
        let geoms = geoms.borrow();
        let mut ex =
            Expander {
                vfs: &vfs.borrow(),
                objects: &objects,
                geoms: &geoms,
                opt,
                level_dir: &dir,
                out: Vec::new(),
                stats: &mut stats,
                placement: 0,
                root: String::new(),
            };
        for (i, o) in placed.iter().enumerate() {
            let t = coords::transform(o.position, o.rotation, o.scale);
            ex.placement = i as u32;
            ex.root = o.template_name.clone();
            ex.expand(&o.template_name, t, &o.template_name, o.team, 0);
        }
        let instances = std::mem::take(&mut ex.out);
        stats.instances = instances.len();
        stats.unique_meshes = instances.iter().map(|i| i.mesh.as_str()).collect::<std::collections::BTreeSet<_>>().len();
        drop(objects);
        drop(geoms);

        let settings = settings.borrow().clone();
        Ok(LoadedLevel { name: level, dir, mode: opt.mode.clone(), terrain, instances, placed, settings, stats, templates })
    }

    /// Rest spawned vehicles on the terrain.
    ///
    /// A spawner only gives a point; in the game the vehicle is dropped there and its
    /// physics settles it. Until vehicles simulate, lift each spawned vehicle (all parts
    /// together) so its lowest mesh point sits on the terrain. Vehicles are only lifted,
    /// and by at most `MAX_LIFT`, so aircraft on carrier decks and boats stay where they are.
    /// Returns how many vehicles moved.
    pub fn settle_vehicles(&mut self, vfs: &Vfs) -> usize {
        const MAX_LIFT: f32 = 4.0;
        let Some(terrain) = &self.terrain else { return 0 };
        let mut bounds: BTreeMap<String, Option<(Vec3, Vec3)>> = BTreeMap::new();
        // placement -> (lowest point, sum of x/z, count)
        let mut groups: BTreeMap<u32, (f32, Vec3, f32)> = BTreeMap::new();
        for inst in self.instances.iter().filter(|i| i.root != i.object && i.mesh.ends_with(".sm")) {
            let b = bounds.entry(inst.mesh.clone()).or_insert_with(|| {
                respawn::model::sm::StandardMesh::load(vfs, &inst.mesh)
                    .ok()
                    .map(|m| (coords::position(m.bounds_min), coords::position(m.bounds_max)))
            });
            let Some((lo, hi)) = *b else { continue };
            let mut lowest = (0..8)
                .map(|i| {
                    let c = Vec3::new(
                        if i & 1 == 0 { lo.x } else { hi.x },
                        if i & 2 == 0 { lo.y } else { hi.y },
                        if i & 4 == 0 { lo.z } else { hi.z },
                    );
                    inst.transform.transform_point3(c).y
                })
                .fold(f32::INFINITY, f32::min);
            // Skinned parts (tracks) hang lower once posed: use their deformed vertices.
            if let Some(sr) = &inst.skin {
                if let (Ok(sm), Ok(skin)) =
                    (respawn::model::sm::StandardMesh::load(vfs, &inst.mesh), respawn::model::skin::Skin::load(vfs, &sr.path))
                {
                    let bones: Vec<Option<respawn::world::Vec3>> =
                        sr.bones.iter().map(|b| b.map(|b| respawn::world::Vec3 { x: b[0], y: b[1], z: b[2] })).collect();
                    for m in sm.lods.iter().take(1).flat_map(|l| &l.materials) {
                        for v in &m.vertices {
                            let p = coords::position(skin.deform(v.position, &bones));
                            lowest = lowest.min(inst.transform.transform_point3(p).y);
                        }
                    }
                }
            }
            let g = groups.entry(inst.placement).or_insert((f32::INFINITY, Vec3::ZERO, 0.0));
            g.0 = g.0.min(lowest);
            g.1 += Vec3::from(inst.transform.translation);
            g.2 += 1.0;
        }
        let mut lifts: BTreeMap<u32, f32> = BTreeMap::new();
        for (placement, (lowest, sum, n)) in groups {
            let c = sum / n;
            let ground = terrain.height_at(c.x, -c.z);
            let lift = ground - lowest;
            if lift > 0.01 && lift <= MAX_LIFT {
                lifts.insert(placement, lift);
            }
        }
        for inst in &mut self.instances {
            if let Some(l) = lifts.get(&inst.placement) {
                inst.transform.translation.y += l;
            }
        }
        lifts.len()
    }

    /// The meshes of an object template (e.g. a hand weapon), in the template's own
    /// space (right-handed), as the level would draw it.
    pub fn template_meshes(&self, vfs: &Vfs, name: &str) -> Vec<MeshInstance> {
        let (Some(objects), Some(geoms)) = (self.templates.get("objecttemplate"), self.templates.get("geometrytemplate")) else {
            return Vec::new();
        };
        let (objects, geoms) = (objects.borrow(), geoms.borrow());
        let opt = LoadOptions::default();
        let mut stats = LoadStats::default();
        let mut ex = Expander {
            vfs,
            objects: &objects,
            geoms: &geoms,
            opt: &opt,
            level_dir: &self.dir,
            out: Vec::new(),
            stats: &mut stats,
            placement: u32::MAX,
            root: name.to_ascii_lowercase(),
        };
        ex.expand(name, Affine3A::IDENTITY, name, 0, 0);
        ex.out
    }

    /// Where to put the camera first: the team-1 pre-spawn camera, else above the map centre.
    pub fn start_position(&self) -> Vec3 {
        if let Some(p) = self.settings.camera_start.values().next() {
            return *p;
        }
        match &self.terrain {
            Some(t) => {
                let c = t.world_size / 2.0;
                Vec3::new(c, t.height_at(c, c) + 80.0, -c)
            }
            None => Vec3::new(0.0, 100.0, 0.0),
        }
    }
}

/// Capture the renderer / sky / game settings level scripts set.
fn bind_settings(con: &mut ConInterpreter, settings: &Rc<RefCell<LevelSettings>>) {
    let s = settings.clone();
    con.register_command("renderer.fogcolorvec", move |a, _| {
        if let Some(c) = rgb(a) {
            s.borrow_mut().fog_color = c;
        }
    });
    let s = settings.clone();
    con.register_command("game.setviewdistance", move |a, _| {
        if let Some(d) = a.first().and_then(|v| v.parse::<f32>().ok()).filter(|d| *d > 0.0) {
            s.borrow_mut().view_distance = d;
        }
    });
    let s = settings.clone();
    con.register_command("sky.sunlightdirectionvec", move |a, _| {
        if let Some(c) = rgb(a) {
            let d = coords::direction(c);
            if d.length() > 1e-3 {
                s.borrow_mut().sun_direction = d.normalize();
            }
        }
    });
    let s = settings.clone();
    con.register_command("renderer.ambientcolor", move |a, _| {
        if let Some(c) = rgb(a) {
            s.borrow_mut().ambient_color = c;
        }
    });
    let s = settings.clone();
    con.register_command("renderer.globalambientcolor", move |a, _| {
        if let Some(c) = rgb(a) {
            s.borrow_mut().global_ambient = c;
        }
    });
    let s = settings.clone();
    con.register_command("terrain.shadowambient", move |a, _| {
        if let Some(c) = rgb(a) {
            s.borrow_mut().shadow_ambient = c;
        }
    });
    let s = settings.clone();
    con.register_command("renderer.diffusecolor", move |a, _| {
        if let Some(c) = rgb(a) {
            s.borrow_mut().sun_color = c;
        }
    });
    let s = settings.clone();
    con.register_command("texturemanager.alternativepath", move |a, _| {
        s.borrow_mut().texture_alternative_path = a.first().cloned();
    });
    let s = settings.clone();
    con.register_command("game.setbeforespawncameraposition", move |a, _| {
        if a.len() >= 2 {
            if let (Ok(team), Some(p)) = (a[0].parse::<i32>(), parse_vec3(&a[1])) {
                s.borrow_mut().camera_start.insert(team, coords::position(p));
            }
        }
    });
}

struct Expander<'a> {
    vfs: &'a Vfs,
    objects: &'a TemplateRegistry,
    geoms: &'a TemplateRegistry,
    opt: &'a LoadOptions,
    level_dir: &'a str,
    out: Vec<MeshInstance>,
    stats: &'a mut LoadStats,
    placement: u32,
    root: String,
}

/// A template's children in declaration order with their local transforms:
/// each `setPosition` / `setRotation` applies to the most recent `addTemplate`.
pub fn children(t: &ObjectTemplate) -> Vec<(String, Affine3A)> {
    let mut out: Vec<(String, respawn::world::Vec3, respawn::world::Vec3)> = Vec::new();
    let zero = respawn::world::Vec3::default();
    for p in &t.properties {
        match p.name.as_str() {
            "addtemplate" => {
                if let Some(n) = p.args.first() {
                    out.push((n.to_ascii_lowercase(), zero, zero));
                }
            }
            "setposition" => {
                if let (Some(last), Some(v)) = (out.last_mut(), p.args.first().and_then(|a| parse_vec3(a))) {
                    last.1 = v;
                }
            }
            "setrotation" => {
                if let (Some(last), Some(v)) = (out.last_mut(), p.args.first().and_then(|a| parse_vec3(a))) {
                    last.2 = v;
                }
            }
            _ => {}
        }
    }
    let one = respawn::world::Vec3 { x: 1.0, y: 1.0, z: 1.0 };
    out.into_iter().map(|(n, pos, rot)| (n, coords::transform(pos, rot, one))).collect()
}

/// VFS path of a `GeometryTemplate.file` value for a mesh kind: a bare name lives in
/// `standardmesh/` (`.sm`) or `treemesh/` (`.tm`); custom maps give a full path
/// (`bf1942/levels/<map>/standardmesh/x`).
pub fn mesh_path_of(file: &str, folder: &str, ext: &str) -> String {
    let f = path::normalize(file);
    let f = f.strip_suffix(&format!(".{ext}")).unwrap_or(&f);
    if f.contains('/') {
        format!("{f}.{ext}")
    } else {
        format!("{folder}/{f}.{ext}")
    }
}

/// [`mesh_path_of`] for StandardMesh files.
pub fn mesh_path(file: &str) -> String {
    mesh_path_of(file, "standardmesh", "sm")
}

/// Where to look for a mesh, in order: the level's own folder (level archives
/// carry custom meshes), then the shared one.
pub fn mesh_candidates_of(file: &str, level_dir: &str, folder: &str, ext: &str) -> Vec<String> {
    let shared = mesh_path_of(file, folder, ext);
    match shared.strip_prefix(&format!("{folder}/")) {
        Some(rest) => vec![format!("{level_dir}/{folder}/{rest}"), shared],
        None => vec![shared],
    }
}

/// [`mesh_candidates_of`] for StandardMesh files.
pub fn mesh_candidates(file: &str, level_dir: &str) -> Vec<String> {
    mesh_candidates_of(file, level_dir, "standardmesh", "sm")
}

impl Expander<'_> {
    fn expand(&mut self, name: &str, world: Affine3A, object: &str, team: i32, depth: usize) {
        if depth > 16 || name.is_empty() {
            return;
        }
        let Some(t) = self.objects.get(name) else {
            *self.stats.missing_templates.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
            return;
        };
        let kind = t.kind.to_ascii_lowercase();

        // Spawners: place the vehicle for the spawner's team (or the only one it has).
        if kind == "objectspawner" {
            if !self.opt.spawn_vehicles {
                return;
            }
            let choices: Vec<(i32, String)> = t
                .properties
                .iter()
                .filter(|p| p.name == "setobjecttemplate" && p.args.len() >= 2)
                .filter_map(|p| Some((p.args[0].parse().ok()?, p.args[1].to_ascii_lowercase())))
                .collect();
            let pick = choices.iter().find(|(tm, _)| *tm == team).or(choices.first());
            if let Some((tm, vehicle)) = pick.cloned() {
                let outer = std::mem::replace(&mut self.root, vehicle.clone());
                self.expand(&vehicle, world, object, tm, depth + 1);
                self.root = outer;
            }
            return;
        }

        if let Some(g) = t.find("geometry").and_then(|p| p.args.first()) {
            let before = self.out.len();
            self.geometry(g, world, object, team);
            // Skinned geometry (tank tracks): attach the skin, bones posed by this template.
            if self.out.len() > before {
                let skin = self.geoms.get(g).and_then(|gt| gt.find("setskin")).and_then(|p| p.args.first()).map(|path| {
                    let path = path::normalize(path);
                    let path = if path.ends_with(".skn") { path } else { format!("{path}.skn") };
                    let skeleton = t
                        .find("createskeleton")
                        .and_then(|p| p.args.first())
                        .and_then(|s| respawn::model::skin::Skeleton::load(self.vfs, &path::normalize(s)).ok());
                    SkinRef { path, bones: skin_bones(t, skeleton.as_ref()) }
                });
                if let Some(skin) = skin.filter(|s| s.bones.iter().any(Option::is_some)) {
                    self.out[before].skin = Some(skin);
                }
            }
        }

        let kids = children(t);
        if kind == "lodobject" {
            // The first child is the most detailed level (e.g. an interior bundle).
            if let Some((child, local)) = kids.first() {
                self.expand(child, world * *local, object, team, depth + 1);
            }
            return;
        }
        for (child, local) in &kids {
            self.expand(child, world * *local, object, team, depth + 1);
        }
    }

    fn geometry(&mut self, name: &str, world: Affine3A, object: &str, team: i32) {
        let Some(g) = self.geoms.get(name) else {
            *self.stats.missing_templates.entry(format!("geometry:{}", name.to_ascii_lowercase())).or_insert(0) += 1;
            return;
        };
        if g.kind.eq_ignore_ascii_case("patchterrain") {
            return; // drawn from LoadedLevel::terrain
        }
        // An AnimatedMesh is a StandardMesh file plus a skin (.skn) that deforms it
        // (tank tracks, flags); unanimated, its bind pose is drawn.
        let (folder, ext) = if g.kind.eq_ignore_ascii_case("standardmesh") || g.kind.eq_ignore_ascii_case("animatedmesh") {
            ("standardmesh", "sm")
        } else if g.kind.eq_ignore_ascii_case("treemesh") {
            ("treemesh", "tm")
        } else {
            *self.stats.skipped_geometry.entry(g.kind.clone()).or_insert(0) += 1;
            return;
        };
        let file = g.find("file").and_then(|p| p.args.first()).map_or_else(|| name.to_string(), |f| f.clone());
        let candidates = mesh_candidates_of(&file, self.level_dir, folder, ext);
        let Some(mesh) = candidates.iter().find(|p| self.vfs.exists(p)).cloned() else {
            *self.stats.missing_meshes.entry(candidates.last().cloned().unwrap_or_default()).or_insert(0) += 1;
            return;
        };
        self.out.push(MeshInstance {
            mesh,
            transform: world,
            object: object.to_string(),
            team,
            placement: self.placement,
            skin: None,
            root: self.root.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn children_take_the_following_position_and_rotation() {
        let mut t = ObjectTemplate::default();
        let p = |n: &str, a: &str| respawn::script::Property { name: n.into(), args: vec![a.into()] };
        t.properties = vec![
            p("geometry", "house"),
            p("addtemplate", "Door"),
            p("setposition", "1/2/3"),
            p("setrotation", "90/0/0"),
            p("addtemplate", "window"),
            p("setposition", "0/0/5"),
        ];
        let kids = children(&t);
        assert_eq!(kids.len(), 2);
        assert_eq!(kids[0].0, "door");
        assert!((kids[0].1.translation - glam::Vec3A::new(1.0, 2.0, -3.0)).length() < 1e-6);
        assert!((kids[1].1.translation - glam::Vec3A::new(0.0, 0.0, -5.0)).length() < 1e-6);
        // Rotation applies to the first child only.
        assert!((kids[1].1.matrix3.x_axis - glam::Vec3A::X).length() < 1e-6);
        assert!((kids[0].1.matrix3.x_axis - glam::Vec3A::Z).length() < 1e-5);
    }
}
