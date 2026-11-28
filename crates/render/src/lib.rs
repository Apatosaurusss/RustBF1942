//! Bevy renderer for Battlefield 1942 levels.
//!
//! [`prepare::prepare`] converts a [`respawn_level::LoadedLevel`] into Bevy
//! meshes, mip-mapped textures and material descriptions on the CPU, in
//! parallel, before the app starts. [`LevelPlugin`] then spawns it: terrain
//! tiles, static objects and parked vehicles, sky dome, water, sun and fog.

pub mod effects;
pub mod prepare;
mod scene;
pub mod shade;
pub mod skinned;
pub mod terrain;

pub use effects::{prepare_effects, EffectRequest, EffectRequests, EffectStats, EffectSystems, EffectsPlugin, PreparedEffects};
pub use prepare::{prepare, MaterialDesc, PrepareStats, Prepared};
pub use scene::{sky_far, HeldWeapon, LevelPlugin, Placement, SkyDome, HELD_WEAPON_PREFIX};
pub use shade::{ShadowMask, ShadowTinted};
pub use terrain::{VertexLighting, VertexLitMaterial};
