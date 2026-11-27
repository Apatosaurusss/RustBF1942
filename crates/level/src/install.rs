//! Finding the game and mounting its archives the way the game does.
//!
//! A retail install has `Mods/<mod>/Archives/**.rfa`. Every archive mounts at
//! the VFS root (entry names already carry their full path, e.g.
//! `bf1942/levels/berlin/init.con`). Patch archives `Name_NNN.rfa` take priority
//! over `Name.rfa`, higher numbers first. Mods stack like `game.addModPath`: a
//! mod listed first overrides the ones after it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use respawn::archive::RfaArchive;
use respawn::{log_info, log_warn, Mount, Vfs};

/// Where game data comes from.
#[derive(Clone, Debug)]
pub enum Install {
    /// A retail install (the folder holding `BF1942.exe` and `Mods/`).
    Game { root: PathBuf },
    /// A plain folder of `.rfa` archives, like this repository's `gamedata/`.
    Folder { dir: PathBuf },
}

#[derive(Debug, Default)]
pub struct MountReport {
    pub archives: Vec<PathBuf>,
    pub skipped_levels: usize,
    pub failed: Vec<PathBuf>,
}

impl Install {
    /// Find game data, in this order: `explicit`, `$RESPAWN_GAME`, `RESPAWN_GAME=`
    /// in a `.env` file in the working directory, the Windows registry, the
    /// usual install folders, then `./gamedata`.
    pub fn discover(explicit: Option<&Path>) -> Result<Install, String> {
        let mut tried: Vec<String> = Vec::new();
        let mut candidates: Vec<(String, PathBuf)> = Vec::new();
        if let Some(p) = explicit {
            candidates.push(("--game".into(), p.to_path_buf()));
        }
        if let Some(p) = std::env::var_os("RESPAWN_GAME") {
            candidates.push(("$RESPAWN_GAME".into(), PathBuf::from(p)));
        }
        if let Some(p) = dotenv_value(Path::new(".env"), "RESPAWN_GAME") {
            candidates.push((".env".into(), PathBuf::from(p)));
        }
        if let Some(p) = registry_game_dir() {
            candidates.push(("registry".into(), p));
        }
        for p in [
            r"C:\Program Files (x86)\EA Games\Battlefield 1942",
            r"C:\Program Files\EA Games\Battlefield 1942",
            r"C:\Program Files (x86)\Origin Games\Battlefield 1942",
            r"C:\Program Files\Origin Games\Battlefield 1942",
        ] {
            candidates.push(("default path".into(), PathBuf::from(p)));
        }
        candidates.push(("./gamedata".into(), PathBuf::from("gamedata")));

        // An explicit choice that doesn't work is an error, not a reason to pick something else.
        for (i, (source, p)) in candidates.iter().enumerate() {
            if let Some(install) = Install::at(p) {
                log_info!("game data: {} (from {source})", p.display());
                return Ok(install);
            }
            if i == 0 && explicit.is_some() {
                return Err(format!("{} is neither a BF1942 install nor a folder of .rfa archives", p.display()));
            }
            tried.push(format!("  {source}: {}", p.display()));
        }
        Err(format!(
            "no Battlefield 1942 data found. Pass --game <dir>, or set RESPAWN_GAME (environment or .env).\ntried:\n{}",
            tried.join("\n")
        ))
    }

    /// `p` as an install: a game folder (has `Mods/`) or a folder holding `.rfa` files.
    pub fn at(p: &Path) -> Option<Install> {
        if p.join("Mods").is_dir() {
            return Some(Install::Game { root: p.to_path_buf() });
        }
        if p.is_dir() && !find_archives(p).is_empty() {
            return Some(Install::Folder { dir: p.to_path_buf() });
        }
        None
    }

    pub fn path(&self) -> &Path {
        match self {
            Install::Game { root } => root,
            Install::Folder { dir } => dir,
        }
    }

    /// The mod path stack for `m`, read from `Mods/<m>/init.con` the way the game
    /// does (`game.addModPath Mods/XPack2/` then `Mods/BF1942/`): highest priority first.
    /// Falls back to `[m]` when there is no init.con or no addModPath.
    pub fn mod_paths(&self, m: &str) -> Vec<String> {
        let Install::Game { root } = self else { return vec![m.to_string()] };
        let Some(dir) = find_ci(&root.join("Mods"), m) else { return vec![m.to_string()] };
        let Some(init) = find_ci(&dir, "init.con").and_then(|p| std::fs::read(p).ok()) else {
            return vec![m.to_string()];
        };
        let mut out: Vec<String> = Vec::new();
        for line in respawn::latin1_decode(&init).lines() {
            let t = respawn::script::tokenize(line);
            if t.len() >= 2 && t[0].eq_ignore_ascii_case("game.addmodpath") {
                let name = t[1].trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
                if !name.is_empty() && !out.contains(&name) {
                    out.push(name);
                }
            }
        }
        if out.is_empty() {
            out.push(m.to_ascii_lowercase());
        }
        out
    }

    /// The archive folders for `mods`, in priority order.
    fn archive_dirs(&self, mods: &[String]) -> Vec<PathBuf> {
        match self {
            Install::Folder { dir } => vec![dir.clone()],
            Install::Game { root } => mods.iter().filter_map(|m| find_ci(&root.join("Mods"), m)).map(|m| m.join("Archives")).collect(),
        }
    }

    /// Mount every archive of `mods` into `vfs`. Level archives are skipped
    /// unless they hold `level` (so a session only pays for the level it loads).
    pub fn mount(&self, vfs: &mut Vfs, mods: &[String], level: Option<&str>) -> MountReport {
        let mut report = MountReport::default();
        let wanted = level.map(|l| format!("bf1942/levels/{}/", l.to_ascii_lowercase()));
        for dir in self.archive_dirs(mods) {
            if !dir.is_dir() {
                log_warn!("mount: {} is not a folder", dir.display());
                continue;
            }
            for file in patch_order(find_archives(&dir)) {
                let Some(archive) = RfaArchive::open(&file) else {
                    report.failed.push(file);
                    continue;
                };
                let is_level = archive.entries().keys().next().is_some_and(|k| k.starts_with("bf1942/levels/"));
                if is_level && !wanted.as_ref().is_some_and(|w| archive.entries().keys().any(|k| k.starts_with(w.as_str()))) {
                    report.skipped_levels += 1;
                    continue;
                }
                vfs.mount(Box::new(archive), "");
                report.archives.push(file);
            }
        }
        report
    }

    /// Level names available in `mods` (lower-case, sorted).
    pub fn levels(&self, mods: &[String]) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        for dir in self.archive_dirs(mods) {
            for file in find_archives(&dir) {
                let Some(a) = RfaArchive::open(&file) else { continue };
                for k in a.list() {
                    if let Some(rest) = k.strip_prefix("bf1942/levels/") {
                        if let Some((name, "init.con")) = rest.split_once('/') {
                            out.insert(name.to_string());
                        }
                    }
                }
            }
        }
        out.into_iter().collect()
    }
}

/// `.rfa` files under `dir`, recursively, sorted.
pub fn find_archives(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("rfa")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Split `Name_003` into ("name", Some(3)); `Name` into ("name", None).
pub fn patch_key(file: &Path) -> (String, Option<u32>) {
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if let Some((base, n)) = stem.rsplit_once('_') {
        if n.len() == 3 && n.bytes().all(|b| b.is_ascii_digit()) {
            return (base.to_string(), n.parse().ok());
        }
    }
    (stem, None)
}

/// Order archives so that, within each base name, patches come first (highest
/// number first) and the base archive last. The VFS gives earlier mounts priority.
pub fn patch_order(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut groups: BTreeMap<String, Vec<(Option<u32>, PathBuf)>> = BTreeMap::new();
    for f in files {
        let (base, n) = patch_key(&f);
        groups.entry(base).or_default().push((n, f));
    }
    let mut out = Vec::new();
    for (_, mut g) in groups {
        // Some(n) sorts after None, so reverse puts the highest patch first and the base last.
        g.sort_by(|a, b| b.0.cmp(&a.0));
        out.extend(g.into_iter().map(|(_, f)| f));
    }
    out
}

/// A child of `dir` matching `name` case-insensitively.
fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
}

fn dotenv_value(file: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines().find_map(|l| {
        let (k, v) = l.trim().split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
    })
}

/// `GAMEDIR` from the retail installer's registry key (Windows only).
fn registry_game_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    for key in [r"HKLM\SOFTWARE\WOW6432Node\EA GAMES\Battlefield 1942", r"HKLM\SOFTWARE\EA GAMES\Battlefield 1942"] {
        let out = std::process::Command::new("reg").args(["query", key, "/v", "GAMEDIR"]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(line) = text.lines().find(|l| l.contains("GAMEDIR")) {
            if let Some((_, value)) = line.split_once("REG_SZ") {
                return Some(PathBuf::from(value.trim()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_mount_before_their_base() {
        let files = ["a/Berlin.rfa", "a/Berlin_000.rfa", "a/Objects.rfa", "a/berlin_003.rfa", "a/texture_001.rfa", "a/Texture.rfa"]
            .map(PathBuf::from)
            .to_vec();
        let order: Vec<String> = patch_order(files).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(order, ["berlin_003.rfa", "Berlin_000.rfa", "Berlin.rfa", "Objects.rfa", "texture_001.rfa", "Texture.rfa"]);
    }

    #[test]
    fn patch_key_only_takes_three_digit_suffixes() {
        assert_eq!(patch_key(Path::new("x/Iwo_Jima_003.rfa")), ("iwo_jima".into(), Some(3)));
        assert_eq!(patch_key(Path::new("x/Iwo_Jima.rfa")), ("iwo_jima".into(), None));
        assert_eq!(patch_key(Path::new("x/El_Alamein.rfa")), ("el_alamein".into(), None));
    }
}
