//! respawn-mesh: inspect, validate and convert BF1942 StandardMesh (.sm) files.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use respawn::log::{self, Level};
use respawn::model::{to_glb, to_obj, ExportOptions, StandardMesh};
use respawn::world::Vec3;
use respawn::{latin1_encode, Vfs};

fn usage() {
    println!(
        "usage: respawn-mesh [--mount <archive|dir>]... <command> ...\n\
         \x20 info  <mesh>                  print LODs, materials, collision\n\
         \x20 obj   <mesh> <out.obj>        convert to Wavefront OBJ\n\
         \x20 gltf  <mesh> <out.glb>        convert to binary glTF 2.0\n\
         \x20 check                         parse every .sm in the mounts, verify the round trip (bounds: warning)\n\
         options for obj/gltf: --lod <n> (default 0), --collision\n\
         <mesh> is a path inside the mounts, or a file on disk when nothing is mounted."
    );
}

/// C `printf("%g")`: 6 significant digits, trailing zeros removed, exponent
/// form below 1e-4 or from 1e6.
fn fmt_g(v: f32) -> String {
    let v = v as f64;
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let sci = format!("{v:.5e}"); // rounded to 6 significant digits, e.g. "1.23450e-5"
    let (mantissa, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let trim = |s: &str| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if exp < -4 || exp >= 6 {
        format!("{}e{}{:02}", trim(mantissa), if exp < 0 { '-' } else { '+' }, exp.abs())
    } else {
        trim(&format!("{:.*}", (5 - exp) as usize, v))
    }
}

fn print_info(m: &StandardMesh) {
    let (lo, hi) = (m.bounds_min, m.bounds_max);
    println!(
        "version {}, bounds ({} {} {}) .. ({} {} {})",
        m.version,
        fmt_g(lo.x),
        fmt_g(lo.y),
        fmt_g(lo.z),
        fmt_g(hi.x),
        fmt_g(hi.y),
        fmt_g(hi.z)
    );
    for (l, lod) in m.lods.iter().enumerate() {
        if lod.is_empty() {
            println!("lod {l}: empty");
            continue;
        }
        println!("lod {l}:");
        for mat in &lod.materials {
            println!(
                "  {:<40} {:>6} verts {:>6} tris  format 0x{:x} flags {}",
                mat.name,
                mat.vertices.len(),
                mat.triangles().len(),
                mat.format,
                mat.flags
            );
        }
    }
    for (i, c) in m.collision.iter().enumerate() {
        println!("collision {i}: v{}, {} verts, {} faces, {} bytes", c.version, c.vertices.len(), c.faces.len(), c.raw.len());
    }
    for (i, set) in m.extra_mesh_sets.iter().enumerate() {
        let tris: usize = set.iter().flat_map(|l| &l.materials).map(|mat| mat.triangles().len()).sum();
        println!("extra mesh set {i}: {} LODs, {tris} tris", set.len());
    }
    println!("trailer: {} bytes", m.trailer.len());
}

/// Bounds in the header equal the min/max of the LOD 0 positions in every retail file.
fn bounds_match(m: &StandardMesh) -> bool {
    let Some(lod0) = m.lods.first() else { return true };
    let mut any = false;
    let (mut lo, mut hi) = (Vec3 { x: 1e30, y: 1e30, z: 1e30 }, Vec3 { x: -1e30, y: -1e30, z: -1e30 });
    for v in lod0.materials.iter().flat_map(|mat| &mat.vertices) {
        any = true;
        let p = v.position;
        lo = Vec3 { x: lo.x.min(p.x), y: lo.y.min(p.y), z: lo.z.min(p.z) };
        hi = Vec3 { x: hi.x.max(p.x), y: hi.y.max(p.y), z: hi.z.max(p.z) };
    }
    if !any {
        return true;
    }
    let eq = |a: f32, b: f32| (a - b).abs() <= 1e-4 * 1f32.max(a.abs());
    eq(lo.x, m.bounds_min.x)
        && eq(lo.y, m.bounds_min.y)
        && eq(lo.z, m.bounds_min.z)
        && eq(hi.x, m.bounds_max.x)
        && eq(hi.y, m.bounds_max.y)
        && eq(hi.z, m.bounds_max.z)
}

fn main() -> ExitCode {
    let mut mounts = Vec::new();
    let mut pos = Vec::new();
    let mut opt = ExportOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut next = || match args.next() {
            Some(v) => v,
            None => {
                usage();
                std::process::exit(2);
            }
        };
        match a.as_str() {
            "--mount" => mounts.push(next()),
            "--lod" => match next().parse() {
                Ok(n) => opt.lod = n,
                Err(_) => {
                    usage();
                    return ExitCode::from(2);
                }
            },
            "--collision" => opt.collision = true,
            "--verbose" => log::set_level(Level::Debug),
            _ if a.starts_with("--") => {
                usage();
                return ExitCode::from(2);
            }
            _ => pos.push(a),
        }
    }
    if pos.is_empty() {
        usage();
        return ExitCode::from(2);
    }
    let cmd = pos[0].as_str();

    let mut vfs = Vfs::new();
    for m in &mounts {
        let p = Path::new(m);
        let ok = if p.is_dir() { vfs.mount_directory(p, "") } else { vfs.mount_archive(p, "") };
        if !ok {
            eprintln!("cannot mount {m}");
            return ExitCode::from(1);
        }
    }

    if cmd == "check" {
        if mounts.is_empty() {
            usage();
            return ExitCode::from(2);
        }
        let (mut total, mut parse_fail, mut bounds_fail, mut round_trip_fail) = (0, 0, 0, 0);
        let mut versions: BTreeMap<u32, usize> = BTreeMap::new();
        let mut tris = 0usize;
        for f in vfs.list() {
            if !f.ends_with(".sm") {
                continue;
            }
            total += 1;
            let data = vfs.read(&f);
            let m = match data.as_deref().map(StandardMesh::parse) {
                Some(Ok(m)) => m,
                Some(Err(e)) => {
                    parse_fail += 1;
                    println!("PARSE  {f}: {e}");
                    continue;
                }
                None => {
                    parse_fail += 1;
                    println!("PARSE  {f}: ");
                    continue;
                }
            };
            *versions.entry(m.version).or_insert(0) += 1;
            if !bounds_match(&m) {
                bounds_fail += 1;
                println!("warning: header bounds differ from LOD 0 in {f}");
            }
            if m.serialize() != *data.as_ref().unwrap() {
                round_trip_fail += 1;
                println!("ROUND  {f}");
            }
            if let Some(lod0) = m.lods.first() {
                tris += lod0.materials.iter().map(|mat| mat.triangles().len()).sum::<usize>();
            }
        }
        let vs: String = versions.iter().map(|(v, n)| format!(" v{v} x{n}")).collect();
        println!(
            "{total} meshes:{vs}, {tris} LOD0 triangles; {parse_fail} parse failures, \
             {round_trip_fail} round-trip mismatches, {bounds_fail} bounds warnings"
        );
        return if parse_fail > 0 || round_trip_fail > 0 { ExitCode::from(1) } else { ExitCode::SUCCESS };
    }

    if pos.len() < 2 {
        usage();
        return ExitCode::from(2);
    }
    let data = if mounts.is_empty() { std::fs::read(&pos[1]).ok() } else { vfs.read(&pos[1]) };
    let Some(data) = data else {
        eprintln!("cannot read {}", pos[1]);
        return ExitCode::from(1);
    };
    let mesh = match StandardMesh::parse(&data) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{}: {e}", pos[1]);
            return ExitCode::from(1);
        }
    };

    if cmd == "info" {
        print_info(&mesh);
        return ExitCode::SUCCESS;
    }
    if pos.len() < 3 {
        usage();
        return ExitCode::from(2);
    }
    if mesh.lods.get(opt.lod).map_or(true, |l| l.is_empty()) {
        eprintln!("warning: LOD {} has no geometry", opt.lod);
    }
    let out = match cmd {
        // Names are Latin-1 in the file; write them back as the same bytes.
        "obj" => latin1_encode(&to_obj(&mesh, &opt)),
        "gltf" => to_glb(&mesh, &opt),
        _ => {
            usage();
            return ExitCode::from(2);
        }
    };
    match std::fs::write(&pos[2], out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cannot write {}: {e}", pos[2]);
            ExitCode::from(1)
        }
    }
}
