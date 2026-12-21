//! RISE physics core.
//!
//! Pure computation: no file I/O, no printing, no global state. Every public
//! function takes SI units (Pa, m, kg, s, K) and returns SI units.
//!
//! Modules `constants`, `flow`, `geometry`, `thrust`, `transient` and
//! `simulation` are ports of RISE 1.x (Python); the others are new in 2.x.
//!
//! Each ported module follows its RISE 1.x (Python) module. To keep bit-level
//! parity with that frozen reference implementation, the ports keep the same
//! operation order as the Python code, even where a different order would
//! read more naturally. The golden tests in `tests/golden.rs` check that.

pub mod atmosphere;
pub mod constants;
pub mod engine;
pub mod error;
pub mod feed;
pub mod flow;
pub mod geometry;
pub mod jet;
pub mod nozzle;
pub mod performance;
pub mod simulation;
pub mod study;
pub mod thermal;
pub mod thrust;
pub mod transient;

pub use error::CoreError;
