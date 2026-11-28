//! BF1942 particle effects (docs/spec/effects.md): effect bundles start emitters, emitters
//! spawn sprite and mesh particles, and particles are drawn as camera-facing quads or small
//! meshes in a few batched dynamic meshes (one per texture and blend mode).
//!
//! The app starts effects by pushing [`EffectRequest`]s into [`EffectRequests`]. Everything
//! here is visual: it runs per frame, not on the 30 Hz simulation tick.
//!
//! Before the app runs, [`prepare_effects`] decodes every effect texture and mesh from the
//! game archives; insert the result as a resource next to [`EffectsPlugin`].

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use respawn::model::sm::StandardMesh;
use respawn::script::TemplateRegistry;
use respawn::Vfs;
use respawn_level::effects::{Blend, EffectLibrary, Emitter, ParticleLook, ParticleTemplate, Rng, View};
use respawn_level::material::resolve_texture;
use respawn_level::RsFile;

/// Gravity for particles, m/s² (the projectile gravity; spec 5.2).
const GRAVITY: f32 = 10.0;
/// Most particles alive at once; the oldest go first.
const MAX_PARTICLES: usize = 6000;
/// Most decals alive at once.
const MAX_DECALS: usize = 300;
/// A looping emitter in a bundle that never ends stops after this long.
const MAX_LOOP_SECONDS: f32 = 20.0;
/// Depth bias and lift off the surface for decals, against z-fighting.
const DECAL_DEPTH_BIAS: f32 = 2.0;
const DECAL_LIFT: f32 = 0.02;

static TIME_SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();

/// Start an effect bundle: world transform (right-handed; the bundle's up axis is +y and
/// its forward axis -z), velocity for `addEmitterSpeed`, and the camera view it is seen in.
#[derive(Clone, Debug)]
pub struct EffectRequest {
    pub bundle: String,
    pub transform: Transform,
    pub velocity: Vec3,
    /// Seen from the first-person camera: skip third-person-only emitters, and vice versa.
    pub first_person: bool,
    /// Ignore emitter delays (weapon casings started on the shot; spec 6.1).
    pub no_delay: bool,
}

impl EffectRequest {
    pub fn at(bundle: &str, transform: Transform) -> EffectRequest {
        EffectRequest { bundle: bundle.to_ascii_lowercase(), transform, velocity: Vec3::ZERO, first_person: false, no_delay: false }
    }
}

/// Effects to start this frame; drained by the plugin.
#[derive(Resource, Default)]
pub struct EffectRequests(pub Vec<EffectRequest>);

/// Live counts, for the HUD.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct EffectStats {
    pub emitters: usize,
    pub particles: usize,
    pub started: u64,
    pub unknown: u64,
}

/// How a batch is blended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum BatchBlend {
    Add,
    Alpha,
    Opaque,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct BatchKey {
    texture: Option<usize>,
    blend: BatchBlend,
    decal: bool,
    lit: bool,
    two_sided: bool,
}

/// One material of an effect mesh, right-handed, ready to be transformed per particle.
#[derive(Clone, Debug)]
struct MeshPart {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    key: BatchKey,
    colour: [f32; 3],
}

/// Effect templates with their decoded textures and meshes. Built before the app runs.
#[derive(Resource)]
pub struct PreparedEffects {
    pub library: EffectLibrary,
    images: Vec<Image>,
    /// Lower-cased sprite texture name -> image index.
    sprite_textures: HashMap<String, Option<usize>>,
    /// Geometry name -> parts.
    meshes: HashMap<String, Vec<MeshPart>>,
    /// Textures and meshes that were not found.
    pub missing: Vec<String>,
}

/// Decode every texture and mesh the library's particles use.
pub fn prepare_effects(vfs: &Vfs, library: EffectLibrary, geometries: &TemplateRegistry, level_dir: &str) -> PreparedEffects {
    let mut out = PreparedEffects {
        library,
        images: Vec::new(),
        sprite_textures: HashMap::new(),
        meshes: HashMap::new(),
        missing: Vec::new(),
    };
    let mut by_path: HashMap<String, Option<usize>> = HashMap::new();
    let mut load_texture = |path: &str, images: &mut Vec<Image>| -> Option<usize> {
        *by_path.entry(path.to_string()).or_insert_with(|| {
            let bytes = vfs.read(path)?;
            let img = crate::prepare::decode(path, &bytes)?;
            images.push(crate::prepare::to_bevy_image(&img, true));
            Some(images.len() - 1)
        })
    };
    let particles: Vec<ParticleTemplate> = out.library.particles.values().cloned().collect();
    for p in &particles {
        match &p.look {
            ParticleLook::Sprite(s) => {
                let key = s.texture.to_ascii_lowercase();
                if out.sprite_textures.contains_key(&key) {
                    continue;
                }
                let idx = resolve_texture(vfs, &format!("texture/{key}"), None, Some(level_dir)).and_then(|path| load_texture(&path, &mut out.images));
                if idx.is_none() {
                    out.missing.push(format!("texture {key}"));
                }
                out.sprite_textures.insert(key, idx);
            }
            ParticleLook::Mesh(m) => {
                if out.meshes.contains_key(&m.geometry) {
                    continue;
                }
                let file = geometries
                    .get(&m.geometry)
                    .and_then(|g| g.find("file"))
                    .and_then(|p| p.args.first().cloned())
                    .unwrap_or_else(|| m.geometry.clone());
                let path = respawn_level::level::mesh_candidates(&file, level_dir).into_iter().find(|c| vfs.exists(c));
                let parts = path
                    .and_then(|path| {
                        let sm = StandardMesh::load(vfs, &path).ok()?;
                        let rs = vfs.read_text(&path.replace(".sm", ".rs")).map(|t| RsFile::parse(&t)).unwrap_or_default();
                        let decal = m.geometry.starts_with("decal");
                        Some(mesh_parts(&sm, &rs, vfs, level_dir, decal, &mut |p, imgs| load_texture(p, imgs), &mut out.images))
                    })
                    .unwrap_or_default();
                if parts.is_empty() {
                    out.missing.push(format!("mesh {}", m.geometry));
                }
                out.meshes.insert(m.geometry.clone(), parts);
            }
        }
    }
    out
}

fn mesh_parts(
    sm: &StandardMesh,
    rs: &RsFile,
    vfs: &Vfs,
    level_dir: &str,
    decal: bool,
    load_texture: &mut dyn FnMut(&str, &mut Vec<Image>) -> Option<usize>,
    images: &mut Vec<Image>,
) -> Vec<MeshPart> {
    let Some(lod) = sm.lods.iter().find(|l| !l.is_empty()) else { return Vec::new() };
    let mut parts = Vec::new();
    for m in &lod.materials {
        let tris = m.triangles();
        if m.vertices.is_empty() || tris.is_empty() {
            continue;
        }
        let sub = rs.get(&m.name);
        let texture = sub
            .and_then(|s| s.texture())
            .and_then(|t| resolve_texture(vfs, t, None, Some(level_dir)))
            .and_then(|p| load_texture(&p, images));
        let blend = match sub.and_then(|s| s.blend()) {
            Some((_, dst)) if dst.contains("one") && !dst.contains("inv") => BatchBlend::Add,
            _ if sub.is_some_and(|s| s.transparent()) => BatchBlend::Alpha,
            _ => BatchBlend::Opaque,
        };
        let lit = sub.is_some_and(|s| s.lighting()) && blend == BatchBlend::Opaque;
        let two_sided = sub.is_some_and(|s| s.two_sided()) || decal;
        let colour = sub.map_or([1.0; 3], |s| s.diffuse());
        // Refractor is left-handed: negate z and reverse the winding.
        parts.push(MeshPart {
            positions: m.vertices.iter().map(|v| Vec3::new(v.position.x, v.position.y, -v.position.z)).collect(),
            normals: m.vertices.iter().map(|v| Vec3::new(v.normal.x, v.normal.y, -v.normal.z)).collect(),
            uvs: m.vertices.iter().map(|v| v.uv0).collect(),
            indices: tris.iter().flat_map(|t| [u32::from(t[0]), u32::from(t[2]), u32::from(t[1])]).collect(),
            key: BatchKey { texture, blend, decal, lit, two_sided },
            // Decals are lit in game; unlit here, so give them a typical lit brightness.
            colour: if decal { [colour[0].max(0.6), colour[1].max(0.6), colour[2].max(0.6)] } else { colour },
        });
    }
    parts
}

pub struct EffectsPlugin;

/// The effect systems (PostUpdate, after transform propagation). Push requests before it.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EffectSystems;

impl Plugin for EffectsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EffectRequests>()
            .init_resource::<EffectStats>()
            .configure_sets(PostUpdate, EffectSystems.after(TransformSystems::Propagate))
            .add_systems(Startup, setup)
            .add_systems(PostUpdate, (start_requested, simulate, draw).chain().in_set(EffectSystems));
    }
}

struct EmitterInst {
    def: usize,
    particle: usize,
    transform: Transform,
    velocity: Vec3,
    delay: f32,
    ttl: f32,
    age: f32,
    next: f32,
    /// Time left before the owning bundle ends it.
    budget: f32,
}

struct ParticleInst {
    template: usize,
    position: Vec3,
    velocity: Vec3,
    age: f32,
    ttl: f32,
    size: f32,
    gravity: f32,
    drag: f32,
    /// Sprites: roll (rad) and roll speed (rad/s). Meshes: orientation and spin (rad/s, local).
    roll: f32,
    roll_speed: f32,
    xy_ratio: f32,
    frame: f32,
    frame_speed: f32,
    rotation: Quat,
    spin: Vec3,
}

#[derive(Resource)]
struct EffectsState {
    rng: Rng,
    emitters_def: Vec<Emitter>,
    emitter_index: HashMap<String, usize>,
    particle_def: Vec<ParticleTemplate>,
    particle_index: HashMap<String, usize>,
    /// Per particle template: its sprite batch, or its mesh parts.
    sprite_key: Vec<Option<BatchKey>>,
    mesh_parts: Vec<Vec<MeshPart>>,
    textures: Vec<Handle<Image>>,
    emitters: Vec<EmitterInst>,
    particles: Vec<ParticleInst>,
    batches: HashMap<BatchKey, (Entity, Handle<Mesh>)>,
    time: f32,
}

fn setup(mut commands: Commands, prepared: Option<ResMut<PreparedEffects>>, mut images: ResMut<Assets<Image>>) {
    let Some(mut prepared) = prepared else { return };
    let textures: Vec<Handle<Image>> = std::mem::take(&mut prepared.images).into_iter().map(|i| images.add(i)).collect();
    let lib = &prepared.library;
    let mut emitters_def = Vec::new();
    let mut emitter_index = HashMap::new();
    for (k, e) in &lib.emitters {
        emitter_index.insert(k.clone(), emitters_def.len());
        emitters_def.push(e.clone());
    }
    let mut particle_def = Vec::new();
    let mut particle_index = HashMap::new();
    let mut sprite_key = Vec::new();
    let mut mesh_parts = Vec::new();
    for (k, p) in &lib.particles {
        particle_index.insert(k.clone(), particle_def.len());
        match &p.look {
            ParticleLook::Sprite(s) => {
                let texture = prepared.sprite_textures.get(&s.texture.to_ascii_lowercase()).copied().flatten();
                let blend = if s.blend == Blend::Additive { BatchBlend::Add } else { BatchBlend::Alpha };
                sprite_key.push(Some(BatchKey { texture, blend, decal: false, lit: false, two_sided: true }));
                mesh_parts.push(Vec::new());
            }
            ParticleLook::Mesh(m) => {
                sprite_key.push(None);
                mesh_parts.push(prepared.meshes.get(&m.geometry).cloned().unwrap_or_default());
            }
        }
        particle_def.push(p.clone());
    }
    commands.insert_resource(EffectsState {
        rng: Rng::new(0x9e37_79b9_7f4a_7c15),
        emitters_def,
        emitter_index,
        particle_def,
        particle_index,
        sprite_key,
        mesh_parts,
        textures,
        emitters: Vec::new(),
        particles: Vec::new(),
        batches: HashMap::new(),
        time: 0.0,
    });
}

/// Flatten requested bundles into emitter instances.
fn start_requested(
    mut requests: ResMut<EffectRequests>,
    prepared: Option<Res<PreparedEffects>>,
    state: Option<ResMut<EffectsState>>,
    mut stats: ResMut<EffectStats>,
    cams: Query<&GlobalTransform, With<Camera3d>>,
) {
    let (Some(prepared), Some(mut state)) = (prepared, state) else {
        requests.0.clear();
        return;
    };
    let cam = cams.iter().next().map_or(Vec3::ZERO, |c| c.translation());
    for r in std::mem::take(&mut requests.0) {
        let before = state.emitters.len();
        start(&prepared.library, &mut state, &r, &r.bundle, r.transform, f32::INFINITY, cam, 0);
        respawn::log_debug!("effect {} at {:.1}: {} emitters", r.bundle, r.transform.translation, state.emitters.len() - before);
        if state.emitters.len() == before && !prepared.library.bundles.contains_key(&r.bundle) && !state.emitter_index.contains_key(&r.bundle) {
            stats.unknown += 1;
        } else {
            stats.started += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn start(lib: &EffectLibrary, state: &mut EffectsState, r: &EffectRequest, name: &str, at: Transform, budget: f32, cam: Vec3, depth: usize) {
    if depth > 8 {
        return;
    }
    if let Some(b) = lib.bundles.get(name) {
        let ttl = b.time_to_live.sample(&mut state.rng);
        let budget = if ttl > 0.0 { budget.min(ttl) } else { budget };
        for c in &b.children {
            let child = at * Transform::from_matrix(Mat4::from(c.transform));
            start(lib, state, r, &c.template, child, budget, cam, depth + 1);
        }
        return;
    }
    let Some(&def) = state.emitter_index.get(name) else { return };
    let e = &state.emitters_def[def];
    let Some(&particle) = state.particle_index.get(&e.template) else { return };
    match e.view {
        View::FirstPerson if !r.first_person => return,
        View::ThirdPerson if r.first_person => return,
        _ => {}
    }
    if at.translation.distance_squared(cam) > e.lod_distance * e.lod_distance {
        return;
    }
    if e.start_probability < 1.0 && state.rng.next_f32() >= e.start_probability {
        return;
    }
    let delay = if r.no_delay { 0.0 } else { e.delay.sample(&mut state.rng).max(0.0) };
    let ttl = e.time_to_live.sample(&mut state.rng);
    let budget = if e.looping && !budget.is_finite() { MAX_LOOP_SECONDS } else { budget };
    let velocity = if e.add_emitter_speed { r.velocity * e.emitter_speed_scale } else { Vec3::ZERO };
    state.emitters.push(EmitterInst { def, particle, transform: at, velocity, delay, ttl, age: 0.0, next: 0.0, budget });
}

fn simulate(time: Res<Time>, state: Option<ResMut<EffectsState>>, mut stats: ResMut<EffectStats>) {
    let Some(mut state) = state else { return };
    // `RESPAWN_FX_TIMESCALE` slows effects down, to look at short flashes in screenshots.
    let scale = *TIME_SCALE.get_or_init(|| std::env::var("RESPAWN_FX_TIMESCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0f32));
    let dt = time.delta_secs().min(0.1) * scale;
    if !dt.is_finite() || dt < 0.0 {
        return;
    }
    let st = &mut *state;
    st.time += dt;

    // Emitters (spec 4.2). Keep emitter order for RNG draws and particle limits.
    let defs = &st.particle_def;
    let mut spawned = Vec::new();
    st.emitters.retain_mut(|em| {
        let def = &st.emitters_def[em.def];
        let particle_def = &defs[em.particle];
        em.advance(def, &mut st.rng, dt, |em, rng, elapsed| {
            let mut particle = spawn_particle(particle_def, em.particle, def, em, rng);
            if advance_particle(&mut particle, particle_def, elapsed) {
                spawned.push(particle);
            }
        })
    });

    // Particles (spec 5.2).
    st.particles.retain_mut(|p| {
        let def = &defs[p.template];
        advance_particle(p, def, dt)
    });
    st.particles.extend(spawned);
    // Budgets: drop the oldest decals, then the oldest particles.
    let decal = |p: &ParticleInst| st.mesh_parts[p.template].first().is_some_and(|m| m.key.decal);
    let decals = st.particles.iter().filter(|p| decal(p)).count();
    if decals > MAX_DECALS {
        let mut extra = decals - MAX_DECALS;
        st.particles.retain(|p| {
            if extra > 0 && decal(p) {
                extra -= 1;
                false
            } else {
                true
            }
        });
    }
    if st.particles.len() > MAX_PARTICLES {
        let extra = st.particles.len() - MAX_PARTICLES;
        st.particles.drain(..extra);
    }
    stats.emitters = st.emitters.len();
    stats.particles = st.particles.len();
}

impl EmitterInst {
    fn advance(
        &mut self,
        def: &Emitter,
        rng: &mut Rng,
        dt: f32,
        mut emit: impl FnMut(&Self, &mut Rng, f32),
    ) -> bool {
        let mut remaining = dt.min(self.budget);
        let after_budget = dt - remaining;
        let budget_ends = self.budget <= dt;
        self.budget -= dt;

        let mut emitted = 0;
        // Bound cycle resets independently of the per-frame emission cap.
        for _ in 0..256 {
            if self.delay > remaining {
                self.delay -= remaining;
                return !budget_ends;
            }
            remaining -= self.delay;
            self.delay = 0.0;

            let end_age = self.age + remaining;
            while emitted < 256 && self.next <= end_age && self.next < self.ttl {
                // A finite bundle budget, like the cycle lifetime, excludes its endpoint.
                let until_birth = (self.next - self.age).max(0.0);
                if budget_ends && until_birth >= remaining {
                    break;
                }
                let elapsed = after_budget + (remaining - until_birth).max(0.0);
                emit(self, rng, elapsed);
                emitted += 1;
                let rate = def.intensity.sample(rng).abs() * def.intensity_over_time.at(self.next / self.ttl)[0];
                let interval = if rate.is_finite() && rate > 1e-6 { 1.0 / rate } else { 100.0 };
                self.next += interval;
            }
            if end_age < self.ttl || (budget_ends && end_age == self.ttl) {
                self.age = end_age;
                return !budget_ends;
            }
            if !def.looping {
                return false;
            }

            remaining -= (self.ttl - self.age).max(0.0);
            self.delay = def.delay.sample(rng).max(0.0);
            self.ttl = def.time_to_live.sample(rng).max(0.01);
            self.age = 0.0;
            self.next = 0.0;
        }
        !budget_ends
    }
}

fn advance_particle(p: &mut ParticleInst, d: &ParticleTemplate, dt: f32) -> bool {
    p.age += dt;
    if p.age >= p.ttl {
        return false;
    }
    let t = p.age / p.ttl;
    p.velocity.y -= GRAVITY * p.gravity * d.gravity_over_time.at(t)[0] * dt;
    let drag = p.drag * d.drag_over_time.at(t)[0];
    if drag > 0.0 {
        p.velocity /= 1.0 + drag * dt;
    }
    p.position += p.velocity * dt;
    match &d.look {
        ParticleLook::Sprite(s) => {
            p.roll += p.roll_speed * s.rotation_speed_over_time.at(t)[0] * dt;
            p.frame += p.frame_speed * dt;
        }
        ParticleLook::Mesh(_) => {
            if p.spin != Vec3::ZERO {
                p.rotation = (p.rotation * Quat::from_scaled_axis(p.spin * dt)).normalize();
            }
        }
    }
    true
}

/// One particle at the emitter (spec 4.3).
fn spawn_particle(d: &ParticleTemplate, index: usize, e: &Emitter, em: &EmitterInst, rng: &mut Rng) -> ParticleInst {
    let axes = |c: &[respawn_level::effects::Crd; 3], rng: &mut Rng| Vec3::new(c[0].sample(rng), c[1].sample(rng), -c[2].sample(rng));
    let rot = em.transform.rotation;
    let position = em.transform.translation + rot * (axes(&e.relative_position, rng) * em.transform.scale);
    let velocity = rot * axes(&e.positional_speed, rng) + em.velocity;
    let mut p = ParticleInst {
        template: index,
        position,
        velocity,
        age: 0.0,
        ttl: d.time_to_live.sample(rng).max(0.001),
        size: d.size.sample(rng).abs(),
        gravity: d.gravity.sample(rng),
        drag: d.drag.sample(rng).max(0.0),
        roll: 0.0,
        roll_speed: 0.0,
        xy_ratio: 1.0,
        frame: 0.0,
        frame_speed: 0.0,
        rotation: rot,
        spin: Vec3::ZERO,
    };
    match &d.look {
        ParticleLook::Sprite(s) => {
            p.roll = s.init_rotation.sample(rng).to_radians();
            p.roll_speed = s.rotation_speed.sample(rng).to_radians();
            p.xy_ratio = s.xy_ratio.sample(rng);
            p.frame = s.init_frame.sample(rng).max(0.0);
            p.frame_speed = s.animation_speed.sample(rng);
        }
        ParticleLook::Mesh(_) => {
            let roll = e.start_rotation.sample(rng).to_radians();
            p.rotation = rot * Quat::from_rotation_z(roll);
            p.spin = axes(&e.rotational_speed, rng) * std::f32::consts::PI / 180.0;
        }
    }
    p
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Default)]
struct Geometry {
    pos: Vec<[f32; 3]>,
    nrm: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
    col: Vec<[f32; 4]>,
    idx: Vec<u32>,
    /// Sort key (camera distance) and the vertex/index range of each item, for alpha sorting.
    items: Vec<(f32, std::ops::Range<usize>)>,
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    state: Option<ResMut<EffectsState>>,
    cams: Query<(&GlobalTransform, Option<&DistanceFog>), With<Camera3d>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut batch_q: Query<(&mut Transform, &mut Visibility)>,
) {
    let Some(mut state) = state else { return };
    let Some((cam, fog)) = cams.iter().next() else { return };
    let eye = cam.translation();
    let (right, up) = (cam.right().as_vec3(), cam.up().as_vec3());
    let fog_linear = fog.and_then(|f| match f.falloff {
        FogFalloff::Linear { start, end } => Some((start, end)),
        _ => None,
    });
    // Additive particles fade to nothing in fog instead of to the fog colour (spec 5.3).
    let fog_fade = |p: Vec3| fog_linear.map_or(1.0, |(s, e)| ((e - p.distance(eye)) / (e - s).max(1e-3)).clamp(0.0, 1.0));

    let st = &mut *state;
    let mut batches: HashMap<BatchKey, Geometry> = HashMap::new();
    for p in &st.particles {
        let d = &st.particle_def[p.template];
        let t = p.age / p.ttl;
        let size = p.size * d.size_over_time.at(t)[0];
        let dist = p.position.distance(eye);
        match (&d.look, st.sprite_key[p.template]) {
            (ParticleLook::Sprite(s), Some(key)) => {
                let [r, g, b, a] = s.colour_over_time.at(t);
                let mut col = [srgb_to_linear(r / 255.0), srgb_to_linear(g / 255.0), srgb_to_linear(b / 255.0), (a / 255.0).clamp(0.0, 1.0)];
                if key.blend == BatchBlend::Add {
                    col[3] *= fog_fade(p.position);
                }
                if col[3] <= 0.002 || size <= 0.0 {
                    continue;
                }
                let w = size * 0.5;
                let h = w * p.xy_ratio * s.xy_ratio_over_time.at(t)[0];
                let (sin, cos) = p.roll.sin_cos();
                let rx = (right * cos + up * sin) * w;
                let uy = (up * cos - right * sin) * h;
                let n = s.frames.max(1);
                let f = (p.frame.floor() as i64).rem_euclid(i64::from(n)) as f32;
                let (u0, u1) = (f / n as f32, (f + 1.0) / n as f32);
                let geo = batches.entry(key).or_default();
                let base = geo.pos.len() as u32;
                let i0 = geo.idx.len();
                for (c, uv) in [(-rx - uy, [u0, 1.0]), (rx - uy, [u1, 1.0]), (rx + uy, [u1, 0.0]), (-rx + uy, [u0, 0.0])] {
                    geo.pos.push((p.position + c).into());
                    geo.nrm.push((eye - p.position).normalize_or_zero().into());
                    geo.uv.push(uv);
                    geo.col.push(col);
                }
                geo.idx.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                geo.items.push((dist, i0..geo.idx.len()));
            }
            (ParticleLook::Mesh(m), _) => {
                let alpha = m.alpha_over_time.at(t)[0].clamp(0.0, 1.0);
                if alpha <= 0.002 {
                    continue;
                }
                // Decals sit a little off the surface (their up axis is the normal).
                let decal = st.mesh_parts[p.template].first().is_some_and(|m| m.key.decal);
                let at = if decal { p.position + p.rotation * Vec3::Y * DECAL_LIFT } else { p.position };
                let affine = Mat4::from_scale_rotation_translation(m.size_modifier * size.max(1e-4), p.rotation, at);
                for part in &st.mesh_parts[p.template] {
                    let mut a = alpha;
                    if part.key.blend == BatchBlend::Add {
                        a *= fog_fade(p.position);
                    }
                    let col = [srgb_to_linear(part.colour[0]), srgb_to_linear(part.colour[1]), srgb_to_linear(part.colour[2]), a];
                    let geo = batches.entry(part.key).or_default();
                    let base = geo.pos.len() as u32;
                    let i0 = geo.idx.len();
                    for (i, v) in part.positions.iter().enumerate() {
                        geo.pos.push(affine.transform_point3(*v).into());
                        geo.nrm.push((p.rotation * part.normals[i]).into());
                        geo.uv.push(part.uvs[i]);
                        geo.col.push(col);
                    }
                    geo.idx.extend(part.indices.iter().map(|i| base + i));
                    geo.items.push((dist, i0..geo.idx.len()));
                }
            }
            _ => {}
        }
    }

    // Hide batches with nothing to draw.
    for (key, (e, _)) in &st.batches {
        if !batches.contains_key(key) {
            if let Ok((_, mut v)) = batch_q.get_mut(*e) {
                *v = Visibility::Hidden;
            }
        }
    }
    for (key, mut geo) in batches {
        if geo.pos.is_empty() {
            continue;
        }
        // Back to front inside alpha batches.
        if key.blend == BatchBlend::Alpha {
            geo.items.sort_by(|a, b| b.0.total_cmp(&a.0));
            let idx: Vec<u32> = geo.items.iter().flat_map(|(_, r)| geo.idx[r.clone()].iter().copied()).collect();
            geo.idx = idx;
        }
        // Vertices relative to their centroid, so batches sort among other transparent things.
        let centre = geo.pos.iter().fold(Vec3::ZERO, |a, p| a + Vec3::from(*p)) / geo.pos.len() as f32;
        let pos: Vec<[f32; 3]> = geo.pos.iter().map(|p| (Vec3::from(*p) - centre).into()).collect();
        let mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, geo.nrm)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, geo.uv)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, geo.col)
            .with_inserted_indices(Indices::U32(geo.idx));
        if let Some((e, h)) = st.batches.get(&key) {
            if let Some(mut m) = meshes.get_mut(h) {
                *m = mesh;
            }
            if let Ok((mut tr, mut v)) = batch_q.get_mut(*e) {
                tr.translation = centre;
                *v = Visibility::Visible;
            }
            continue;
        }
        let handle = meshes.add(mesh);
        let material = materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: key.texture.and_then(|i| st.textures.get(i).cloned()),
            unlit: !key.lit,
            alpha_mode: match key.blend {
                BatchBlend::Add => AlphaMode::Add,
                BatchBlend::Alpha => AlphaMode::Blend,
                BatchBlend::Opaque => AlphaMode::Mask(0.5),
            },
            double_sided: key.two_sided,
            cull_mode: if key.two_sided { None } else { StandardMaterial::default().cull_mode },
            fog_enabled: key.blend != BatchBlend::Add,
            depth_bias: if key.decal { DECAL_DEPTH_BIAS } else { 0.0 },
            perceptual_roughness: 0.8,
            ..default()
        });
        let e = commands
            .spawn((
                Mesh3d(handle.clone()),
                MeshMaterial3d(material),
                Transform::from_translation(centre),
                Visibility::Visible,
                NoFrustumCulling,
                NotShadowCaster,
                NotShadowReceiver,
                Name::new("effect batch"),
            ))
            .id();
        st.batches.insert(key, (e, handle));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use respawn_level::effects::{Crd, Curve, MeshParticle};

    fn emitter(ttl: f32, delay: f32, looping: bool) -> (EmitterInst, Emitter) {
        let zero = Crd::constant(0.0);
        let instance = EmitterInst {
            def: 0,
            particle: 0,
            transform: Transform::IDENTITY,
            velocity: Vec3::ZERO,
            delay,
            ttl,
            age: 0.0,
            next: 0.0,
            budget: f32::INFINITY,
        };
        let def = Emitter {
            name: String::new(),
            template: String::new(),
            time_to_live: Crd::constant(ttl),
            delay: Crd::constant(delay),
            intensity: Crd::constant(64.0),
            intensity_over_time: Curve::flat([1.0]),
            relative_position: [zero; 3],
            positional_speed: [zero; 3],
            rotational_speed: [zero; 3],
            start_rotation: zero,
            add_emitter_speed: false,
            emitter_speed_scale: 0.0,
            looping,
            start_probability: 1.0,
            lod_distance: 100.0,
            view: View::Both,
        };
        (instance, def)
    }

    #[test]
    fn emits_due_particles_before_lifetime_or_bundle_budget_expires() {
        for (ttl, budget) in [(3.0 / 64.0, f32::INFINITY), (1.0, 3.0 / 64.0)] {
            let (mut em, def) = emitter(ttl, 0.0, false);
            em.budget = budget;
            let mut rng = Rng::new(1);
            let mut ages = Vec::new();
            assert!(em.advance(&def, &mut rng, 1.0 / 64.0, |_, _, age| ages.push(age)));
            assert_eq!(ages, [1.0 / 64.0, 0.0]);
            ages.clear();
            assert!(!em.advance(&def, &mut rng, 4.0 / 64.0, |_, _, age| ages.push(age)));
            assert_eq!(ages, [3.0 / 64.0]);
        }
    }

    #[test]
    fn loop_drains_previous_cycle_and_consumes_reset_delay_in_same_frame() {
        let (mut em, def) = emitter(2.0 / 64.0, 1.0 / 64.0, true);
        let mut ages = Vec::new();
        assert!(em.advance(&def, &mut Rng::new(1), 5.0 / 64.0, |_, _, age| ages.push(age)));
        assert_eq!(ages, [4.0 / 64.0, 3.0 / 64.0, 1.0 / 64.0, 0.0]);
    }

    #[test]
    fn particle_moves_and_ages_only_after_its_scheduled_birth() {
        let (mut em, def) = emitter(1.0, 3.0 / 64.0, false);
        em.velocity = Vec3::X;
        let particle_def = ParticleTemplate {
            name: String::new(),
            time_to_live: Crd::constant(2.0 / 64.0),
            size: Crd::constant(1.0),
            size_over_time: Curve::flat([1.0]),
            gravity: Crd::constant(0.0),
            gravity_over_time: Curve::flat([1.0]),
            drag: Crd::constant(0.0),
            drag_over_time: Curve::flat([1.0]),
            look: ParticleLook::Mesh(MeshParticle {
                geometry: String::new(),
                size_modifier: Vec3::ONE,
                alpha_over_time: Curve::flat([1.0]),
            }),
        };
        let mut particles = Vec::new();
        assert!(em.advance(&def, &mut Rng::new(1), 4.0 / 64.0, |em, rng, age| {
            let mut particle = spawn_particle(&particle_def, 0, &def, em, rng);
            assert!(advance_particle(&mut particle, &particle_def, age));
            particles.push((particle.age, particle.position.x));
        }));
        assert_eq!(particles, [(1.0 / 64.0, 1.0 / 64.0), (0.0, 0.0)]);
    }
}
