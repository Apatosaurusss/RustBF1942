//! Skins (`.skn`): how an AnimatedMesh's vertices follow bones. See docs/formats/skin.md.
//!
//! ```text
//! u32 version (1), u32 vertexCount
//! vertexCount x {
//!     f32 position[3]                  // bind-pose position (mesh space, left-handed)
//!     u8  influenceCount
//!     influenceCount x { u16 bone; f32 weight; f32 offset[3] }   // offset in bone space
//! }
//! u16 boneCount; boneCount x { u16 length; char name[length] }   // `bone` indexes this
//! ```
//!
//! A skin vertex is matched to mesh vertices by position: the mesh stores each
//! position once per material and LOD, the skin once.

use crate::world::Vec3;
use crate::Vfs;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Influence {
    pub bone: u16,
    pub weight: f32,
    /// Vertex position relative to the bone.
    pub offset: Vec3,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkinVertex {
    pub position: Vec3,
    pub influences: Vec<Influence>,
}

#[derive(Clone, Debug, Default)]
pub struct Skin {
    pub vertices: Vec<SkinVertex>,
    /// Bone names that [`Influence::bone`] indexes (soldier skins list only the bones they
    /// use, in their own order). Empty when the trailer is missing or unreadable.
    pub bones: Vec<String>,
}

fn f32_at(b: &[u8], p: usize) -> Option<f32> {
    Some(f32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}

fn vec3_at(b: &[u8], p: usize) -> Option<Vec3> {
    Some(Vec3 { x: f32_at(b, p)?, y: f32_at(b, p + 4)?, z: f32_at(b, p + 8)? })
}

/// The trailer: `u16 count` then `count` length-prefixed names.
fn bone_names(b: &[u8]) -> Option<Vec<String>> {
    let n = usize::from(u16::from_le_bytes(b.get(0..2)?.try_into().ok()?));
    let mut p = 2;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let len = usize::from(u16::from_le_bytes(b.get(p..p + 2)?.try_into().ok()?));
        let s = b.get(p + 2..p + 2 + len)?;
        out.push(crate::latin1_decode(s.split(|c| *c == 0).next().unwrap_or_default()));
        p += 2 + len;
    }
    Some(out)
}

impl Skin {
    pub fn parse(b: &[u8]) -> Result<Skin, String> {
        let u32_at = |p: usize| b.get(p..p + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
        let version = u32_at(0).ok_or("truncated header")?;
        if version != 1 {
            return Err(format!("unsupported skin version {version}"));
        }
        let n = u32_at(4).ok_or("truncated header")? as usize;
        if n > 1 << 20 {
            return Err(format!("implausible vertex count {n}"));
        }
        let mut p = 8;
        let mut vertices = Vec::with_capacity(n);
        for i in 0..n {
            let position = vec3_at(b, p).ok_or_else(|| format!("truncated vertex {i}"))?;
            let k = *b.get(p + 12).ok_or_else(|| format!("truncated vertex {i}"))? as usize;
            p += 13;
            let mut influences = Vec::with_capacity(k);
            for _ in 0..k {
                let bone = b.get(p..p + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or("truncated influence")?;
                let weight = f32_at(b, p + 2).ok_or("truncated influence")?;
                let offset = vec3_at(b, p + 6).ok_or("truncated influence")?;
                influences.push(Influence { bone, weight, offset });
                p += 18;
            }
            vertices.push(SkinVertex { position, influences });
        }
        Ok(Skin { vertices, bones: bone_names(b.get(p..).unwrap_or_default()).unwrap_or_default() })
    }

    pub fn load(vfs: &Vfs, path: &str) -> Result<Skin, String> {
        Skin::parse(&vfs.read(path).ok_or("file not found")?)
    }

    /// The skin vertex at (within 1 mm of) `position`, if any.
    pub fn find(&self, position: Vec3) -> Option<&SkinVertex> {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        self.vertices
            .iter()
            .find(|v| close(v.position.x, position.x) && close(v.position.y, position.y) && close(v.position.z, position.z))
    }

    /// `position` deformed with posed bones (translations, bone space = mesh axes): the
    /// weighted sum of `bone + offset`. A bone that is `None` (not posed) keeps its share
    /// of the vertex at the bind position. Positions without a skin vertex stay put.
    pub fn deform(&self, position: Vec3, bones: &[Option<Vec3>]) -> Vec3 {
        let Some(v) = self.find(position) else { return position };
        let (mut out, mut total) = (Vec3::default(), 0.0f32);
        for inf in &v.influences {
            let p = match bones.get(inf.bone as usize).copied().flatten() {
                Some(b) => Vec3 { x: b.x + inf.offset.x, y: b.y + inf.offset.y, z: b.z + inf.offset.z },
                None => position,
            };
            out.x += inf.weight * p.x;
            out.y += inf.weight * p.y;
            out.z += inf.weight * p.z;
            total += inf.weight;
        }
        if total <= 1e-6 {
            return position;
        }
        Vec3 { x: out.x / total, y: out.y / total, z: out.z / total }
    }
}

/// A skeleton (`.ske`): bones with a parent and a 3x4 row-major matrix.
#[derive(Clone, Debug, Default)]
pub struct Skeleton {
    pub bones: Vec<SkeletonBone>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonBone {
    pub name: String,
    /// Parent bone index, -1 for none.
    pub parent: i16,
    /// Row-major 3x4: rotation in the first three columns, translation in the fourth.
    pub matrix: [f32; 12],
}

impl SkeletonBone {
    pub fn translation(&self) -> Vec3 {
        Vec3 { x: self.matrix[3], y: self.matrix[7], z: self.matrix[11] }
    }
}

impl Skeleton {
    pub fn parse(b: &[u8]) -> Result<Skeleton, String> {
        let u32_at = |p: usize| b.get(p..p + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
        if u32_at(0).ok_or("truncated header")? != 1 {
            return Err("unsupported skeleton version".into());
        }
        let n = u32_at(4).ok_or("truncated header")? as usize;
        if n > 4096 {
            return Err(format!("implausible bone count {n}"));
        }
        let mut p = 8;
        let mut bones = Vec::with_capacity(n);
        for i in 0..n {
            let len = b
                .get(p..p + 2)
                .map(|s| u16::from_le_bytes([s[0], s[1]]))
                .ok_or_else(|| format!("truncated bone {i}"))? as usize;
            let name = b.get(p + 2..p + 2 + len).ok_or_else(|| format!("truncated bone {i}"))?;
            let name = crate::latin1_decode(name.split(|c| *c == 0).next().unwrap_or_default());
            p += 2 + len;
            let parent = b.get(p..p + 2).map(|s| i16::from_le_bytes([s[0], s[1]])).ok_or("truncated bone")?;
            p += 2;
            let mut matrix = [0.0f32; 12];
            for (k, m) in matrix.iter_mut().enumerate() {
                *m = f32_at(b, p + 4 * k).ok_or("truncated bone matrix")?;
            }
            p += 48;
            bones.push(SkeletonBone { name, parent, matrix });
        }
        Ok(Skeleton { bones })
    }

    pub fn load(vfs: &Vfs, path: &str) -> Result<Skeleton, String> {
        Skeleton::parse(&vfs.read(path).ok_or("file not found")?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skin_bytes() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        for v in [-1.245f32, 0.056, 1.473] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.push(1);
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1.0f32.to_le_bytes());
        for v in [-0.245f32, -0.214, 0.273] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b
    }

    #[test]
    fn parse_and_deform() {
        let s = Skin::parse(&skin_bytes()).unwrap();
        assert_eq!(s.vertices.len(), 1);
        let p = s.vertices[0].position;
        let bones = [None, Some(Vec3 { x: -1.0, y: -0.03, z: 1.2 })];
        let d = s.deform(p, &bones);
        assert!((d.x + 1.245).abs() < 1e-4 && (d.y + 0.244).abs() < 1e-4 && (d.z - 1.473).abs() < 1e-4, "{d:?}");
        // Unknown positions and unposed or missing bones leave the vertex alone.
        let q = Vec3 { x: 5.0, y: 5.0, z: 5.0 };
        assert_eq!(s.deform(q, &bones), q);
        assert_eq!(s.deform(p, &bones[..1]), p);
        assert_eq!(s.deform(p, &[None, None]), p);
        assert!(Skin::parse(&[1, 0, 0, 0]).is_err());
    }
}
