//! Source engine particle systems: reads the PCF files they are kept in and runs them.
//!
//! [`read_pcf`] gives the systems of a file as [`Definition`]s. A [`Program`] is one made
//! ready to run, and a [`System`] plays it.

mod definition;
pub mod dmx;
mod random;
pub mod sim;

pub use definition::{read_pcf, Child, Definition, Function, FunctionKind, Settings};
pub use dmx::{DmxError, Value};
#[cfg(feature = "reference")]
pub use random::use_tables;
pub use sim::{Axes, ControlPoint, Particle, Program, Renderer, System, World, CONTROL_POINTS};
