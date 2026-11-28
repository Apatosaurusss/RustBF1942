//! Engine-independent simulation, written from docs/spec/simulation-and-movement.md.
//!
//! - [`clock::TickClock`]: the fixed 30 Hz tick with the retail catch-up rule.
//! - [`collision::CollisionWorld`]: terrain heightfield plus static-object collision
//!   triangles, in right-handed world coordinates (see `respawn_level::coords`).
//! - [`soldier::Soldier`]: soldier movement (stances, speeds, jump, gravity, ground).
//! - [`vehicle::Vehicle`]: cars and tanks (engine, gears, wheels, tracks).
//!
//! Nothing here depends on a renderer; the launcher drives it from Bevy.

pub mod clock;
pub mod collision;
pub mod damage;
pub mod health;
pub mod materials;
pub mod projectile;
pub mod soldier;
pub mod vehicle;
pub mod weapons;

/// Retail simulation rate: 30 ticks per second.
pub const TICK_HZ: u32 = 30;
/// Length of one tick in seconds.
pub const DT: f32 = 1.0 / TICK_HZ as f32;
/// World gravity (m/s², downward). BF1942 uses 14.73, not 9.81.
pub const GRAVITY: f32 = 14.73;
