//! CPU-side conversion of a loaded level into Bevy assets.

use std::collections::BTreeMap;
use std::time::Instant;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use respawn::model::skin::Skin;
use respawn::model::sm::StandardMesh;
use respawn::model::tm::{TmPartKind, TreeMesh};
use respawn::world::Terrain;
use respawn::{image as rimage, Vfs};
use respawn_level::material::resolve_texture;
use respawn_level::{LevelSettings, LoadedLevel, RsFile, SkinRef};

/// How a mesh part is drawn. Turned into a `StandardMaterial` by the scene.
#[derive(Clone, Debug)]
pub struct MaterialDesc {
    pub texture: Option<usize>,
    pub base_color: [f32; 3],
    pub alpha: AlphaMode,
    pub double_sided: bool,
    pub unlit: bool,
    pub fog: bool,
    pub roughness: f32,
}

impl Default for MaterialDesc {
    fn default() -> Self {
        MaterialDesc {
            texture: None,
            base_color: [0.6; 3],
            alpha: AlphaMode::Opaque,
            double_sided: false,
            unlit: false,
            fog: true,
            roughness: 0.9,
        }
    }
}

/// A placed object: a transform and the (mesh, material) parts to draw.
#[derive(Clone, Debug)]
pub struct PreparedObject {
    pub transform: Transform,
    pub parts: Vec<(usize, usize)>,
    pub name: String,
    /// Placement index of the placed object (shared by all parts of a vehicle).
    pub placement: u32,
}

#[derive(Clone, Debug, Default)]
pub struct PrepareStats {
    pub meshes: usize,
    pub textures: usize,
    pub materials: usize,
    pub missing_textures: BTreeMap<String, usize>,
    pub bad_meshes: BTreeMap<String, String>,
    pub seconds: f32,
}

/// Everything the scene spawns. Plain data: built before the app runs.
#[derive(Resource, Default)]
pub struct Prepared {
    pub meshes: Vec<Mesh>,
    pub images: Vec<Image>,
    pub materials: Vec<MaterialDesc>,
    pub objects: Vec<PreparedObject>,
    /// Terrain tiles: mesh index and material index.
    pub terrain: Vec<(usize, usize)>,
    /// The terrain's tiling detail texture (index into `images`) and per-channel gains
    /// that keep the colour map's average colour when multiplying by it.
    pub terrain_detail: Option<(usize, Vec3)>,
    /// Sky dome parts and the dome's radius in mesh units.
    pub sky: Option<(Vec<(usize, usize)>, f32)>,
    pub settings: LevelSettings,
    pub world_size: f32,
    pub water_level: Option<f32>,
    pub start: Vec3,
    pub name: String,
    pub stats: PrepareStats,
}

/// Decoded textures with full mip chains, shared between materials.
struct Textures {
    paths: Vec<String>,
    index: BTreeMap<String, usize>,
    clamp: Vec<bool>,
}

impl Textures {
    fn add(&mut self, path: String, clamp: bool) -> usize {
        if let Some(&i) = self.index.get(&path) {
            return i;
        }
        self.paths.push(path.clone());
        self.clamp.push(clamp);
        self.index.insert(path, self.paths.len() - 1);
        self.paths.len() - 1
    }
}

pub fn prepare(vfs: &Vfs, level: &LoadedLevel) -> Prepared {
    let t0 = Instant::now();
    let mut out = Prepared {
        settings: level.settings.clone(),
        start: level.start_position(),
        name: level.name.clone(),
        ..Default::default()
    };
    let mut tex = Textures { paths: Vec::new(), index: BTreeMap::new(), clamp: Vec::new() };
    let mut mat_index: BTreeMap<String, usize> = BTreeMap::new();
    let alt = level.settings.texture_alternative_path.as_deref();

    // ---- Meshes: each unique .sm once, parts shared by every instance.
    let mut mesh_parts: BTreeMap<String, Option<Vec<(usize, usize)>>> = BTreeMap::new();
    let mut sky_radius = 1.0;
    // Skinned meshes are converted once per pose: key = mesh + skin + bones.
    let key_of = |mesh: &str, skin: Option<&SkinRef>| match skin {
        Some(s) => format!("{mesh}#{}#{:?}", s.path, s.bones),
        None => mesh.to_string(),
    };
    let mut wanted: Vec<(String, &str, Option<&SkinRef>)> =
        level.instances.iter().map(|i| (key_of(&i.mesh, i.skin.as_ref()), i.mesh.as_str(), i.skin.as_ref())).collect();
    if let Some(s) = &level.settings.sky_mesh {
        wanted.push((s.clone(), s, None));
    }
    let mut skins: BTreeMap<String, Option<Skin>> = BTreeMap::new();
    for (key, path, skin_ref) in wanted {
        if mesh_parts.contains_key(&key) {
            continue;
        }
        let is_sky = level.settings.sky_mesh.as_deref() == Some(path);
        if path.ends_with(".tm") {
            let parts = match TreeMesh::load(vfs, path) {
                Ok(tm) => Some(convert_tree(&tm, vfs, alt, &level.dir, &mut out, &mut tex, &mut mat_index)),
                Err(e) => {
                    out.stats.bad_meshes.insert(path.to_string(), e);
                    None
                }
            };
            mesh_parts.insert(key, parts);
            continue;
        }
        let parts = match StandardMesh::load(vfs, path) {
            Ok(mut sm) => {
                // Pose skinned geometry (tank tracks follow their road wheels).
                if let Some(sr) = skin_ref {
                    let skin = skins.entry(sr.path.clone()).or_insert_with(|| Skin::load(vfs, &sr.path).ok());
                    if let Some(skin) = skin {
                        let bones: Vec<respawn::world::Vec3> =
                            sr.bones.iter().map(|b| respawn::world::Vec3 { x: b[0], y: b[1], z: b[2] }).collect();
                        for lod in &mut sm.lods {
                            for m in &mut lod.materials {
                                for v in &mut m.vertices {
                                    v.position = skin.deform(v.position, &bones);
                                }
                            }
                        }
                    }
                }
                if is_sky {
                    let (a, b) = (sm.bounds_min, sm.bounds_max);
                    sky_radius = [a.x, a.y, a.z, b.x, b.y, b.z].iter().fold(1.0f32, |m, v| m.max(v.abs()));
                }
                let rs = vfs.read_text(&path.replace(".sm", ".rs")).map(|t| RsFile::parse(&t)).unwrap_or_default();
                Some(convert_mesh(&sm, &rs, vfs, alt, &level.dir, is_sky, &mut out, &mut tex, &mut mat_index))
            }
            Err(e) => {
                out.stats.bad_meshes.insert(path.to_string(), e);
                None
            }
        };
        mesh_parts.insert(key, parts);
    }
    if let Some(s) = &level.settings.sky_mesh {
        if let Some(Some(parts)) = mesh_parts.get(s) {
            out.sky = Some((parts.clone(), sky_radius));
        }
    }
    for inst in &level.instances {
        if let Some(Some(parts)) = mesh_parts.get(&key_of(&inst.mesh, inst.skin.as_ref())) {
            if parts.is_empty() {
                continue;
            }
            out.objects.push(PreparedObject {
                transform: Transform::from_matrix(Mat4::from(inst.transform)),
                parts: parts.clone(),
                name: inst.object.clone(),
                placement: inst.placement,
            });
        }
    }

    // ---- Terrain
    if let Some(t) = &level.terrain {
        out.world_size = t.world_size;
        out.water_level = Some(t.water_level);
        build_terrain(t, vfs, &mut out, &mut tex);
        let detail = format!("{}.dds", respawn::path::normalize(&t.detail_tex_name));
        if !t.detail_tex_name.is_empty() && vfs.exists(&detail) {
            out.terrain_detail = Some((tex.add(detail, false), Vec3::ONE));
        }
    }

    // ---- Decode every texture in parallel (the VFS is read serially, decoding is the cost).
    let raw: Vec<Option<Vec<u8>>> = tex.paths.iter().map(|p| vfs.read(p)).collect();
    let mut images: Vec<Option<Image>> = (0..raw.len()).map(|_| None).collect();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).max(1);
    let chunk = raw.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for ((raw, imgs), (paths, clamp)) in
            raw.chunks(chunk).zip(images.chunks_mut(chunk)).zip(tex.paths.chunks(chunk).zip(tex.clamp.chunks(chunk)))
        {
            s.spawn(move || {
                for (((r, img), p), c) in raw.iter().zip(imgs.iter_mut()).zip(paths).zip(clamp) {
                    *img = r.as_ref().and_then(|b| decode(p, b)).map(|i| to_bevy_image(&i, *c));
                }
            });
        }
    });
    for (i, img) in images.into_iter().enumerate() {
        out.images.push(img.unwrap_or_else(|| {
            *out.stats.missing_textures.entry(tex.paths[i].clone()).or_insert(0) += 1;
            to_bevy_image(&checker(), false)
        }));
    }

    // Detail gains: 1 / mean linear value per channel, so detail * gain averages to 1.
    if let Some((i, gain)) = out.terrain_detail.as_mut() {
        if let Some(data) = out.images[*i].data.as_ref() {
            let w = out.images[*i].texture_descriptor.size.width as usize;
            let h = out.images[*i].texture_descriptor.size.height as usize;
            let lin = |b: u8| {
                let c = f32::from(b) / 255.0;
                if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            let n = (w * h).min(data.len() / 4).max(1);
            let sum = data[..n * 4].chunks_exact(4).fold(Vec3::ZERO, |acc, p| acc + Vec3::new(lin(p[0]), lin(p[1]), lin(p[2])));
            let mean = sum / n as f32;
            *gain = Vec3::new(1.0 / mean.x.max(0.02), 1.0 / mean.y.max(0.02), 1.0 / mean.z.max(0.02));
        }
    }

    out.stats.meshes = out.meshes.len();
    out.stats.textures = out.images.len();
    out.stats.materials = out.materials.len();
    out.stats.seconds = t0.elapsed().as_secs_f32();
    out
}

fn decode(path: &str, bytes: &[u8]) -> Option<rimage::Image> {
    if path.ends_with(".tga") {
        rimage::decode_tga(bytes)
    } else {
        rimage::decode_dds(bytes)
    }
}

/// Magenta/black placeholder for textures that don't decode.
fn checker() -> rimage::Image {
    let mut img = rimage::Image::new(8, 8);
    for y in 0..8 {
        for x in 0..8 {
            let on = (x + y) % 2 == 0;
            img.at_mut(x, y).copy_from_slice(&if on { [255, 0, 255, 255] } else { [0, 0, 0, 255] });
        }
    }
    img
}

/// RGBA8 sRGB image with a full box-filtered mip chain and a trilinear,
/// anisotropic sampler (repeat, or clamp for terrain tiles).
fn to_bevy_image(img: &rimage::Image, clamp: bool) -> Image {
    let (mut w, mut h) = (img.width.max(1) as u32, img.height.max(1) as u32);
    let mut data = img.rgba.clone();
    let mut level = img.rgba.clone();
    let mut levels = 1;
    while w > 1 || h > 1 {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let mut sum = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let sx = (x * 2 + dx).min(w - 1);
                        let sy = (y * 2 + dy).min(h - 1);
                        sum += u32::from(level[((sy * w + sx) * 4 + c) as usize]);
                    }
                    next[((y * nw + x) * 4 + c) as usize] = ((sum + 2) / 4) as u8;
                }
            }
        }
        data.extend_from_slice(&next);
        level = next;
        w = nw;
        h = nh;
        levels += 1;
    }
    let mut image = Image::new(
        Extent3d { width: img.width.max(1) as u32, height: img.height.max(1) as u32, depth_or_array_layers: 1 },
        TextureDimension::D2,
        img.rgba.clone(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
    let mode = if clamp { ImageAddressMode::ClampToEdge } else { ImageAddressMode::Repeat };
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: mode,
        address_mode_v: mode,
        address_mode_w: mode,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 16,
        ..default()
    });
    image
}

#[allow(clippy::too_many_arguments)]
fn convert_mesh(
    sm: &StandardMesh,
    rs: &RsFile,
    vfs: &Vfs,
    alt: Option<&str>,
    level_dir: &str,
    is_sky: bool,
    out: &mut Prepared,
    tex: &mut Textures,
    mat_index: &mut BTreeMap<String, usize>,
) -> Vec<(usize, usize)> {
    let Some(lod) = sm.lods.iter().find(|l| !l.is_empty()) else { return Vec::new() };
    let mut parts = Vec::new();
    for m in &lod.materials {
        let tris = m.triangles();
        if m.vertices.is_empty() || tris.is_empty() {
            continue;
        }
        // Refractor is left-handed: negate z and reverse the winding.
        let pos: Vec<[f32; 3]> = m.vertices.iter().map(|v| [v.position.x, v.position.y, -v.position.z]).collect();
        let nrm: Vec<[f32; 3]> = m.vertices.iter().map(|v| [v.normal.x, v.normal.y, -v.normal.z]).collect();
        let uv: Vec<[f32; 2]> = m.vertices.iter().map(|v| v.uv0).collect();
        let idx: Vec<u32> = tris.iter().flat_map(|t| [u32::from(t[0]), u32::from(t[2]), u32::from(t[1])]).collect();
        let mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv)
            .with_inserted_indices(Indices::U32(idx));
        out.meshes.push(mesh);
        let mesh_i = out.meshes.len() - 1;

        let sub = rs.get(&m.name);
        let mut desc = MaterialDesc::default();
        let mut key = String::from("none");
        if let Some(s) = sub {
            if let Some(t) = s.texture() {
                match resolve_texture(vfs, t, alt, Some(level_dir)) {
                    Some(p) => {
                        key = p.clone();
                        desc.texture = Some(tex.add(p, false));
                    }
                    None => *out.stats.missing_textures.entry(t.to_ascii_lowercase()).or_insert(0) += 1,
                }
            }
            let d = s.diffuse();
            desc.base_color = if desc.texture.is_some() { d } else { [d[0] * 0.6, d[1] * 0.6, d[2] * 0.6] };
            desc.double_sided = s.two_sided();
            desc.unlit = !s.lighting();
            desc.alpha = match (s.alpha_test_ref(), s.transparent(), s.blend()) {
                (_, _, Some((src, dst))) if dst.contains("one") && !dst.contains("inv") && src != "bmzero" => AlphaMode::Add,
                (Some(r), _, _) => AlphaMode::Mask(r.clamp(0.05, 0.95)),
                (None, true, _) => AlphaMode::Blend,
                _ => AlphaMode::Opaque,
            };
            if let Some((c, power)) = s.specular() {
                let strength = (c[0] + c[1] + c[2]) / 3.0;
                desc.roughness = (1.0 - strength * (power / 50.0).min(1.0)).clamp(0.35, 0.95);
            }
        }
        if is_sky {
            desc.unlit = true;
            desc.fog = false;
            desc.double_sided = true;
        }
        key = format!("{key}|{:?}|{}|{}|{}|{:?}|{}", desc.alpha, desc.double_sided, desc.unlit, desc.fog, desc.base_color, desc.roughness);
        let mat_i = *mat_index.entry(key).or_insert_with(|| {
            out.materials.push(desc);
            out.materials.len() - 1
        });
        parts.push((mesh_i, mat_i));
    }
    parts
}

/// A tree: one Bevy mesh per part. Textures are named in the `.tm` itself (no `.rs`).
/// Leaf clusters are alpha-tested and double-sided; trunks are opaque.
fn convert_tree(
    tm: &TreeMesh,
    vfs: &Vfs,
    alt: Option<&str>,
    level_dir: &str,
    out: &mut Prepared,
    tex: &mut Textures,
    mat_index: &mut BTreeMap<String, usize>,
) -> Vec<(usize, usize)> {
    let pos: Vec<[f32; 3]> = tm.vertices.iter().map(|v| [v.position.x, v.position.y, -v.position.z]).collect();
    let nrm: Vec<[f32; 3]> = tm
        .vertices
        .iter()
        .map(|v| {
            let n = Vec3::new(v.normal.x, v.normal.y, -v.normal.z);
            if n.length_squared() > 1e-6 { n.normalize().to_array() } else { [0.0, 1.0, 0.0] }
        })
        .collect();
    let uv: Vec<[f32; 2]> = tm.vertices.iter().map(|v| v.uv0).collect();
    let mut parts = Vec::new();
    for part in &tm.parts {
        // Refractor is left-handed: z was negated above, so reverse the winding.
        let idx: Vec<u32> = tm.triangles(part).flat_map(|t| [u32::from(t[0]), u32::from(t[2]), u32::from(t[1])]).collect();
        let mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos.clone())
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm.clone())
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv.clone())
            .with_inserted_indices(Indices::U32(idx));
        out.meshes.push(mesh);
        let mesh_i = out.meshes.len() - 1;

        let leaves = part.kind == TmPartKind::Leaves;
        let mut desc = MaterialDesc { roughness: 0.95, ..default() };
        let mut key = String::from("none");
        match resolve_texture(vfs, &part.texture, alt, Some(level_dir)) {
            Some(p) => {
                key = p.clone();
                desc.texture = Some(tex.add(p, false));
                desc.base_color = [1.0; 3];
            }
            None => *out.stats.missing_textures.entry(part.texture.to_ascii_lowercase()).or_insert(0) += 1,
        }
        if leaves {
            desc.alpha = AlphaMode::Mask(0.5);
            desc.double_sided = true;
        }
        key = format!("tree|{key}|{leaves}");
        let mat_i = *mat_index.entry(key).or_insert_with(|| {
            out.materials.push(desc);
            out.materials.len() - 1
        });
        parts.push((mesh_i, mat_i));
    }
    parts
}

/// Terrain as one mesh per colour-map tile (`<texBaseName>XXxZZ.dds`, XX = column
/// west to east, ZZ = row south to north; a tile's first image row is its south edge).
fn build_terrain(t: &Terrain, vfs: &Vfs, out: &mut Prepared, tex: &mut Textures) {
    let base = respawn::path::normalize(&t.tex_base_name);
    // Tile sets can be sparse (Berlin ships only tx06x06..tx07x07 of an 8x8 grid),
    // so size the grid from the highest tile index present: the next power of two.
    let mut max_index = None;
    for a in 0..32usize {
        for b in 0..32usize {
            if vfs.exists(&format!("{base}{a:02}x{b:02}.dds")) {
                max_index = Some(max_index.unwrap_or(0).max(a).max(b));
            }
        }
    }
    let grid = max_index.map_or(1, |m| (m + 1).next_power_of_two());
    let ws = t.world_size;
    let tile = ws / grid as f32;
    let cell = ws / t.resolution as f32;
    let cells = ((tile / cell).round() as usize).max(1);
    let step = tile / cells as f32;

    for a in 0..grid {
        for b in 0..grid {
            let (x0, z0) = (a as f32 * tile, b as f32 * tile);
            let n = cells + 1;
            let mut pos = Vec::with_capacity(n * n);
            let mut nrm = Vec::with_capacity(n * n);
            let mut uv = Vec::with_capacity(n * n);
            for j in 0..n {
                for i in 0..n {
                    let (x, z) = (x0 + i as f32 * step, z0 + j as f32 * step);
                    let h = t.height_at(x, z);
                    let dx = (t.height_at(x + cell, z) - t.height_at(x - cell, z)) / (2.0 * cell);
                    let dz = (t.height_at(x, z + cell) - t.height_at(x, z - cell)) / (2.0 * cell);
                    pos.push([x, h, -z]);
                    // Normal (-dh/dx, 1, -dh/dz) in Refractor axes, z mirrored.
                    nrm.push(Vec3::new(-dx, 1.0, dz).normalize().to_array());
                    uv.push([i as f32 / cells as f32, j as f32 / cells as f32]);
                }
            }
            let mut idx = Vec::with_capacity(cells * cells * 6);
            for j in 0..cells {
                for i in 0..cells {
                    let v = |i: usize, j: usize| (j * n + i) as u32;
                    let (p00, p10, p01, p11) = (v(i, j), v(i + 1, j), v(i, j + 1), v(i + 1, j + 1));
                    idx.extend_from_slice(&[p00, p10, p01, p10, p11, p01]);
                }
            }
            let mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
                .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
                .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm)
                .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv)
                .with_inserted_indices(Indices::U32(idx));
            out.meshes.push(mesh);
            let path = format!("{base}{a:02}x{b:02}.dds");
            let texture = vfs.exists(&path).then(|| tex.add(path, true));
            // The colour map has the lighting baked in, so terrain is drawn unlit.
            // Tiles the map has no colour map for get a neutral ground colour.
            let base_color = if texture.is_some() { [1.0; 3] } else { [0.42, 0.40, 0.34] };
            out.materials.push(MaterialDesc { texture, base_color, unlit: true, roughness: 1.0, ..default() });
            out.terrain.push((out.meshes.len() - 1, out.materials.len() - 1));
        }
    }
}
