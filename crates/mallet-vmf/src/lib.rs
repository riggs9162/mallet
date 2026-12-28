//! Typed, lossless model of Hammer's VMF map format, plus brush geometry helpers.
//!
//! [`Vmf`] keeps every block it does not understand verbatim, so loading and saving a
//! map changes nothing except number formatting that parses back to the same value.

pub mod breakable;
pub mod build;
pub mod carve;
pub mod clip;
pub mod cordon;
pub mod displacement;
pub mod edit;
pub mod geometry;
pub mod hollow;
pub mod hull;
mod index;
pub mod instance;
pub mod io;
pub mod light;
pub mod lightmap;
pub mod merge;
mod model;
pub mod overlay;
pub mod primitive;
pub mod push;
pub mod scalable;
pub mod sides;
pub mod particles;
pub mod smoke;
pub mod sound;
pub mod sound_lua;
pub mod texture;
pub mod transform;
pub mod vertex;
mod view;
pub mod visgroup;

pub use mallet_kv as kv;
pub use model::*;
pub use view::{SavedCamera, NO_VIEW_TYPE};
