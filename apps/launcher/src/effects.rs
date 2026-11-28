//! Combat -> BF1942 effects: turns [`FxEvent`]s from `combat` into effect requests for
//! `respawn_render::effects` (docs/spec/effects.md section 6).
//!
//! - A shot starts the weapon's own effect children (muzzle flash, casings) at their
//!   `setPosition` on the held weapon model.
//! - An impact starts the material cell's effect at the hit, up axis on the surface normal.
//! - A destroyed vehicle starts its `addArmorEffect 0 ...` effects.

use bevy::prelude::*;
use respawn::Vfs;
use respawn_sim::collision::HitKind;
use respawn_level::effects::EffectLibrary;
use respawn_level::LoadedLevel;
use respawn_render::{prepare_effects, EffectRequest, EffectRequests, EffectSystems, HeldWeapon, PreparedEffects};

use crate::combat::{Combat, FxEvent};

/// Read the level's effect templates and decode their textures and meshes.
pub fn prepare(vfs: &Vfs, level: &LoadedLevel) -> PreparedEffects {
    let lib = EffectLibrary::from_registry(&level.templates["objecttemplate"].borrow());
    let fx = prepare_effects(vfs, lib, &level.templates["geometrytemplate"].borrow(), &level.dir);
    if !fx.missing.is_empty() {
        respawn::log_debug!("effects: missing {}", fx.missing.join(", "));
    }
    fx
}

pub struct CombatEffectsPlugin;

impl Plugin for CombatEffectsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(respawn_render::EffectsPlugin)
            .add_systems(PostUpdate, combat_effects.after(TransformSystems::Propagate).before(EffectSystems));
    }
}

/// A frame whose up axis is `normal` and forward (-z) axis is `direction` along the surface.
fn surface_frame(point: Vec3, normal: Vec3, direction: Vec3) -> Transform {
    let n = normal.normalize_or(Vec3::Y);
    let mut f = direction - n * direction.dot(n);
    if f.length_squared() < 1e-6 {
        f = n.any_orthonormal_vector();
    }
    Transform::from_translation(point).looking_to(f.normalize(), n)
}

fn combat_effects(
    mut combat: ResMut<Combat>,
    fx: Option<Res<PreparedEffects>>,
    mut requests: ResMut<EffectRequests>,
    held: Query<(&HeldWeapon, &GlobalTransform)>,
    cams: Query<&GlobalTransform, With<Camera3d>>,
) {
    if combat.fx.is_empty() {
        return;
    }
    let events = std::mem::take(&mut combat.fx);
    let Some(fx) = fx else { return };
    let lib = &fx.library;
    for e in events {
        match e {
            FxEvent::Fire { weapon } => {
                let Some(w) = combat.weapons.get(weapon) else { continue };
                let name = w.def.name.to_ascii_lowercase();
                let Some(list) = lib.weapons.get(&name) else { continue };
                // The held model is in the weapon template's frame; without one, a spot
                // below and right of the camera.
                let frame = held
                    .iter()
                    .find(|(h, _)| h.0 == name)
                    .map(|(_, g)| g.compute_transform())
                    .or_else(|| cams.iter().next().map(|c| c.compute_transform() * Transform::from_xyz(0.12, -0.12, -0.25)));
                let Some(frame) = frame else { continue };
                for we in list {
                    let t = frame * Transform::from_matrix(Mat4::from(we.transform));
                    requests.0.push(EffectRequest {
                        bundle: we.bundle.clone(),
                        transform: t,
                        velocity: Vec3::ZERO,
                        first_person: true,
                        no_delay: we.start_on_effects,
                    });
                }
            }
            FxEvent::Impact { point, normal, direction, attacker, defender, kind } => {
                // A pair with no effect cell: the plain ricochet for that kind of surface.
                let effect = combat.table.effect(attacker, defender).unwrap_or(match kind {
                    HitKind::Water => "e_richowater",
                    HitKind::Terrain => "e_richoground",
                    HitKind::Object => "e_richostone",
                });
                requests.0.push(EffectRequest::at(effect, surface_frame(point, normal, direction)));
            }
            FxEvent::Destroyed { template, position } => {
                for a in lib.armor.get(&template.to_ascii_lowercase()).into_iter().flatten() {
                    if a.hit_points <= 0.0 {
                        requests.0.push(EffectRequest::at(&a.bundle, Transform::from_translation(position + a.offset)));
                    }
                }
            }
        }
    }
}
