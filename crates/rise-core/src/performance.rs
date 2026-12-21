//! Flow and performance: quasi-1D isentropic flow along the contour,
//! expansion state and separation, plume boundary angle, thrust coefficient
//! and altitude sweeps.
//!
//! Model: calorically perfect gas with the chamber γ and molecular weight
//! (frozen composition, constant γ). It is the textbook ideal-rocket model
//! (Sutton & Biblarz, ch. 3). `tests/nozzle_flow_vs_cea.rs` measures how far it is
//! from NASA CEA's frozen and equilibrium expansion.
//!
//! Unlike RISE 1.x, thrust here is F = ṁ·vₑ + (pₑ − pₐ)·Aₑ with vₑ from the
//! same isentropic expansion, so the pressure term is counted once.

use crate::atmosphere::standard_atmosphere;
use crate::constants::{R_UNIVERSAL_J_PER_KMOL_K, STANDARD_GRAVITY_M_S2};
use crate::flow::{
    mach_from_area, mach_from_pressure_ratio, prandtl_meyer, pressure_ratio, temperature_ratio,
};
use crate::nozzle::Contour;
use crate::CoreError;
use std::f64::consts::PI;

/// Chamber gas state for the ideal-rocket model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gas {
    pub gamma: f64,
    pub molecular_weight_kg_per_kmol: f64,
    pub chamber_temperature_k: f64,
    pub chamber_pressure_pa: f64,
}

impl Gas {
    fn r(&self) -> f64 {
        R_UNIVERSAL_J_PER_KMOL_K / self.molecular_weight_kg_per_kmol
    }
    /// Vandenkerckhove function Γ(γ).
    pub fn big_gamma(&self) -> f64 {
        let g = self.gamma;
        g.sqrt() * (2.0 / (g + 1.0)).powf((g + 1.0) / (2.0 * (g - 1.0)))
    }
    /// Characteristic velocity c*, m/s.
    pub fn c_star(&self) -> f64 {
        (self.r() * self.chamber_temperature_k).sqrt() / self.big_gamma()
    }
    /// Choked mass flow through a throat of area `at`, kg/s.
    pub fn mass_flow(&self, throat_area_m2: f64) -> f64 {
        self.chamber_pressure_pa * throat_area_m2 / self.c_star()
    }
    fn validate(&self) -> Result<(), CoreError> {
        if !(self.gamma > 1.0
            && self.molecular_weight_kg_per_kmol > 0.0
            && self.chamber_temperature_k > 0.0
            && self.chamber_pressure_pa > 0.0)
        {
            return Err(CoreError::InvalidValue(
                "gas needs gamma > 1 and positive MW, Tc and Pc",
            ));
        }
        Ok(())
    }
}

/// Effective constant γ for which the ideal model's exit pressure ratio at
/// area ratio ε equals `pe_over_pc` (e.g. NASA CEA's). Calibrating to the
/// exit makes a constant-γ profile follow a real expansion much more closely
/// than the chamber γ does (measured in `rise-thermo/tests/nozzle_flow_vs_cea.rs`).
pub fn effective_gamma(expansion_ratio: f64, pe_over_pc: f64) -> Result<f64, CoreError> {
    let f = |g: f64| -> Result<f64, CoreError> {
        Ok(pressure_ratio(mach_from_area(expansion_ratio, g, true)?, g).ln() - pe_over_pc.ln())
    };
    // monotone in γ (p/p0 at fixed ε falls as γ rises); bisect on the sign change
    let (mut lo, mut hi) = (1.01_f64, 1.67_f64);
    let (flo, fhi) = (f(lo)?, f(hi)?);
    if flo.signum() == fhi.signum() {
        return Err(CoreError::OutOfRange(format!(
            "no gamma in [1.01, 1.67] gives pe/pc = {pe_over_pc:.3e} at area ratio {expansion_ratio}"
        )));
    }
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if f(mid)?.signum() == flo.signum() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(0.5 * (lo + hi))
}

/// Effective constant γ for which the ideal model's exit Mach number at area
/// ratio ε equals `exit_mach` (e.g. NASA CEA's). Both thermochemistry sources
/// report exit Mach, so this is the calibration the engine model uses.
pub fn effective_gamma_from_mach(expansion_ratio: f64, exit_mach: f64) -> Result<f64, CoreError> {
    if !(exit_mach > 1.0 && exit_mach.is_finite()) {
        return Err(CoreError::OutOfRange(format!(
            "exit Mach {exit_mach} cannot calibrate gamma"
        )));
    }
    let f = |g: f64| crate::flow::area_mach_ratio(exit_mach, g).ln() - expansion_ratio.ln();
    let (mut lo, mut hi) = (1.01_f64, 1.67_f64);
    let flo = f(lo);
    if flo.signum() == f(hi).signum() {
        return Err(CoreError::OutOfRange(format!(
            "no gamma in [1.01, 1.67] gives exit Mach {exit_mach:.4} at area ratio {expansion_ratio}"
        )));
    }
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if f(mid).signum() == flo.signum() {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(0.5 * (lo + hi))
}

/// Flow quantities at every contour station (struct of arrays).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AxialProfile {
    pub x_m: Vec<f64>,
    pub r_m: Vec<f64>,
    pub area_ratio: Vec<f64>,
    pub mach: Vec<f64>,
    pub pressure_pa: Vec<f64>,
    pub temperature_k: Vec<f64>,
    pub velocity_m_s: Vec<f64>,
    pub density_kg_m3: Vec<f64>,
    /// Pressure on the wall. Equal to `pressure_pa` in quasi-1D flow;
    /// [`crate::engine::EngineModel`] replaces it with the 2D solution.
    pub wall_pressure_pa: Vec<f64>,
}

impl AxialProfile {
    pub fn len(&self) -> usize {
        self.x_m.len()
    }
    pub fn is_empty(&self) -> bool {
        self.x_m.is_empty()
    }
}

/// Quasi-1D isentropic flow along `contour`: subsonic before the throat,
/// supersonic after it (a nozzle running full).
pub fn axial_flow(contour: &Contour, gas: &Gas) -> Result<AxialProfile, CoreError> {
    gas.validate()?;
    let n = contour.len();
    let rt = contour.throat_radius_m();
    let (g, r, t0, p0) = (
        gas.gamma,
        gas.r(),
        gas.chamber_temperature_k,
        gas.chamber_pressure_pa,
    );
    let mut p = AxialProfile {
        x_m: contour.x_m.clone(),
        r_m: contour.r_m.clone(),
        area_ratio: Vec::with_capacity(n),
        mach: Vec::with_capacity(n),
        pressure_pa: Vec::with_capacity(n),
        temperature_k: Vec::with_capacity(n),
        velocity_m_s: Vec::with_capacity(n),
        density_kg_m3: Vec::with_capacity(n),
        wall_pressure_pa: Vec::with_capacity(n),
    };
    for k in 0..n {
        let ar = ((contour.r_m[k] / rt).powi(2)).max(1.0);
        let m = if k == contour.throat_index {
            1.0
        } else {
            mach_from_area(ar, g, k > contour.throat_index)?
        };
        let t = t0 * temperature_ratio(m, g);
        let ps = p0 * pressure_ratio(m, g);
        p.area_ratio.push(ar);
        p.mach.push(m);
        p.pressure_pa.push(ps);
        p.wall_pressure_pa.push(ps);
        p.temperature_k.push(t);
        p.velocity_m_s.push(m * (g * r * t).sqrt());
        p.density_kg_m3.push(ps / (r * t));
    }
    Ok(p)
}

/// Exit flow regime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpansionState {
    /// pₑ > 1.05·pₐ: the jet keeps expanding after the exit.
    UnderExpanded,
    /// pₑ within ±5 % of pₐ.
    Ideal,
    /// pₑ < 0.95·pₐ: shocks bring the jet up to ambient pressure.
    OverExpanded,
}

impl ExpansionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::UnderExpanded => "under-expanded",
            Self::Ideal => "ideally expanded",
            Self::OverExpanded => "over-expanded",
        }
    }
}

/// Wall-to-ambient pressure ratio at which the boundary layer separates from
/// the wall at Mach number `mach` (Schmucker 1973): (1.88·M − 1)^−0.64.
///
/// The older Summerfield rule (a fixed 0.4) predicts separation in engines that
/// are known to run full at sea level, such as the RS-25.
pub fn separation_pressure_ratio(mach: f64) -> f64 {
    (1.88 * mach.max(1.0) - 1.0).powf(-0.64)
}

/// Exhaust state at one ambient pressure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plume {
    pub ambient_pressure_pa: f64,
    pub state: ExpansionState,
    /// pₑ/pₐ (∞ in vacuum).
    pub exit_to_ambient: f64,
    /// Station index where the flow separates (Schmucker), if it does.
    pub separation_index: Option<usize>,
    pub separation_x_m: Option<f64>,
    /// Mach number the jet reaches when it has expanded (or been compressed)
    /// to ambient pressure (∞ in vacuum).
    pub jet_mach: f64,
    /// Initial angle of the jet boundary to the axis, degrees: the wall exit
    /// angle plus the Prandtl–Meyer turn to ambient pressure. Negative means
    /// the jet necks in (over-expanded; the PM estimate is a rough stand-in
    /// for the oblique-shock turn there). Capped at 90° in vacuum.
    pub boundary_angle_deg: f64,
}

/// Classify the exit and look for separation.
pub fn plume(
    profile: &AxialProfile,
    contour: &Contour,
    gas: &Gas,
    ambient_pressure_pa: f64,
) -> Plume {
    let g = gas.gamma;
    let n = profile.len();
    let pe = profile.pressure_pa[n - 1];
    let me = profile.mach[n - 1];
    let pa = ambient_pressure_pa.max(0.0);
    let ratio = if pa > 0.0 { pe / pa } else { f64::INFINITY };
    let state = if ratio > 1.05 {
        ExpansionState::UnderExpanded
    } else if ratio < 0.95 {
        ExpansionState::OverExpanded
    } else {
        ExpansionState::Ideal
    };
    let separation_index = if pa > 0.0 {
        (contour.throat_index + 1..n).find(|&k| {
            let pw = profile.wall_pressure_pa[k];
            let m = mach_from_pressure_ratio(gas.chamber_pressure_pa / pw, g);
            m > 1.0 && pw < separation_pressure_ratio(m) * pa
        })
    } else {
        None
    };
    let (jet_mach, turn) = if pa > 0.0 {
        let mj = mach_from_pressure_ratio(gas.chamber_pressure_pa / pa, g);
        (mj, prandtl_meyer(mj.max(1.0), g) - prandtl_meyer(me, g))
    } else {
        // vacuum: turn to the limiting Prandtl–Meyer angle
        let nu_max = PI / 2.0 * (((g + 1.0) / (g - 1.0)).sqrt() - 1.0);
        (f64::INFINITY, nu_max - prandtl_meyer(me, g))
    };
    Plume {
        ambient_pressure_pa: pa,
        state,
        exit_to_ambient: ratio,
        separation_index,
        separation_x_m: separation_index.map(|k| profile.x_m[k]),
        jet_mach,
        boundary_angle_deg: (contour.theta_e_rad + turn).to_degrees().min(90.0),
    }
}

/// Thrust and its coefficients at one ambient pressure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Performance {
    pub ambient_pressure_pa: f64,
    pub thrust_n: f64,
    pub specific_impulse_s: f64,
    pub thrust_coefficient: f64,
    pub mass_flow_kg_s: f64,
    /// True when the thrust is a separated-flow estimate.
    pub separated: bool,
}

/// Thrust from the axial profile (momentum + pressure at the exit). If the
/// flow separates inside the nozzle (Schmucker), the estimate uses the
/// separation station as the effective exit and ambient pressure downstream.
pub fn performance(
    profile: &AxialProfile,
    contour: &Contour,
    gas: &Gas,
    ambient_pressure_pa: f64,
) -> Performance {
    let at = PI * contour.throat_radius_m().powi(2);
    let mdot = gas.mass_flow(at);
    let pa = ambient_pressure_pa.max(0.0);
    let pl = plume(profile, contour, gas, pa);
    let k = pl.separation_index.unwrap_or(profile.len() - 1);
    let ak = PI * profile.r_m[k].powi(2);
    let thrust = mdot * profile.velocity_m_s[k] + (profile.pressure_pa[k] - pa) * ak;
    Performance {
        ambient_pressure_pa: pa,
        thrust_n: thrust,
        specific_impulse_s: thrust / (mdot * STANDARD_GRAVITY_M_S2),
        thrust_coefficient: thrust / (gas.chamber_pressure_pa * at),
        mass_flow_kg_s: mdot,
        separated: pl.separation_index.is_some(),
    }
}

/// Closed-form ideal thrust coefficient (Sutton & Biblarz eq. 3-30) for a
/// full-flowing nozzle of area ratio ε.
pub fn ideal_thrust_coefficient(
    gamma: f64,
    expansion_ratio: f64,
    pa_over_pc: f64,
) -> Result<f64, CoreError> {
    let me = mach_from_area(expansion_ratio, gamma, true)?;
    let pe = pressure_ratio(me, gamma);
    let g = gamma;
    let momentum = (2.0 * g * g / (g - 1.0)
        * (2.0 / (g + 1.0)).powf((g + 1.0) / (g - 1.0))
        * (1.0 - pe.powf((g - 1.0) / g)))
    .sqrt();
    Ok(momentum + (pe - pa_over_pc) * expansion_ratio)
}

/// One point of an altitude sweep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AltitudePoint {
    pub altitude_m: f64,
    pub performance: Performance,
    pub plume: Plume,
}

/// Thrust, Isp and plume state from sea level to vacuum (U.S. Standard
/// Atmosphere 1976), at `n` evenly spaced altitudes in [0, `top_m`].
pub fn altitude_sweep(
    profile: &AxialProfile,
    contour: &Contour,
    gas: &Gas,
    top_m: f64,
    n: usize,
) -> Vec<AltitudePoint> {
    let n = n.max(2);
    (0..n)
        .map(|i| {
            let h = top_m * i as f64 / (n - 1) as f64;
            let pa = standard_atmosphere(h).pressure_pa;
            AltitudePoint {
                altitude_m: h,
                performance: performance(profile, contour, gas, pa),
                plume: plume(profile, contour, gas, pa),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nozzle::{build_contour, ContourInput, NozzleKind};

    fn setup(eps: f64) -> (Contour, Gas) {
        let rt = 0.05;
        let c = build_contour(
            &ContourInput {
                throat_radius_m: rt,
                expansion_ratio: eps,
                contraction_ratio: 4.0,
                chamber_volume_m3: 1.0 * PI * rt * rt,
                convergent_half_angle_deg: 30.0,
                kind: NozzleKind::Bell { fraction: 0.8 },
            },
            200,
        )
        .unwrap();
        let gas = Gas {
            gamma: 1.2,
            molecular_weight_kg_per_kmol: 22.0,
            chamber_temperature_k: 3400.0,
            chamber_pressure_pa: 7e6,
        };
        (c, gas)
    }

    #[test]
    fn profile_is_physical() {
        let (c, gas) = setup(20.0);
        let p = axial_flow(&c, &gas).unwrap();
        assert_eq!(p.mach[c.throat_index], 1.0);
        for k in 1..p.len() {
            assert!(
                p.mach[k] >= p.mach[k - 1] - 1e-12 || k <= c.throat_index,
                "Mach must rise downstream of the throat"
            );
            if k > c.throat_index {
                assert!(p.pressure_pa[k] < p.pressure_pa[k - 1]);
            }
        }
        // mass conservation: ρ v A is the choked mass flow at every station
        let mdot = gas.mass_flow(PI * 0.05 * 0.05);
        for k in 0..p.len() {
            let f = p.density_kg_m3[k] * p.velocity_m_s[k] * PI * p.r_m[k].powi(2);
            assert!((f / mdot - 1.0).abs() < 1e-10, "station {k}: {f} vs {mdot}");
        }
    }

    /// Two independent paths to Cf: momentum from the profile, and the
    /// closed form of Sutton eq. 3-30. Also the ε → ∞ vacuum limit
    /// Cf = Γ·√(2γ/(γ−1)) (2.2466 for γ = 1.2).
    #[test]
    fn thrust_coefficient_matches_closed_form() {
        for eps in [4.0, 10.0, 40.0, 100.0] {
            let (c, gas) = setup(eps);
            let p = axial_flow(&c, &gas).unwrap();
            for pa in [0.0, 30_000.0, 101_325.0] {
                let perf = performance(&p, &c, &gas, pa);
                if perf.separated {
                    continue;
                }
                let cf =
                    ideal_thrust_coefficient(gas.gamma, eps, pa / gas.chamber_pressure_pa).unwrap();
                assert!(
                    (perf.thrust_coefficient / cf - 1.0).abs() < 1e-9,
                    "eps {eps} pa {pa}: {} vs {cf}",
                    perf.thrust_coefficient
                );
            }
        }
        let g: f64 = 1.2;
        let limit =
            (2.0 * g * g / (g - 1.0) * (2.0 / (g + 1.0)).powf((g + 1.0) / (g - 1.0))).sqrt();
        assert!((limit - 2.2466).abs() < 1e-4);
        // slow convergence for γ = 1.2: pₑ^((γ−1)/γ) falls like ε^(−0.18)
        let cf = ideal_thrust_coefficient(g, 1e12, 0.0).unwrap();
        assert!(cf < limit && (limit - cf) / limit < 0.01, "{cf}");
    }

    #[test]
    fn expansion_states_and_separation() {
        let (c, gas) = setup(100.0);
        let p = axial_flow(&c, &gas).unwrap();
        let sl = plume(&p, &c, &gas, 101_325.0);
        assert_eq!(sl.state, ExpansionState::OverExpanded);
        let k = sl
            .separation_index
            .expect("ε = 100 at 7 MPa separates at sea level");
        // the first station where the wall pressure is below Schmucker's limit
        let limit = |k: usize| separation_pressure_ratio(p.mach[k]) * 101_325.0;
        assert!(p.wall_pressure_pa[k] < limit(k) && p.wall_pressure_pa[k - 1] >= limit(k - 1));
        // Mach 3 and 4: 0.3745 and 0.3012 by hand
        assert!((separation_pressure_ratio(3.0) - 0.3745).abs() < 1e-4);
        assert!((separation_pressure_ratio(4.0) - 0.3012).abs() < 1e-4);
        assert!(sl.boundary_angle_deg < 0.0);
        let vac = plume(&p, &c, &gas, 0.0);
        assert_eq!(vac.state, ExpansionState::UnderExpanded);
        assert!(vac.separation_index.is_none());
        assert!(vac.boundary_angle_deg > 30.0);
        // ideal: ambient equal to exit pressure
        let pe = *p.pressure_pa.last().unwrap();
        let id = plume(&p, &c, &gas, pe);
        assert_eq!(id.state, ExpansionState::Ideal);
        assert!((id.boundary_angle_deg - c.theta_e_rad.to_degrees()).abs() < 1e-6);
    }

    #[test]
    fn thrust_rises_with_altitude() {
        let (c, gas) = setup(20.0);
        let p = axial_flow(&c, &gas).unwrap();
        let s = altitude_sweep(&p, &c, &gas, 100_000.0, 51);
        for w in s.windows(2) {
            assert!(w[1].performance.thrust_n >= w[0].performance.thrust_n - 1e-9);
        }
        let vac = performance(&p, &c, &gas, 0.0);
        assert!((s.last().unwrap().performance.thrust_n - vac.thrust_n).abs() < 1e-9);
    }
}
