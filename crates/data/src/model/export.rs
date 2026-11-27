//! Mesh exporters. Both convert to a right-handed system: z is negated and the
//! winding is reversed (see docs/formats/sm.md). Material names are kept;
//! textures are not referenced yet (they come from the .rs files).

use std::fmt::Write as _;

use super::sm::{SmLod, StandardMesh};
use crate::world::Vec3;

#[derive(Clone, Copy, Debug, Default)]
pub struct ExportOptions {
    /// Which render LOD to export.
    pub lod: usize,
    /// Also export the collision meshes.
    pub collision: bool,
}

/// Finite floats only: JSON and most importers reject NaN/inf.
fn finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Shortest round-trip decimal digits of a finite, non-zero `v` (no sign) and
/// the decimal exponent of the first digit: `v = d.ddd × 10^exp`.
///
/// When two shortest candidates are exactly equally close to `v` (e.g. both
/// 0.43164062 and 0.43164063 for 0.431640625), Rust rounds half up but C++
/// `to_chars` (Ryu) picks the even digit; this follows C++.
fn shortest_digits(v: f32) -> (String, i32) {
    let sci = format!("{:e}", v.abs()); // e.g. "4.3164063e-1"
    let (mantissa, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let mut digits: String = mantissa.chars().filter(|c| *c != '.').collect();

    // f32 -> f64 is exact, and Rust formats with an explicit precision exactly.
    let exact = format!("{:.160e}", v.abs() as f64);
    let (exact_m, exact_e) = exact.split_once('e').unwrap();
    let exact_digits: Vec<u8> = exact_m.bytes().filter(|c| *c != b'.').collect();
    let n = digits.len();
    let is_tie = exact_e.parse::<i32>() == Ok(exp)
        && exact_digits.len() > n
        && exact_digits[n] == b'5'
        && exact_digits[n + 1..].iter().all(|&c| c == b'0');
    if is_tie {
        let lower: String = String::from_utf8(exact_digits[..n].to_vec()).unwrap();
        let last = lower.as_bytes()[n - 1];
        if last != b'9' {
            let mut upper = lower.clone().into_bytes();
            upper[n - 1] = last + 1;
            let upper = String::from_utf8(upper).unwrap();
            digits = if (last - b'0') % 2 == 0 { lower } else { upper };
        }
    }
    (digits, exp)
}

/// Shortest round-trip text for `v`, like C++ `std::format("{}")` /
/// `std::to_chars`: fixed or scientific, whichever is shorter (fixed on a
/// tie), with at least two exponent digits ("5.8663638e-08").
fn num(v: f32) -> String {
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let sign = if v < 0.0 { "-" } else { "" };
    let (digits, exp) = shortest_digits(v);
    let n = digits.len() as i32;

    let fixed = if exp >= n - 1 {
        format!("{sign}{digits}{}", "0".repeat((exp - (n - 1)) as usize))
    } else if exp >= 0 {
        let (int, frac) = digits.split_at(exp as usize + 1);
        format!("{sign}{int}.{frac}")
    } else {
        format!("{sign}0.{}{digits}", "0".repeat((-exp - 1) as usize))
    };
    let (first, rest) = digits.split_at(1);
    let dot = if rest.is_empty() { String::new() } else { format!(".{rest}") };
    let esign = if exp < 0 { '-' } else { '+' };
    let sci = format!("{sign}{first}{dot}e{esign}{:02}", exp.abs());
    if sci.len() < fixed.len() {
        sci
    } else {
        fixed
    }
}

fn json_string(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        let code = c as u32;
        if c == '"' || c == '\\' {
            o.push('\\');
            o.push(c);
        } else if code < 0x20 || code >= 0x80 {
            // Names are Latin-1 in the file.
            let _ = write!(o, "\\u{code:04x}");
        } else {
            o.push(c);
        }
    }
    o.push('"');
    o
}

fn pick_lod(m: &StandardMesh, lod: usize) -> Option<&SmLod> {
    m.lods.get(lod)
}

/// Wavefront OBJ (one group per material, `usemtl <name>`; v flipped to 1 - v).
pub fn to_obj(mesh: &StandardMesh, opt: &ExportOptions) -> String {
    let mut o = String::from("# exported by respawn-mesh\n");
    let mut base = 1usize; // OBJ indices are 1-based and global
    if let Some(lod) = pick_lod(mesh, opt.lod) {
        for m in &lod.materials {
            let _ = write!(o, "g {}\nusemtl {}\n", m.name, m.name);
            for v in &m.vertices {
                let p = v.position;
                let _ = writeln!(o, "v {} {} {}", num(finite(p.x)), num(finite(p.y)), num(-finite(p.z)));
            }
            for v in &m.vertices {
                let n = v.normal;
                let _ = writeln!(o, "vn {} {} {}", num(finite(n.x)), num(finite(n.y)), num(-finite(n.z)));
            }
            for v in &m.vertices {
                let _ = writeln!(o, "vt {} {}", num(finite(v.uv0[0])), num(1.0 - finite(v.uv0[1])));
            }
            for t in m.triangles() {
                let (a, b, c) = (base + t[0] as usize, base + t[2] as usize, base + t[1] as usize);
                let _ = writeln!(o, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}");
            }
            base += m.vertices.len();
        }
    }
    if opt.collision {
        for (i, c) in mesh.collision.iter().enumerate() {
            let _ = writeln!(o, "g collision{i}");
            for v in &c.vertices {
                let p = v.position;
                let _ = writeln!(o, "v {} {} {}", num(finite(p.x)), num(finite(p.y)), num(-finite(p.z)));
            }
            for f in &c.faces {
                let _ = writeln!(o, "f {} {} {}", base + f.v[0] as usize, base + f.v[2] as usize, base + f.v[1] as usize);
            }
            base += c.vertices.len();
        }
    }
    o
}

/// Collects the binary buffer, buffer views and accessors of a glTF file.
#[derive(Default)]
struct GlbBuilder {
    bin: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
}

impl GlbBuilder {
    fn align4(&mut self) {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
    }

    fn put_f(&mut self, f: f32) {
        self.bin.extend_from_slice(&finite(f).to_bits().to_le_bytes());
    }

    fn put_u16(&mut self, v: u16) {
        self.bin.extend_from_slice(&v.to_le_bytes());
    }

    /// Adds a bufferView + accessor for data appended by `fill`; returns the accessor index.
    fn add_accessor(
        &mut self,
        count: usize,
        kind: &str,
        component_type: u32,
        target: u32,
        extra: &str,
        fill: impl FnOnce(&mut Self),
    ) -> usize {
        self.align4();
        let off = self.bin.len();
        fill(self);
        self.views.push(format!(
            r#"{{"buffer":0,"byteOffset":{},"byteLength":{},"target":{}}}"#,
            off,
            self.bin.len() - off,
            target
        ));
        self.accessors.push(format!(
            r#"{{"bufferView":{},"componentType":{},"count":{},"type":"{}"{}}}"#,
            self.views.len() - 1,
            component_type,
            count,
            kind,
            extra
        ));
        self.accessors.len() - 1
    }

    /// POSITION accessor (z negated) with the min/max glTF requires.
    fn positions(&mut self, points: &[Vec3]) -> usize {
        let mut lo = [f32::MAX; 3];
        let mut hi = [-f32::MAX; 3];
        for p in points {
            let c = [finite(p.x), finite(p.y), -finite(p.z)];
            for k in 0..3 {
                // Same tie behaviour as std::min / std::max.
                if c[k] < lo[k] {
                    lo[k] = c[k];
                }
                if hi[k] < c[k] {
                    hi[k] = c[k];
                }
            }
        }
        let mm = format!(r#","min":[{},{},{}],"max":[{},{},{}]"#, num(lo[0]), num(lo[1]), num(lo[2]), num(hi[0]), num(hi[1]), num(hi[2]));
        self.add_accessor(points.len(), "VEC3", 5126, 34962, &mm, |b| {
            for p in points {
                b.put_f(p.x);
                b.put_f(p.y);
                b.put_f(-p.z);
            }
        })
    }
}

/// Binary glTF 2.0 (.glb): one mesh with a primitive per material, plus a
/// separate node per collision mesh when requested.
pub fn to_glb(mesh: &StandardMesh, opt: &ExportOptions) -> Vec<u8> {
    let mut g = GlbBuilder::default();
    let (mut materials, mut meshes, mut nodes, mut prims) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());

    if let Some(lod) = pick_lod(mesh, opt.lod) {
        for m in &lod.materials {
            let tris = m.triangles();
            if m.vertices.is_empty() || tris.is_empty() {
                continue;
            }
            materials.push(format!(r#"{{"name":{},"pbrMetallicRoughness":{{"metallicFactor":0}}}}"#, json_string(&m.name)));
            let points: Vec<Vec3> = m.vertices.iter().map(|v| v.position).collect();
            let pos = g.positions(&points);
            let nrm = g.add_accessor(m.vertices.len(), "VEC3", 5126, 34962, "", |b| {
                for v in &m.vertices {
                    b.put_f(v.normal.x);
                    b.put_f(v.normal.y);
                    b.put_f(-v.normal.z);
                }
            });
            let uv0 = g.add_accessor(m.vertices.len(), "VEC2", 5126, 34962, "", |b| {
                for v in &m.vertices {
                    b.put_f(v.uv0[0]);
                    b.put_f(v.uv0[1]);
                }
            });
            let mut attrs = format!(r#""POSITION":{pos},"NORMAL":{nrm},"TEXCOORD_0":{uv0}"#);
            if m.has_uv1() {
                let uv1 = g.add_accessor(m.vertices.len(), "VEC2", 5126, 34962, "", |b| {
                    for v in &m.vertices {
                        b.put_f(v.uv1[0]);
                        b.put_f(v.uv1[1]);
                    }
                });
                let _ = write!(attrs, r#","TEXCOORD_1":{uv1}"#);
            }
            let idx = g.add_accessor(tris.len() * 3, "SCALAR", 5123, 34963, "", |b| {
                for t in &tris {
                    b.put_u16(t[0]);
                    b.put_u16(t[2]);
                    b.put_u16(t[1]);
                }
            });
            prims.push(format!(r#"{{"attributes":{{{}}},"indices":{},"material":{}}}"#, attrs, idx, materials.len() - 1));
        }
    }
    if !prims.is_empty() {
        meshes.push(format!(r#"{{"name":"render","primitives":[{}]}}"#, prims.join(",")));
        nodes.push(format!(r#"{{"name":"render","mesh":{}}}"#, meshes.len() - 1));
    }
    if opt.collision {
        for (i, c) in mesh.collision.iter().enumerate() {
            if c.vertices.is_empty() || c.faces.is_empty() {
                continue;
            }
            let points: Vec<Vec3> = c.vertices.iter().map(|v| v.position).collect();
            let pos = g.positions(&points);
            let idx = g.add_accessor(c.faces.len() * 3, "SCALAR", 5123, 34963, "", |b| {
                for f in &c.faces {
                    b.put_u16(f.v[0]);
                    b.put_u16(f.v[2]);
                    b.put_u16(f.v[1]);
                }
            });
            meshes.push(format!(
                r#"{{"name":"collision{i}","primitives":[{{"attributes":{{"POSITION":{pos}}},"indices":{idx}}}]}}"#
            ));
            nodes.push(format!(r#"{{"name":"collision{}","mesh":{}}}"#, i, meshes.len() - 1));
        }
    }
    g.align4();

    let node_ids: Vec<String> = (0..nodes.len()).map(|i| i.to_string()).collect();
    let mut json = format!(
        r#"{{"asset":{{"version":"2.0","generator":"respawn-mesh"}},"scene":0,"scenes":[{{"nodes":[{}]}}],"nodes":[{}]"#,
        node_ids.join(","),
        nodes.join(",")
    );
    if !meshes.is_empty() {
        let _ = write!(json, r#","meshes":[{}]"#, meshes.join(","));
    }
    if !materials.is_empty() {
        let _ = write!(json, r#","materials":[{}]"#, materials.join(","));
    }
    if !g.accessors.is_empty() {
        let _ = write!(json, r#","accessors":[{}],"bufferViews":[{}]"#, g.accessors.join(","), g.views.join(","));
    }
    if !g.bin.is_empty() {
        let _ = write!(json, r#","buffers":[{{"byteLength":{}}}]"#, g.bin.len());
    }
    json.push('}');
    while json.len() % 4 != 0 {
        json.push(' ');
    }

    let total = 12 + 8 + json.len() + if g.bin.is_empty() { 0 } else { 8 + g.bin.len() };
    let mut out = Vec::with_capacity(total);
    let put32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    put32(&mut out, 0x4654_6C67); // "glTF"
    put32(&mut out, 2);
    put32(&mut out, total as u32);
    put32(&mut out, json.len() as u32);
    put32(&mut out, 0x4E4F_534A); // "JSON"
    out.extend_from_slice(json.as_bytes());
    if !g.bin.is_empty() {
        put32(&mut out, g.bin.len() as u32);
        put32(&mut out, 0x004E_4942); // "BIN\0"
        out.extend_from_slice(&g.bin);
    }
    out
}
