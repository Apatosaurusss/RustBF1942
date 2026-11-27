//! Load a retail level end to end. Runs only when retail archives are present:
//! `$RESPAWN_GAMEDATA`, else the repository's `gamedata/` folder.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use respawn::Vfs;
use respawn_level::{Install, LoadOptions, LoadedLevel};

fn gamedata() -> Option<PathBuf> {
    let dir = std::env::var_os("RESPAWN_GAMEDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../gamedata"));
    if dir.join("marshall_island.rfa").exists() {
        Some(dir)
    } else {
        println!("(skipped: no marshall_island.rfa in {})", dir.display());
        None
    }
}

#[test]
fn marshall_island_expands_into_mesh_instances() {
    let Some(dir) = gamedata() else { return };
    let install = Install::at(&dir).expect("install");
    let mut vfs = Vfs::new();
    let report = install.mount(&mut vfs, &["bf1942".into()], Some("marshall_island"));
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let level = LoadedLevel::load(Rc::new(RefCell::new(vfs)), "Marshall_Island", &LoadOptions::default()).expect("load");
    let s = &level.stats;
    println!("{s:#?}");
    println!("settings: {:#?}", level.settings);

    assert!(level.terrain.is_some());
    assert_eq!(s.script_errors, 0);
    assert!(s.placed_objects > 1000, "{}", s.placed_objects);
    // Everything but animated meshes is drawn, trees included.
    assert!(s.instances > 1700, "{}", s.instances);
    assert!(level.instances.iter().any(|i| i.mesh.ends_with(".tm")));
    assert!(s.skipped_geometry.keys().all(|k| k == "AnimatedMesh"), "{:?}", s.skipped_geometry);
    assert!(s.missing_templates.is_empty(), "{:?}", s.missing_templates);
    assert!(s.missing_meshes.is_empty(), "{:?}", s.missing_meshes);
    assert!(level.settings.sky_mesh.is_some());
    assert!((level.settings.view_distance - 525.0).abs() < 1e-3);

    // Static objects sit on the terrain; right-handed z is the negated Refractor z.
    let t = level.terrain.as_ref().unwrap();
    let hangar = level.instances.iter().find(|i| i.mesh == "standardmesh/hangar1_m1.sm").expect("hangar");
    let p = hangar.transform.translation;
    assert!((p.y - t.height_at(p.x, -p.z)).abs() < 2.0, "{p}");
}
