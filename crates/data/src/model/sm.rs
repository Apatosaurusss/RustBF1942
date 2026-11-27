//! Battlefield 1942 StandardMesh (`.sm`). See docs/formats/sm.md.

use crate::vfs::Vfs;
use crate::world::Vec3;
use crate::{latin1_decode, latin1_encode};

const COLLISION_MAGIC: u32 = 0xEB97_C2FA;

/// One vertex of a render mesh. `uv1` (lightmap) is only stored in format 0x2411.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SmVertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum SmPrimitive {
    /// Direct3D D3DPT_TRIANGLELIST
    #[default]
    TriangleList = 4,
    /// Direct3D D3DPT_TRIANGLESTRIP (some patch-1.6 meshes)
    TriangleStrip = 5,
}

/// Triangles drawn with one material (a subshader in the matching .rs file).
#[derive(Clone, Debug, PartialEq)]
pub struct SmMaterial {
    /// Original spelling, e.g. "Willy_Hul_M1_Material0".
    pub name: String,
    pub primitive: SmPrimitive,
    /// 0x411 = pos/normal/uv0, 0x2411 = + uv1
    pub format: u32,
    /// Render hints (see docs/formats/sm.md).
    pub flags: u32,
    pub vertices: Vec<SmVertex>,
    /// Local to this material's vertices.
    pub indices: Vec<u16>,
}

impl Default for SmMaterial {
    fn default() -> Self {
        SmMaterial {
            name: String::new(),
            primitive: SmPrimitive::TriangleList,
            format: 0x411,
            flags: 0,
            vertices: Vec::new(),
            indices: Vec::new(),
        }
    }
}

impl SmMaterial {
    pub fn has_uv1(&self) -> bool {
        self.format & 0x2000 != 0
    }

    pub fn stride(&self) -> u32 {
        if self.has_uv1() {
            40
        } else {
            32
        }
    }

    /// The indices as a triangle list in the file's winding. Strips are expanded
    /// the Direct3D way (every odd triangle flipped) and degenerate triangles dropped.
    pub fn triangles(&self) -> Vec<[u16; 3]> {
        let idx = &self.indices;
        if self.primitive == SmPrimitive::TriangleList {
            return idx.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
        }
        let mut out = Vec::new();
        for k in 0..idx.len().saturating_sub(2) {
            let (mut a, mut b, c) = (idx[k], idx[k + 1], idx[k + 2]);
            if a == b || b == c || a == c {
                continue;
            }
            if k & 1 == 1 {
                std::mem::swap(&mut a, &mut b);
            }
            out.push([a, b, c]);
        }
        out
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SmLod {
    pub materials: Vec<SmMaterial>,
}

impl SmLod {
    pub fn is_empty(&self) -> bool {
        self.materials.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CollisionVertex {
    pub position: Vec3,
    pub material: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CollisionFace {
    pub v: [u16; 3],
    pub material: u16,
}

/// A collision block. Vertices and faces are decoded; the rest (probably a
/// query tree) is kept as raw bytes so the block can be written back unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SmCollision {
    pub version: u32,
    pub vertices: Vec<CollisionVertex>,
    pub faces: Vec<CollisionFace>,
    /// The whole block as stored (empty for meshes built in code).
    pub raw: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StandardMesh {
    pub version: u32,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    /// Only stored when version >= 10.
    pub unknown_v10: u8,
    pub collision: Vec<SmCollision>,
    /// Render LODs, finest first.
    pub lods: Vec<SmLod>,
    /// Optional second mesh set (shadow?).
    pub extra_mesh_sets: Vec<Vec<SmLod>>,
    pub trailer: Vec<u8>,
}

impl Default for StandardMesh {
    fn default() -> Self {
        StandardMesh {
            version: 9,
            bounds_min: Vec3::default(),
            bounds_max: Vec3::default(),
            unknown_v10: 0,
            collision: Vec::new(),
            lods: Vec::new(),
            extra_mesh_sets: Vec::new(),
            trailer: Vec::new(),
        }
    }
}

/// Bounds-checked little-endian reader. After the first failed read every
/// further read fails too, so callers can check once per logical step.
struct Reader<'a> {
    d: &'a [u8],
    p: usize,
    ok: bool,
    err: String,
}

impl<'a> Reader<'a> {
    fn new(d: &'a [u8]) -> Self {
        Reader { d, p: 0, ok: true, err: String::new() }
    }

    fn remaining(&self) -> usize {
        if self.ok {
            self.d.len() - self.p
        } else {
            0
        }
    }

    fn fail(&mut self, what: impl Into<String>) -> bool {
        if self.ok {
            self.ok = false;
            self.err = format!("{} at offset {}", what.into(), self.p);
        }
        false
    }

    fn need(&mut self, bytes: u64, what: &str) -> bool {
        if !self.ok {
            return false;
        }
        let left = self.d.len() - self.p;
        if bytes > left as u64 {
            return self.fail(format!("truncated {what} (need {bytes} bytes, {left} left)"));
        }
        true
    }

    fn u8(&mut self) -> u8 {
        if !self.need(1, "u8") {
            return 0;
        }
        let v = self.d[self.p];
        self.p += 1;
        v
    }

    fn u16(&mut self) -> u16 {
        if !self.need(2, "u16") {
            return 0;
        }
        let v = u16::from_le_bytes([self.d[self.p], self.d[self.p + 1]]);
        self.p += 2;
        v
    }

    fn u32(&mut self) -> u32 {
        if !self.need(4, "u32") {
            return 0;
        }
        let s = &self.d[self.p..self.p + 4];
        self.p += 4;
        u32::from_le_bytes([s[0], s[1], s[2], s[3]])
    }

    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }

    fn vec3(&mut self) -> Vec3 {
        let x = self.f32();
        let y = self.f32();
        let z = self.f32();
        Vec3 { x, y, z }
    }

    fn str(&mut self, what: &str) -> String {
        let len = self.u32();
        if !self.need(len as u64, what) {
            return String::new();
        }
        let s = latin1_decode(&self.d[self.p..self.p + len as usize]);
        self.p += len as usize;
        s
    }

    fn bytes(&mut self, len: u64, what: &str) -> Vec<u8> {
        if !self.need(len, what) {
            return Vec::new();
        }
        let b = self.d[self.p..self.p + len as usize].to_vec();
        self.p += len as usize;
        b
    }
}

#[derive(Default)]
struct Writer {
    out: Vec<u8>,
}

impl Writer {
    fn u8(&mut self, v: u8) {
        self.out.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn vec3(&mut self, v: &Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }
    fn str(&mut self, s: &str) {
        let b = latin1_encode(s);
        self.u32(b.len() as u32);
        self.out.extend_from_slice(&b);
    }
    fn bytes(&mut self, b: &[u8]) {
        self.out.extend_from_slice(b);
    }
}

/// Decode the documented part of a collision block. The block is kept whole in
/// `raw`; a block that does not match the known layout is kept raw only.
fn decode_collision(block: Vec<u8>) -> SmCollision {
    let mut c = SmCollision::default();
    {
        let mut r = Reader::new(&block);
        if r.u32() == COLLISION_MAGIC {
            c.version = r.u32();
            let nv = r.u32();
            if r.need(nv as u64 * 16, "collision vertices") {
                c.vertices = (0..nv)
                    .map(|_| {
                        let position = r.vec3();
                        let material = r.u16();
                        r.u16();
                        CollisionVertex { position, material }
                    })
                    .collect();
            }
            let nf = r.u32();
            if r.need(nf as u64 * 8, "collision faces") {
                c.faces = (0..nf)
                    .map(|_| {
                        let v = [r.u16(), r.u16(), r.u16()];
                        CollisionFace { v, material: r.u16() }
                    })
                    .collect();
            }
            let mut valid = r.ok;
            let nverts = c.vertices.len();
            if c.faces.iter().any(|f| f.v.iter().any(|&i| i as usize >= nverts)) {
                valid = false;
            }
            if !valid {
                c.vertices.clear();
                c.faces.clear();
            }
        }
    }
    c.raw = block;
    c
}

/// Collision block from decoded data, for meshes built in code (no raw bytes).
fn encode_collision(c: &SmCollision) -> Vec<u8> {
    let mut w = Writer::default();
    w.u32(COLLISION_MAGIC);
    w.u32(if c.version != 0 { c.version } else { 5 });
    w.u32(c.vertices.len() as u32);
    for v in &c.vertices {
        w.vec3(&v.position);
        w.u16(v.material);
        w.u16(0);
    }
    w.u32(c.faces.len() as u32);
    for f in &c.faces {
        for &i in &f.v {
            w.u16(i);
        }
        w.u16(f.material);
    }
    w.out
}

fn read_lod(r: &mut Reader, lod: &mut SmLod) -> bool {
    let count = r.u32();
    // Each header is at least 40 bytes; reject absurd counts before allocating.
    if !r.need(count as u64 * 40, "material headers") {
        return false;
    }
    lod.materials = vec![SmMaterial::default(); count as usize];
    let mut counts = vec![(0u32, 0u32, 0u32); count as usize]; // stride, vertices, indices
    for m in 0..count as usize {
        let mat = &mut lod.materials[m];
        mat.name = r.str("material name");
        for _ in 0..3 {
            if r.u32() != 0 && r.ok {
                return r.fail("unexpected non-zero material field");
            }
        }
        let prim = r.u32();
        if r.ok && prim != 4 && prim != 5 {
            return r.fail(format!("unsupported primitive type {prim}"));
        }
        mat.primitive = if prim == 5 { SmPrimitive::TriangleStrip } else { SmPrimitive::TriangleList };
        mat.format = r.u32();
        counts[m].0 = r.u32();
        counts[m].1 = r.u32();
        counts[m].2 = r.u32();
        mat.flags = r.u32();
        if !r.ok {
            return false;
        }
        if mat.format != 0x411 && mat.format != 0x2411 {
            return r.fail(format!("unknown vertex format 0x{:x}", mat.format));
        }
        if counts[m].0 != mat.stride() {
            return r.fail(format!("stride {} does not match format 0x{:x}", counts[m].0, mat.format));
        }
        if mat.primitive == SmPrimitive::TriangleList && counts[m].2 % 3 != 0 {
            return r.fail("triangle list index count is not a multiple of 3");
        }
    }
    for m in 0..count as usize {
        let (stride, nverts, nidx) = counts[m];
        if !r.need(nverts as u64 * stride as u64 + nidx as u64 * 2, "vertex/index data") {
            return false;
        }
        let mat = &mut lod.materials[m];
        let uv1 = mat.has_uv1();
        mat.vertices = (0..nverts)
            .map(|_| {
                let position = r.vec3();
                let normal = r.vec3();
                let uv0 = [r.f32(), r.f32()];
                let uv1 = if uv1 { [r.f32(), r.f32()] } else { [0.0; 2] };
                SmVertex { position, normal, uv0, uv1 }
            })
            .collect();
        mat.indices = Vec::with_capacity(nidx as usize);
        for _ in 0..nidx {
            let i = r.u16();
            if i as u32 >= nverts {
                return r.fail(format!("index {i} out of range ({nverts} vertices)"));
            }
            mat.indices.push(i);
        }
    }
    r.ok
}

fn read_mesh_set(r: &mut Reader, lods: &mut Vec<SmLod>) -> bool {
    let count = r.u32();
    if !r.need(count as u64 * 4, "LOD list") {
        return false;
    }
    *lods = vec![SmLod::default(); count as usize];
    lods.iter_mut().all(|lod| read_lod(r, lod))
}

fn write_mesh_set(w: &mut Writer, lods: &[SmLod]) {
    w.u32(lods.len() as u32);
    for lod in lods {
        w.u32(lod.materials.len() as u32);
        for m in &lod.materials {
            w.str(&m.name);
            w.u32(0);
            w.u32(0);
            w.u32(0);
            w.u32(m.primitive as u32);
            w.u32(m.format);
            w.u32(m.stride());
            w.u32(m.vertices.len() as u32);
            w.u32(m.indices.len() as u32);
            w.u32(m.flags);
        }
        for m in &lod.materials {
            for v in &m.vertices {
                w.vec3(&v.position);
                w.vec3(&v.normal);
                w.f32(v.uv0[0]);
                w.f32(v.uv0[1]);
                if m.has_uv1() {
                    w.f32(v.uv1[0]);
                    w.f32(v.uv1[1]);
                }
            }
            for &i in &m.indices {
                w.u16(i);
            }
        }
    }
}

impl StandardMesh {
    /// Parse a file. Every read is bounds-checked; on failure returns a
    /// description including the byte offset.
    pub fn parse(data: &[u8]) -> Result<StandardMesh, String> {
        let mut r = Reader::new(data);
        let mut m = StandardMesh::default();
        fn failed(r: &Reader) -> Result<StandardMesh, String> {
            Err(if r.ok { "invalid mesh".to_string() } else { r.err.clone() })
        }

        m.version = r.u32();
        if r.ok && m.version != 9 && m.version != 10 {
            r.fail(format!("unsupported version {}", m.version));
            return failed(&r);
        }
        if r.u32() != 0 && r.ok {
            r.fail("unexpected non-zero header field");
            return failed(&r);
        }
        m.bounds_min = r.vec3();
        m.bounds_max = r.vec3();
        if m.version >= 10 {
            m.unknown_v10 = r.u8();
        }

        let ncol = r.u32();
        if !r.need(ncol as u64 * 4, "collision list") {
            return failed(&r);
        }
        for _ in 0..ncol {
            if !r.ok {
                break;
            }
            let size = r.u32();
            let block = r.bytes(size as u64, "collision block");
            if r.ok {
                m.collision.push(decode_collision(block));
            }
        }
        if !r.ok || !read_mesh_set(&mut r, &mut m.lods) {
            return failed(&r);
        }

        let nextra = r.u32();
        if !r.need(nextra as u64 * 4, "extra mesh sets") {
            return failed(&r);
        }
        m.extra_mesh_sets = vec![Vec::new(); nextra as usize];
        for set in m.extra_mesh_sets.iter_mut() {
            if !read_mesh_set(&mut r, set) {
                return failed(&r);
            }
        }

        let tsize = r.u32();
        m.trailer = r.bytes(tsize as u64, "trailer");
        if !r.ok {
            return failed(&r);
        }
        if r.remaining() != 0 {
            let n = r.remaining();
            r.fail(format!("{n} unexpected trailing bytes"));
            return failed(&r);
        }
        Ok(m)
    }

    pub fn load(vfs: &Vfs, path: &str) -> Result<StandardMesh, String> {
        let data = vfs.read(path).ok_or_else(|| "file not found".to_string())?;
        StandardMesh::parse(&data)
    }

    /// Write the mesh back in the same layout. Parsing a retail file and
    /// serializing it again reproduces the original bytes.
    pub fn serialize(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u32(self.version);
        w.u32(0);
        w.vec3(&self.bounds_min);
        w.vec3(&self.bounds_max);
        if self.version >= 10 {
            w.u8(self.unknown_v10);
        }
        w.u32(self.collision.len() as u32);
        for c in &self.collision {
            let encoded;
            let block: &[u8] = if c.raw.is_empty() {
                encoded = encode_collision(c);
                &encoded
            } else {
                &c.raw
            };
            w.u32(block.len() as u32);
            w.bytes(block);
        }
        write_mesh_set(&mut w, &self.lods);
        w.u32(self.extra_mesh_sets.len() as u32);
        for set in &self.extra_mesh_sets {
            write_mesh_set(&mut w, set);
        }
        w.u32(self.trailer.len() as u32);
        w.bytes(&self.trailer);
        w.out
    }

    /// Number of LODs that contain geometry.
    pub fn used_lod_count(&self) -> usize {
        self.lods.iter().filter(|l| !l.is_empty()).count()
    }
}
