//! respawn-map: load a BF1942 level the way the game does, report compatibility
//! and render a top-down overview (terrain colour map + hill shading + objects).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;

use respawn::image::{decode_dds, write_png, Image};
use respawn::script::{Args, ConInterpreter, TemplateRegistry, TEMPLATE_NAMESPACES};
use respawn::world::{ObjectInstance, Terrain, Vec3, World};
use respawn::{log, log_error, path, Vfs};

fn usage() -> ExitCode {
    println!(
        "usage: respawn-map --mount <archive>... --level <name> [options]\n  \
         --mode <conquest|ctf|tdm|coop>   game mode scripts to run (default conquest)\n  \
         --png <file>                     write an overview image\n  \
         --size <px>                      overview size (default 2048)\n  \
         --verbose"
    );
    ExitCode::from(2)
}

#[derive(Clone, Copy)]
struct Marker {
    r: u8,
    g: u8,
    b: u8,
    radius: i32,
}

fn main() -> ExitCode {
    let mut mounts = Vec::new();
    let (mut level, mut mode, mut png) = (String::new(), "conquest".to_string(), String::new());
    let mut size: i32 = 2048;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut next = || it.next();
        match a.as_str() {
            "--mount" | "--level" | "--mode" | "--png" | "--size" => {
                let Some(v) = next() else { return usage() };
                match a.as_str() {
                    "--mount" => mounts.push(v),
                    "--level" => level = v,
                    "--mode" => mode = v,
                    "--png" => png = v,
                    _ => match v.trim().parse() {
                        Ok(n) if n > 0 => size = n,
                        _ => return usage(),
                    },
                }
            }
            "--verbose" => log::set_level(log::Level::Debug),
            _ => return usage(),
        }
    }
    if level.is_empty() || mounts.is_empty() {
        return usage();
    }

    let vfs = Rc::new(RefCell::new(Vfs::new()));
    for m in &mounts {
        if !vfs.borrow_mut().mount_archive(Path::new(m), "") {
            return ExitCode::from(1);
        }
    }

    let mut con = ConInterpreter::new(vfs.clone());
    let reg: BTreeMap<String, Rc<RefCell<TemplateRegistry>>> =
        TEMPLATE_NAMESPACES.iter().map(|ns| (path::to_lower(ns), TemplateRegistry::bound(ns, &mut con))).collect();
    let world = World::bound(&mut con);

    // 1. Object library (every .con under objects/).
    let files = vfs.borrow().list();
    let mut scripts = 0;
    for f in files.iter().filter(|f| f.starts_with("objects/") && f.ends_with(".con")) {
        con.run_file(f, &[]);
        scripts += 1;
    }
    let library_objects = world.borrow().objects().len();

    // 2. Level scripts, in game order.
    let dir = format!("bf1942/levels/{}", path::to_lower(&level));
    if !vfs.borrow().exists(&format!("{dir}/init.con")) {
        log_error!("level {level} not found in mounted archives");
        return ExitCode::from(1);
    }
    con.run_file(&format!("{dir}/init.con"), &[]);
    con.run_file(&format!("{dir}/staticobjects.con"), &[]);
    con.run_file(&format!("{dir}/{mode}.con"), &["host".to_string()]);

    // 3. Terrain.
    let mut terrain: Option<Terrain> = None;
    for t in reg["geometrytemplate"].borrow().all().values() {
        if !path::iequals(&t.kind, "patchTerrain") {
            continue;
        }
        let props: BTreeMap<String, Args> = t.properties.iter().map(|p| (p.name.clone(), p.args.clone())).collect();
        terrain = Terrain::load(&vfs.borrow(), &props);
    }

    // ---- Report
    let world = world.borrow();
    let placed: Vec<&ObjectInstance> = world.objects()[library_objects..].iter().collect();
    let otr = reg["objecttemplate"].borrow();
    let mut missing: BTreeMap<String, i32> = BTreeMap::new();
    let mut by_type: BTreeMap<String, i32> = BTreeMap::new();
    let (mut height_err, mut height_n, mut floating) = (0f64, 0, 0);
    for o in &placed {
        let Some(t) = otr.get(&o.template_name) else {
            *missing.entry(o.template_name.clone()).or_default() += 1;
            continue;
        };
        *by_type.entry(t.kind.clone()).or_default() += 1;
        if let Some(tr) = &terrain {
            if o.source_file.ends_with("staticobjects.con") {
                let d = o.position.y - tr.height_at(o.position.x, o.position.z);
                height_err += d.abs() as f64;
                height_n += 1;
                if d > 3.0 {
                    floating += 1;
                }
            }
        }
    }
    println!("level {level} ({mode})");
    println!(
        "  object library: {scripts} scripts, {} object templates, {} geometries",
        otr.all().len(),
        reg["geometrytemplate"].borrow().all().len()
    );
    if let Some(t) = &terrain {
        let lo = *t.heights.iter().min().unwrap() as f32 * t.y_scale / 256.0;
        let hi = *t.heights.iter().max().unwrap() as f32 * t.y_scale / 256.0;
        println!(
            "  terrain: {0}x{0} samples, {1:.0} m, yScale {2:.2}, water {3:.2} m, height {4:.1}..{5:.1} m",
            t.resolution, t.world_size, t.y_scale, t.water_level, lo, hi
        );
    }
    let n_missing: i32 = missing.values().sum();
    println!("  placed objects: {} ({} with known templates)", placed.len(), placed.len() as i64 - n_missing as i64);
    for (t, n) in &by_type {
        println!("    {t:<24} {n}");
    }
    if height_n > 0 {
        println!(
            "  static objects vs terrain: mean |dy| {:.2} m, {floating} more than 3 m above ground",
            height_err / height_n as f64
        );
    }
    if !missing.is_empty() {
        let list: String = missing.iter().map(|(t, n)| format!(" {t}({n})")).collect();
        println!("  templates not found ({}):{list}", missing.len());
    }
    println!("  script errors {}, unhandled command kinds {}", con.error_count(), con.unhandled_commands().len());

    let Some(terrain) = terrain else { return ExitCode::SUCCESS };
    if png.is_empty() {
        return ExitCode::SUCCESS;
    }

    // ---- Overview image
    // Colour map: texBaseName + "XXxZZ.dds" tiles (XX = column west to east, ZZ = row south to north).
    let vfs = vfs.borrow();
    // Fixed 256 m cells; cell (a, b) shows tile (a - texOffsetX, b - texOffsetY).
    let base = respawn::path::normalize(&terrain.tex_base_name);
    let tile_m = respawn::world::COLOR_TILE_METRES;
    let grid = ((terrain.world_size / tile_m).ceil() as i32).max(1);
    let (ox, oz) = terrain.tex_offset;
    let tiles: Vec<Vec<Option<Image>>> = (0..grid)
        .map(|a| {
            (0..grid)
                .map(|b| {
                    let (xx, zz) = (a - ox, b - oz);
                    if xx < 0 || zz < 0 {
                        return None;
                    }
                    vfs.read(&format!("{base}{xx:02}x{zz:02}.dds")).and_then(|d| decode_dds(&d))
                })
                .collect()
        })
        .collect();

    let mut img = Image::new(size, size);
    let ws = terrain.world_size;
    let sizef = size as f32;
    // North (z+) is up.
    let to_pixel = |x: f32, z: f32| ((x / ws * sizef) as i32, ((1.0 - z / ws) * sizef) as i32);
    let light = [-0.5f32, 0.7, 0.5];
    let cell = ws / terrain.resolution as f32;
    for py in 0..size {
        for px in 0..size {
            let x = (px as f32 + 0.5) / sizef * ws;
            let z = (1.0 - (py as f32 + 0.5) / sizef) * ws;
            let (u, v) = (x / tile_m, z / tile_m);
            let mut col = [120f32, 120.0, 120.0];
            {
                let ta = (u as i32).min(grid - 1);
                let tb = (v as i32).min(grid - 1);
                if let Some(t) = &tiles[ta as usize][tb as usize] {
                    let lu = u - ta as f32;
                    let lv = v - tb as f32;
                    let tx = ((lu * t.width as f32) as i32).clamp(0, t.width - 1);
                    let ty = ((lv * t.height as f32) as i32).clamp(0, t.height - 1);
                    let c = t.at(tx, ty);
                    col = [c[0] as f32, c[1] as f32, c[2] as f32];
                }
            }
            let h = terrain.height_at(x, z);
            let dx = (terrain.height_at(x + cell, z) - terrain.height_at(x - cell, z)) / (2.0 * cell);
            let dz = (terrain.height_at(x, z + cell) - terrain.height_at(x, z - cell)) / (2.0 * cell);
            let (nx, ny, nz) = (-dx, 1.0f32, -dz);
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            let mut shade = ((nx * light[0] + ny * light[1] + nz * light[2]) / len / 0.7).clamp(0.35, 1.25);
            if h < terrain.water_level {
                let depth = ((terrain.water_level - h) / 20.0).clamp(0.0, 1.0);
                let w = [40f32, 90.0, 130.0];
                for i in 0..3 {
                    col[i] = col[i] * (1.0 - depth) * 0.4 + w[i] * (0.6 + 0.4 * depth);
                }
                shade = 1.0;
            }
            let o = img.at_mut(px, py);
            for i in 0..3 {
                o[i] = (col[i] * shade).clamp(0.0, 255.0) as u8;
            }
            o[3] = 255;
        }
    }

    let dot = |img: &mut Image, p: &Vec3, m: Marker| {
        let (cx, cy) = to_pixel(p.x, p.z);
        let r = m.radius * size / 2048;
        for y in -r - 1..=r + 1 {
            for x in -r - 1..=r + 1 {
                let (xx, yy) = (cx + x, cy + y);
                if xx < 0 || yy < 0 || xx >= size || yy >= size {
                    continue;
                }
                let d2 = x * x + y * y;
                if d2 > (r + 1) * (r + 1) {
                    continue;
                }
                let o = img.at_mut(xx, yy);
                let edge = d2 > r * r;
                o[0] = if edge { 0 } else { m.r };
                o[1] = if edge { 0 } else { m.g };
                o[2] = if edge { 0 } else { m.b };
            }
        }
    };
    let team_colour = |team: i32| match team {
        1 => Marker { r: 220, g: 60, b: 50, radius: 0 },
        2 => Marker { r: 60, g: 120, b: 230, radius: 0 },
        _ => Marker { r: 235, g: 235, b: 235, radius: 0 },
    };
    for o in &placed {
        let t = otr.get(&o.template_name);
        let ty = t.map(|t| path::to_lower(&t.kind)).unwrap_or_default();
        let mut m = Marker { r: 200, g: 200, b: 200, radius: 0 };
        if t.is_none() {
            m = Marker { r: 255, g: 0, b: 255, radius: 4 };
        } else if ty == "bundle" || ty == "simpleobject" || ty == "obstacle" {
            // Scenery: a single darkened pixel.
            let (cx, cy) = to_pixel(o.position.x, o.position.z);
            if cx >= 0 && cy >= 0 && cx < size && cy < size {
                for c in &mut img.at_mut(cx, cy)[..3] {
                    *c /= 2;
                }
            }
            continue;
        } else if ty == "controlpoint" {
            m = team_colour(o.team);
            m.radius = 14;
        } else if ty == "objectspawner" {
            m = team_colour(o.team);
            m.radius = 7;
            m.r = (m.r as f64 * 0.8 + 40.0) as u8;
            m.g = (m.g as f64 * 0.8 + 40.0) as u8;
        } else if ty == "spawnpoint" {
            m = Marker { r: 255, g: 210, b: 60, radius: 3 };
        }
        dot(&mut img, &o.position, m);
    }
    if !write_png(&img, Path::new(&png)) {
        log_error!("cannot write {png}");
        return ExitCode::from(1);
    }
    println!("  wrote {png} ({size}x{size}, {} m per pixel)", (ws / sizef) as i32);
    ExitCode::SUCCESS
}
