//! respawn-con: run Refractor .con scripts against real game data and report
//! what the engine understood. Primary compatibility-tracking tool.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use respawn::script::{Args, ConInterpreter, TemplateRegistry, TEMPLATE_NAMESPACES};
use respawn::{log, log_info, log_warn, path, Vfs};

fn usage() {
    println!(
        "usage: respawn-con [options] [script.con] [args...]
  --mount <archive>   mount a .rfa/.zip archive at the VFS root (repeatable)
  --scan <dir>        run every .con file under a VFS directory (e.g. objects),
                      the way BF1942 loads its object folders
  --root <dir>        game/mod directory (mounted at VFS root, default '.')
  --archives <file>   run an archive list (e.g. ServerArchives.con) first;
                      fileManager.mountArchive paths resolve against --root
  --dump <template>   print a template's properties
  --verbose           debug logging"
    );
}

fn main() -> ExitCode {
    let mut root = PathBuf::from(".");
    let (mut archives, mut dump, mut script, mut scan) = (String::new(), String::new(), String::new(), String::new());
    let mut mounts: Vec<String> = Vec::new();
    let mut args = Args::new();

    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut next = || match it.next() {
            Some(v) => v,
            None => {
                usage();
                std::process::exit(2);
            }
        };
        match a.as_str() {
            "--root" => root = PathBuf::from(next()),
            "--archives" => archives = next(),
            "--dump" => dump = next(),
            "--mount" => mounts.push(next()),
            "--scan" => scan = next(),
            "--verbose" => log::set_level(log::Level::Debug),
            "-h" | "--help" => {
                usage();
                return ExitCode::SUCCESS;
            }
            _ if script.is_empty() => script = a,
            _ => args.push(a),
        }
    }
    if script.is_empty() && scan.is_empty() {
        usage();
        return ExitCode::from(2);
    }

    let vfs = Rc::new(RefCell::new(Vfs::new()));
    let mut con = ConInterpreter::new(vfs.clone());
    let registries: Vec<Rc<RefCell<TemplateRegistry>>> =
        TEMPLATE_NAMESPACES.iter().map(|ns| TemplateRegistry::bound(ns, &mut con)).collect();

    {
        let (vfs, root) = (vfs.clone(), root.clone());
        con.register_command("filemanager.mountarchive", move |a, s| {
            if let Some(archive) = a.first() {
                let prefix = a.get(1).map_or("", String::as_str);
                if !vfs.borrow_mut().mount_archive(&root.join(archive), prefix) {
                    log_warn!("{}:{}: mount failed", s.file, s.line);
                }
            }
        });
    }

    // Archive lists are read from disk directly; they bootstrap the VFS.
    if !archives.is_empty() {
        let list = Path::new(&archives);
        let dir = match list.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let bootstrap = Rc::new(RefCell::new(Vfs::new()));
        bootstrap.borrow_mut().mount_directory(&dir, "");
        let mut boot = ConInterpreter::new(bootstrap);
        {
            let (vfs, root) = (vfs.clone(), root.clone());
            boot.register_command("filemanager.mountarchive", move |a, _| {
                if let Some(archive) = a.first() {
                    vfs.borrow_mut().mount_archive(&root.join(archive), a.get(1).map_or("", String::as_str));
                }
            });
        }
        let name = list.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        boot.run_file(&name, &[]);
    }
    for m in &mounts {
        vfs.borrow_mut().mount_archive(Path::new(m), "");
    }
    vfs.borrow_mut().mount_directory(&root, "");
    log_info!("vfs: {} mount(s)", vfs.borrow().mount_count());

    if !scan.is_empty() {
        let prefix = format!("{}/", path::normalize(&scan));
        let files: Vec<String> =
            vfs.borrow().list().into_iter().filter(|f| f.starts_with(&prefix) && f.ends_with(".con")).collect();
        for f in &files {
            con.run_file(f, &[]);
        }
        log_info!("scan: ran {} script(s) under {scan}", files.len());
    }
    if !script.is_empty() && !con.run_file(&script, &args) {
        return ExitCode::from(1);
    }

    for reg in &registries {
        let reg = reg.borrow();
        if reg.all().is_empty() {
            continue;
        }
        let mut by_type: BTreeMap<&str, usize> = BTreeMap::new();
        for t in reg.all().values() {
            *by_type.entry(t.kind.as_str()).or_insert(0) += 1;
        }
        println!("\n{}: {} templates", reg.name(), reg.all().len());
        for (kind, n) in by_type {
            println!("  {kind:<32} {n}");
        }
    }

    let mut unhandled: Vec<(&String, &usize)> = con.unhandled_commands().iter().collect();
    unhandled.sort_by(|a, b| b.1.cmp(a.1));
    println!("\n{} unhandled command kinds, {} script errors", unhandled.len(), con.error_count());
    for (name, n) in unhandled.iter().take(20) {
        println!("  {name:<40} {n}");
    }

    if !dump.is_empty() {
        let objects = registries[0].borrow();
        let Some(t) = objects.get(&dump) else {
            println!("\nno template '{dump}'");
            return ExitCode::from(1);
        };
        println!("\n{} ({})", t.name, t.kind);
        for p in &t.properties {
            let mut line = format!("  {}", p.name);
            for v in &p.args {
                line.push(' ');
                line.push_str(v);
            }
            println!("{line}");
        }
    }
    ExitCode::SUCCESS
}
