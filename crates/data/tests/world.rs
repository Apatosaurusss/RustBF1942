//! World, terrain and image tests (ported from tests/tests.cpp).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use respawn::image::{decode_dds, decode_tga, encode_png};
use respawn::script::{Args, ConInterpreter};
use respawn::world::{parse_vec3, Terrain, World};
use respawn::{Mount, Vfs};

#[derive(Default)]
struct MemoryMount {
    files: BTreeMap<String, Vec<u8>>,
}

impl Mount for MemoryMount {
    fn exists(&self, p: &str) -> bool {
        self.files.contains_key(p)
    }
    fn read(&self, p: &str) -> Option<Vec<u8>> {
        self.files.get(p).cloned()
    }
    fn list(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }
    fn describe(&self) -> String {
        "memory".into()
    }
}

#[test]
fn vec3_parse() {
    let v = parse_vec3("827.51/104.00/-815.91").unwrap();
    assert!(v.x == 827.51f32 && v.y == 104.0 && v.z == -815.91f32);
    assert_eq!(parse_vec3("1/2").unwrap().z, 0.0);
    assert!(parse_vec3("a/b/c").is_none());
}

#[test]
fn world_object_placement() {
    let mut con = ConInterpreter::new(Rc::new(RefCell::new(Vfs::new())));
    let world = World::bound(&mut con);
    con.run_string(
        "Object.create Hangar1_M1\nObject.absolutePosition 1/2/3\nObject.rotation 90/0/0\n\
         Object.geometry.scale 2/1/1\nObject.setTeam 2\n",
        "<string>",
        &[],
    );
    let w = world.borrow();
    assert_eq!(w.objects().len(), 1);
    let o = &w.objects()[0];
    assert_eq!(o.template_name, "hangar1_m1");
    assert!(o.position.z == 3.0 && o.rotation.x == 90.0 && o.scale.x == 2.0 && o.team == 2 && o.os_id == -1);
}

#[test]
fn terrain_heights() {
    // 2x2 heightmap over 8 m: raw value 256 * k => k * yScale metres.
    let mut mem = MemoryMount::default();
    let raw: Vec<u8> = [256u16, 512, 768, 1024].iter().flat_map(|v| v.to_le_bytes()).collect();
    mem.files.insert("levels/x/heightmap.raw".into(), raw);
    let mut vfs = Vfs::new();
    vfs.mount(Box::new(mem), "");
    let props: BTreeMap<String, Args> = [
        ("file".to_string(), vec!["Levels\\X\\Heightmap".to_string()]),
        ("worldsize".to_string(), vec!["8".to_string()]),
        ("yscale".to_string(), vec!["0.5".to_string()]),
    ]
    .into();
    let t = Terrain::load(&vfs, &props).unwrap();
    assert_eq!(t.resolution, 2);
    assert!(t.sample(0, 0) == 0.5 && t.sample(1, 0) == 1.0 && t.sample(0, 1) == 1.5);
    assert!((t.height_at(2.0, 2.0) - 1.25).abs() < 1e-5); // bilinear midpoint
}

fn dds_header(w: u32, h: u32, flags: u32, cc: &[u8; 4]) -> Vec<u8> {
    let mut d = vec![0u8; 128];
    d[..4].copy_from_slice(b"DDS ");
    d[12..16].copy_from_slice(&h.to_le_bytes());
    d[16..20].copy_from_slice(&w.to_le_bytes());
    d[80..84].copy_from_slice(&flags.to_le_bytes());
    d[84..88].copy_from_slice(cc);
    d
}

#[test]
fn dds_dxt1_block() {
    let mut d = dds_header(4, 4, 0x4, b"DXT1");
    // c0 = pure red (0xF800), c1 = pure blue (0x001F); index row 0 = 0,1,2,3
    d.extend_from_slice(&[0x00, 0xF8, 0x1F, 0x00, 0b1110_0100, 0, 0, 0]);
    let img = decode_dds(&d).unwrap();
    assert_eq!(img.width, 4);
    assert!(img.at(0, 0)[0] == 255 && img.at(0, 0)[2] == 0);
    assert!(img.at(1, 0)[0] == 0 && img.at(1, 0)[2] == 255);
    assert!(img.at(2, 0)[0] == 170 && img.at(2, 0)[2] == 85); // 2/3 red + 1/3 blue
    assert_eq!(img.at(0, 1)[0], 255); // index 0
}

#[test]
fn image_decoders_reject_garbage_without_panicking() {
    // Truncated block data, huge dimensions, bad fourcc, truncated TGA.
    let mut d = dds_header(4096, 4096, 0x4, b"DXT5");
    d.extend_from_slice(&[0; 64]);
    assert!(decode_dds(&d).is_none());
    assert!(decode_dds(&dds_header(1 << 20, 4, 0x4, b"DXT1")).is_none());
    assert!(decode_dds(&dds_header(4, 4, 0x4, b"ATI2")).is_none());
    for n in 0..200 {
        let bytes: Vec<u8> = (0..n).map(|i| (i * 37 % 251) as u8).collect();
        let _ = decode_dds(&bytes);
        let _ = decode_tga(&bytes);
    }
    let mut tga = vec![0u8; 18];
    tga[2] = 10; // RLE
    tga[12] = 8;
    tga[14] = 8;
    tga[16] = 32;
    tga.extend_from_slice(&[0x85, 1, 2, 3]); // run packet cut short
    assert!(decode_tga(&tga).is_none());
}

#[test]
fn tga_rle_bottom_up() {
    // 2x2, 24-bit RLE, bottom-up: a run of 3 red pixels, then one raw green.
    let mut d = vec![0u8; 18];
    d[2] = 10;
    d[12] = 2;
    d[14] = 2;
    d[16] = 24;
    d.extend_from_slice(&[0x82, 0, 0, 255, 0x00, 0, 255, 0]);
    let img = decode_tga(&d).unwrap();
    assert_eq!(img.at(0, 1), &[255, 0, 0, 255]); // first pixel = bottom-left
    assert_eq!(img.at(1, 0), &[0, 255, 0, 255]); // last pixel = top-right
}

#[test]
fn png_structure() {
    let img = respawn::image::Image::new(3, 2);
    let png = encode_png(&img);
    assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']);
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 3);
    assert!(png.ends_with(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]));
}

#[test]
fn tga_colour_mapped() {
    // 2x1, 8-bit indices into a 2-entry 24-bit palette (BGR), bottom-up.
    let mut d = vec![0u8, 1, 1, 0, 0, 2, 0, 24, 0, 0, 0, 0, 2, 0, 1, 0, 8, 0];
    d.extend_from_slice(&[0, 0, 255, 255, 255, 255]); // palette: red, white
    d.extend_from_slice(&[1, 0]); // pixels: white, red
    let img = respawn::image::decode_tga(&d).expect("decode");
    assert_eq!(img.at(0, 0), &[255, 255, 255, 255]);
    assert_eq!(img.at(1, 0), &[255, 0, 0, 255]);
}
