//! Helpers shared by the integration tests.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use respawn::Mount;

/// A tiny in-memory mount for script tests.
#[derive(Default)]
pub struct MemoryMount {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl MemoryMount {
    pub fn with(files: &[(&str, &[u8])]) -> MemoryMount {
        MemoryMount { files: files.iter().map(|(k, v)| (k.to_string(), v.to_vec())).collect() }
    }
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

/// Retail game data (never committed; see README): `$RESPAWN_GAMEDATA`, or `gamedata/`.
pub fn gamedata(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("RESPAWN_GAMEDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../gamedata"));
    let p = dir.join(name);
    if p.exists() {
        Some(p)
    } else {
        println!("  (skipped: {} not present)", p.display());
        None
    }
}

pub fn put32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}
