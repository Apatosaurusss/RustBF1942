//! Battlefield 1942 TreeMesh (`.tm`): trees, bushes and palms. See docs/formats/tm.md.
//!
//! ```text
//! u32 version (3), u32 0, u32 8
//! f32 boundsMin[3], boundsMax[3]   (twice)
//! 4 x part list: u32 count, count x { u32 firstIndex, u32 count, string texture }
//!     list 0 and 2: leaf clusters, `count` is in units of 24 indices (8 triangles)
//!     list 1:       trunk and branches, `count` is in triangles
//!     list 3:       unused in retail files
//! optional collision block (starts with 0xEB97C2FA, same layout as in .sm, no size prefix)
//! u32 vertexCount, vertexCount x 44 bytes:
//!     f32 position[3], f32 normal[3], u8 rgba[4], f32 uv0[2], f32 extra[2]
//! u32 indexCount, u16 indices[indexCount]
//! n x 40-byte sprite records (billboard data, not decoded)
//! ```
//!
//! The collision block has no length prefix and its query-tree tail is not
//! decoded, so the geometry is located by scanning for the first offset where
//! a vertex block, an index block whose indices are all in range, and a tail of
//! whole 40-byte records fit the rest of the file exactly. Every retail file
//! parses this way.

use crate::world::Vec3;
use crate::{latin1_decode, Vfs};

const COLLISION_MAGIC: u32 = 0xEB97_C2FA;
const VERTEX_SIZE: usize = 44;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TmVertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub color: [u8; 4],
    pub uv0: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TmPartKind {
    /// Leaf clusters (lists 0 and 2): alpha-tested, double-sided foliage.
    Leaves,
    /// Trunk and branches (list 1).
    Branches,
    /// List 3 (no retail file uses it).
    Other,
}

/// A run of triangles drawn with one texture.
#[derive(Clone, Debug, PartialEq)]
pub struct TmPart {
    pub kind: TmPartKind,
    /// The texture path as written, e.g. "texture/KE_leaf_T".
    pub texture: String,
    /// Index range into [`TreeMesh::indices`].
    pub first_index: usize,
    pub index_count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct TreeMesh {
    pub version: u32,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    pub parts: Vec<TmPart>,
    pub has_collision: bool,
    pub vertices: Vec<TmVertex>,
    pub indices: Vec<u16>,
    /// Number of 40-byte sprite records after the indices.
    pub sprite_records: usize,
}

fn u32_at(b: &[u8], p: usize) -> Option<u32> {
    let s = b.get(p..p.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn f32_at(b: &[u8], p: usize) -> Option<f32> {
    u32_at(b, p).map(f32::from_bits)
}
fn vec3_at(b: &[u8], p: usize) -> Option<Vec3> {
    Some(Vec3 { x: f32_at(b, p)?, y: f32_at(b, p + 4)?, z: f32_at(b, p + 8)? })
}

/// If a geometry block starts at `p`, its vertex count, index count and end offset.
/// `expected_indices` is where the last part ends: retail files match it exactly.
fn geometry_at(b: &[u8], p: usize, expected_indices: usize) -> Option<(usize, usize, usize)> {
    let nv = u32_at(b, p)? as usize;
    if nv == 0 || nv > 65536 {
        return None;
    }
    let q = p.checked_add(4)?.checked_add(nv.checked_mul(VERTEX_SIZE)?)?;
    let ni = u32_at(b, q)? as usize;
    let end = q.checked_add(4)?.checked_add(ni.checked_mul(2)?)?;
    if ni == 0 || ni % 3 != 0 || (expected_indices > 0 && ni != expected_indices) || end > b.len() || (b.len() - end) % 40 != 0 {
        return None;
    }
    let all_in_range = b[q + 4..end].chunks_exact(2).all(|c| (u16::from_le_bytes([c[0], c[1]]) as usize) < nv);
    all_in_range.then_some((nv, ni, end))
}

impl TreeMesh {
    pub fn parse(b: &[u8]) -> Result<TreeMesh, String> {
        let version = u32_at(b, 0).ok_or("truncated header")?;
        if version != 3 {
            return Err(format!("unsupported version {version}"));
        }
        let bounds_min = vec3_at(b, 12).ok_or("truncated bounds")?;
        let bounds_max = vec3_at(b, 24).ok_or("truncated bounds")?;

        // Four part lists.
        let mut p = 60usize;
        let mut raw_parts: Vec<(TmPartKind, usize, usize, String)> = Vec::new();
        for list in 0..4 {
            let n = u32_at(b, p).ok_or("truncated part list")? as usize;
            p += 4;
            if n > 1024 {
                return Err(format!("implausible part count {n} at offset {}", p - 4));
            }
            for _ in 0..n {
                let first = u32_at(b, p).ok_or("truncated part")? as usize;
                let count = u32_at(b, p + 4).ok_or("truncated part")? as usize;
                let len = u32_at(b, p + 8).ok_or("truncated part")? as usize;
                let name = b.get(p + 12..p + 12 + len).ok_or("truncated texture name")?;
                p += 12 + len;
                let kind = match list {
                    0 | 2 => TmPartKind::Leaves,
                    1 => TmPartKind::Branches,
                    _ => TmPartKind::Other,
                };
                let units = if kind == TmPartKind::Branches { 3 } else { 24 };
                raw_parts.push((kind, first, count.saturating_mul(units), latin1_decode(name)));
            }
        }

        // Optional collision block, then the geometry (located by scanning, see module docs).
        let expected = raw_parts.iter().map(|(_, first, count, _)| first.saturating_add(*count)).max().unwrap_or(0);
        let has_collision = u32_at(b, p) == Some(COLLISION_MAGIC);
        let start = if has_collision { p } else { p + 4 };
        let (geo, (nv, ni, end)) = (start..b.len().saturating_sub(8))
            .find_map(|q| geometry_at(b, q, expected).map(|g| (q, g)))
            .ok_or("no geometry block found")?;

        let mut vertices = Vec::with_capacity(nv);
        for i in 0..nv {
            let o = geo + 4 + i * VERTEX_SIZE;
            vertices.push(TmVertex {
                position: vec3_at(b, o).ok_or("truncated vertex")?,
                normal: vec3_at(b, o + 12).ok_or("truncated vertex")?,
                color: [b[o + 24], b[o + 25], b[o + 26], b[o + 27]],
                uv0: [f32_at(b, o + 28).ok_or("truncated vertex")?, f32_at(b, o + 32).ok_or("truncated vertex")?],
            });
        }
        let ib = geo + 4 + nv * VERTEX_SIZE + 4;
        let indices: Vec<u16> = b[ib..end].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        debug_assert_eq!(indices.len(), ni);

        // Clamp each part to the index buffer; drop empty ones.
        let parts = raw_parts
            .into_iter()
            .filter_map(|(kind, first, count, texture)| {
                let first = first.min(ni);
                let count = count.min(ni - first) / 3 * 3;
                (count > 0).then_some(TmPart { kind, texture, first_index: first, index_count: count })
            })
            .collect();

        Ok(TreeMesh {
            version,
            bounds_min,
            bounds_max,
            parts,
            has_collision,
            vertices,
            indices,
            sprite_records: (b.len() - end) / 40,
        })
    }

    pub fn load(vfs: &Vfs, path: &str) -> Result<TreeMesh, String> {
        TreeMesh::parse(&vfs.read(path).ok_or("file not found")?)
    }

    /// The triangles of a part, in the file's (left-handed) winding.
    pub fn triangles(&self, part: &TmPart) -> impl Iterator<Item = [u16; 3]> + '_ {
        self.indices[part.first_index..part.first_index + part.index_count].chunks_exact(3).map(|t| [t[0], t[1], t[2]])
    }
}
