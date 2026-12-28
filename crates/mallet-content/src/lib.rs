//! Reads Source engine game content the way the engine and Hammer find it.
//!
//! [`GameFs`] mounts the search paths listed in a game's `gameinfo.txt`: loose folders and
//! VPK archives, in priority order. [`Materials`] resolves material names to the texture
//! Hammer shows for them and decodes it from VTF, [`load_model`] reads prop models, [`load_collision`] their
//! collision models and [`GameData`] reads the entity classes of FGD files.

mod error;
pub mod fgd;
pub mod filesystem;
mod four_way;
pub mod material;
pub mod model;
mod motion;
mod particle;
pub mod physics;
mod plain;
pub mod pose;
mod ray_tree;
mod sheet;
pub mod sound;
pub mod steam;
pub mod vpk;
pub mod vtf;
mod vtx_layout;
mod water;

pub use error::ContentError;
pub use fgd::{default_fgd, fgd_folders, Choice, ClassKind, EntityClass, GameData, Port, Property};
pub use filesystem::{mounted_games, GameFile, GameFs, Source, SourceKind};
pub use four_way::FourWayMix;
pub use material::{
    cloud_turns, parallel_map, AlphaMode, Detail, DetailBlend, EmissiveBlend, EmissiveMaps, GlowFresnel, GlowMask, GlowPictures, Gloss, GlossMaps, Material, MaterialDetails, MaterialInfo, MaterialLoader, Materials,
    Phong, Reflection, ReflectionMask, Rim, SpriteLook, SpriteOrientation, Surface, Texture, TextureTransform,
};
pub use motion::{Motion, Moved};
pub use model::{
    load_model, load_model_variant, prop_traits, BodyGroup, Model, ModelDetails, ModelMesh, ModelVariant, ModelVertex,
    PropData, PropTraits, PROP_CLASSES,
};
pub use physics::{load_collision, parse_collision, CollisionModel, CollisionSolid};
pub use particle::{ParticleBlend, ParticleMaterial, ParticleMaps, ParticleShader};
pub use plain::plain_io_error;
pub use ray_tree::RayCache;
pub use sheet::{Sequence, Sheet, SheetFrame, SheetMoment};
pub use water::{CheapWater, Water};
pub use sound::{decode_sound, load_sound, SoundData};
