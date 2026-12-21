//! Steady-state thrust and specific impulse.
//!
//! Port of `thrust_service.py` plus the `Nozzle` entity and the
//! `OperatingPoint` value object, including their validation messages.

use crate::constants::STANDARD_GRAVITY_M_S2;
use crate::CoreError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nozzle {
    pub throat_area_m2: f64,
    pub exit_area_m2: f64,
}

impl Nozzle {
    pub fn expansion_ratio(&self) -> f64 {
        self.exit_area_m2 / self.throat_area_m2
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if self.throat_area_m2 <= 0.0 {
            return Err(CoreError::InvalidValue(
                "throat_area_m2 must be greater than 0",
            ));
        }
        if self.exit_area_m2 <= 0.0 {
            return Err(CoreError::InvalidValue(
                "exit_area_m2 must be greater than 0",
            ));
        }
        if self.exit_area_m2 < self.throat_area_m2 {
            return Err(CoreError::InvalidValue(
                "exit_area_m2 must be >= throat_area_m2",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OperatingPoint {
    pub chamber_pressure_pa: f64,
    pub ambient_pressure_pa: f64,
    pub mass_flow_kg_s: f64,
    pub exit_velocity_m_s: f64,
    pub exit_pressure_pa: f64,
}

impl OperatingPoint {
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.chamber_pressure_pa <= 0.0 {
            return Err(CoreError::InvalidValue(
                "chamber_pressure_pa must be greater than 0",
            ));
        }
        if self.ambient_pressure_pa < 0.0 {
            return Err(CoreError::InvalidValue(
                "ambient_pressure_pa cannot be negative",
            ));
        }
        if self.mass_flow_kg_s <= 0.0 {
            return Err(CoreError::InvalidValue(
                "mass_flow_kg_s must be greater than 0",
            ));
        }
        if self.exit_velocity_m_s <= 0.0 {
            return Err(CoreError::InvalidValue(
                "exit_velocity_m_s must be greater than 0",
            ));
        }
        if self.exit_pressure_pa < 0.0 {
            return Err(CoreError::InvalidValue(
                "exit_pressure_pa cannot be negative",
            ));
        }
        Ok(())
    }
}

/// F = ṁ·vₑ + (pₑ − pₐ)·Aₑ
pub fn compute_thrust(nozzle: &Nozzle, op: &OperatingPoint) -> Result<f64, CoreError> {
    nozzle.validate()?;
    op.validate()?;
    let momentum_thrust = op.mass_flow_kg_s * op.exit_velocity_m_s;
    let pressure_thrust = (op.exit_pressure_pa - op.ambient_pressure_pa) * nozzle.exit_area_m2;
    Ok(momentum_thrust + pressure_thrust)
}

/// Isp = F / (ṁ·g₀)
pub fn compute_specific_impulse(nozzle: &Nozzle, op: &OperatingPoint) -> Result<f64, CoreError> {
    let thrust_n = compute_thrust(nozzle, op)?;
    Ok(thrust_n / (op.mass_flow_kg_s * STANDARD_GRAVITY_M_S2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op() -> OperatingPoint {
        OperatingPoint {
            chamber_pressure_pa: 2e6,
            ambient_pressure_pa: 101_325.0,
            mass_flow_kg_s: 2.0,
            exit_velocity_m_s: 3000.0,
            exit_pressure_pa: 101_325.0,
        }
    }

    #[test]
    fn matched_nozzle_has_only_momentum_thrust() {
        let n = Nozzle {
            throat_area_m2: 1e-3,
            exit_area_m2: 5e-3,
        };
        assert_eq!(compute_thrust(&n, &op()).unwrap(), 6000.0);
    }

    #[test]
    fn validation_messages_match_python() {
        let n = Nozzle {
            throat_area_m2: 5e-3,
            exit_area_m2: 1e-3,
        };
        assert_eq!(
            compute_thrust(&n, &op()).unwrap_err().to_string(),
            "exit_area_m2 must be >= throat_area_m2"
        );
        let n = Nozzle {
            throat_area_m2: 1e-3,
            exit_area_m2: 5e-3,
        };
        let bad = OperatingPoint {
            mass_flow_kg_s: 0.0,
            ..op()
        };
        assert_eq!(
            compute_thrust(&n, &bad).unwrap_err().to_string(),
            "mass_flow_kg_s must be greater than 0"
        );
    }
}
