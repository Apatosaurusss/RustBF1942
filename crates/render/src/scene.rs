//! Spawning a [`Prepared`] level into the Bevy world.

use bevy::light::{light_consts, CascadeShadowConfigBuilder, NotShadowCaster};
use bevy::prelude::*;

use crate::prepare::Prepared;
use crate::terrain::{
    TerrainDetail, TerrainMaterial, DETAIL_FADE_DISTANCE, DETAIL_REPEAT_PER_METRE, DETAIL_SECOND_SCALE, DETAIL_STRENGTH,
};

/// Spawns the level in [`Prepared`] (inserted as a resource) at startup.
pub struct LevelPlugin;

impl Plugin for LevelPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "terrain.wesl");
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default())
            .add_systems(Startup, spawn_level)
            .add_systems(PostUpdate, follow_camera.before(TransformSystems::Propagate));
    }
}

/// Placement index of a rendered level object (see `respawn_level::MeshInstance::placement`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement(pub u32);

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
) {
    let p = &mut *prepared;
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

    // Objects: one entity per placed mesh, one child per material part.
    for o in &p.objects {
        commands.spawn((o.transform, Visibility::default(), Name::new(o.name.clone()), Placement(o.placement))).with_children(|c| {
            for &(m, mat) in &o.parts {
                c.spawn((Mesh3d(mesh_handles[m].clone()), MeshMaterial3d(mat_handles[mat].clone())));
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
            illuminance: light_consts::lux::AMBIENT_DAYLIGHT,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_translation(Vec3::ZERO).looking_to(-sun_dir, Vec3::Y),
        CascadeShadowConfigBuilder { num_cascades: 4, maximum_distance: 400.0, first_cascade_far_bound: 30.0, ..default() }.build(),
        Name::new("sun"),
    ));
    let a = s.ambient_color;
    let ap = a.iter().cloned().fold(0.01f32, f32::max);
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(a[0] / ap, a[1] / ap, a[2] / ap),
        brightness: 2500.0,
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
