//! RISE input/output.
//!
//! - [`config`]: engine YAML files → validated [`rise_core::simulation::SimulationInput`]
//!   (port of the Pydantic schema in `schema.py` and `engine_config_loader.py`).
//! - [`presenter`]: console text (port of `console_presenter.py`).
//! - [`plot`]: SVG line plots written directly, with no browser or plotting library
//!   (replaces Plotly + kaleido, which started a hidden Chromium; see
//!   docs/simulator/01-baseline.md).

pub mod config;
pub mod plot;
pub mod presenter;
