//! Refractor (left-handed, x east, y up, z north) to right-handed y-up.
//!
//! The conversion mirrors z: `p_rh = S p_lh` with `S = diag(1, 1, -1)`. A
//! Refractor rotation matrix `R` becomes `S R S`, which keeps products intact,
//! so parent/child transforms can be composed after converting each one.
//! Refractor's `yaw/pitch/roll` (degrees) is the Direct3D yaw-pitch-roll order
//! (roll about z first, then pitch about x, then yaw about y). Conjugating by
//! `S` negates the yaw and pitch angles and keeps roll.

use glam::{Affine3A, EulerRot, Quat, Vec3};

/// A Refractor position (`x/y/z`) in right-handed coordinates.
pub fn position(p: respawn::world::Vec3) -> Vec3 {
    Vec3::new(p.x, p.y, -p.z)
}

/// A Refractor direction vector in right-handed coordinates.
pub fn direction(p: [f32; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], -p[2])
}

/// A Refractor `yaw/pitch/roll` rotation in degrees, as a right-handed quaternion.
pub fn rotation(ypr: respawn::world::Vec3) -> Quat {
    Quat::from_euler(EulerRot::YXZ, (-ypr.x).to_radians(), (-ypr.y).to_radians(), ypr.z.to_radians())
}

/// Position, rotation and per-axis scale (scale is not mirrored: it is a magnitude).
pub fn transform(pos: respawn::world::Vec3, ypr: respawn::world::Vec3, scale: respawn::world::Vec3) -> Affine3A {
    Affine3A::from_scale_rotation_translation(Vec3::new(scale.x, scale.y, scale.z), rotation(ypr), position(pos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use respawn::world::Vec3 as RVec3;

    fn v(x: f32, y: f32, z: f32) -> RVec3 {
        RVec3 { x, y, z }
    }

    #[test]
    fn yaw_turns_east_toward_south() {
        // In Refractor, yaw 90 turns an object's +x (east) axis to point south (-z in Refractor),
        // which is +z in right-handed coordinates.
        let q = rotation(v(90.0, 0.0, 0.0));
        let east = q * Vec3::X;
        assert!((east - Vec3::Z).length() < 1e-5, "{east}");
    }

    #[test]
    fn conversion_matches_mirroring_the_refractor_matrix() {
        // Build the Refractor rotation as a numeric (Direct3D-style) matrix and mirror it.
        let (yaw, pitch, roll) = (30f32.to_radians(), 20f32.to_radians(), 10f32.to_radians());
        let r_lh = glam::Mat3::from_rotation_y(yaw) * glam::Mat3::from_rotation_x(pitch) * glam::Mat3::from_rotation_z(roll);
        let s = glam::Mat3::from_diagonal(Vec3::new(1.0, 1.0, -1.0));
        let expected = s * r_lh * s;
        let got = glam::Mat3::from_quat(rotation(v(30.0, 20.0, 10.0)));
        for (a, b) in expected.to_cols_array().iter().zip(got.to_cols_array()) {
            assert!((a - b).abs() < 1e-5, "{expected} vs {got}");
        }
    }
}
