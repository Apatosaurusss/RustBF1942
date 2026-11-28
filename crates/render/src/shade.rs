//! Baked terrain shadow on moving things (vehicles, soldiers). Each frame, entities with
//! [`ShadowTinted`] lose their sun term where the level's shadow mask
//! (`LightmapShadowBits.lsb`) says the ground under them is in shadow.

use bevy::prelude::*;
use respawn::shadowbits::ShadowBits;

use crate::terrain::VertexLitMaterial;

/// The level's shadow mask.
#[derive(Resource)]
pub struct ShadowMask {
    pub bits: ShadowBits,
}

impl ShadowMask {
    /// How much sun reaches world point `p` (right-handed): 1 in the open, 0 in shadow.
    /// Samples the centre and four points around it so edges blend.
    pub fn sun_at(&self, p: Vec3) -> f32 {
        let (x, z) = (p.x, -p.z);
        const R: f32 = 0.8;
        [(0.0, 0.0), (R, 0.0), (-R, 0.0), (0.0, R), (0.0, -R)]
            .iter()
            .filter(|(dx, dz)| !self.bits.in_shadow(x + dx, z + dz))
            .count() as f32
            / 5.0
    }
}

/// An entity whose own vertex-lit materials follow the shadow mask.
#[derive(Component)]
pub struct ShadowTinted {
    pub materials: Vec<Handle<VertexLitMaterial>>,
    /// The sun factor last applied.
    pub applied: f32,
}

impl ShadowTinted {
    pub fn new(materials: Vec<Handle<VertexLitMaterial>>) -> Self {
        ShadowTinted { materials, applied: 1.0 }
    }
}

pub fn update_shadow_tint(
    mask: Option<Res<ShadowMask>>,
    mut tinted: Query<(&GlobalTransform, &mut ShadowTinted)>,
    mut materials: ResMut<Assets<VertexLitMaterial>>,
) {
    let Some(mask) = mask else { return };
    for (t, mut s) in &mut tinted {
        let k = mask.sun_at(t.translation());
        if (k - s.applied).abs() < 0.01 {
            continue;
        }
        s.applied = k;
        for h in &s.materials {
            if let Some(mut m) = materials.get_mut(h) {
                m.extension.diffuse.w = k;
            }
        }
    }
}
