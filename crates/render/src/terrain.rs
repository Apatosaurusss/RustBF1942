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
