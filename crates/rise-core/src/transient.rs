//! 0D chamber-pressure transient. Port of `compute_transient` in
//! `transient_service.py`.
//!
//! Model: dPc/dt = (R·Tc / Vc)·(ṁ_in − ṁ_out), with choked outflow
//! ṁ_out ∝ Pc/√Tc and isentropic exit conditions fixed by the area ratio.
//! Explicit Euler time stepping.
//!
//! Results are stored as a struct of arrays (one `Vec` per quantity), sized
//! once before the loop, so a run makes six allocations no matter how many
//! steps it takes.

use crate::constants::{R_UNIVERSAL_J_PER_KMOL_K, STANDARD_GRAVITY_M_S2};
use crate::flow::supersonic_mach;
use crate::CoreError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransientInput {
    pub initial_chamber_pressure_pa: f64,
    pub mass_flow_in_kg_s: f64,
    pub ambient_pressure_pa: f64,
    pub throat_area_m2: f64,
    pub exit_area_m2: f64,
    pub chamber_volume_m3: f64,
    pub gamma: f64,
    pub molecular_weight_kg_per_kmol: f64,
    pub chamber_temperature_k: f64,
    pub burn_time_s: f64,
    pub time_step_s: f64,
    pub propellant_mass_kg: Option<f64>,
    pub min_chamber_pressure_pa: Option<f64>,
}

/// Time series of a transient run. All vectors have the same length.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransientSeries {
    pub time_s: Vec<f64>,
    pub chamber_pressure_pa: Vec<f64>,
    pub mass_flow_kg_s: Vec<f64>,
    pub thrust_n: Vec<f64>,
    pub specific_impulse_s: Vec<f64>,
    /// 0.0 when the config gives no propellant mass (RISE 1.x behaviour).
    pub remaining_propellant_kg: Vec<f64>,
}

impl TransientSeries {
    fn with_capacity(n: usize) -> Self {
        Self {
            time_s: Vec::with_capacity(n),
            chamber_pressure_pa: Vec::with_capacity(n),
            mass_flow_kg_s: Vec::with_capacity(n),
            thrust_n: Vec::with_capacity(n),
            specific_impulse_s: Vec::with_capacity(n),
            remaining_propellant_kg: Vec::with_capacity(n),
        }
    }

    pub fn len(&self) -> usize {
        self.time_s.len()
    }

    pub fn is_empty(&self) -> bool {
        self.time_s.is_empty()
    }
}

pub fn compute_transient(i: &TransientInput) -> Result<TransientSeries, CoreError> {
    let gamma = i.gamma;
    let r = R_UNIVERSAL_J_PER_KMOL_K / i.molecular_weight_kg_per_kmol;
    let g0 = STANDARD_GRAVITY_M_S2;
    let t_c = i.chamber_temperature_k;

    let expansion_ratio = i.exit_area_m2 / i.throat_area_m2;
    let m_e = supersonic_mach(expansion_ratio, gamma)?;

    // Isentropic exit conditions (constant over the run).
    let t_e = t_c / (1.0 + (gamma - 1.0) / 2.0 * m_e.powf(2.0));
    let p_e_over_p_c = (1.0 + (gamma - 1.0) / 2.0 * m_e.powf(2.0)).powf(-gamma / (gamma - 1.0));
    let v_e = m_e * (gamma * r * t_e).sqrt();

    // Choked flow: ṁ_out = coeff · Pc / √Tc
    let coeff = i.throat_area_m2
        * (gamma / r).sqrt()
        * (1.0 + (gamma - 1.0) / 2.0).powf(-(gamma + 1.0) / (2.0 * (gamma - 1.0)));
    let coeff_press = (r * t_c) / i.chamber_volume_m3;
    let sqrt_t_c = t_c.sqrt();

    // Upper bound on the number of states, so the loop never reallocates.
    let capacity = if i.time_step_s > 0.0 {
        ((i.burn_time_s + 1e-9) / i.time_step_s) as usize + 2
    } else {
        1
    };
    let mut s = TransientSeries::with_capacity(capacity);

    let mut p_c = i.initial_chamber_pressure_pa;
    let mut t = 0.0_f64;
    let mut remaining = i.propellant_mass_kg;

    while t <= i.burn_time_s + 1e-9 {
        if let Some(p_min) = i.min_chamber_pressure_pa {
            if p_c < p_min {
                break;
            }
        }

        let m_dot_out = coeff * p_c / sqrt_t_c;
        let dp_dt = coeff_press * (i.mass_flow_in_kg_s - m_dot_out);

        let p_e = p_c * p_e_over_p_c;
        let pressure_thrust = (p_e - i.ambient_pressure_pa) * i.exit_area_m2;
        let thrust = m_dot_out * v_e + pressure_thrust;
        let isp = if m_dot_out > 0.0 {
            thrust / (m_dot_out * g0)
        } else {
            0.0
        };

        s.time_s.push(t);
        s.chamber_pressure_pa.push(p_c);
        s.mass_flow_kg_s.push(m_dot_out);
        s.thrust_n.push(thrust);
        s.specific_impulse_s.push(isp);
        s.remaining_propellant_kg.push(remaining.unwrap_or(0.0));

        p_c += i.time_step_s * dp_dt;
        if p_c < 0.0 {
            p_c = 0.0;
        }
        t += i.time_step_s;

        if let Some(rem) = remaining.as_mut() {
            *rem -= i.mass_flow_in_kg_s * i.time_step_s;
            if *rem <= 0.0 {
                break;
            }
        }
    }
    Ok(s)
}
