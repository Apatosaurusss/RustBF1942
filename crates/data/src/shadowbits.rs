//! `LightmapShadowBits.lsb`: which ground texels lie in baked shadow. The engine uses
//! it to darken things standing in the shadow of buildings and hills (trees, soldiers,
//! vehicles). See docs/formats/lsb.md.
//!
//! ```text
//! one record per colour-map tile that exists, tiles in (z outer, x inner) order:
//!     u32 width                    // texels per row (1024 in retail); 0: no record body
//!     u32 rows
//!     u32 extra[rows]
//!     rows x { u16 run[1 + extra[i]] }   // low 11 bits: run length; bit 0x2000: shadow
//! ```
//!
//! Row 0 is a tile's south edge, like the colour-map image. Each row's runs add up to
//! `width`. A tile covers [`crate::world::COLOR_TILE_METRES`] of the world.

use crate::world::{Terrain, COLOR_TILE_METRES};
use crate::Vfs;
use std::collections::BTreeMap;

const SHADOW: u16 = 0x2000;
const LENGTH: u16 = 0x07ff;

#[derive(Clone, Debug, Default)]
struct Tile {
    width: u32,
    rows: Vec<Vec<u16>>,
}

impl Tile {
    fn shadowed(&self, u: f32, v: f32) -> bool {
        if self.rows.is_empty() || self.width == 0 {
            return false;
        }
        let row = ((v * self.rows.len() as f32) as usize).min(self.rows.len() - 1);
        let col = ((u * self.width as f32) as u32).min(self.width - 1);
        let mut x = 0u32;
        for &r in &self.rows[row] {
            x += u32::from(r & LENGTH);
            if col < x {
                return r & SHADOW != 0;
            }
        }
        false
    }
}

/// Parsed shadow mask, keyed by world tile cell (x, z).
#[derive(Clone, Debug, Default)]
pub struct ShadowBits {
    cells: BTreeMap<(i32, i32), Tile>,
}

fn u32_at(b: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}

impl ShadowBits {
    /// Parse records for `cells` (world tile cells in file order).
    pub fn parse(b: &[u8], cells: &[(i32, i32)]) -> Result<ShadowBits, String> {
        let mut p = 0;
        let mut out = ShadowBits::default();
        for &cell in cells {
            let Some(width) = u32_at(b, p) else { break };
            p += 4;
            if width == 0 {
                continue;
            }
            let n = u32_at(b, p).ok_or("truncated record")? as usize;
            p += 4;
            if n > 1 << 16 {
                return Err(format!("implausible row count {n}"));
            }
            let extra: Vec<usize> = (0..n).map(|i| u32_at(b, p + 4 * i).map(|v| v as usize)).collect::<Option<_>>().ok_or("truncated row table")?;
            p += 4 * n;
            let mut rows = Vec::with_capacity(n);
            for e in extra {
                let k = 1 + e;
                let s = b.get(p..p + 2 * k).ok_or("truncated row")?;
                rows.push(s.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect());
                p += 2 * k;
            }
            out.cells.insert(cell, Tile { width, rows });
        }
        Ok(out)
    }

    /// The level's mask, next to its colour-map tiles. Records follow the tiles that
    /// exist, walking the world's tile cells row by row (z outer, x inner).
    pub fn load(vfs: &Vfs, t: &Terrain) -> Option<ShadowBits> {
        let base = crate::path::normalize(&t.tex_base_name);
        let dir = base.rsplit_once('/').map_or("", |(d, _)| d);
        let bytes = vfs.read(&format!("{dir}/lightmapshadowbits.lsb"))?;
        let grid = ((t.world_size / COLOR_TILE_METRES).ceil() as i32).max(1);
        let mut cells = Vec::new();
        for b in 0..grid {
            for a in 0..grid {
                let (xx, zz) = (a - t.tex_offset.0, b - t.tex_offset.1);
                if xx >= 0 && zz >= 0 && vfs.exists(&format!("{base}{xx:02}x{zz:02}.dds")) {
                    cells.push((a, b));
                }
            }
        }
        ShadowBits::parse(&bytes, &cells).ok()
    }

    /// Number of tile records read.
    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Whether world point (x, z) (Refractor metres, z north) is in baked shadow.
    pub fn in_shadow(&self, x: f32, z: f32) -> bool {
        let (a, b) = ((x / COLOR_TILE_METRES).floor() as i32, (z / COLOR_TILE_METRES).floor() as i32);
        self.cells
            .get(&(a, b))
            .is_some_and(|t| t.shadowed(x / COLOR_TILE_METRES - a as f32, z / COLOR_TILE_METRES - b as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_query() {
        // One 4x2 tile: row 0 = [lit 1, shadow 2, lit 1], row 1 = [lit 4].
        let mut b = Vec::new();
        for v in [4u32, 2, 2, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in [1u16, 2 | SHADOW, 1, 4] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let s = ShadowBits::parse(&b, &[(1, 0)]).unwrap();
        let m = COLOR_TILE_METRES;
        assert!(!s.in_shadow(m + 0.1 * m, 0.1 * m));
        assert!(s.in_shadow(m + 0.4 * m, 0.1 * m));
        assert!(!s.in_shadow(m + 0.9 * m, 0.1 * m));
        assert!(!s.in_shadow(m + 0.4 * m, 0.9 * m));
        assert!(!s.in_shadow(0.4 * m, 0.1 * m)); // no record for cell (0, 0)
    }
}
