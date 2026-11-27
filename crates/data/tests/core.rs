//! Paths, LZO, archives, VFS and the script interpreter.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::{gamedata, put32, MemoryMount};
use respawn::archive::{lzo, RfaArchive};
use respawn::script::{tokenize, Args, ConInterpreter, TemplateRegistry};
use respawn::{path, Mount, Vfs};

// ---------------------------------------------------------------- path

#[test]
fn path_normalize() {
    assert_eq!(path::normalize("Objects\\Vehicles\\Land\\Willy\\Objects.con"), "objects/vehicles/land/willy/objects.con");
    assert_eq!(path::normalize("a/b/../c/./d//e"), "a/c/d/e");
    assert_eq!(
        path::join("objects/soldiers/ussoldier", "../Common/CommonSoldierData.inc"),
        "objects/soldiers/common/commonsoldierdata.inc"
    );
}

// ---------------------------------------------------------------- lzo

#[test]
fn lzo_literals_only() {
    // 0x11+5 => 5 literals, then the end marker 0x11 0x00 0x00.
    let input = [17 + 5, b'h', b'e', b'l', b'l', b'o', 0x11, 0x00, 0x00];
    let mut out = [0u8; 5];
    assert_eq!(lzo::decompress1x(&input, &mut out), Some(5));
    assert_eq!(&out, b"hello");
}

#[test]
fn lzo_m2_match() {
    // "abcd" literals then an M2 match: len 3, distance 4 => "abcdabc".
    // M2 byte: ((len-1)<<5) | ((dist-1)&7)<<2, next byte (dist-1)>>3.
    let input = [17 + 4, b'a', b'b', b'c', b'd', (2 << 5) | (3 << 2), 0, 0x11, 0, 0];
    let mut out = [0u8; 7];
    assert_eq!(lzo::decompress1x(&input, &mut out), Some(7));
    assert_eq!(&out, b"abcdabc");
}

#[test]
fn lzo_rejects_bad_input() {
    let mut out = [0u8; 16];
    assert_eq!(lzo::decompress1x(&[17 + 5, b'h', b'e'], &mut out), None);
    assert_eq!(lzo::decompress1x(&[17 + 1, b'a', (2 << 5) | (7 << 2), 0xff, 0x11, 0, 0], &mut out), None);
    let mut small = [0u8; 3];
    assert_eq!(lzo::decompress1x(&[17 + 5, b'h', b'e', b'l', b'l', b'o', 0x11, 0, 0], &mut small), None);
}

#[test]
fn lzo_never_panics_on_garbage() {
    // Deterministic pseudo-random inputs; every one must return, not panic.
    let mut x: u32 = 0x1234_5678;
    let mut out = [0u8; 256];
    for len in 0..2000usize {
        let input: Vec<u8> = (0..len % 97)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let _ = lzo::decompress1x(&input, &mut out);
    }
}

// ---------------------------------------------------------------- rfa

#[test]
fn rfa_synthetic_roundtrip() {
    // Build an archive with one compressed file "Objects/Test.con" = "hello".
    let mut f = Vec::new();
    put32(&mut f, 0); // directory offset, patched below
    put32(&mut f, 1); // compressed
    let data_offset = f.len() as u32;
    let lzo_data = [17 + 5, b'h', b'e', b'l', b'l', b'o', 0x11, 0, 0];
    put32(&mut f, 1); // one segment
    put32(&mut f, lzo_data.len() as u32); // compressed size
    put32(&mut f, 5); // uncompressed size
    put32(&mut f, 0); // offset after the segment table
    f.extend_from_slice(&lzo_data);
    let stored = f.len() as u32 - data_offset;
    let dir = f.len() as u32;
    f[0..4].copy_from_slice(&dir.to_le_bytes());
    put32(&mut f, 1);
    let name = b"Objects/Test.con";
    put32(&mut f, name.len() as u32);
    f.extend_from_slice(name);
    for v in [stored, 5, data_offset, 0, 0, 0x028a_0220, 0] {
        put32(&mut f, v); // entry fields, then the trailer
    }

    let tmp = std::env::temp_dir().join(format!("respawn_test_{}.rfa", std::process::id()));
    std::fs::write(&tmp, &f).unwrap();
    let mut vfs = Vfs::new();
    assert!(vfs.mount_archive(&tmp, ""));
    assert!(vfs.exists("OBJECTS\\test.CON"));
    assert_eq!(vfs.read_text("objects/test.con").as_deref(), Some("hello"));
    std::fs::remove_file(&tmp).unwrap();
}

#[test]
fn rfa_rejects_truncated_archives() {
    for f in [vec![], vec![1, 2, 3], vec![0xff, 0xff, 0xff, 0x7f, 1, 0, 0, 0], vec![8, 0, 0, 0, 1, 0, 0, 0, 5, 0, 0, 0]] {
        let tmp = std::env::temp_dir().join(format!("respawn_bad_{}_{}.rfa", std::process::id(), f.len()));
        std::fs::write(&tmp, &f).unwrap();
        assert!(RfaArchive::open(&tmp).is_none());
        std::fs::remove_file(&tmp).unwrap();
    }
}

#[test]
fn rfa_retail_objects() {
    // Runs only when a retail archive is present.
    let Some(p) = gamedata("objects.rfa") else { return };
    let a = RfaArchive::open(&p).expect("open objects.rfa");
    let bad = a.list().iter().filter(|f| a.read(f).is_none()).count();
    assert_eq!(bad, 0);
    assert!(a.exists("objects/vehicles/land/willy/objects.con"));
}

#[test]
fn vfs_mount_priority_and_prefix() {
    let mut vfs = Vfs::new();
    vfs.mount(Box::new(MemoryMount::with(&[("a.con", b"mod")])), "");
    vfs.mount(Box::new(MemoryMount::with(&[("a.con", b"base"), ("b.con", b"b")])), "");
    vfs.mount(Box::new(MemoryMount::with(&[("x/y.con", b"p")])), "Objects");
    assert_eq!(vfs.read_text("A.CON").as_deref(), Some("mod")); // earlier mount wins
    assert_eq!(vfs.read_text("b.con").as_deref(), Some("b"));
    assert_eq!(vfs.read_text("objects\\X\\y.con").as_deref(), Some("p"));
    assert!(!vfs.exists("objectsx/y.con"));
    assert_eq!(vfs.list(), vec!["a.con", "b.con", "objects/x/y.con"]);
}

// ---------------------------------------------------------------- script

fn interpreter(files: &[(&str, &[u8])]) -> ConInterpreter {
    let mut vfs = Vfs::new();
    vfs.mount(Box::new(MemoryMount::with(files)), "");
    ConInterpreter::new(Rc::new(RefCell::new(vfs)))
}

fn args(a: &[&str]) -> Args {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn tokenize_quotes() {
    let t = tokenize("game.setName \"Wake Island\"  2\t3\r");
    assert_eq!(t, args(&["game.setName", "Wake Island", "2", "3"]));
}

#[test]
fn con_conditionals_and_comments() {
    let mut con = interpreter(&[]);
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let s = seen.clone();
    con.register_command("test.hit", move |a, _| s.borrow_mut().push(a[0].clone()));
    con.run_string(
        "rem test.hit no\n\
         beginRem\n test.hit no\nendRem\n\
         if v_arg1 == Server\n test.hit server\n\
         elseIf v_arg1 == Client\n test.hit client\n\
           if v_arg2 > 10\n   test.hit big\n  else\n   test.hit small\n  endIf\n\
         else\n test.hit other\nendIf\n\
         const C_X = 42\n\
         test.hit C_X\n",
        "<t>",
        &args(&["client", "12"]),
    );
    assert_eq!(*seen.borrow(), args(&["client", "big", "42"]));
    assert_eq!(con.error_count(), 0);
}

#[test]
fn con_unbalanced_blocks_are_errors() {
    let mut con = interpreter(&[]);
    con.run_string("endIf\nelse\nif 1\n", "<t>", &[]);
    assert_eq!(con.error_count(), 3);
}

#[test]
fn con_run_include_relative_with_args() {
    let mut con = interpreter(&[
        ("objects/soldiers/us/objects.con", b"include ../Common/Data.inc us 3\n"),
        ("objects/soldiers/common/data.inc", b"var v_n = v_arg2\ntest.got v_arg1 v_n\n"),
    ]);
    let got = Rc::new(RefCell::new(Args::new()));
    let g = got.clone();
    con.register_command("test.got", move |a, _| *g.borrow_mut() = a.to_vec());
    assert!(con.run_file("Objects/Soldiers/US/Objects.con", &[]));
    assert_eq!(*got.borrow(), args(&["us", "3"]));
    assert_eq!(con.error_count(), 0);
}

#[test]
fn con_run_without_extension_and_recursion_limit() {
    let mut con = interpreter(&[
        ("init.con", b"run Init/Terrain\n"),
        ("init/terrain.con", b"test.hit\n"),
        ("loop.con", b"run loop\n"),
    ]);
    let hits = Rc::new(RefCell::new(0));
    let h = hits.clone();
    con.register_command("test.hit", move |_, _| *h.borrow_mut() += 1);
    con.run_file("init.con", &[]);
    assert_eq!(*hits.borrow(), 1);
    assert_eq!(con.error_count(), 0);
    con.run_file("loop.con", &[]);
    assert_eq!(con.error_count(), 1);
}

#[test]
fn template_registry() {
    let mut con = interpreter(&[]);
    let objects = TemplateRegistry::bound("ObjectTemplate", &mut con);
    let ai = TemplateRegistry::bound("AiTemplate", &mut con);
    con.run_string(
        "ObjectTemplate.create Bundle house_m1\n\
         objectTemplate.geometry house_m1\n\
         ObjectTemplate.addTemplate door\n\
         ObjectTemplate.setPosition 1/2/3\n\
         AiTemplate.create HouseAi\n\
         AiTemplate.degeneration 0.5\n\
         ObjectTemplate.activeSafe Bundle HOUSE_M1\n\
         ObjectTemplate.geometry house_m2\n",
        "<string>",
        &[],
    );
    let objects = objects.borrow();
    let t = objects.get("house_m1").expect("house_m1");
    assert_eq!(t.kind, "Bundle");
    assert_eq!(t.children, vec!["door"]);
    assert_eq!(t.find("geometry").unwrap().args[0], "house_m2");
    assert!(ai.borrow().get("houseai").unwrap().kind.is_empty());
    assert!(con.unhandled_commands().is_empty());
}
