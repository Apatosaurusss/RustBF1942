//! Static collision world: the terrain heightfield plus the collision meshes of
//! placed objects (`.sm` collision blocks), in right-handed world coordinates.
//!
//! Queries are sphere-based: [`CollisionWorld::push_sphere`] returns contacts that
//! push a sphere out of the terrain and out of every triangle it overlaps; segments
//! ([`CollisionWorld::segment_hit`]) serve projectiles and vehicle wheels.
//!
//! Spawned vehicles are [`Mover`]s: their triangles are kept apart from the static
//! grid and follow the vehicle (see [`CollisionWorld::move_object`]).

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
/// Vehicle-vs-world collision (block 0): vehicle hulls and wheels.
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
    /// The segment hit the outside of the surface (always true for terrain and
    /// water). Collision triangles wind so that `(b - a) x (c - a)` points out.
    pub front: bool,
}

/// A push-out contact: move the sphere centre by `normal * depth`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub normal: Vec3,
    pub depth: f32,
    /// Collision material id (terrain contacts use the terrain material map value).
    pub material: u16,
    pub terrain: bool,
    /// The sphere centre is behind the triangle (inside a closed hull).
    pub inside: bool,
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

/// The collision triangles of one movable object (a spawned vehicle).
pub struct Mover {
    /// Triangles where the object was built (world space at load).
    pub rest: Vec<Tri>,
    /// Triangles where the object is now.
    pub tris: Vec<Tri>,
    /// Current bounds of `tris`.
    pub lo: Vec3,
    pub hi: Vec3,
}

impl Mover {
    fn new(rest: Vec<Tri>) -> Mover {
        let mut m = Mover { tris: rest.clone(), rest, lo: Vec3::ZERO, hi: Vec3::ZERO };
        m.refresh_bounds();
        m
    }

    fn refresh_bounds(&mut self) {
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for t in &self.tris {
            lo = lo.min(t.a).min(t.b).min(t.c);
            hi = hi.max(t.a).max(t.b).max(t.c);
        }
        self.lo = lo;
        self.hi = hi;
    }

    fn overlaps(&self, lo: Vec3, hi: Vec3) -> bool {
        self.lo.cmple(hi).all() && self.hi.cmpge(lo).all()
    }
}

#[derive(Default)]
pub struct CollisionWorld {
    pub heightfield: Option<Heightfield>,
    pub tris: Vec<Tri>,
    grid: HashMap<(i32, i32), Vec<u32>>,
    /// Movable objects (spawned vehicles) by placement index.
    pub movers: HashMap<u32, Mover>,
    /// Destroyed objects: their triangles are ignored by every query.
    pub disabled: std::collections::HashSet<u32>,
    /// Meshes whose collision could not be read, for diagnostics.
    pub failed_meshes: Vec<String>,
}

fn cell_of(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

impl CollisionWorld {
    /// Build from a level: terrain plus the collision blocks of every placed `.sm`.
    /// Parts of spawned vehicles (`root != object`) become [`Mover`]s.
    pub fn build(vfs: &Vfs, terrain: Option<Terrain>, instances: &[MeshInstance]) -> CollisionWorld {
        let mut world = CollisionWorld { heightfield: terrain.map(|terrain| Heightfield { terrain }), ..Default::default() };
        let mut movers: HashMap<u32, Vec<Tri>> = HashMap::new();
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
                    let movable = inst.root != inst.object;
                    let t = &inst.transform;
                    for &(a, b, c, material, flags) in tris.iter() {
                        let (a, b, c) = (t.transform_point3(a), t.transform_point3(b), t.transform_point3(c));
                        if (b - a).cross(c - a).length_squared() < 1e-12 {
                            continue; // degenerate
                        }
                        let tri = Tri { a, b, c, material, flags, object: inst.placement };
                        if movable {
                            movers.entry(inst.placement).or_default().push(tri);
                        } else {
                            world.push_tri(tri);
                        }
                    }
                }
                None => world.failed_meshes.push(inst.mesh.clone()),
            }
        }
        world.movers = movers.into_iter().map(|(p, tris)| (p, Mover::new(tris))).collect();
        world
    }

    /// Move a [`Mover`]: `delta` maps where the object was built to where it is now.
    pub fn move_object(&mut self, placement: u32, delta: &Affine3A) {
        if let Some(m) = self.movers.get_mut(&placement) {
            for (t, r) in m.tris.iter_mut().zip(&m.rest) {
                t.a = delta.transform_point3(r.a);
                t.b = delta.transform_point3(r.b);
                t.c = delta.transform_point3(r.c);
            }
            m.refresh_bounds();
        }
    }

    /// Add a movable object (used by tests and tools).
    pub fn add_mover(&mut self, placement: u32, tris: Vec<Tri>) {
        self.movers.insert(placement, Mover::new(tris));
    }

    /// Movers' triangles overlapping a box, skipping `exclude` and destroyed objects.
    fn mover_tris(&self, lo: Vec3, hi: Vec3, exclude: u32) -> impl Iterator<Item = &Tri> {
        self.movers
            .iter()
            .filter(move |(p, m)| **p != exclude && !self.disabled.contains(*p) && m.overlaps(lo, hi))
            .flat_map(|(_, m)| m.tris.iter())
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

    /// Contacts pushing a sphere (centre, radius) out of the terrain and of [`WALK`] triangles.
    pub fn push_sphere(&self, centre: Vec3, radius: f32, out: &mut Vec<Contact>) {
        self.push_sphere_with(centre, radius, WALK, NO_OBJECT, out);
    }

    /// [`Self::push_sphere`] against triangles with any of `flags`, ignoring object `exclude`.
    pub fn push_sphere_with(&self, centre: Vec3, radius: f32, flags: u8, exclude: u32, out: &mut Vec<Contact>) {
        out.clear();
        if let Some(h) = &self.heightfield {
            let ground = h.height(centre.x, centre.z);
            let n = h.normal(centre.x, centre.z);
            // Distance from the centre to the local tangent plane of the terrain.
            let dist = (centre.y - ground) * n.y;
            if dist < radius {
                out.push(Contact { normal: n, depth: radius - dist, material: h.material(centre.x, centre.z), terrain: true, inside: false });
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
                    if t.flags & flags == 0 || (exclude != NO_OBJECT && t.object == exclude) || self.disabled.contains(&t.object) {
                        continue;
                    }
                    sphere_contact(centre, radius, t, out);
                }
            }
        }
        let r = Vec3::splat(radius);
        for t in self.mover_tris(centre - r, centre + r, exclude) {
            if t.flags & flags != 0 {
                sphere_contact(centre, radius, t, out);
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
        let (lo, hi) = (Vec3::new(x, f32::NEG_INFINITY, z), Vec3::new(x, from_y, z));
        for t in self.mover_tris(lo, hi, NO_OBJECT) {
            if t.flags & WALK == 0 {
                continue;
            }
            if let Some(y) = ray_down(x, z, t) {
                if y <= from_y && best.is_none_or(|b| y > b) {
                    best = Some(y);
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
        self.segment_hit_with(start, end, water, BULLET, NO_OBJECT)
    }

    /// [`Self::segment_hit`] against triangles with any of `flags`, ignoring object `exclude`.
    pub fn segment_hit_with(&self, start: Vec3, end: Vec3, water: bool, flags: u8, exclude: u32) -> Option<SegmentHit> {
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
                        take(SegmentHit { t: hi, point: p, normal: h.normal(p.x, p.z), material: h.material(p.x, p.z), kind: HitKind::Terrain, object: NO_OBJECT, front: true });
                        break;
                    }
                    prev_t = t;
                }
            }
            if water {
                let w = h.water_level();
                if start.y >= w && end.y < w {
                    let t = (start.y - w) / (start.y - end.y);
                    take(SegmentHit { t, point: start + d * t, normal: Vec3::Y, material: 1, kind: HitKind::Water, object: NO_OBJECT, front: true });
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
                if (exclude != NO_OBJECT && tri.object == exclude) || self.disabled.contains(&tri.object) {
                    continue;
                }
                if let Some(h) = segment_tri_hit(start, d, tri, flags) {
                    take(h);
                }
            }
        }
        for tri in self.mover_tris(start.min(end), start.max(end), exclude) {
            if let Some(h) = segment_tri_hit(start, d, tri, flags) {
                take(h);
            }
        }
        best
    }
}

fn sphere_contact(centre: Vec3, radius: f32, t: &Tri, out: &mut Vec<Contact>) {
    let p = closest_point_on_triangle(centre, t.a, t.b, t.c);
    let d = centre - p;
    let len = d.length();
    if len < radius && len > 1e-6 {
        let inside = (t.b - t.a).cross(t.c - t.a).dot(centre - t.a) < 0.0;
        out.push(Contact { normal: d / len, depth: radius - len, material: t.material, terrain: false, inside });
    }
}

/// Segment `start + d * t` against one triangle with any of `flags` (shoot-through skipped).
fn segment_tri_hit(start: Vec3, d: Vec3, tri: &Tri, flags: u8) -> Option<SegmentHit> {
    if tri.flags & flags == 0 || tri.material == SHOOT_THROUGH_MATERIAL {
        return None;
    }
    let t = segment_triangle(start, d, tri.a, tri.b, tri.c)?;
    let a = tri.a.as_dvec3();
    let mut n = (tri.b.as_dvec3() - a).cross(tri.c.as_dvec3() - a).normalize().as_vec3();
    let front = n.dot(d) < 0.0;
    if !front {
        n = -n;
    }
    Some(SegmentHit { t, point: start + d * t, normal: n, material: tri.material, kind: HitKind::Object, object: tri.object, front })
}

/// Moller-Trumbore:fraction t in [0, 1] where `start + d * t` meets triangle abc (either side).
fn segment_triangle(start: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let a = a.as_dvec3();
    let d = d.as_dvec3();
    let e1 = b.as_dvec3() - a;
    let e2 = c.as_dvec3() - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    // Compare the angle to the triangle plane independently of area and segment length.
    if det.abs() <= 1e-9 * e1.cross(e2).length() * d.length() {
        return None;
    }
    let inv = 1.0 / det;
    let s = start.as_dvec3() - a;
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
    (0.0..=1.0).contains(&t).then_some(t as f32)
}

/// Height where a vertical line at (x, z) meets the triangle, if it does.
fn ray_down(x: f32, z: f32, t: &Tri) -> Option<f32> {
    let (a, b, c) = (t.a.as_dvec3(), t.b.as_dvec3(), t.c.as_dvec3());
    let (x, z) = (f64::from(x), f64::from(z));
    let d = (b.z - c.z) * (a.x - c.x) + (c.x - b.x) * (a.z - c.z);
    if d.abs() <= 1e-9 * (b - a).cross(c - a).length() {
        return None;
    }
    let w1 = ((b.z - c.z) * (x - c.x) + (c.x - b.x) * (z - c.z)) / d;
    let w2 = ((c.z - a.z) * (x - c.x) + (a.x - c.x) * (z - c.z)) / d;
    let w3 = 1.0 - w1 - w2;
    (w1 >= 0.0 && w2 >= 0.0 && w3 >= 0.0).then(|| (w1 * a.y + w2 * b.y + w3 * c.y) as f32)
}

/// Closest point on triangle abc to p (Ericson, Real-Time Collision Detection 5.1.5).
pub fn closest_point_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (p, a, b, c) = (p.as_dvec3(), a.as_dvec3(), b.as_dvec3(), c.as_dvec3());
    let ab = b - a;
    let ac = c - a;
    if ab.cross(ac).length_squared() == 0.0 {
        // For collinear vertices the longest edge contains the entire triangle.
        let (origin, edge, length_sq) = [(a, ab), (a, ac), (b, c - b)]
            .into_iter()
            .map(|(origin, edge)| (origin, edge, edge.length_squared()))
            .max_by(|lhs, rhs| lhs.2.total_cmp(&rhs.2))
            .unwrap();
        if length_sq == 0.0 {
            return a.as_vec3();
        }
        return (origin + edge * ((p - origin).dot(edge) / length_sq).clamp(0.0, 1.0)).as_vec3();
    }
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a.as_vec3();
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b.as_vec3();
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return (a + ab * (d1 / (d1 - d3))).as_vec3();
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c.as_vec3();
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return (a + ac * (d2 / (d2 - d6))).as_vec3();
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return (b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)))).as_vec3();
    }
    let denom = 1.0 / (va + vb + vc);
    (a + ab * (vb * denom) + ac * (vc * denom)).as_vec3()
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
    fn movers_follow_their_object_and_skip_themselves() {
        let mut w = CollisionWorld::default();
        let (a, b, c) = (Vec3::new(-1.0, 0.0, 1.0), Vec3::new(1.0, 0.0, 1.0), Vec3::new(0.0, 0.0, -1.0));
        w.add_mover(7, vec![Tri { a, b, c, material: 3, flags: WALK | BULLET | VEHICLE, object: 7 }]);
        let down = |w: &CollisionWorld, x: f32, ex: u32| w.segment_hit_with(Vec3::new(x, 5.0, 0.0), Vec3::new(x, -5.0, 0.0), false, BULLET, ex);
        assert!(down(&w, 0.0, NO_OBJECT).is_some_and(|h| h.object == 7 && h.point.y.abs() < 1e-5));
        assert!(down(&w, 0.0, 7).is_none());
        w.move_object(7, &Affine3A::from_translation(Vec3::new(10.0, 2.0, 0.0)));
        assert!(down(&w, 0.0, NO_OBJECT).is_none());
        assert!(down(&w, 10.0, NO_OBJECT).is_some_and(|h| (h.point.y - 2.0).abs() < 1e-5));
        assert_eq!(w.ground_below(10.0, 0.0, 5.0), Some(2.0));
        w.disabled.insert(7);
        assert!(down(&w, 10.0, NO_OBJECT).is_none());
    }

    #[test]
    fn small_triangles_register_perpendicular_hits() {
        let scale = 1.0 / 4096.0;
        let a = Vec3::ZERO;
        let b = Vec3::Z * scale;
        let c = Vec3::X * scale;
        let start = Vec3::new(0.25, 1.0, 0.25) * scale;
        let d = -2.0 * scale * Vec3::Y;
        let tri = Tri { a, b, c, material: 1, flags: WALK | BULLET, object: NO_OBJECT };
        let hit = segment_tri_hit(start, d, &tri, BULLET).expect("perpendicular hit");
        assert_eq!(hit.t, 0.5);
        assert_eq!(hit.normal, Vec3::Y);
        assert_eq!(segment_triangle(start + d, -d, a, b, c), Some(0.5));
        assert_eq!(segment_triangle(start, Vec3::X * scale, a, b, c), None);

        let scale = scale / 16.0;
        let tri = Tri { b: Vec3::Z * scale, c: Vec3::X * scale, ..tri };
        assert_eq!(ray_down(scale * 0.25, scale * 0.25, &tri), Some(0.0));
    }

    #[test]
    fn closest_point_on_degenerate_triangles() {
        let a = Vec3::ZERO;
        let b = Vec3::X;
        let c = 2.0 * Vec3::X;
        let p = Vec3::new(1.5, 2.0, 0.0);
        let expected = 1.5 * Vec3::X;
        assert_eq!(closest_point_on_triangle(p, a, a, c), expected);
        assert_eq!(closest_point_on_triangle(p, b, a, c), expected);
        assert_eq!(closest_point_on_triangle(Vec3::X * 3.0, b, a, c), c);
        assert_eq!(closest_point_on_triangle(p, b, b, b), b);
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
