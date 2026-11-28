//! Effect templates from the retail object library. Runs only when retail archives are
//! present: `$RESPAWN_GAMEDATA`, else the repository's `gamedata/` folder.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use respawn::Vfs;
use respawn_level::effects::{Blend, EffectLibrary, ParticleLook, View};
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
fn retail_effect_templates() {
    let Some(dir) = gamedata() else { return };
    let install = Install::at(&dir).expect("install");
    let mut vfs = Vfs::new();
    install.mount(&mut vfs, &["bf1942".into()], Some("marshall_island"));
    let vfs = Rc::new(RefCell::new(vfs));
    let level = LoadedLevel::load(vfs.clone(), "Marshall_Island", &LoadOptions::default()).expect("load");
    let lib = EffectLibrary::from_registry(&level.templates["objecttemplate"].borrow());
    println!("{} bundles, {} emitters, {} particles", lib.bundles.len(), lib.emitters.len(), lib.particles.len());
    assert!(lib.bundles.len() > 200 && lib.emitters.len() > 300 && lib.particles.len() > 300);

    // K98: muzzle flash at the barrel end on every shot, casings on the secondary trigger.
    let k98 = &lib.weapons["k98"];
    let muzz = k98.iter().find(|w| w.bundle == "e_muzzgun").expect("muzzle");
    assert!(!muzz.start_on_effects);
    assert!((muzz.transform.translation - glam::Vec3A::new(0.0, 0.05, -0.84)).length() < 1e-4);
    assert!(k98.iter().any(|w| w.bundle == "e_shell792d" && w.start_on_effects));

    // e_MuzzGun: a third-person mesh flash, a first-person flash plane, an additive glow.
    let b = &lib.bundles["e_muzzgun"];
    assert_eq!(b.children.len(), 3);
    assert_eq!(lib.emitters["em_muzzgun"].view, View::ThirdPerson);
    assert_eq!(lib.emitters["em_1p_muzzgun"].view, View::FirstPerson);
    let glow = &lib.particles["fx_muzzgun_glow"];
    let ParticleLook::Sprite(s) = &glow.look else { panic!("glow is a sprite") };
    assert_eq!((s.texture.to_ascii_lowercase().as_str(), s.blend), ("e_fire4", Blend::Additive));
    assert_eq!(s.colour_over_time.at(0.0), [255.0, 255.0, 128.0, 255.0]);
    let ParticleLook::Mesh(m) = &lib.particles["fx_1p_muzzgun"].look else { panic!("mesh") };
    assert_eq!(m.geometry, "e_muzzgun_m1");

    // The bazooka explosion lives in effects/common (its own file is an empty UTF-16 stub).
    let bz = lib.particles_of("e_ExplBazooka");
    assert!(bz.len() >= 5, "{}", bz.len());
    let smoke = &lib.particles["fx_explbazooka_smoke"];
    assert!((smoke.time_to_live.a - 4.0).abs() < 1e-6 && smoke.gravity.a < 0.0);
    assert!(matches!(&smoke.look, ParticleLook::Sprite(s) if s.blend == Blend::Alpha));
    assert!((lib.emitters["em_explbazooka_smoke"].delay.a - 0.2).abs() < 1e-6);

    // Impact decals: a mesh particle living 15 s.
    let ParticleLook::Mesh(d) = &lib.particles["fx_richostonedecal"].look else { panic!("decal mesh") };
    assert_eq!(d.geometry, "decal_stone_m1");
    assert!(lib.particles_of("RichoStoneDecal").len() >= 3);

    // Vehicles start effects on destruction.
    assert!(lib.armor["sherman"].iter().any(|a| a.hit_points == 0.0 && a.bundle == "e_explgas"));

    // Emitters that spawn no particle spawn debris objects (gibs, wrecks), out of scope.
    let objects = level.templates["objecttemplate"].borrow();
    let odd: Vec<&str> = lib
        .emitters
        .values()
        .filter(|e| !e.template.is_empty() && !lib.particles.contains_key(&e.template))
        .filter(|e| objects.get(&e.template).is_none_or(|t| t.kind.eq_ignore_ascii_case("particle") || t.kind.eq_ignore_ascii_case("spriteparticle")))
        .map(|e| e.template.as_str())
        .collect();
    assert!(odd.len() <= 1, "emitters naming missing particles: {odd:?}");
}
