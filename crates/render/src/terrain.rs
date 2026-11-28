//! Terrain material: the colour map times a tiling detail texture (`terrain.wesl`).

use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;

/// Terrain tiles use this material.
pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, TerrainDetail>;

/// How many times the detail texture repeats per metre (one repeat every 8 m).
pub const DETAIL_REPEAT_PER_METRE: f32 = 1.0 / 8.0;
/// How strongly the detail modulates the colour map (1 = fully).
pub const DETAIL_STRENGTH: f32 = 0.55;
/// Distance at which the detail has faded out completely, metres.
pub const DETAIL_FADE_DISTANCE: f32 = 120.0;
/// The second detail layer repeats this much slower (breaks up the tiling).
pub const DETAIL_SECOND_SCALE: f32 = 0.217;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct TerrainDetail {
    /// x: repeats per metre; y, z, w: red, green, blue gains (1 / the detail texture's mean).
    #[uniform(100)]
    pub params: Vec4,
    /// x: detail strength (0..1), y: fade-out distance in metres, z: second-scale multiplier.
    #[uniform(100)]
    pub blend: Vec4,
    #[texture(101)]
    #[sampler(102)]
    pub detail: Option<Handle<Image>>,
}

impl MaterialExtension for TerrainDetail {
    fn fragment_shader() -> ShaderRef {
        "embedded://respawn_render/terrain.wesl".into()
    }
}

/// Static objects with a baked object lightmap use this material.
pub type LightmappedMaterial = ExtendedMaterial<StandardMaterial, Lightmapped>;

/// Gain on BF1942 object lightmaps. The original modulates texture x lightmap x 2 in
/// gamma space; with sRGB-sampled (linear) values that is lightmap x 2^2.2.
pub const LIGHTMAP_GAIN: f32 = 4.6;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct Lightmapped {
    /// x: gain.
    #[uniform(100)]
    pub params: Vec4,
    #[texture(101)]
    #[sampler(102)]
    pub lightmap: Option<Handle<Image>>,
}

impl MaterialExtension for Lightmapped {
    fn fragment_shader() -> ShaderRef {
        "embedded://respawn_render/lightmapped.wesl".into()
    }
}

/// Objects without a baked lightmap (props, trees, vehicles, soldiers) use this material:
/// BF1942's fixed-function vertex lighting instead of physically based shading.
pub type VertexLitMaterial = ExtendedMaterial<StandardMaterial, VertexLit>;

/// `texture x (ambient + diffuse x max(N.L, 0) x sun) x 2`, in gamma space, with
/// `renderer.ambientColor` and `renderer.diffuseColor`. The x2 is the same double-strength
/// blend as the object lightmaps: a level with ambient 0.12 and diffuse 0.4 draws its
/// dark sides at 0.24 and faces toward the sun at about 1.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct VertexLit {
    /// rgb: `renderer.ambientColor` + `renderer.globalAmbientColor`; w: 1 to light as if
    /// facing the sun (tree leaves).
    #[uniform(100)]
    pub ambient: Vec4,
    /// rgb: `renderer.diffuseColor`; w: how much sun reaches the object (0 in baked shadow).
    #[uniform(100)]
    pub diffuse: Vec4,
    /// xyz: direction toward the sun (world, right-handed); w: overall gain (2).
    #[uniform(100)]
    pub sun: Vec4,
}

impl MaterialExtension for VertexLit {
    fn fragment_shader() -> ShaderRef {
        "embedded://respawn_render/vertexlit.wesl".into()
    }
}

/// The level's fixed-function light, for building [`VertexLitMaterial`]s.
#[derive(Resource, Clone, Copy, Debug)]
pub struct VertexLighting {
    pub ambient: Vec3,
    pub diffuse: Vec3,
    /// Direction toward the sun, right-handed.
    pub sun: Vec3,
}

/// Gain of BF1942's vertex lighting (double-strength modulate).
pub const VERTEX_LIGHT_GAIN: f32 = 2.0;

impl VertexLighting {
    /// A vertex-lit copy of `base` with `sun` (0..1) of the sun reaching it.
    pub fn material(&self, base: StandardMaterial, sun: f32) -> VertexLitMaterial {
        VertexLitMaterial { base, extension: self.extension(sun, false) }
    }
    pub fn extension(&self, sun: f32, flat: bool) -> VertexLit {
        VertexLit {
            ambient: self.ambient.extend(if flat { 1.0 } else { 0.0 }),
            diffuse: self.diffuse.extend(sun),
            sun: self.sun.normalize_or(Vec3::Y).extend(VERTEX_LIGHT_GAIN),
        }
    }
}
