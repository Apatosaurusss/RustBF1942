//! respawn-archive: list, verify or extract .rfa (BF1942/BFV) and .zip (BF2) archives.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use respawn::archive::{RfaArchive, ZipArchive};
use respawn::Mount;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    if argv.len() < 3 {
        println!("usage: respawn-archive <list|verify|extract> <archive> [outdir]");
        return ExitCode::from(2);
    }
    let cmd = argv[1].as_str();
    let file = Path::new(&argv[2]);
    let is_zip = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    let a: Option<Box<dyn Mount>> = if is_zip {
        ZipArchive::open(file).map(|a| Box::new(a) as Box<dyn Mount>)
    } else {
        RfaArchive::open(file).map(|a| Box::new(a) as Box<dyn Mount>)
    };
    let Some(a) = a else {
        eprintln!("cannot open {}", file.display());
        return ExitCode::from(1);
    };

    let files = a.list();
    if cmd == "list" {
        // Stop quietly when the reader goes away (e.g. `| head`).
        let mut out = std::io::stdout().lock();
        for f in &files {
            if writeln!(out, "{f}").is_err() {
                break;
            }
        }
        return ExitCode::SUCCESS;
    }
    let out_dir = PathBuf::from(argv.get(3).map_or(".", String::as_str));
    let (mut bad, mut total) = (0usize, 0usize);
    for f in &files {
        let Some(data) = a.read(f) else {
            bad += 1;
            eprintln!("FAIL {f}");
            continue;
        };
        total += data.len();
        if cmd == "extract" {
            // Entry names are normalized (no "..", no root), so they stay inside out_dir.
            let out = out_dir.join(f);
            if let Some(parent) = out.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = std::fs::write(&out, &data) {
                bad += 1;
                eprintln!("FAIL {f}: {e}");
            }
        }
    }
    println!("{} files, {total} bytes, {bad} failed", files.len());
    if bad > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
