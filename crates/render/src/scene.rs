//! Spawning a [`Prepared`] level into the Bevy world.

use bevy::light::NotShadowCaster;
use bevy::prelude::*;

use crate::prepare::Prepared;
use std::collections::HashMap;

use crate::terrain::{
    Lightmapped, LightmappedMaterial, TerrainDetail, TerrainMaterial, VertexLighting, VertexLitMaterial,
    DETAIL_FADE_DISTANCE, DETAIL_REPEAT_PER_METRE, DETAIL_SECOND_SCALE, DETAIL_STRENGTH, LIGHTMAP_GAIN,
};

/// Spawns the level in [`Prepared`] (inserted as a resource) at startup.
pub struct LevelPlugin;

impl Plugin for LevelPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "terrain.wesl");
        bevy::asset::embedded_asset!(app, "lightmapped.wesl");
        bevy::asset::embedded_asset!(app, "vertexlit.wesl");
        app.add_plugins((
            MaterialPlugin::<TerrainMaterial>::default(),
            MaterialPlugin::<LightmappedMaterial>::default(),
            MaterialPlugin::<VertexLitMaterial>::default(),
        ))
            .add_systems(Startup, spawn_level)
            .add_systems(PostUpdate, crate::shade::update_shadow_tint.after(TransformSystems::Propagate))
            .add_systems(PostUpdate, follow_camera.before(TransformSystems::Propagate));
    }
}

/// Object names starting with this are hand weapons (the rest is the weapon template's
/// name, lower-cased): spawned hidden, for the app to hold in front of the camera.
pub const HELD_WEAPON_PREFIX: &str = "@weapon:";

/// A hand weapon's model (see [`HELD_WEAPON_PREFIX`]); the name is the weapon template.
#[derive(Component, Clone, Debug)]
pub struct HeldWeapon(pub String);

/// Placement index of a rendered level object (see `respawn_level::MeshInstance::placement`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement(pub u32);

/// Sun illuminance (lux) for a level whose `renderer.diffuseColor` peaks at 0.4.
const SUN_LUX_AT_0_4: f32 = 9000.0;
/// Ambient brightness (cd/m²) for a level whose `renderer.ambientColor` peaks at 0.1.
const AMBIENT_AT_0_1: f32 = 4000.0;

/// The sky dome: kept centred on the camera.
#[derive(Component)]
pub struct SkyDome;

fn srgb(c: [f32; 3]) -> Color {
    Color::srgb(c[0], c[1], c[2])
}

fn spawn_level(
    mut commands: Commands,
    mut prepared: ResMut<Prepared>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut terrain_materials: ResMut<Assets<TerrainMaterial>>,
    mut lightmapped_materials: ResMut<Assets<LightmappedMaterial>>,
    mut vertex_materials: ResMut<Assets<VertexLitMaterial>>,
) {
    let p = &mut *prepared;
    if let Some(bits) = p.shadow.take() {
        commands.insert_resource(crate::shade::ShadowMask { bits });
    }
    let mesh_handles: Vec<Handle<Mesh>> = std::mem::take(&mut p.meshes).into_iter().map(|m| meshes.add(m)).collect();
    let image_handles: Vec<Handle<Image>> = std::mem::take(&mut p.images).into_iter().map(|i| images.add(i)).collect();
    let mat_handles: Vec<Handle<StandardMaterial>> = p
        .materials
        .iter()
        .map(|d| {
            materials.add(StandardMaterial {
                base_color: srgb(d.base_color),
                base_color_texture: d.texture.map(|i| image_handles[i].clone()),
                alpha_mode: d.alpha,
                double_sided: d.double_sided,
                cull_mode: if d.double_sided { None } else { Some(bevy::render::render_resource::Face::Back) },
                unlit: d.unlit,
                fog_enabled: d.fog,
                perceptual_roughness: d.roughness,
                metallic: 0.0,
                reflectance: 0.3,
                ..default()
            })
        })
        .collect();

    // Terrain: colour map times the tiling detail texture when the level has one.
    for &(m, mat) in &p.terrain {
        let mesh = Mesh3d(mesh_handles[m].clone());
        match p.terrain_detail {
            Some((detail, gain)) => {
                // Lit, so slopes shade with the sun and objects cast shadows on the ground.
                let mut base = materials.get(&mat_handles[mat]).cloned().unwrap_or_default();
                base.unlit = false;
                // The colour map already carries some baked light: tone it down under the sun.
                base.base_color = Color::srgb(0.8, 0.8, 0.8);
                base.perceptual_roughness = 1.0;
                base.reflectance = 0.1;
                let tm = terrain_materials.add(TerrainMaterial {
                    base,
                    extension: TerrainDetail {
                        params: Vec4::new(DETAIL_REPEAT_PER_METRE, gain.x, gain.y, gain.z),
                        blend: Vec4::new(DETAIL_STRENGTH, DETAIL_FADE_DISTANCE, DETAIL_SECOND_SCALE, 0.0),
                        detail: Some(image_handles[detail].clone()),
                    },
                });
                commands.spawn((mesh, MeshMaterial3d(tm), Transform::IDENTITY, Name::new("terrain")));
            }
            None => {
                commands.spawn((mesh, MeshMaterial3d(mat_handles[mat].clone()), Transform::IDENTITY, Name::new("terrain")));
            }
        }
    }

    // Objects: one entity per placed mesh, one child per material part. Objects with a
    // baked lightmap draw texture x lightmap; the rest use BF1942's vertex lighting, with
    // the sun term removed where the terrain shadow mask says they stand in shadow.
    let s = &p.settings;
    let lighting = VertexLighting {
        ambient: Vec3::from(s.ambient_color) + Vec3::from(s.global_ambient),
        diffuse: Vec3::from(s.sun_color),
        sun: s.sun_direction,
    };
    commands.insert_resource(lighting);
    enum Part {
        Standard(Handle<StandardMaterial>),
        Lightmapped(Handle<LightmappedMaterial>),
        VertexLit(Handle<VertexLitMaterial>),
    }
    let mut lit_cache: HashMap<(usize, usize), Handle<LightmappedMaterial>> = HashMap::new();
    let mut vertex_cache: HashMap<(usize, u8), Handle<VertexLitMaterial>> = HashMap::new();
    for o in &p.objects {
        let mut parts = Vec::with_capacity(o.parts.len());
        let mut tinted = Vec::new();
        for &(m, mat) in &o.parts {
            let base = || materials.get(&mat_handles[mat]).cloned().unwrap_or_default();
            let part = match o.lightmap {
                Some(lm) => Part::Lightmapped(
                    lit_cache
                        .entry((mat, lm))
                        .or_insert_with(|| {
                            lightmapped_materials.add(LightmappedMaterial {
                                base: base(),
                                extension: Lightmapped {
                                    params: Vec4::new(LIGHTMAP_GAIN, 0.0, 0.0, 0.0),
                                    lightmap: Some(image_handles[lm].clone()),
                                },
                            })
                        })
                        .clone(),
                ),
                // `lighting false` materials (glows, decals) stay unlit.
                None if p.materials[mat].unlit => Part::Standard(mat_handles[mat].clone()),
                None if o.dynamic => {
                    // Vehicles get their own materials so the shadow can follow them.
                    let h = vertex_materials.add(lighting.material(base(), 1.0));
                    tinted.push(h.clone());
                    Part::VertexLit(h)
                }
                None => {
                    // Static: shared per material and sun step.
                    let step = (o.sun.clamp(0.0, 1.0) * 20.0).round() as u8;
                    Part::VertexLit(
                        vertex_cache
                            .entry((mat, step))
                            .or_insert_with(|| {
                                vertex_materials.add(VertexLitMaterial {
                                    base: base(),
                                    extension: lighting.extension(f32::from(step) / 20.0, p.materials[mat].flat_light),
                                })
                            })
                            .clone(),
                    )
                }
            };
            parts.push((mesh_handles[m].clone(), part));
        }
        let mut e = commands.spawn((o.transform, Visibility::default(), Name::new(o.name.clone()), Placement(o.placement)));
        if let Some(w) = o.name.strip_prefix(HELD_WEAPON_PREFIX) {
            e.insert((HeldWeapon(w.to_ascii_lowercase()), Visibility::Hidden, bevy::light::NotShadowCaster));
        }
        if !tinted.is_empty() {
            e.insert(crate::shade::ShadowTinted::new(tinted));
        }
        e.with_children(|c| {
            for (mesh, part) in parts {
                match part {
                    Part::Standard(h) => c.spawn((Mesh3d(mesh), MeshMaterial3d(h))),
                    Part::Lightmapped(h) => c.spawn((Mesh3d(mesh), MeshMaterial3d(h))),
                    Part::VertexLit(h) => c.spawn((Mesh3d(mesh), MeshMaterial3d(h))),
                };
            }
        });
    }

    // Sky dome, scaled to sit well inside the far plane, drawn without fog.
    let far = sky_far(p);
    if let Some((parts, radius)) = &p.sky {
        let scale = (far * 0.8) / radius.max(1.0);
        commands
            .spawn((Transform::from_scale(Vec3::splat(scale)), Visibility::default(), SkyDome, NotShadowCaster, Name::new("sky")))
            .with_children(|c| {
                for &(m, mat) in parts {
                    c.spawn((Mesh3d(mesh_handles[m].clone()), MeshMaterial3d(mat_handles[mat].clone()), NotShadowCaster));
                }
            });
    }

    // Water: a large translucent plane at the terrain's water level.
    if let Some(level) = p.water_level {
        let size = p.world_size.max(1.0) * 6.0;
        let centre = p.world_size / 2.0;
        commands.spawn((
            Mesh3d(meshes.add(Plane3d::default().mesh().size(size, size))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgba(0.16, 0.30, 0.38, 0.82),
                alpha_mode: AlphaMode::Blend,
                perceptual_roughness: 0.12,
                reflectance: 0.6,
                ..default()
            })),
            Transform::from_xyz(centre, level, -centre),
            NotShadowCaster,
            Name::new("water"),
        ));
    }

    // Sun: shines from `sun_direction` (toward the sun) onto the level.
    let s = &p.settings;
    let sun_dir = if s.sun_direction.length() > 1e-3 { s.sun_direction.normalize() } else { Vec3::new(-0.3, 0.5, 0.8).normalize() };
    let peak = s.sun_color.iter().cloned().fold(0.05f32, f32::max);
    commands.spawn((
        DirectionalLight {
            color: Color::srgb(s.sun_color[0] / peak, s.sun_color[1] / peak, s.sun_color[2] / peak),
            // Scaled by the level's `renderer.diffuseColor` (0.4 on Marshall Island, 0.3 on
            // overcast Market Garden). No shadow maps: the original lights objects with baked
            // lightmaps and has no dynamic building shadows.
            illuminance: SUN_LUX_AT_0_4 * (peak / 0.4),
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_translation(Vec3::ZERO).looking_to(-sun_dir, Vec3::Y),
        Name::new("sun"),
    ));
    let a = s.ambient_color;
    let ap = a.iter().cloned().fold(0.01f32, f32::max);
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(a[0] / ap, a[1] / ap, a[2] / ap),
        // Scaled by `renderer.ambientColor`: overcast maps get flatter light.
        brightness: AMBIENT_AT_0_1 * (ap / 0.1),
        ..default()
    });
    commands.insert_resource(ClearColor(srgb(s.fog_color)));
}

/// The far plane distance the launcher's camera uses.
pub fn sky_far(p: &Prepared) -> f32 {
    (p.settings.view_distance * 4.0).max(2500.0)
}

fn follow_camera(cams: Query<&GlobalTransform, With<Camera3d>>, mut sky: Query<&mut Transform, With<SkyDome>>) {
    let Some(cam) = cams.iter().next() else { return };
    for mut t in &mut sky {
        t.translation = cam.translation();
    }
}
