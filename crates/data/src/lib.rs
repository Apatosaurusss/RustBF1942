//! Battlefield Respawn: a free, data-compatible recreation of the Refractor
//! engines. Contains no EA/DICE code or assets; it reads the original game's
//! data formats, which you supply from your own copy of the game.

pub mod log;

pub mod archive;
pub mod image;
pub mod model;
pub mod path;
pub mod script;
pub mod shadowbits;
pub mod vfs;
pub mod world;

pub use vfs::{Mount, Vfs};

/// Decode bytes as Latin-1. Refractor data is 8-bit text (mostly ASCII, with
/// some Latin-1 in names and comments); mapping each byte to the char of the
/// same code point is lossless, and [`latin1_encode`] gives the bytes back.
pub fn latin1_decode(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// Inverse of [`latin1_decode`]. Chars above U+00FF (which never come from
/// game data) are written as `?`.
pub fn latin1_encode(s: &str) -> Vec<u8> {
    s.chars().map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }).collect()
}
