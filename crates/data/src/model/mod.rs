//! Models: the BF1942 StandardMesh (`.sm`) format and exporters.

pub mod baf;
pub mod export;
pub mod skin;
pub mod sm;
pub mod tm;

pub use export::{to_glb, to_obj, ExportOptions};
pub use sm::{CollisionFace, CollisionVertex, SmCollision, SmLod, SmMaterial, SmPrimitive, SmVertex, StandardMesh};
