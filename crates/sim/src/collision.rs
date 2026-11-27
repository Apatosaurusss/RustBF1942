//! Static collision world: the terrain heightfield plus the collision meshes of
//! placed objects (`.sm` collision blocks), in right-handed world coordinates.
//!
//! Queries are sphere-based: [`CollisionWorld::push_sphere`] returns contacts that
//! push a sphere out of the terrain and out of every triangle it overlaps. That is
//! enough for soldier movement; vehicles and projectiles get their own queries later.

use std::collections::HashMap;

use glam::{Affine3A, Vec3};
use respawn::model::sm::StandardMesh;
use respawn::world::Terrain;
use respawn::Vfs;
use respawn_level::MeshInstance;

/// Size of a cell of the triangle grid, metres.
const CELL: f32 = 8.0;

/// Which queries a triangle takes part in. Objects with two collision blocks have a
/// coarse block 0 (closed hulls: vehicle-vs-world) and a detailed block 1 with open
/// doorways and interiors, which soldiers walk on and projectiles hit.
pub const WALK: u8 = 1;
/// Projectiles test the detailed block (block 1) when an object has one.
pub const BULLET: u8 = 2;
/// Vehicle-vs-world collision (block 0); not used by any query yet.
pub const VEHICLE: u8 = 4;

/// `Tri::object` for triangles that belong to no placed object.
pub const NO_OBJECT: u32 = u32::MAX;

/// Shoot-through collision material (weapons spec 11, step 4).
pub const SHOOT_THROUGH_MATERIAL: u16 = 90;

/// A world-space triangle with its collision material id.
#[derive(Clone, Copy, Debug)]
pub struct Tri {
    pub a: Vec3,
    pub b: Vec3,
    pub c: Vec3,
    pub material: u16,
    /// [`WALK`] and/or [`BULLET`].
    pub flags: u8,
    /// Placement index of the object this triangle belongs to ([`NO_OBJECT`] for none).
    pub object: u32,
}

/// What a swept segment hit first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HitKind {
    Terrain,
    Water,
    Object,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentHit {
    /// Fraction along the segment, 0..1.
    pub t: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub material: u16,
    pub kind: HitKind,
    /// The placed object hit ([`NO_OBJECT`] for terrain and water).
    pub object: u32,
}

/// A push-out contact: move the sphere centre by `normal * depth`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub normal: Vec3,
    pub depth: f32,
    /// Collision material id (terrain contacts use the terrain material map value).
    pub material: u16,
    pub terrain: bool,
}

/// The terrain as a heightfield, sampled the way the game does (bilinear).
pub struct Heightfield {
    pub terrain: Terrain,
}

impl Heightfield {
    /// Height at right-handed world (x, z): Refractor z is `-z`.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        self.terrain.height_at(x, -z)
    }

    /// Surface normal at right-handed (x, z), from central differences.
    pub fn normal(&self, x: f32, z: f32) -> Vec3 {
        let e = (self.terrain.world_size / self.terrain.resolution.max(1) as f32).max(0.5);
        let dx = (self.height(x + e, z) - self.height(x - e, z)) / (2.0 * e);
        let dz = (self.height(x, z + e) - self.height(x, z - e)) / (2.0 * e);
        Vec3::new(-dx, 1.0, -dz).normalize()
    }

    pub fn water_level(&self) -> f32 {
        self.terrain.water_level
    }

    /// Ground material id at right-handed (x, z) from the level's material map
    /// (`materialmap.raw`: one byte per cell, rows south to north like the heightmap).
    pub fn material(&self, x: f32, z: f32) -> u16 {
        let m = &self.terrain.materials;
        let size = (m.len() as f64).sqrt() as usize;
        if size == 0 || size * size != m.len() || self.terrain.world_size <= 0.0 {
            return 0;
        }
        let cell = |v: f32| ((v / self.terrain.world_size * size as f32).floor() as isize).clamp(0, size as isize - 1) as usize;
        u16::from(m[cell(-z) * size + cell(x)])
    }
}

#[derive(Default)]
pub struct CollisionWorld {
    pub heightfield: Option<Heightfield>,
    pub tris: Vec<Tri>,
    grid: HashMap<(i32, i32), Vec<u32>>,
    /// Destroyed objects: their triangles are ignored by every query.
    pub disabled: std::collections::HashSet<u32>,
    /// Meshes whose collision could not be read, for diagnostics.
    pub failed_meshes: Vec<String>,
}

fn cell_of(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

impl CollisionWorld {
    /// Build from a level: terrain plus the first collision block of every placed `.sm`.
    pub fn build(vfs: &Vfs, terrain: Option<Terrain>, instances: &[MeshInstance]) -> CollisionWorld {
        let mut world = CollisionWorld { heightfield: terrain.map(|terrain| Heightfield { terrain }), ..Default::default() };
        // Each mesh's collision triangles once, in mesh space (already right-handed).
        let mut cache: HashMap<&str, Option<Vec<(Vec3, Vec3, Vec3, u16, u8)>>> = HashMap::new();
        for inst in instances.iter().filter(|i| i.mesh.ends_with(".sm")) {
            let local = cache.entry(inst.mesh.as_str()).or_insert_with(|| match StandardMesh::load(vfs, &inst.mesh) {
                Ok(sm) if !sm.collision.is_empty() => {
                    // Block 0 is the coarse vehicle hull; block 1 (when present) is the
                    // detailed mesh soldiers walk on and projectiles hit.
                    let blocks: Vec<(usize, u8)> = if sm.collision.len() >= 2 {
                        vec![(0, VEHICLE), (1, WALK | BULLET)]
                    } else {
                        vec![(0, WALK | BULLET | VEHICLE)]
                    };
                    let mut tris = Vec::new();
                    for (bi, flags) in blocks {
                        let c = &sm.collision[bi];
                        let p = |i: u16| {
                            let v = c.vertices[i as usize].position;
                            Vec3::new(v.x, v.y, -v.z)
                        };
                        tris.extend(c.faces.iter().map(|f| (p(f.v[0]), p(f.v[1]), p(f.v[2]), f.material, flags)));
                    }
                    Some(tris)
                }
                Ok(_) => Some(Vec::new()),
                Err(_) => None,
            });
            match local {
                Some(tris) => {
                    for &(a, b, c, material, flags) in tris.iter() {
                        world.add_tri(&inst.transform, a, b, c, material, flags, inst.placement);
                    }
                }
                None => world.failed_meshes.push(inst.mesh.clone()),
            }
        }
        world
    }

    #[allow(clippy::too_many_arguments)]
    fn add_tri(&mut self, t: &Affine3A, a: Vec3, b: Vec3, c: Vec3, material: u16, flags: u8, object: u32) {
        let tri = Tri { a: t.transform_point3(a), b: t.transform_point3(b), c: t.transform_point3(c), material, flags, object };
        if (tri.b - tri.a).cross(tri.c - tri.a).length_squared() < 1e-12 {
            return; // degenerate
        }
        self.push_tri(tri);
    }

    /// Add a world-space triangle (used by tests and tools).
    pub fn push_tri(&mut self, tri: Tri) {
        let idx = self.tris.len() as u32;
        let lo = tri.a.min(tri.b).min(tri.c);
        let hi = tri.a.max(tri.b).max(tri.c);
        for cx in cell_of(lo.x)..=cell_of(hi.x) {
            for cz in cell_of(lo.z)..=cell_of(hi.z) {
                self.grid.entry((cx, cz)).or_default().push(idx);
            }
        }
        self.tris.push(tri);
    }

    /// Contacts pushing a sphere (centre, radius) out of the terrain and of triangles.
    pub fn push_sphere(&self, centre: Vec3, radius: f32, out: &mut Vec<Contact>) {
        out.clear();
        if let Some(h) = &self.heightfield {
            let ground = h.height(centre.x, centre.z);
            let n = h.normal(centre.x, centre.z);
            // Distance from the centre to the local tangent plane of the terrain.
            let dist = (centre.y - ground) * n.y;
            if dist < radius {
                out.push(Contact { normal: n, depth: radius - dist, material: h.material(centre.x, centre.z), terrain: true });
            }
        }
        let mut seen: Vec<u32> = Vec::new();
        for cx in cell_of(centre.x - radius)..=cell_of(centre.x + radius) {
            for cz in cell_of(centre.z - radius)..=cell_of(centre.z + radius) {
                let Some(list) = self.grid.get(&(cx, cz)) else { continue };
                for &i in list {
                    if seen.contains(&i) {
                        continue;
                    }
                    seen.push(i);
                    let t = &self.tris[i as usize];
                    if t.flags & WALK == 0 || self.disabled.contains(&t.object) {
                        continue;
                    }
                    let p = closest_point_on_triangle(centre, t.a, t.b, t.c);
                    let d = centre - p;
                    let len = d.length();
                    if len < radius && len > 1e-6 {
                        out.push(Contact { normal: d / len, depth: radius - len, material: t.material, terrain: false });
                    }
                }
            }
        }
    }

    /// Ground height under (x, z): the terrain, or the highest triangle below `from_y`.
    pub fn ground_below(&self, x: f32, z: f32, from_y: f32) -> Option<f32> {
        let mut best = self.heightfield.as_ref().map(|h| h.height(x, z)).filter(|h| *h <= from_y);
        if let Some(list) = self.grid.get(&(cell_of(x), cell_of(z))) {
            for &i in list {
                let t = &self.tris[i as usize];
                if t.flags & WALK == 0 || self.disabled.contains(&t.object) {
                    continue;
                }
                if let Some(y) = ray_down(x, z, t) {
                    if y <= from_y && best.is_none_or(|b| y > b) {
                        best = Some(y);
                    }
                }
            }
        }
        best
    }

    pub fn water_level(&self) -> Option<f32> {
        self.heightfield.as_ref().map(Heightfield::water_level)
    }

    /// The first thing a projectile moving from `start` to `end` touches (weapons spec 11):
    /// terrain, the water plane (if `water`), or a [`BULLET`] triangle. Shoot-through
    /// material 90 is skipped.
    pub fn segment_hit(&self, start: Vec3, end: Vec3, water: bool) -> Option<SegmentHit> {
        let d = end - start;
        let len = d.length();
        if len < 1e-6 {
            return None;
        }
        let mut best: Option<SegmentHit> = None;
        let mut take = |h: SegmentHit| {
            if best.is_none_or(|b| h.t < b.t) {
                best = Some(h);
            }
        };

        if let Some(h) = &self.heightfield {
            // March in 1 m steps; refine the first crossing by bisection.
            let steps = (len.ceil() as usize).clamp(1, 4096);
            let above = |p: Vec3| p.y - h.height(p.x, p.z);
            if above(start) >= 0.0 {
                let mut prev_t = 0.0f32;
                for i in 1..=steps {
                    let t = i as f32 / steps as f32;
                    if above(start + d * t) < 0.0 {
                        let (mut lo, mut hi) = (prev_t, t);
                        for _ in 0..12 {
                            let mid = (lo + hi) * 0.5;
                            if above(start + d * mid) < 0.0 {
                                hi = mid;
                            } else {
                                lo = mid;
                            }
                        }
                        let p = start + d * hi;
                        take(SegmentHit { t: hi, point: p, normal: h.normal(p.x, p.z), material: h.material(p.x, p.z), kind: HitKind::Terrain, object: NO_OBJECT });
                        break;
                    }
                    prev_t = t;
                }
            }
            if water {
                let w = h.water_level();
                if start.y >= w && end.y < w {
                    let t = (start.y - w) / (start.y - end.y);
                    take(SegmentHit { t, point: start + d * t, normal: Vec3::Y, material: 1, kind: HitKind::Water, object: NO_OBJECT });
                }
            }
        }

        // Triangles in the cells the segment crosses (sampled every half cell, plus neighbours).
        let samples = ((len / (CELL * 0.5)).ceil() as usize).max(1);
        let mut cells: Vec<(i32, i32)> = Vec::new();
        for i in 0..=samples {
            let p = start + d * (i as f32 / samples as f32);
            for dx in -1..=1 {
                for dz in -1..=1 {
                    let c = (cell_of(p.x) + dx, cell_of(p.z) + dz);
                    if !cells.contains(&c) {
                        cells.push(c);
                    }
                }
            }
        }
        let mut seen: Vec<u32> = Vec::new();
        for c in cells {
            let Some(list) = self.grid.get(&c) else { continue };
            for &i in list {
                if seen.contains(&i) {
                    continue;
                }
                seen.push(i);
                let tri = &self.tris[i as usize];
                if tri.flags & BULLET == 0 || tri.material == SHOOT_THROUGH_MATERIAL || self.disabled.contains(&tri.object) {
                    continue;
                }
                if let Some(t) = segment_triangle(start, d, tri.a, tri.b, tri.c) {
                    let mut n = (tri.b - tri.a).cross(tri.c - tri.a).normalize_or(Vec3::Y);
                    if n.dot(d) > 0.0 {
                        n = -n;
                    }
                    take(SegmentHit { t, point: start + d * t, normal: n, material: tri.material, kind: HitKind::Object, object: tri.object });
                }
            }
        }
        best
    }
}

/// Moller-Trumbore: fraction t in [0, 1] where `start + d * t` meets triangle abc (either side).
fn segment_triangle(start: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = start - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (0.0..=1.0).contains(&t).then_some(t)
}

/// Height where a vertical line at (x, z) meets the triangle, if it does.
fn ray_down(x: f32, z: f32, t: &Tri) -> Option<f32> {
    let (a, b, c) = (t.a, t.b, t.c);
    let d = (b.z - c.z) * (a.x - c.x) + (c.x - b.x) * (a.z - c.z);
    if d.abs() < 1e-9 {
        return None;
    }
    let w1 = ((b.z - c.z) * (x - c.x) + (c.x - b.x) * (z - c.z)) / d;
    let w2 = ((c.z - a.z) * (x - c.x) + (a.x - c.x) * (z - c.z)) / d;
    let w3 = 1.0 - w1 - w2;
    (w1 >= 0.0 && w2 >= 0.0 && w3 >= 0.0).then(|| w1 * a.y + w2 * b.y + w3 * c.y)
}

/// Closest point on triangle abc to p (Ericson, Real-Time Collision Detection 5.1.5).
pub fn closest_point_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor(y: f32) -> CollisionWorld {
        let mut w = CollisionWorld::default();
        let (a, b, c, d) = (Vec3::new(-10.0, y, -10.0), Vec3::new(10.0, y, -10.0), Vec3::new(10.0, y, 10.0), Vec3::new(-10.0, y, 10.0));
        w.push_tri(Tri { a, b, c, material: 1, flags: WALK | BULLET, object: NO_OBJECT });
        w.push_tri(Tri { a, b: c, c: d, material: 1, flags: WALK | BULLET, object: NO_OBJECT });
        w
    }

    #[test]
    fn segments_hit_the_nearest_surface_and_skip_material_90() {
        let mut w = floor(0.0);
        let (a, b, c) = (Vec3::new(-5.0, 2.0, -5.0), Vec3::new(5.0, 2.0, -5.0), Vec3::new(0.0, 2.0, 5.0));
        w.push_tri(Tri { a, b, c, material: SHOOT_THROUGH_MATERIAL, flags: BULLET, object: NO_OBJECT });
        let h = w.segment_hit(Vec3::new(0.5, 10.0, 0.5), Vec3::new(0.5, -10.0, 0.5), true).expect("hit");
        assert_eq!(h.kind, HitKind::Object);
        assert!((h.t - 0.5).abs() < 1e-5 && h.normal.y > 0.99 && h.material == 1, "{h:?}");
        assert!(w.segment_hit(Vec3::new(0.5, 10.0, 0.5), Vec3::new(0.5, 5.0, 0.5), true).is_none());
    }

    #[test]
    fn sphere_resting_in_a_floor_is_pushed_up() {
        let w = floor(0.0);
        let mut cs = Vec::new();
        w.push_sphere(Vec3::new(0.5, 0.2, 0.5), 0.3, &mut cs);
        assert!(!cs.is_empty());
        for c in &cs {
            assert!((c.normal - Vec3::Y).length() < 1e-4);
            assert!((c.depth - 0.1).abs() < 1e-4);
        }
        w.push_sphere(Vec3::new(0.5, 1.0, 0.5), 0.3, &mut cs);
        assert!(cs.is_empty());
    }

    #[test]
    fn ground_below_finds_the_floor() {
        let w = floor(3.0);
        assert_eq!(w.ground_below(1.0, 1.0, 10.0), Some(3.0));
        assert_eq!(w.ground_below(1.0, 1.0, 2.0), None);
        assert_eq!(w.ground_below(50.0, 1.0, 10.0), None);
    }

    #[test]
    fn closest_point_regions() {
        let (a, b, c) = (Vec3::ZERO, Vec3::X, Vec3::Z);
        let p = closest_point_on_triangle(Vec3::new(0.2, 1.0, 0.2), a, b, c);
        assert!((p - Vec3::new(0.2, 0.0, 0.2)).length() < 1e-6, "{p}");
        assert_eq!(closest_point_on_triangle(Vec3::new(-1.0, 0.0, -1.0), a, b, c), a);
        assert_eq!(closest_point_on_triangle(Vec3::new(2.0, 0.0, 0.0), a, b, c), b);
    }
}
