//! Retail damage numbers from the game's own material scripts. Needs a BF1942 install
//! (`RESPAWN_GAME`, the registry, or the usual folders); skipped otherwise.

use std::cell::RefCell;
use std::rc::Rc;

use glam::Vec3;
use respawn::Vfs;
use respawn_level::{Install, LoadOptions, LoadedLevel};
use respawn_sim::damage::direct_hit;
use respawn_sim::materials::MaterialTable;
use respawn_sim::weapons::WeaponDef;

fn retail_vfs(level: Option<&str>) -> Option<Rc<RefCell<Vfs>>> {
    let install = Install::discover(None).ok().filter(|i| matches!(i, Install::Game { .. }));
    let Some(install) = install else {
        println!("(skipped: no retail install)");
        return None;
    };
    let mut vfs = Vfs::new();
    install.mount(&mut vfs, &["bf1942".into()], level);
    Some(Rc::new(RefCell::new(vfs)))
}

#[test]
fn spec_worked_examples() {
    let Some(vfs) = retail_vfs(None) else { return };
    let t = MaterialTable::load(vfs);
    assert!(t.cells.len() > 5000, "{} cells", t.cells.len());

    let level = LoadedLevel::load(retail_vfs(Some("wake")).unwrap(), "wake", &LoadOptions::default()).expect("wake");
    let objects = level.templates["objecttemplate"].borrow();
    let k98 = WeaponDef::from_templates(&objects, "K98").expect("K98");
    assert_eq!(k98.projectile.material, 219);
    assert_eq!((k98.mag_size, k98.num_of_mag), (5, 5));
    assert!(k98.fire_once);

    let hit = |w: &WeaponDef, mat: u32, dist: f32| direct_hit(&t, &w.projectile, mat, dist, Vec3::NEG_Z, Vec3::Z, 1.0).damage;
    // Spec 11: K98 does 50 to the head (40), 20 to the torso (41), 10 to a limb (42).
    assert!((hit(&k98, 40, 50.0) - 50.0).abs() < 1e-3, "{}", hit(&k98, 40, 50.0));
    assert!((hit(&k98, 41, 50.0) - 20.0).abs() < 1e-3);
    assert!((hit(&k98, 42, 50.0) - 10.0).abs() < 1e-3);

    // Thompson torso: 9 up close, 6.75 at 60 m.
    let thompson = WeaponDef::from_templates(&objects, "Thompson").expect("Thompson");
    assert!((hit(&thompson, 41, 10.0) - 9.0).abs() < 1e-3, "{}", hit(&thompson, 41, 10.0));
    assert!((hit(&thompson, 41, 60.0) - 6.75).abs() < 1e-3);

    // Bazooka on a Sherman: rear/top 50, side 51, front 52.
    let bazooka = WeaponDef::from_templates(&objects, "Bazooka").expect("Bazooka");
    let (rear, side, front) = (hit(&bazooka, 50, 50.0), hit(&bazooka, 51, 50.0), hit(&bazooka, 52, 50.0));
    println!("bazooka vs sherman: rear {rear} side {side} front {front}");
    assert!(rear > side && side > front && front > 0.0);
}
