//! Virtual file system mirroring Refractor's `fileManager`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::archive::{RfaArchive, ZipArchive};
use crate::{latin1_decode, log_debug, log_warn, path};

/// A source of files: a real directory or an archive.
/// Paths passed in are already normalized and relative to the mount.
pub trait Mount {
    fn exists(&self, path: &str) -> bool;
    fn read(&self, path: &str) -> Option<Vec<u8>>;
    fn list(&self) -> Vec<String>;
    fn describe(&self) -> String;
}

/// A directory on disk, indexed case-insensitively so Windows-authored paths
/// resolve on any OS.
pub struct DirectoryMount {
    root: PathBuf,
    index: BTreeMap<String, PathBuf>,
}

impl DirectoryMount {
    pub fn new(root: &Path) -> DirectoryMount {
        let mut index = BTreeMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                let p = entry.path();
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_dir() {
                    stack.push(p);
                } else if ft.is_file() {
                    if let Ok(rel) = p.strip_prefix(root) {
                        let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                        index.insert(path::normalize(&rel.join("/")), p);
                    }
                }
            }
        }
        DirectoryMount { root: root.to_path_buf(), index }
    }
}

impl Mount for DirectoryMount {
    fn exists(&self, p: &str) -> bool {
        self.index.contains_key(p)
    }
    fn read(&self, p: &str) -> Option<Vec<u8>> {
        std::fs::read(self.index.get(p)?).ok()
    }
    fn list(&self) -> Vec<String> {
        self.index.keys().cloned().collect()
    }
    fn describe(&self) -> String {
        format!("dir:{}", self.root.display())
    }
}

/// Mounts are attached at a virtual prefix (e.g. "objects"), matching
/// `fileManager.mountArchive <archive> <virtualPath>`. Earlier mounts take
/// precedence, which is how mods override base game content.
#[derive(Default)]
pub struct Vfs {
    mounts: Vec<(String, Box<dyn Mount>)>,
}

impl Vfs {
    pub fn new() -> Vfs {
        Vfs::default()
    }

    pub fn mount(&mut self, m: Box<dyn Mount>, virtual_prefix: &str) {
        log_debug!("vfs: mount {} at '{virtual_prefix}'", m.describe());
        self.mounts.push((path::normalize(virtual_prefix), m));
    }

    pub fn mount_archive(&mut self, archive: &Path, virtual_prefix: &str) -> bool {
        let is_rfa = archive.extension().is_some_and(|e| e.eq_ignore_ascii_case("rfa"));
        let m: Option<Box<dyn Mount>> = if is_rfa {
            RfaArchive::open(archive).map(|a| Box::new(a) as Box<dyn Mount>)
        } else {
            ZipArchive::open(archive).map(|a| Box::new(a) as Box<dyn Mount>)
        };
        match m {
            Some(m) => {
                self.mount(m, virtual_prefix);
                true
            }
            None => {
                log_warn!("vfs: cannot open archive {}", archive.display());
                false
            }
        }
    }

    pub fn mount_directory(&mut self, dir: &Path, virtual_prefix: &str) -> bool {
        if !dir.is_dir() {
            log_warn!("vfs: not a directory {}", dir.display());
            return false;
        }
        self.mount(Box::new(DirectoryMount::new(dir)), virtual_prefix);
        true
    }

    /// The first mount holding `normalized`, and the path relative to it.
    fn resolve<'a>(&'a self, n: &'a str) -> Option<(&'a dyn Mount, &'a str)> {
        for (prefix, m) in &self.mounts {
            let rel = if prefix.is_empty() {
                n
            } else if n.len() > prefix.len() && n.starts_with(prefix.as_str()) && n.as_bytes()[prefix.len()] == b'/' {
                &n[prefix.len() + 1..]
            } else {
                continue;
            };
            if m.exists(rel) {
                return Some((m.as_ref(), rel));
            }
        }
        None
    }

    pub fn exists(&self, p: &str) -> bool {
        self.resolve(&path::normalize(p)).is_some()
    }

    pub fn read(&self, p: &str) -> Option<Vec<u8>> {
        let n = path::normalize(p);
        let (m, rel) = self.resolve(&n)?;
        m.read(rel)
    }

    /// File contents as text (Latin-1, lossless).
    pub fn read_text(&self, p: &str) -> Option<String> {
        self.read(p).map(|b| latin1_decode(&b))
    }

    /// Every file in every mount, with its virtual prefix, sorted and unique.
    pub fn list(&self) -> Vec<String> {
        let mut out = BTreeSet::new();
        for (prefix, m) in &self.mounts {
            for f in m.list() {
                out.insert(if prefix.is_empty() { f } else { format!("{prefix}/{f}") });
            }
        }
        out.into_iter().collect()
    }

    pub fn mount_count(&self) -> usize {
        self.mounts.len()
    }
}
