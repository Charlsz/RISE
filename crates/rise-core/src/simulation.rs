//! The simulation pipeline. Port of `RunSimulation` in `run_simulation.py`.
//!
//! Thermochemistry comes in through the [`ThermoProvider`] trait, so the core
//! doesn't know whether values come from NASA CEA, pre-computed tables, or a
//! test double. This is the same port/adapter split as RISE 1.x, where the
//! application layer used a `RocketCEAAdapter`.

use crate::constants::{PA_TO_PSIA, PSIA_TO_PA, STANDARD_GRAVITY_M_S2};
use crate::geometry::{compute_geometry, GeometryInput, GeometryResult};
use crate::thrust::{compute_specific_impulse, compute_thrust, Nozzle, OperatingPoint};
use crate::transient::{compute_transient, TransientInput, TransientSeries};
use crate::CoreError;

/// Validated simulation request. Port of the `SimulationInput` DTO.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SimulationInput {
    pub engine_name: String,
    pub throat_area_m2: f64,
    pub exit_area_m2: f64,
    pub chamber_pressure_pa: f64,
    pub ambient_pressure_pa: f64,
    pub mass_flow_kg_s: f64,
    pub characteristic_length_m: f64,
    pub contraction_ratio: f64,
    pub convergent_half_angle_deg: f64,
    pub divergent_half_angle_deg: f64,
    pub nozzle_length_method: String,
    pub oxidizer: Option<String>,
    pub fuel: Option<String>,
    pub gamma: Option<f64>,
    pub molecular_weight_kg_per_kmol: Option<f64>,
    pub chamber_temperature_k: Option<f64>,
    pub exit_velocity_m_s: Option<f64>,
    pub exit_pressure_pa: Option<f64>,
    pub initial_chamber_pressure_pa: Option<f64>,
    pub burn_time_s: Option<f64>,
    pub time_step_s: Option<f64>,
    pub propellant_mass_kg: Option<f64>,
    pub min_chamber_pressure_pa: Option<f64>,
    pub mixture_ratio: Option<f64>,
    pub mass_flow_decay_model: Option<String>,
}

/// What a thermochemistry source returns for one operating point
/// (equilibrium chemistry, as RocketCEA's defaults).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermoPoint {
    /// Chamber ratio of specific heats.
    pub gamma: f64,
    /// Chamber molecular weight, kg/kmol.
    pub molecular_weight_kg_per_kmol: f64,
    /// Adiabatic flame temperature, K.
    pub chamber_temperature_k: f64,
    /// Vacuum specific impulse at the given expansion ratio, s.
    pub isp_vac_s: f64,
    /// Exit Mach number at the given expansion ratio.
    pub exit_mach: f64,
    /// A caveat about this point's exit Mach (e.g. a phase change makes the
    /// source unreliable here). Shown to the user when exit pressure is taken
    /// from it.
    pub note: Option<&'static str>,
}

/// Source of thermochemistry. `mixture_ratio: None` must behave like
/// RocketCEA without an `MR` argument, which uses MR = 1.0.
pub trait ThermoProvider {
    fn evaluate(
        &self,
        oxidizer: &str,
        fuel: &str,
        mixture_ratio: Option<f64>,
        chamber_pressure_pa: f64,
        expansion_ratio: f64,
    ) -> Result<ThermoPoint, String>;
}

/// A provider for configs that don't name propellants. Any call is a bug.
pub struct NoThermo;

impl ThermoProvider for NoThermo {
    fn evaluate(
        &self,
        ox: &str,
        fuel: &str,
        _: Option<f64>,
        _: f64,
        _: f64,
    ) -> Result<ThermoPoint, String> {
        Err(format!(
            "no thermochemistry source available for {ox}/{fuel}"
        ))
    }
}

/// Port of `TransientSimulationResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct TransientResult {
    pub series: TransientSeries,
    pub burn_time_s: f64,
}

/// Thermochemistry values the run actually used (after manual overrides).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedThermo {
    pub gamma: f64,
    pub molecular_weight_kg_per_kmol: f64,
    pub chamber_temperature_k: f64,
    pub exit_velocity_m_s: f64,
    pub exit_pressure_pa: f64,
    /// Caveat from the thermochemistry source that applies to these values.
    pub note: Option<&'static str>,
    /// Exit Mach number from the thermochemistry source (None with manual
    /// thermochemistry). Not used by the 1.x pipeline; the nozzle model calibrates its
    /// constant-γ flow profile to it.
    pub exit_mach: Option<f64>,
}

/// Port of `SimulationResult`, plus the resolved thermochemistry.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationResult {
    pub engine_name: String,
    pub expansion_ratio: f64,
    pub thrust_n: f64,
    pub specific_impulse_s: f64,
    pub geometry: GeometryResult,
    pub resolved: ResolvedThermo,
    pub transient: Option<TransientResult>,
}

/// Exit pressure from the exit Mach number, as `RocketCEAAdapter.get_performance_at_exit`
/// computes it (in psia, then converted back; kept for parity).
fn exit_pressure_from_mach(chamber_pressure_pa: f64, mach: f64, gamma: f64) -> f64 {
    let pc_psia = chamber_pressure_pa * PA_TO_PSIA;
    let p_exit_psia =
        pc_psia * (1.0 + (gamma - 1.0) / 2.0 * mach.powf(2.0)).powf(-gamma / (gamma - 1.0));
    p_exit_psia * PSIA_TO_PA
}

/// Step 1: resolve thermochemistry. CEA (through `thermo`) is the source of
/// truth when propellants are named; manual fields in the request override it.
pub fn resolve_thermo(
    request: &SimulationInput,
    thermo: &dyn ThermoProvider,
) -> Result<ResolvedThermo, CoreError> {
    let mut gamma = request.gamma;
    let mut molecular_weight = request.molecular_weight_kg_per_kmol;
    let mut chamber_temperature = request.chamber_temperature_k;
    let mut exit_velocity = request.exit_velocity_m_s;
    let mut exit_pressure = request.exit_pressure_pa;
    let mut note = None;
    let mut source_exit_mach = None;

    let has_propellants = request.oxidizer.as_deref().is_some_and(|s| !s.is_empty())
        && request.fuel.as_deref().is_some_and(|s| !s.is_empty());
    if has_propellants {
        let ox = request.oxidizer.as_deref().unwrap_or_default();
        let fuel = request.fuel.as_deref().unwrap_or_default();
        let eps = request.exit_area_m2 / request.throat_area_m2;
        let props = thermo
            .evaluate(
                ox,
                fuel,
                request.mixture_ratio,
                request.chamber_pressure_pa,
                eps,
            )
            .map_err(CoreError::Thermo)?;

        gamma = gamma.or(Some(props.gamma));
        molecular_weight = molecular_weight.or(Some(props.molecular_weight_kg_per_kmol));
        chamber_temperature = chamber_temperature.or(Some(props.chamber_temperature_k));
        exit_velocity = exit_velocity.or(Some(props.isp_vac_s * STANDARD_GRAVITY_M_S2));
        // RISE 1.x uses the CEA gamma here even when gamma is overridden.
        let cea_exit_pressure =
            exit_pressure_from_mach(request.chamber_pressure_pa, props.exit_mach, props.gamma);
        if exit_pressure.is_none() {
            note = props.note;
        }
        source_exit_mach = Some(props.exit_mach);
        exit_pressure = exit_pressure.or(Some(cea_exit_pressure));
    }

    let (Some(gamma), Some(molecular_weight_kg_per_kmol), Some(chamber_temperature_k)) =
        (gamma, molecular_weight, chamber_temperature)
    else {
        return Err(CoreError::MissingThermochemistry);
    };
    let (Some(exit_velocity_m_s), Some(exit_pressure_pa)) = (exit_velocity, exit_pressure) else {
        return Err(CoreError::MissingExitConditions);
    };
    Ok(ResolvedThermo {
        gamma,
        molecular_weight_kg_per_kmol,
        chamber_temperature_k,
        exit_velocity_m_s,
        exit_pressure_pa,
        note,
        exit_mach: source_exit_mach,
    })
}

/// Both steps: resolve thermochemistry, then simulate.
pub fn run_simulation(
    request: &SimulationInput,
    thermo: &dyn ThermoProvider,
) -> Result<SimulationResult, CoreError> {
    let resolved = resolve_thermo(request, thermo)?;
    run_with_thermo(request, &resolved)
}

/// Step 2: steady point, geometry and transient for already-resolved thermochemistry.
pub fn run_with_thermo(
    request: &SimulationInput,
    resolved: &ResolvedThermo,
) -> Result<SimulationResult, CoreError> {
    let ResolvedThermo {
        gamma,
        molecular_weight_kg_per_kmol: molecular_weight,
        chamber_temperature_k: chamber_temperature,
        exit_velocity_m_s: exit_velocity,
        exit_pressure_pa: exit_pressure,
        note: _,
        exit_mach: _,
    } = *resolved;

    // 2. Domain objects
    let nozzle = Nozzle {
        throat_area_m2: request.throat_area_m2,
        exit_area_m2: request.exit_area_m2,
    };
    let op = OperatingPoint {
        chamber_pressure_pa: request.chamber_pressure_pa,
        ambient_pressure_pa: request.ambient_pressure_pa,
        mass_flow_kg_s: request.mass_flow_kg_s,
        exit_velocity_m_s: exit_velocity,
        exit_pressure_pa: exit_pressure,
    };
    nozzle.validate()?;
    op.validate()?;

    // 3. Geometry
    let geometry = compute_geometry(&GeometryInput {
        throat_area_m2: request.throat_area_m2,
        exit_area_m2: request.exit_area_m2,
        characteristic_length_m: request.characteristic_length_m,
        contraction_ratio: request.contraction_ratio,
        convergent_half_angle_deg: request.convergent_half_angle_deg,
        divergent_half_angle_deg: request.divergent_half_angle_deg,
    });

    // 4. Transient
    let transient = match (request.burn_time_s, request.time_step_s) {
        (Some(burn_time_s), Some(time_step_s)) => {
            let series = compute_transient(&TransientInput {
                initial_chamber_pressure_pa: request
                    .initial_chamber_pressure_pa
                    .unwrap_or(request.chamber_pressure_pa),
                mass_flow_in_kg_s: request.mass_flow_kg_s,
                ambient_pressure_pa: request.ambient_pressure_pa,
                throat_area_m2: request.throat_area_m2,
                exit_area_m2: request.exit_area_m2,
                chamber_volume_m3: geometry.chamber_volume_m3,
                gamma,
                molecular_weight_kg_per_kmol: molecular_weight,
                chamber_temperature_k: chamber_temperature,
                burn_time_s,
                time_step_s,
                propellant_mass_kg: request.propellant_mass_kg,
                min_chamber_pressure_pa: request.min_chamber_pressure_pa,
            })?;
            Some(TransientResult {
                series,
                burn_time_s,
            })
        }
        _ => None,
    };

    // 5. Result
    Ok(SimulationResult {
        engine_name: request.engine_name.clone(),
        expansion_ratio: nozzle.expansion_ratio(),
        thrust_n: compute_thrust(&nozzle, &op)?,
        specific_impulse_s: compute_specific_impulse(&nozzle, &op)?,
        geometry,
        resolved: *resolved,
        transient,
    })
}
