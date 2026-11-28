//! Engine-independent level loading for Battlefield 1942 content.
//!
//! Turns an installed game (or a folder of archives) into renderer-ready data:
//! terrain, a flat list of mesh instances with world transforms, materials
//! parsed from `.rs` shader files, and the level's rendering settings. Nothing
//! here depends on a graphics API; `respawn-render` consumes it.
//!
//! Coordinates: Refractor is left-handed (x east, y up, z north). Everything
//! this crate returns is converted to a right-handed y-up frame by negating z
//! (see [`coords`]); mesh data must get the same treatment and a reversed
//! triangle winding.

pub mod coords;
pub mod effects;
pub mod install;
pub mod level;
pub mod material;

pub use install::{Install, MountReport};
pub use level::{LevelSettings, LoadOptions, LoadStats, LoadedLevel, MeshInstance, SkinRef};
pub use material::{RsFile, Subshader};
