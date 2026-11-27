//! Direct-hit damage (docs/spec/hit-detection.md section 3):
//! `damage = base × rangeFactor × damageMod(attMat, defMat) × angleFactor`, dropped at 0.01 or less.

use glam::Vec3;

use crate::materials::MaterialTable;
use crate::weapons::ProjectileDef;

/// Smallest damage that is applied (spec 3.5).
pub const DAMAGE_THRESHOLD: f32 = 0.01;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageBreakdown {
    pub attacker_material: u32,
    pub defender_material: u32,
    pub base: f32,
    pub range_factor: f32,
    pub damage_mod: f32,
    pub angle_factor: f32,
    /// The product, or 0 when at or below the threshold.
    pub damage: f32,
}

/// Linear falloff from 1.0 at `distToStartLoseDamage` to `minDamage` at `distToMinDamage` (spec 3.2).
pub fn range_factor(p: &ProjectileDef, distance: f32) -> f32 {
    let (m, d0, d1) = (p.min_damage, p.dist_to_start_lose_damage, p.dist_to_min_damage);
    if m >= 1.0 || d0 <= 0.0 || distance <= d0 {
        1.0
    } else if distance >= d1 || d1 <= d0 {
        m
    } else {
        m + (1.0 - m) * (d1 - distance) / (d1 - d0)
    }
}

/// `a + (1 - a) * sin(c * π/2)` with `c = |dot(dir, normal)|` (spec 3.4). Retail `angleMod` is 1.
pub fn angle_factor(angle_mod: f32, velocity: Vec3, normal: Vec3) -> f32 {
    let c = velocity.normalize_or_zero().dot(normal.normalize_or_zero()).abs();
    angle_mod + (1.0 - angle_mod) * (c * std::f32::consts::FRAC_PI_2).sin()
}

/// Damage from a projectile hitting a surface of material `surface`.
pub fn direct_hit(
    table: &MaterialTable,
    p: &ProjectileDef,
    surface: u32,
    distance: f32,
    velocity: Vec3,
    normal: Vec3,
    angle_mod: f32,
) -> DamageBreakdown {
    let att = if p.material == 0 { surface } else { p.material };
    let base = table.material(att).damage;
    let rf = range_factor(p, distance);
    let dm = table.damage_mod(att, surface);
    let af = angle_factor(angle_mod, velocity, normal);
    let product = base * rf * dm * af;
    DamageBreakdown {
        attacker_material: att,
        defender_material: surface,
        base,
        range_factor: rf,
        damage_mod: dm,
        angle_factor: af,
        damage: if product > DAMAGE_THRESHOLD { product } else { 0.0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn thompson_projectile() -> ProjectileDef {
        ProjectileDef {
            name: "ThomsonProjectile".into(),
            material: 216,
            gravity_modifier: 0.0,
            time_to_live: 1.0,
            min_damage: 0.5,
            dist_to_start_lose_damage: 40.0,
            dist_to_min_damage: 80.0,
            damage_type: 0,
            material2: 0,
            die_after_collision: true,
            detonate_on_water: true,
            has_collision_effect: true,
            radius: 10.0,
            y_mod: 1.0,
        }
    }

    #[test]
    fn falloff_is_linear_between_the_two_distances() {
        let p = thompson_projectile();
        assert_eq!(range_factor(&p, 10.0), 1.0);
        assert!((range_factor(&p, 60.0) - 0.75).abs() < 1e-6);
        assert_eq!(range_factor(&p, 200.0), 0.5);
        let rifle = ProjectileDef { min_damage: 1.0, ..thompson_projectile() };
        assert_eq!(range_factor(&rifle, 900.0), 1.0);
    }

    #[test]
    fn angle_factor_is_one_for_retail_angle_mod() {
        assert_eq!(angle_factor(1.0, Vec3::X, Vec3::Y), 1.0);
        assert!(angle_factor(0.0, Vec3::X, Vec3::Y).abs() < 1e-6);
        assert!((angle_factor(0.0, Vec3::NEG_Y, Vec3::Y) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn thompson_torso_at_60_m_is_6_75() {
        // Spec worked example: base 5 × damageMod 1.8 (216 vs torso 41) = 9, × 0.75 at 60 m.
        let mut con = respawn::script::ConInterpreter::new(Rc::new(RefCell::new(respawn::Vfs::new())));
        let t = MaterialTable::bound(&mut con);
        con.run_string(
            "MaterialManager.material 216\nMaterialManager.materialAttGroup 216\nMaterialManager.materialDamage 5\n\
             MaterialManager.material 41\nMaterialManager.materialDefGroup 41\n\
             MaterialManager.attGroup 216\nMaterialManager.defGroup 41\nMaterialManager.damageMod 1.8\n",
            "<t>",
            &[],
        );
        let d = direct_hit(&t.borrow(), &thompson_projectile(), 41, 60.0, Vec3::NEG_Z, Vec3::Z, 1.0);
        assert!((d.damage - 6.75).abs() < 1e-4, "{d:?}");
        let none = direct_hit(&t.borrow(), &thompson_projectile(), 99, 60.0, Vec3::NEG_Z, Vec3::Z, 1.0);
        assert_eq!(none.damage, 0.0);
    }
}
