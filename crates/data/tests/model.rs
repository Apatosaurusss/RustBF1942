//! StandardMesh (.sm) parsing, round trip and export.

use std::path::PathBuf;

use respawn::archive::RfaArchive;
use respawn::model::*;
use respawn::world::Vec3;
use respawn::Mount;

fn gamedata() -> PathBuf {
    std::env::var_os("RESPAWN_GAMEDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../gamedata"))
}

fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3 { x, y, z }
}

fn vert(p: [f32; 3], uv0: [f32; 2], uv1: [f32; 2]) -> SmVertex {
    SmVertex { position: v3(p[0], p[1], p[2]), normal: v3(0.0, 1.0, 0.0), uv0, uv1 }
}

/// A small mesh built in code: version 10, one collision block, a textured
/// quad with lightmap UVs in LOD 0, a triangle in LOD 1, an empty LOD 2.
fn make_test_mesh() -> StandardMesh {
    let quad = SmMaterial {
        name: "test_m1_Material0".into(),
        format: 0x2411,
        flags: 2,
        vertices: vec![
            vert([-1.0, 0.0, -2.0], [0.0, 1.0], [0.0, 0.0]),
            vert([1.0, 0.0, -2.0], [1.0, 1.0], [1.0, 0.0]),
            vert([1.0, 0.0, 2.0], [1.0, 0.0], [1.0, 1.0]),
            vert([-1.0, 0.0, 2.0], [0.0, 0.0], [0.0, 1.0]),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    let tri = SmMaterial {
        name: "test_m1_Material1".into(),
        vertices: vec![
            vert([0.0, 0.0, 0.0], [0.0, 0.0], [0.0; 2]),
            vert([1.0, 0.0, 0.0], [1.0, 0.0], [0.0; 2]),
            vert([0.0, 0.0, 1.0], [0.0, 1.0], [0.0; 2]),
        ],
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    let cv = |x, y, z| CollisionVertex { position: v3(x, y, z), material: 7 };
    StandardMesh {
        version: 10,
        unknown_v10: 1,
        bounds_min: v3(-1.0, 0.0, -2.0),
        bounds_max: v3(1.0, 0.0, 2.0),
        lods: vec![SmLod { materials: vec![quad] }, SmLod { materials: vec![tri] }, SmLod::default()],
        collision: vec![SmCollision {
            version: 5,
            vertices: vec![cv(0.0, 0.0, 0.0), cv(1.0, 0.0, 0.0), cv(0.0, 1.0, 0.0)],
            faces: vec![CollisionFace { v: [0, 1, 2], material: 7 }],
            raw: Vec::new(),
        }],
        trailer: vec![0xFC, 0xC2, 0xC3, 0x99, 3, 0, 0, 0],
        ..Default::default()
    }
}

#[test]
fn sm_roundtrip_hand_built() {
    let bytes = make_test_mesh().serialize();
    let m = StandardMesh::parse(&bytes).expect("parse");
    assert!(m.version == 10 && m.unknown_v10 == 1);
    assert!(m.lods.len() == 3 && m.used_lod_count() == 2);
    let q = &m.lods[0].materials[0];
    assert!(q.name == "test_m1_Material0" && q.has_uv1() && q.stride() == 40 && q.flags == 2);
    assert!(q.vertices.len() == 4 && q.vertices[2].position.z == 2.0 && q.vertices[3].uv1[1] == 1.0);
    assert_eq!(q.indices, vec![0, 1, 2, 0, 2, 3]);
    assert_eq!(m.lods[1].materials[0].stride(), 32);
    assert!(m.collision.len() == 1 && m.collision[0].faces.len() == 1 && m.collision[0].vertices[2].material == 7);
    assert_eq!(m.trailer.len(), 8);
    assert_eq!(m.serialize(), bytes, "parsed data re-encodes to the same bytes");
}

#[test]
fn sm_rejects_truncated_and_corrupt() {
    let bytes = make_test_mesh().serialize();
    // Every proper prefix must fail cleanly (no panic).
    let accepted = (0..bytes.len()).filter(|&n| StandardMesh::parse(&bytes[..n]).is_ok()).count();
    assert_eq!(accepted, 0);
    // Trailing garbage is an error.
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(StandardMesh::parse(&longer).is_err());
    // A huge vertex count must be rejected before allocating. The count sits right
    // after the format and stride of the first material header (format 0x2411).
    let mut huge = bytes.clone();
    if let Some(i) = (0..huge.len().saturating_sub(11)).find(|&i| huge[i] == 0x11 && huge[i + 1] == 0x24 && huge[i + 4] == 40) {
        huge[i + 8..i + 12].fill(0xFF);
    }
    let err = StandardMesh::parse(&huge).unwrap_err();
    assert!(err.contains("truncated"), "{err}");
    // An index outside the material's vertices is an error.
    let mut bad = make_test_mesh();
    bad.lods[1].materials[0].indices[2] = 3;
    assert!(StandardMesh::parse(&bad.serialize()).is_err());
}

#[test]
fn sm_triangle_strip() {
    let s = SmMaterial {
        primitive: SmPrimitive::TriangleStrip,
        vertices: vec![SmVertex::default(); 5],
        indices: vec![0, 1, 2, 3, 3, 4], // two triangles, then two degenerate ones
        ..Default::default()
    };
    assert_eq!(s.triangles(), vec![[0, 1, 2], [2, 1, 3]]);
    // Strips need not have a multiple of 3 indices, and survive a round trip.
    let mut m = make_test_mesh();
    m.lods[1].materials[0].primitive = SmPrimitive::TriangleStrip;
    m.lods[1].materials[0].indices = vec![0, 1, 2, 1];
    let bytes = m.serialize();
    let p = StandardMesh::parse(&bytes).expect("parse");
    assert_eq!(p.lods[1].materials[0].primitive, SmPrimitive::TriangleStrip);
    assert_eq!(p.serialize(), bytes);
}

#[test]
fn sm_export_obj_and_glb() {
    let m = make_test_mesh();
    let opt = ExportOptions { collision: true, ..Default::default() };
    let obj = to_obj(&m, &opt);
    // z negated, winding reversed (0,2,1), v flipped for OBJ.
    assert!(obj.contains("v -1 0 2\n"));
    assert!(obj.contains("f 1/1/1 3/3/3 2/2/2\n"));
    assert!(obj.contains("vt 0 0\n"));
    assert!(obj.contains("usemtl test_m1_Material0"));
    assert!(obj.contains("g collision0"));

    let glb = to_glb(&m, &opt);
    let rd = |o: usize| u32::from_le_bytes([glb[o], glb[o + 1], glb[o + 2], glb[o + 3]]);
    assert!(glb.len() > 28 && rd(0) == 0x4654_6C67 && rd(4) == 2 && rd(8) as usize == glb.len());
    let json_len = rd(12) as usize;
    assert!(json_len % 4 == 0 && rd(16) == 0x4E4F_534A);
    let json = std::str::from_utf8(&glb[20..20 + json_len]).unwrap();
    assert!(json.contains("\"TEXCOORD_1\""));
    assert!(json.contains("\"min\":[-1,0,-2],\"max\":[1,0,2]"), "{json}");
    assert!(json.contains("\"collision0\""));
    let bin_header = 20 + json_len;
    assert!(rd(bin_header + 4) == 0x004E_4942 && bin_header + 8 + rd(bin_header) as usize == glb.len());
}

#[test]
fn sm_retail_standardmesh() {
    // Base game and the 1.6 patch archive (which adds triangle strips).
    let (mut meshes, mut bad, mut round_trip) = (0, 0, 0);
    for name in ["standardmesh.rfa", "standardmesh_001.rfa"] {
        let p = gamedata().join(name);
        if !p.exists() {
            println!("  (skipped: {} not present)", p.display());
            continue;
        }
        let a = RfaArchive::open(&p).expect("open archive");
        for f in a.list() {
            if !f.ends_with(".sm") {
                continue;
            }
            meshes += 1;
            let Some(data) = a.read(&f) else {
                bad += 1;
                eprintln!("  {f}: unreadable");
                continue;
            };
            match StandardMesh::parse(&data) {
                Ok(m) => {
                    if m.serialize() != data {
                        round_trip += 1;
                    }
                }
                Err(e) => {
                    bad += 1;
                    eprintln!("  {f}: {e}");
                }
            }
        }
    }
    if meshes == 0 {
        return;
    }
    assert!(meshes > 1000, "{meshes}");
    assert_eq!(bad, 0);
    assert_eq!(round_trip, 0);
}

#[test]
fn tm_retail_treemesh() {
    // Every retail tree mesh parses, its parts cover only valid indices, and leaves exist.
    use respawn::archive::RfaArchive;
    use respawn::model::tm::{TmPartKind, TreeMesh};
    use respawn::Mount;
    let p = gamedata().join("treemesh.rfa");
    if !p.exists() {
        println!("  (skipped: {} not present)", p.display());
        return;
    }
    let a = RfaArchive::open(&p).expect("open treemesh.rfa");
    let (mut n, mut leaves) = (0, 0);
    for f in a.list().iter().filter(|f| f.ends_with(".tm")) {
        let t = TreeMesh::parse(&a.read(f).unwrap()).unwrap_or_else(|e| panic!("{f}: {e}"));
        assert!(!t.parts.is_empty(), "{f}");
        for part in &t.parts {
            assert!(part.first_index + part.index_count <= t.indices.len(), "{f}");
            leaves += usize::from(part.kind == TmPartKind::Leaves);
        }
        n += 1;
    }
    assert!(n > 100, "{n}");
    assert!(leaves > 50, "{leaves}");
}

#[test]
fn tm_rejects_garbage() {
    use respawn::model::tm::TreeMesh;
    assert!(TreeMesh::parse(&[]).is_err());
    assert!(TreeMesh::parse(&[3, 0, 0, 0]).is_err());
    let mut b = vec![0u8; 200];
    b[0] = 3;
    assert!(TreeMesh::parse(&b).is_err());
}

#[test]
fn skn_retail_skins_parse() {
    use respawn::archive::RfaArchive;
    use respawn::model::skin::Skin;
    use respawn::Mount;
    let dir = std::env::var_os("RESPAWN_GAME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Program Files (x86)\EA Games\Battlefield 1942"));
    let p = dir.join("Mods/bf1942/Archives/animations.rfa");
    if !p.exists() {
        println!("  (skipped: {} not present)", p.display());
        return;
    }
    let a = RfaArchive::open(&p).expect("animations.rfa");
    let (mut n, mut empty) = (0, 0);
    for f in a.list().iter().filter(|f| f.ends_with(".skn")) {
        let s = Skin::parse(&a.read(f).unwrap()).unwrap_or_else(|e| panic!("{f}: {e}"));
        empty += usize::from(s.vertices.is_empty()); // a few retail skins are empty
        n += 1;
    }
    assert!(n > 10 && empty * 10 < n, "{n} skins, {empty} empty");
}

fn retail_archive(name: &str) -> Option<respawn::archive::RfaArchive> {
    let dir = std::env::var_os("RESPAWN_GAME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Program Files (x86)\EA Games\Battlefield 1942"));
    let p = dir.join("Mods/bf1942/Archives").join(name);
    if !p.exists() {
        println!("  (skipped: {} not present)", p.display());
        return None;
    }
    respawn::archive::RfaArchive::open(&p)
}

#[test]
fn baf_retail_animations_parse() {
    use respawn::model::baf::Animation;
    use respawn::Mount;
    let Some(a) = retail_archive("animations.rfa") else { return };
    let mut n = 0;
    for f in a.list().iter().filter(|f| f.ends_with(".baf")) {
        let anim = Animation::parse(&a.read(f).unwrap()).unwrap_or_else(|e| panic!("{f}: {e}"));
        assert!(anim.frames > 0 && !anim.bones.is_empty(), "{f}");
        n += 1;
    }
    assert!(n > 1000, "{n} animations");

    // The standing lower-body cycle: 11 leg bones, 18 frames; the calf hangs 0.48 m below
    // the knee like in the skeleton, and the pelvis root sits about 1 m from the origin.
    let stand = Animation::parse(&a.read("animations/standwalkrun/lowerbody/3pstandlower.baf").unwrap()).unwrap();
    assert_eq!((stand.frames, stand.bones.len()), (18, 11));
    let calf = stand.bone("Bip01 L Calf").unwrap();
    assert!((calf.positions[0].x - 0.4803).abs() < 1e-3, "{:?}", calf.positions[0]);
    let root = stand.bone("bip01").unwrap();
    assert!((root.positions[0].z + 1.0).abs() < 0.01, "{:?}", root.positions[0]);
    // A 1p weapon animation drives the arms, the hands and the forearm twist bones.
    let fire = Animation::parse(&a.read("animations/weaponhandling/1p/k98/1pfirek98.baf").unwrap()).unwrap();
    assert!(fire.bone("Bip01 R Hand").is_some() && fire.bone("Wrist bone Right").is_some());
}

#[test]
fn skn_soldier_skin_names_its_bones() {
    use respawn::model::skin::Skin;
    use respawn::Mount;
    let Some(a) = retail_archive("animations.rfa") else { return };
    let s = Skin::parse(&a.read("animations/usbody.skn").unwrap()).unwrap();
    assert_eq!(s.bones.len(), 19);
    assert_eq!(s.bones[0], "Bip01 Spine3");
    let max = s.vertices.iter().flat_map(|v| v.influences.iter().map(|i| i.bone)).max().unwrap();
    assert!(usize::from(max) < s.bones.len());
}
