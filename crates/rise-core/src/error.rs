//! Errors raised by the physics core.
//!
//! The messages match the `ValueError` messages of RISE 1.x word for word, so
//! users see the same text from either implementation.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum CoreError {
    /// A domain value is outside its physical range (e.g. a negative area).
    InvalidValue(&'static str),
    /// The supersonic area–Mach relation has no solution below Mach 20.
    ExpansionRatioTooLarge { expansion_ratio: f64, gamma: f64 },
    /// Neither propellants nor manual gamma / molecular weight / temperature.
    MissingThermochemistry,
    /// Neither propellants nor manual exit velocity / exit pressure.
    MissingExitConditions,
    /// The thermochemistry provider could not evaluate the request.
    Thermo(String),
    /// A nozzle, feed or thermal model was asked for something outside its validity range.
    OutOfRange(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidValue(msg) => f.write_str(msg),
            Self::ExpansionRatioTooLarge {
                expansion_ratio,
                gamma,
            } => write!(
                f,
                "Expansion ratio {expansion_ratio} too large for gamma={gamma}"
            ),
            Self::MissingThermochemistry => f.write_str(
                "Thermochemistry values missing. Provide propellant names for CEA \
                 or set gamma, molecular_weight, and chamber_temperature manually.",
            ),
            Self::MissingExitConditions => f.write_str(
                "Exit velocity or exit pressure missing. Provide propellant names for CEA \
                 or set exit_velocity_m_s and exit_pressure_pa manually.",
            ),
            Self::Thermo(msg) | Self::OutOfRange(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for CoreError {}
