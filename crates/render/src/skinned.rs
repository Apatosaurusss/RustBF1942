//! Skeletal animation and CPU skinning for BF1942 soldiers and hand weapons.
//!
//! A [`Rig`] is a `.ske` skeleton; a [`Clip`] is a `.baf` animation bound to a rig by bone
//! name; a [`Pose`] holds every bone's local and model-space transform; a
//! [`SkinnedPart`] deforms one prepared mesh part with a pose. See docs/formats/baf.md
//! and docs/formats/skin.md for the axes.
//!
//! Three spaces meet here:
//! - skeleton space (`.ske`, `.baf`, `.skn` offsets): bone frames and the frame the root
//!   bone hangs from, x right, y forward, z down;
//! - mesh space (the soldier's `.sm` and the `.skn` positions): x left, y forward, z up,
//!   a half turn about y from skeleton space;
//! - Bevy object space: x right, y up, -z forward ([`FROM_SKELETON`]).

use std::collections::HashMap;

use bevy::math::{Affine3A, Mat3, Quat, Vec3, Vec3A};
use respawn::model::baf::{bone_key, Animation, FRAME_RATE};
use respawn::model::skin::{Skeleton, Skin};

/// Skeleton space to Bevy object space: (x, y, z) -> (x, -z, -y).
pub const FROM_SKELETON: Mat3 = Mat3::from_cols(Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y);

/// A rigid mesh attached to a bone (a weapon on its base bone, a helmet on "A"): its
/// prepared (Bevy-axes) vertices to the bone's frame. The `.sm` is in Refractor axes,
/// `(x, y, z)`, and the bone sees it turned half way about y: `(-x, y, -z)`; the prepared
/// mesh has z mirrored, so together only x flips.
pub const ATTACHED_MESH: Mat3 = Mat3::from_cols(Vec3::NEG_X, Vec3::Y, Vec3::Z);

/// The model matrix of a rigid part on a bone whose skeleton-space transform is `bone`.
pub fn attached_transform(root: Affine3A, bone: Affine3A) -> Affine3A {
    root * Affine3A::from_mat3(FROM_SKELETON) * bone * Affine3A::from_mat3(ATTACHED_MESH)
}

/// A `.ske` matrix (row-major 3x4, column vectors: `parent = R * child + t`) as rotation
/// and translation.
fn bone_rt(m: &[f32; 12]) -> (Quat, Vec3) {
    let r = Mat3::from_cols(Vec3::new(m[0], m[4], m[8]), Vec3::new(m[1], m[5], m[9]), Vec3::new(m[2], m[6], m[10]));
    (Quat::from_mat3(&orthonormal(r)).normalize(), Vec3::new(m[3], m[7], m[11]))
}

/// Gram-Schmidt on the columns, keeping the first column's direction.
fn orthonormal(m: Mat3) -> Mat3 {
    let x = m.x_axis.normalize_or(Vec3::X);
    let y = (m.y_axis - x * x.dot(m.y_axis)).normalize_or(Vec3::Y);
    let mut z = x.cross(y);
    if z.dot(m.z_axis) < 0.0 {
        z = -z; // keep a mirrored basis mirrored rather than flipping it
    }
    Mat3::from_cols(x, y, z)
}

#[derive(Clone, Debug, Default)]
pub struct Rig {
    pub names: Vec<String>,
    pub parents: Vec<Option<usize>>,
    /// The skeleton file's pose, parent-relative.
    pub bind: Vec<(Quat, Vec3)>,
    keys: HashMap<String, usize>,
}

impl Rig {
    pub fn new(s: &Skeleton) -> Rig {
        let mut rig = Rig::default();
        for (i, b) in s.bones.iter().enumerate() {
            rig.names.push(b.name.clone());
            let p = usize::try_from(b.parent).ok().filter(|p| *p < i);
            rig.parents.push(p);
            rig.bind.push(bone_rt(&b.matrix));
            rig.keys.entry(bone_key(&b.name)).or_insert(i);
        }
        rig
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Bone index by name ([`bone_key`] rules; `_` matches a space, as in con scripts:
    /// `Bip01_Spine3`).
    pub fn index(&self, name: &str) -> Option<usize> {
        self.keys.get(&bone_key(name)).or_else(|| self.keys.get(&bone_key(&name.replace('_', " ")))).copied()
    }
}

/// An animation bound to a rig.
#[derive(Clone, Debug)]
pub struct Clip {
    pub anim: Animation,
    /// For each rig bone, the animation track that drives it.
    map: Vec<Option<usize>>,
}

impl Clip {
    pub fn new(anim: Animation, rig: &Rig) -> Clip {
        let mut map = vec![None; rig.len()];
        for (t, b) in anim.bones.iter().enumerate() {
            if let Some(i) = rig.index(&b.name) {
                map[i] = Some(t);
            }
        }
        Clip { anim, map }
    }

    /// Seconds per loop at speed 1.
    pub fn duration(&self) -> f32 {
        self.anim.frames.max(1) as f32 / FRAME_RATE
    }

    /// Does this clip move bone `i`?
    pub fn drives(&self, i: usize) -> bool {
        self.map.get(i).copied().flatten().is_some()
    }

    /// The local transform of rig bone `i` at `time` seconds, or `None` if the clip has no
    /// track for it. Looping clips wrap; others hold their last frame. If one rotation key
    /// is invalid, use the other key; if both are invalid, use identity.
    pub fn sample(&self, i: usize, time: f32, looping: bool) -> Option<(Quat, Vec3)> {
        let t = &self.anim.bones[self.map.get(i).copied().flatten()?];
        let n = self.anim.frames;
        if n == 0 {
            return None;
        }
        let f = time * FRAME_RATE;
        let (a, b, k) = if looping {
            let frame_count = n as f32;
            let f = f.rem_euclid(frame_count);
            // A small negative remainder can round up to the loop boundary.
            let f = if f == frame_count { 0.0 } else { f };
            let base = f.floor();
            let a = base as usize;
            (a, (a + 1) % n, f - base)
        } else {
            let f = f.clamp(0.0, (n - 1) as f32);
            let a = f.floor() as usize;
            (a, (a + 1).min(n - 1), f - f.floor())
        };
        // The file stores the inverse rotation (see the spec): conjugate.
        let q = |r: [f32; 4]| {
            let rotation = Quat::from_xyzw(-r[0], -r[1], -r[2], r[3]);
            let length_squared = rotation.length_squared();
            (length_squared.is_finite() && length_squared >= f32::MIN_POSITIVE)
                .then(|| rotation.normalize())
        };
        let v = |p: respawn::world::Vec3| Vec3::new(p.x, p.y, p.z);
        let rot = match (q(t.rotations[a]), q(t.rotations[b])) {
            (Some(a), Some(b)) => a.slerp(b, k).normalize(),
            (a, b) => a.or(b).unwrap_or(Quat::IDENTITY),
        };
        Some((rot, v(t.positions[a]).lerp(v(t.positions[b]), k)))
    }
}

/// Every bone's transform: parent-relative and skeleton-space.
#[derive(Clone, Debug, Default)]
pub struct Pose {
    pub local: Vec<(Quat, Vec3)>,
    /// Skeleton-space transforms, after [`Pose::update`].
    pub model: Vec<Affine3A>,
}

impl Pose {
    pub fn new(rig: &Rig) -> Pose {
        Pose { local: rig.bind.clone(), model: vec![Affine3A::IDENTITY; rig.len()] }
    }

    pub fn reset(&mut self, rig: &Rig) {
        self.local.clone_from(&rig.bind);
    }

    /// Blend `clip` at `time` into the bones it drives, by `weight` (1 replaces).
    pub fn apply(&mut self, clip: &Clip, time: f32, looping: bool, weight: f32) {
        if weight <= 0.0 {
            return;
        }
        for (i, l) in self.local.iter_mut().enumerate() {
            if let Some((r, t)) = clip.sample(i, time, looping) {
                *l = if weight >= 1.0 { (r, t) } else { (l.0.slerp(r, weight), l.1.lerp(t, weight)) };
            }
        }
    }

    /// Compose parent-relative transforms. Root bones hang from `root`.
    pub fn update(&mut self, rig: &Rig, root: Affine3A) {
        for i in 0..self.local.len() {
            let (r, t) = self.local[i];
            let local = Affine3A::from_rotation_translation(r, t);
            self.model[i] = match rig.parents[i] {
                Some(p) => self.model[p] * local,
                None => root * local,
            };
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Weight {
    bone: u16,
    weight: f32,
    offset: Vec3A,
    /// The bind normal in this bone's frame.
    normal: Vec3A,
}

/// One prepared mesh part bound to a skin: per vertex, its bone influences.
#[derive(Clone, Debug, Default)]
pub struct SkinnedPart {
    /// Per vertex: range into `weights`.
    ranges: Vec<(u32, u32)>,
    weights: Vec<Weight>,
    /// Vertices with no skin vertex within 1 cm (left in place).
    pub unmatched: usize,
}

/// Least-squares rigid fit of `pos = R * off + t` for one bone, from its influences.
fn fit_rotation(pairs: &[(Vec3, Vec3)]) -> Option<Mat3> {
    if pairs.len() < 4 {
        return None;
    }
    // Normal equations per output row: [off 1] . [r t] = pos.
    let mut a = [[0.0f64; 4]; 4];
    let mut y = [[0.0f64; 4]; 3];
    for (o, p) in pairs {
        let x = [f64::from(o.x), f64::from(o.y), f64::from(o.z), 1.0];
        let pv = [f64::from(p.x), f64::from(p.y), f64::from(p.z)];
        for i in 0..4 {
            for j in 0..4 {
                a[i][j] += x[i] * x[j];
            }
            for r in 0..3 {
                y[r][i] += x[i] * pv[r];
            }
        }
    }
    let mut rows = [[0.0f32; 3]; 3];
    for r in 0..3 {
        let s = solve4(a, y[r])?;
        rows[r] = [s[0] as f32, s[1] as f32, s[2] as f32];
    }
    let m = Mat3::from_cols(
        Vec3::new(rows[0][0], rows[1][0], rows[2][0]),
        Vec3::new(rows[0][1], rows[1][1], rows[2][1]),
        Vec3::new(rows[0][2], rows[1][2], rows[2][2]),
    );
    (m.determinant().abs() > 0.1).then(|| orthonormal(m))
}

fn solve4(mut a: [[f64; 4]; 4], mut b: [f64; 4]) -> Option<[f64; 4]> {
    for c in 0..4 {
        let p = (c..4).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        for r in 0..4 {
            if r != c {
                let f = a[r][c] / a[c][c];
                for k in 0..4 {
                    a[r][k] -= f * a[c][k];
                }
                b[r] -= f * b[c];
            }
        }
    }
    Some([b[0] / a[0][0], b[1] / a[1][1], b[2] / a[2][2], b[3] / a[3][3]])
}

/// The rig's bind pose in mesh space, for bones the skin can't fit.
fn rig_bind_mesh_rotation(rig: &Rig) -> Vec<Mat3> {
    let mut pose = Pose::new(rig);
    pose.update(rig, Affine3A::IDENTITY);
    // Mesh space is skeleton space turned half way about y.
    pose.model.iter().map(|m| Mat3::from_rotation_y(std::f32::consts::PI) * Mat3::from(m.matrix3)).collect()
}

impl SkinnedPart {
    /// Bind a prepared mesh part (Bevy axes: the `.sm` with z mirrored) to `skin`, whose
    /// bones are looked up in `rig` by name.
    pub fn new(positions: &[[f32; 3]], normals: &[[f32; 3]], skin: &Skin, rig: &Rig) -> Result<SkinnedPart, String> {
        let bone_map: Vec<Option<usize>> = if skin.bones.is_empty() {
            (0..rig.len()).map(Some).collect()
        } else {
            skin.bones.iter().map(|n| rig.index(n)).collect()
        };
        // Each bone's bind rotation (bone frame -> mesh space), fitted from the skin.
        let mut pairs: Vec<Vec<(Vec3, Vec3)>> = vec![Vec::new(); bone_map.len()];
        for v in &skin.vertices {
            let p = Vec3::new(v.position.x, v.position.y, v.position.z);
            for inf in &v.influences {
                if let Some(list) = pairs.get_mut(usize::from(inf.bone)) {
                    list.push((Vec3::new(inf.offset.x, inf.offset.y, inf.offset.z), p));
                }
            }
        }
        let fallback = rig_bind_mesh_rotation(rig);
        let bind: Vec<Mat3> = pairs
            .iter()
            .enumerate()
            .map(|(b, list)| {
                fit_rotation(list).unwrap_or_else(|| bone_map[b].and_then(|i| fallback.get(i).copied()).unwrap_or(Mat3::IDENTITY))
            })
            .collect();

        // Skin vertices by position (1 mm grid).
        let key = |p: Vec3| ((p.x * 1000.0).round() as i32, (p.y * 1000.0).round() as i32, (p.z * 1000.0).round() as i32);
        let mut grid: HashMap<(i32, i32, i32), usize> = HashMap::new();
        for (i, v) in skin.vertices.iter().enumerate() {
            grid.entry(key(Vec3::new(v.position.x, v.position.y, v.position.z))).or_insert(i);
        }
        let mut part = SkinnedPart::default();
        for (vi, p) in positions.iter().enumerate() {
            let raw = Vec3::new(p[0], p[1], -p[2]);
            let n = normals.get(vi).map_or(Vec3::Z, |n| Vec3::new(n[0], n[1], -n[2]));
            let found = grid.get(&key(raw)).copied().or_else(|| {
                // Rounding at a grid edge: fall back to the nearest skin vertex.
                skin.vertices
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (i, Vec3::new(v.position.x, v.position.y, v.position.z).distance_squared(raw)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .filter(|(_, d)| *d < 1e-4)
                    .map(|(i, _)| i)
            });
            let start = part.weights.len() as u32;
            if let Some(sv) = found.map(|i| &skin.vertices[i]) {
                for inf in &sv.influences {
                    let Some(Some(bone)) = bone_map.get(usize::from(inf.bone)) else { continue };
                    let r = bind.get(usize::from(inf.bone)).copied().unwrap_or(Mat3::IDENTITY);
                    part.weights.push(Weight {
                        bone: *bone as u16,
                        weight: inf.weight,
                        offset: Vec3A::new(inf.offset.x, inf.offset.y, inf.offset.z),
                        normal: Vec3A::from(r.transpose() * n),
                    });
                }
            }
            if part.weights.len() as u32 == start {
                part.unmatched += 1;
            }
            part.ranges.push((start, part.weights.len() as u32));
        }
        if part.unmatched * 2 > positions.len().max(1) {
            return Err(format!("{} of {} vertices have no skin vertex", part.unmatched, positions.len()));
        }
        Ok(part)
    }

    pub fn vertex_count(&self) -> usize {
        self.ranges.len()
    }

    /// Deformed positions and normals in Bevy object space. Vertices without a skin
    /// vertex keep `rest` (the prepared bind positions).
    pub fn deform(&self, pose: &Pose, rest: &[[f32; 3]], positions: &mut Vec<[f32; 3]>, normals: &mut Vec<[f32; 3]>) {
        positions.clear();
        normals.clear();
        let c = bevy::math::Mat3A::from(FROM_SKELETON);
        for (vi, &(a, b)) in self.ranges.iter().enumerate() {
            if a == b {
                positions.push(rest.get(vi).copied().unwrap_or_default());
                normals.push([0.0, 1.0, 0.0]);
                continue;
            }
            let (mut p, mut n, mut total) = (Vec3A::ZERO, Vec3A::ZERO, 0.0f32);
            for w in &self.weights[a as usize..b as usize] {
                let m = pose.model[usize::from(w.bone)];
                p += w.weight * m.transform_point3a(w.offset);
                n += w.weight * (m.matrix3 * w.normal);
                total += w.weight;
            }
            let p = c * (p / total.max(1e-6));
            let n = (c * n).normalize_or(Vec3A::Y);
            positions.push(p.into());
            normals.push(n.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use respawn::model::baf::BoneTrack;
    use respawn::model::skin::{Influence, SkeletonBone, SkinVertex};

    fn rv(x: f32, y: f32, z: f32) -> respawn::world::Vec3 {
        respawn::world::Vec3 { x, y, z }
    }

    fn two_key_clip(rotations: [[f32; 4]; 2]) -> Clip {
        Clip {
            anim: Animation {
                frames: 2,
                precision: 0,
                bones: vec![BoneTrack {
                    name: "root".into(),
                    rotations: rotations.into(),
                    positions: vec![rv(0.0, 0.0, 0.0), rv(2.0, 0.0, 0.0)],
                }],
            },
            map: vec![Some(0)],
        }
    }

    #[test]
    fn looping_sample_wraps_rounded_boundary_to_first_key() {
        let clip = two_key_clip([[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.0]]);
        let time = -1e-9;
        assert_eq!((time * FRAME_RATE).rem_euclid(2.0), 2.0);
        assert_eq!(clip.sample(0, time, true), clip.sample(0, 0.0, true));
        let (_, position) = clip.sample(0, -0.25 / FRAME_RATE, true).unwrap();
        assert_eq!(position, Vec3::new(0.5, 0.0, 0.0));
    }

    #[test]
    fn sample_normalizes_rotation_keys_before_interpolation() {
        let clip = two_key_clip([[0.0, 0.0, 0.0, 2.0], [0.0, 0.0, 3.0, 3.0]]);
        let (rotation, _) = clip.sample(0, 0.5 / FRAME_RATE, false).unwrap();
        let expected = Quat::from_rotation_z(-std::f32::consts::FRAC_PI_4);
        assert!(((rotation * Vec3::X) - (expected * Vec3::X)).length() < 1e-5);
    }

    #[test]
    fn sample_falls_back_for_invalid_rotation_keys() {
        let valid = [0.0, 0.0, 2.0, 0.0];
        let zero = [0.0; 4];
        let non_finite = [0.0, 0.0, f32::NAN, 1.0];
        for keys in [[valid, zero], [non_finite, valid], [zero, non_finite]] {
            let clip = two_key_clip(keys);
            let (rotation, position) = clip.sample(0, 0.5 / FRAME_RATE, false).unwrap();
            let expected = if keys.contains(&valid) { Vec3::NEG_X } else { Vec3::X };
            assert_eq!(rotation * Vec3::X, expected);
            assert_eq!(position, Vec3::X);
        }
    }

    #[test]
    fn rig_pose_and_skin() {
        // Root at 1 m below its frame's origin (z down = up), a child 0.5 m along x.
        let id = |t: [f32; 3]| [1.0, 0.0, 0.0, t[0], 0.0, 1.0, 0.0, t[1], 0.0, 0.0, 1.0, t[2]];
        let ske = Skeleton {
            bones: vec![
                SkeletonBone { name: "Bip01".into(), parent: -1, matrix: id([0.0, 0.0, -1.0]) },
                SkeletonBone { name: "Bip01 Arm".into(), parent: 0, matrix: id([0.5, 0.0, 0.0]) },
            ],
        };
        let rig = Rig::new(&ske);
        assert_eq!(rig.index("BIP01_ARM"), Some(1));
        let mut pose = Pose::new(&rig);
        pose.update(&rig, Affine3A::IDENTITY);
        // Skeleton z down is Bevy up.
        let at = FROM_SKELETON * Vec3::from(pose.model[1].translation);
        assert!((at - Vec3::new(0.5, 1.0, 0.0)).length() < 1e-5, "{at}");

        // One vertex on the arm, 0.1 m further along x. Mesh space is the half turn of
        // skeleton space: skeleton (0.6, 0, -1) is mesh (-0.6, 0, 1).
        let skin = Skin {
            vertices: vec![SkinVertex {
                position: rv(-0.6, 0.0, 1.0),
                influences: vec![Influence { bone: 0, weight: 1.0, offset: rv(0.1, 0.0, 0.0) }],
            }],
            bones: vec!["Bip01 Arm".into()],
        };
        // Prepared mesh: mesh space with z mirrored.
        let part = SkinnedPart::new(&[[-0.6, 0.0, -1.0]], &[[0.0, 0.0, -1.0]], &skin, &rig).unwrap();
        let (mut p, mut n) = (Vec::new(), Vec::new());
        part.deform(&pose, &[], &mut p, &mut n);
        assert!((Vec3::from(p[0]) - Vec3::new(0.6, 1.0, 0.0)).length() < 1e-5, "{:?}", p[0]);
    }
}
