//! Level contents: objects placed with `Object.*` and the heightfield terrain.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::script::{parse_f32_prefix, parse_i32_prefix, Args, CallSite, ConInterpreter};
use crate::vfs::Vfs;
use crate::{log_debug, log_warn};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3 { x, y, z }
    }
}

/// Parse Refractor vectors written as "x/y/z" (missing components are 0).
pub fn parse_vec3(s: &str) -> Option<Vec3> {
    let mut v = [0f32; 3];
    let mut rest = s;
    for c in v.iter_mut() {
        if rest.is_empty() {
            break;
        }
        let (part, tail) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => (rest, ""),
        };
        *c = parse_f32_prefix(part)?;
        rest = tail;
    }
    Some(Vec3::new(v[0], v[1], v[2]))
}

/// An object placed in the level with `Object.create <template>`.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectInstance {
    /// Lower-cased.
    pub template_name: String,
    /// absolutePosition: x east, y up, z north (metres).
    pub position: Vec3,
    /// Yaw / pitch / roll in degrees.
    pub rotation: Vec3,
    /// Object.geometry.scale
    pub scale: Vec3,
    pub team: i32,
    /// Object spawner id.
    pub os_id: i32,
    pub name: String,
    pub source_file: String,
}

impl Default for ObjectInstance {
    fn default() -> Self {
        ObjectInstance {
            template_name: String::new(),
            position: Vec3::default(),
            rotation: Vec3::default(),
            scale: Vec3::new(1.0, 1.0, 1.0),
            team: 0,
            os_id: -1,
            name: String::new(),
            source_file: String::new(),
        }
    }
}

/// Implements the `Object.*` script namespace (level placement).
#[derive(Default)]
pub struct World {
    objects: Vec<ObjectInstance>,
}

impl World {
    /// A shared world bound to `con` as the `object.*` handler.
    pub fn bound(con: &mut ConInterpreter) -> Rc<RefCell<World>> {
        let w = Rc::new(RefCell::new(World::default()));
        let h = w.clone();
        con.register_command("object.*", move |a, s| h.borrow_mut().handle(a, s));
        w
    }

    pub fn objects(&self) -> &[ObjectInstance] {
        &self.objects
    }

    pub fn handle(&mut self, a: &[String], s: &CallSite) {
        let m = a[0].as_str();
        if m == "create" {
            if a.len() < 2 {
                return;
            }
            self.objects.push(ObjectInstance {
                template_name: a[1].to_ascii_lowercase(),
                source_file: s.file.clone(),
                ..Default::default()
            });
            return;
        }
        let Some(o) = self.objects.last_mut() else {
            log_warn!("{}:{}: Object.{m} before Object.create", s.file, s.line);
            return;
        };
        let vec = || -> Option<Vec3> {
            let arg = a.get(1)?;
            let v = parse_vec3(arg);
            if v.is_none() {
                log_warn!("{}:{}: bad vector '{arg}'", s.file, s.line);
            }
            v
        };
        let num = |out: &mut i32| {
            if let Some(n) = a.get(1).and_then(|x| parse_i32_prefix(x)) {
                *out = n;
            }
        };
        match m {
            "absoluteposition" => {
                if let Some(v) = vec() {
                    o.position = v;
                }
            }
            "rotation" => {
                if let Some(v) = vec() {
                    o.rotation = v;
                }
            }
            "geometry.scale" => {
                if let Some(v) = vec() {
                    o.scale = v;
                }
            }
            "setteam" => num(&mut o.team),
            "setosid" => num(&mut o.os_id),
            "setname" => {
                if let Some(n) = a.get(1) {
                    o.name = n.clone();
                }
            }
            _ => log_debug!("{}:{}: Object.{m} ignored", s.file, s.line),
        }
    }
}

/// World size of one terrain colour-map tile (`<texBaseName>XXxZZ.dds`), in metres.
/// Fixed in BF1942: 2048 m maps use up to 8x8 tiles, 1024 m maps 4x4, and maps that
/// only texture their playable middle ship fewer tiles plus a `texOffset`.
pub const COLOR_TILE_METRES: f32 = 256.0;

/// BF1942 heightfield terrain (GeometryTemplate of type patchTerrain).
#[derive(Clone, Debug, Default)]
pub struct Terrain {
    /// Samples per side.
    pub resolution: i32,
    /// Metres per side.
    pub world_size: f32,
    pub y_scale: f32,
    pub water_level: f32,
    pub sea_floor_level: f32,
    pub heightmap_file: String,
    pub material_map_file: String,
    pub tex_base_name: String,
    /// `texOffsetX` / `texOffsetY`: colour-map tile `XXxZZ` covers tile cell
    /// (XX + offset x, ZZ + offset z) of the world (see `COLOR_TILE_METRES`).
    pub tex_offset: (i32, i32),
    pub detail_tex_name: String,
    /// Row-major, row = z, column = x.
    pub heights: Vec<u16>,
    pub materials: Vec<u8>,
}

impl Terrain {
    /// Height of sample (i, j) in metres: raw * yScale / 256 (clamped to the edge).
    pub fn sample(&self, i: i32, j: i32) -> f32 {
        let i = i.clamp(0, self.resolution - 1);
        let j = j.clamp(0, self.resolution - 1);
        self.heights[j as usize * self.resolution as usize + i as usize] as f32 * self.y_scale / 256.0
    }

    /// Bilinear height at world position (x, z).
    pub fn height_at(&self, x: f32, z: f32) -> f32 {
        let cell = self.world_size / self.resolution as f32;
        let (fx, fz) = (x / cell, z / cell);
        let (i, j) = (fx.floor() as i32, fz.floor() as i32);
        let (tx, tz) = (fx - i as f32, fz - j as f32);
        let (a, b) = (self.sample(i, j), self.sample(i + 1, j));
        let (c, d) = (self.sample(i, j + 1), self.sample(i + 1, j + 1));
        (a * (1.0 - tx) + b * tx) * (1.0 - tz) + (c * (1.0 - tx) + d * tx) * tz
    }

    /// Build from a patchTerrain template's properties (lower-cased name -> args).
    pub fn load(vfs: &Vfs, p: &BTreeMap<String, Args>) -> Option<Terrain> {
        let s = |k: &str| p.get(k).and_then(|a| a.first()).cloned().unwrap_or_default();
        let f = |k: &str, def: f32| parse_f32_prefix(&s(k)).unwrap_or(def);

        let mut t = Terrain {
            heightmap_file: s("file"),
            material_map_file: s("materialmap"),
            tex_base_name: s("texbasename"),
            detail_tex_name: s("detailtexname"),
            world_size: f("worldsize", 0.0),
            y_scale: f("yscale", 1.0),
            water_level: f("waterlevel", 0.0),
            sea_floor_level: f("seafloorlevel", 0.0),
            tex_offset: (f("texoffsetx", 0.0) as i32, f("texoffsety", 0.0) as i32),
            ..Default::default()
        };

        let Some(raw) = vfs.read(&format!("{}.raw", t.heightmap_file)) else {
            log_warn!("terrain: heightmap {}.raw not found", t.heightmap_file);
            return None;
        };
        let n = raw.len() / 2;
        t.resolution = (n as f64).sqrt().round() as i32;
        if (t.resolution as usize) * (t.resolution as usize) != n || t.world_size <= 0.0 || n == 0 {
            log_warn!("terrain: unexpected heightmap size {}", raw.len());
            return None;
        }
        t.heights = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        if let Some(mat) = vfs.read(&format!("{}.raw", t.material_map_file)) {
            t.materials = mat;
        }
        Some(t)
    }
}
