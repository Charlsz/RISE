//! The engine model: everything the 3D view and the plots need, built
//! from a config and its resolved thermochemistry.
//!
//! - Contour from `nozzle_length_method` (`"80_percent_bell"`, `"conical"`).
//! - Axial flow with a constant γ calibrated so the exit Mach number matches the
//!   thermochemistry source (CEA or tables); see `performance::effective_gamma_from_mach`
//!   and the measured error against NASA CEA in rise-thermo/tests/nozzle_flow_vs_cea.rs.
//! - Thrust anchored to the source's vacuum Isp: F(pₐ) = F_vac − pₐ·Aₑ for a
//!   nozzle running full, so thrust doesn't inherit the constant-γ error.
//!   Separated flow (Schmucker, on the 2D wall pressure) uses the profile-based estimate instead.

use crate::atmosphere::standard_atmosphere;
use crate::constants::STANDARD_GRAVITY_M_S2;
use crate::jet::{march_nozzle, JetInput, NozzleField};
use crate::nozzle::{build_contour, Contour, ContourInput, NozzleKind};
use crate::performance::{
    axial_flow, effective_gamma, effective_gamma_from_mach, performance, plume, AxialProfile, Gas,
    Performance, Plume,
};
use crate::simulation::{ResolvedThermo, SimulationInput};
use crate::CoreError;
use std::f64::consts::PI;

/// Parse `nozzle_length_method`: `"<N>_percent_bell"` (N = 60–90) or `"conical"`.
pub fn nozzle_kind(method: &str, divergent_half_angle_deg: f64) -> Result<NozzleKind, CoreError> {
    let m = method.trim().to_ascii_lowercase();
    if m == "conical" || m == "cone" {
        return Ok(NozzleKind::Conical {
            half_angle_deg: divergent_half_angle_deg,
        });
    }
    if let Some(n) = m.strip_suffix("_percent_bell") {
        if let Ok(p) = n.parse::<f64>() {
            return Ok(NozzleKind::Bell {
                fraction: p / 100.0,
            });
        }
    }
    Err(CoreError::OutOfRange(format!(
        "nozzle_length_method '{method}' not understood: use '<60-90>_percent_bell' or 'conical'"
    )))
}

/// The engine as a 3D-ready model.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineModel {
    pub kind: NozzleKind,
    pub contour: Contour,
    pub profile: AxialProfile,
    /// Gas with the exit-calibrated γ.
    pub gas: Gas,
    /// Chamber γ from the thermochemistry source.
    pub chamber_gamma: f64,
    pub throat_area_m2: f64,
    pub exit_area_m2: f64,
    /// Choked mass flow pc·At/c*, kg/s.
    pub mass_flow_kg_s: f64,
    /// Vacuum thrust from the source's vacuum Isp, N.
    pub vacuum_thrust_n: f64,
    /// 2D flow between the throat and the exit; `None` when there is no
    /// divergent part or no fully supersonic solution.
    pub field: Option<NozzleField>,
}

/// Cells across the nozzle radius in the 2D solution.
const FIELD_CELLS: usize = 32;

/// Length of the solved exhaust region, exit radii. The last few radii feel the
/// outlet boundary, so less than this should be shown.
pub const JET_LENGTH: f64 = 14.0;

impl EngineModel {
    /// Build from a validated request and its resolved thermochemistry.
    pub fn build(
        request: &SimulationInput,
        resolved: &ResolvedThermo,
        n_stations: usize,
    ) -> Result<Self, CoreError> {
        let kind = nozzle_kind(
            &request.nozzle_length_method,
            request.divergent_half_angle_deg,
        )?;
        let at = request.throat_area_m2;
        let eps = request.exit_area_m2 / at;
        let contour = build_contour(
            &ContourInput {
                throat_radius_m: (at / PI).sqrt(),
                expansion_ratio: eps,
                contraction_ratio: request.contraction_ratio,
                chamber_volume_m3: request.characteristic_length_m * at,
                convergent_half_angle_deg: request.convergent_half_angle_deg,
                kind,
            },
            n_stations,
        )?;
        let pc = request.chamber_pressure_pa;
        // Calibrate γ to the source's exit Mach (CEA or tables); with manual
        // thermochemistry, to the given exit pressure; else the chamber γ.
        let gamma = resolved
            .exit_mach
            .and_then(|m| effective_gamma_from_mach(eps, m).ok())
            .or_else(|| effective_gamma(eps, resolved.exit_pressure_pa / pc).ok())
            .unwrap_or(resolved.gamma);
        let gas = Gas {
            gamma,
            molecular_weight_kg_per_kmol: resolved.molecular_weight_kg_per_kmol,
            chamber_temperature_k: resolved.chamber_temperature_k,
            chamber_pressure_pa: pc,
        };
        let mut profile = axial_flow(&contour, &gas)?;
        let field = march_nozzle(&contour, &gas, FIELD_CELLS).ok();
        if let Some(f) = &field {
            for k in contour.throat_index + 1..profile.len() {
                if let Some(s) = f.sample(profile.x_m[k], profile.r_m[k]) {
                    profile.wall_pressure_pa[k] = s.p;
                }
            }
        }
        // c* with the chamber γ (throat conditions are close to the chamber's)
        let chamber_gas = Gas {
            gamma: resolved.gamma,
            ..gas
        };
        let mass_flow_kg_s = chamber_gas.mass_flow(at);
        Ok(Self {
            kind,
            contour,
            profile,
            gas,
            chamber_gamma: resolved.gamma,
            throat_area_m2: at,
            exit_area_m2: request.exit_area_m2,
            mass_flow_kg_s,
            vacuum_thrust_n: mass_flow_kg_s * resolved.exit_velocity_m_s,
            field,
        })
    }

    /// Same engine at another chamber pressure (for transient playback): the
    /// flow field scales with pc, the Mach field doesn't change.
    pub fn at_chamber_pressure(&self, pc: f64) -> (Gas, f64) {
        let s = pc / self.gas.chamber_pressure_pa;
        (
            Gas {
                chamber_pressure_pa: pc,
                ..self.gas
            },
            s,
        )
    }

    pub fn plume(&self, ambient_pressure_pa: f64) -> Plume {
        plume(&self.profile, &self.contour, &self.gas, ambient_pressure_pa)
    }

    /// Conditions for the free-jet solver at an ambient pressure and air
    /// density: the 2D exit flow, or the flow where it leaves the wall when the
    /// nozzle is separated (the wall further downstream is then ignored).
    ///
    /// With the chamber at a fraction of its design pressure, divide both
    /// ambient values by that fraction: the flow only depends on the ratios.
    pub fn jet_input(&self, ambient_pressure_pa: f64, air_density_kg_m3: f64) -> JetInput {
        let p = &self.profile;
        let end = p.len() - 1;
        let k = self
            .plume(ambient_pressure_pa)
            .separation_index
            .unwrap_or(end);
        let (inlet, x, r) = match &self.field {
            Some(f) => {
                let i = f
                    .x_m
                    .partition_point(|x| *x < p.x_m[k] * (1.0 - 1e-9))
                    .min(f.x_m.len() - 1);
                (f.section(i).to_vec(), f.x_m[i], f.r_wall_m[i])
            }
            None => (
                vec![crate::jet::isentropic(&self.gas, p.mach[end].max(1.01)); 2],
                p.x_m[end],
                p.r_m[end],
            ),
        };
        JetInput {
            gamma: self.gas.gamma,
            inlet,
            inlet_radius_m: r,
            inlet_x_m: x,
            ambient_pressure_pa,
            ambient_density_kg_m3: air_density_kg_m3,
            length: JET_LENGTH,
            resolution: 12,
            max_iterations: 2000,
        }
    }

    /// Thrust at an ambient pressure (anchored to the vacuum Isp unless separated).
    pub fn performance(&self, ambient_pressure_pa: f64) -> Performance {
        let pa = ambient_pressure_pa.max(0.0);
        let profile_based = performance(&self.profile, &self.contour, &self.gas, pa);
        if profile_based.separated {
            // separated estimate, scaled by the anchored/ideal vacuum thrust ratio
            let ideal_vac = performance(&self.profile, &self.contour, &self.gas, 0.0).thrust_n;
            let thrust = profile_based.thrust_n * self.vacuum_thrust_n / ideal_vac;
            return self.pack(pa, thrust, true);
        }
        self.pack(pa, self.vacuum_thrust_n - pa * self.exit_area_m2, false)
    }

    fn pack(&self, pa: f64, thrust: f64, separated: bool) -> Performance {
        Performance {
            ambient_pressure_pa: pa,
            thrust_n: thrust,
            specific_impulse_s: thrust / (self.mass_flow_kg_s * STANDARD_GRAVITY_M_S2),
            thrust_coefficient: thrust / (self.gas.chamber_pressure_pa * self.throat_area_m2),
            mass_flow_kg_s: self.mass_flow_kg_s,
            separated,
        }
    }

    /// Thrust/Isp/plume from sea level to `top_m` (U.S. Standard Atmosphere 1976).
    pub fn altitude_sweep(&self, top_m: f64, n: usize) -> Vec<(f64, Performance, Plume)> {
        let n = n.max(2);
        (0..n)
            .map(|i| {
                let h = top_m * i as f64 / (n - 1) as f64;
                let pa = standard_atmosphere(h).pressure_pa;
                (h, self.performance(pa), self.plume(pa))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_methods() {
        assert_eq!(
            nozzle_kind("80_percent_bell", 15.0).unwrap(),
            NozzleKind::Bell { fraction: 0.8 }
        );
        assert_eq!(
            nozzle_kind("conical", 12.0).unwrap(),
            NozzleKind::Conical {
                half_angle_deg: 12.0
            }
        );
        assert!(nozzle_kind("spike", 15.0).is_err());
    }
}
