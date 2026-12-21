//! Wall heat transfer along the contour.
//!
//! - **Gas side:** Bartz (1957) correlation with the σ property correction
//!   (ω = 0.6), gas viscosity μ = 1.184e-7·M^0.5·T^0.6 Pa·s and Pr =
//!   4γ/(9γ−5) (Bartz's own estimates, SI form), cp = γR/(γ−1).
//! - **Adiabatic wall temperature:** turbulent recovery factor r = Pr^(1/3).
//! - **Wall:** 1D conduction through a wall of thickness t and conductivity k.
//! - **Coolant (regenerative):** counterflow channels from the nozzle exit to
//!   the injector, Dittus–Boelter h = 0.023·Re^0.8·Pr^0.4·k/D_h, energy
//!   balance ṁ·cp·dT = q·dA, Blasius friction for the pressure drop.
//!   Constant coolant properties (a liquid well below its boiling point).
//!
//! At each station the gas-side wall temperature and σ depend on each other;
//! a few fixed-point passes converge them.
//!
//! Bartz is an engineering correlation: published comparisons put it within
//! roughly ±30 % of measured throat heat fluxes, often on the high side.

use crate::constants::R_UNIVERSAL_J_PER_KMOL_K;
use crate::engine::EngineModel;
use crate::CoreError;
use std::f64::consts::PI;

/// Hot-gas properties needed by Bartz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HotGas {
    pub gamma: f64,
    pub molecular_weight_kg_per_kmol: f64,
    pub chamber_temperature_k: f64,
    pub chamber_pressure_pa: f64,
    pub c_star_m_s: f64,
}

impl HotGas {
    /// Bartz's viscosity estimate at temperature T, Pa·s.
    pub fn viscosity(&self, t_k: f64) -> f64 {
        1.184e-7 * self.molecular_weight_kg_per_kmol.sqrt() * t_k.powf(0.6)
    }
    /// Eucken estimate of the Prandtl number.
    pub fn prandtl(&self) -> f64 {
        4.0 * self.gamma / (9.0 * self.gamma - 5.0)
    }
    pub fn cp(&self) -> f64 {
        self.gamma * R_UNIVERSAL_J_PER_KMOL_K
            / self.molecular_weight_kg_per_kmol
            / (self.gamma - 1.0)
    }
}

/// Bartz gas-side coefficient, W/(m²·K).
///
/// `throat_curvature_m` is the mean throat radius of curvature; `area_ratio`
/// A/At at the station; `wall_k` the gas-side wall temperature (for σ).
pub fn bartz(
    gas: &HotGas,
    throat_diameter_m: f64,
    throat_curvature_m: f64,
    area_ratio: f64,
    mach: f64,
    wall_k: f64,
) -> f64 {
    let g = gas.gamma;
    let t0 = gas.chamber_temperature_k;
    let mu0 = gas.viscosity(t0);
    let pr = gas.prandtl();
    let k = 1.0 + (g - 1.0) / 2.0 * mach * mach;
    let sigma = 1.0 / ((0.5 * wall_k / t0 * k + 0.5).powf(0.68) * k.powf(0.12));
    0.026 / throat_diameter_m.powf(0.2)
        * (mu0.powf(0.2) * gas.cp() / pr.powf(0.6))
        * (gas.chamber_pressure_pa / gas.c_star_m_s).powf(0.8)
        * (throat_diameter_m / throat_curvature_m).powf(0.1)
        * (1.0 / area_ratio).powf(0.9)
        * sigma
}

/// Wall material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wall {
    pub thickness_m: f64,
    pub conductivity_w_mk: f64,
    /// Maximum allowed gas-side wall temperature, K.
    pub max_temperature_k: f64,
    pub name: &'static str,
}

/// A coolant with constant properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coolant {
    pub density_kg_m3: f64,
    pub cp_j_kgk: f64,
    pub viscosity_pa_s: f64,
    pub conductivity_w_mk: f64,
    /// Temperature the coolant must stay below (boiling/coking), K.
    pub max_temperature_k: f64,
    pub name: &'static str,
}

/// Regenerative cooling jacket.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Jacket {
    pub coolant: Coolant,
    pub mass_flow_kg_s: f64,
    pub inlet_temperature_k: f64,
    pub inlet_pressure_pa: f64,
    pub channels: usize,
    pub channel_width_m: f64,
    pub channel_height_m: f64,
}

/// Wall thermal state along the contour.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThermalProfile {
    pub x_m: Vec<f64>,
    pub gas_h_w_m2k: Vec<f64>,
    pub heat_flux_w_m2: Vec<f64>,
    pub adiabatic_wall_k: Vec<f64>,
    pub wall_gas_side_k: Vec<f64>,
    pub wall_coolant_side_k: Vec<f64>,
    pub coolant_k: Vec<f64>,
    pub coolant_pressure_pa: Vec<f64>,
    /// Total heat into the coolant, W.
    pub total_heat_w: f64,
}

/// A limit exceeded somewhere along the wall.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalWarning {
    pub x_m: f64,
    pub message: String,
}

/// Gas properties from an engine model (uses the chamber γ for transport).
pub fn hot_gas(m: &EngineModel) -> HotGas {
    let gas = m.gas;
    HotGas {
        gamma: m.chamber_gamma,
        molecular_weight_kg_per_kmol: gas.molecular_weight_kg_per_kmol,
        chamber_temperature_k: gas.chamber_temperature_k,
        chamber_pressure_pa: gas.chamber_pressure_pa,
        c_star_m_s: gas.chamber_pressure_pa * m.throat_area_m2 / m.mass_flow_kg_s,
    }
}

/// Gas-side heat flux along the contour for a prescribed wall temperature
/// (no coolant model): q = h_g·(T_aw − T_w), W/m². Returns (h_g, q) per station.
pub fn gas_side_flux(m: &EngineModel, gas: &HotGas, wall_k: f64) -> (Vec<f64>, Vec<f64>) {
    let p = &m.profile;
    let rt = m.contour.throat_radius_m();
    let r_curv = 0.5 * (1.5 + 0.382) * rt;
    let recovery = gas.prandtl().cbrt();
    let g = gas.gamma;
    (0..p.len())
        .map(|k| {
            let mach = p.mach[k];
            let kk = 1.0 + (g - 1.0) / 2.0 * mach * mach;
            let t_aw =
                gas.chamber_temperature_k * (1.0 + recovery * (g - 1.0) / 2.0 * mach * mach) / kk;
            let h = bartz(gas, 2.0 * rt, r_curv, p.area_ratio[k], mach, wall_k);
            (h, h * (t_aw - wall_k))
        })
        .unzip()
}

/// March the coolant from the nozzle exit to the injector and solve the wall
/// at every station.
pub fn regen_cooling(
    m: &EngineModel,
    gas: &HotGas,
    wall: &Wall,
    jacket: &Jacket,
) -> Result<ThermalProfile, CoreError> {
    let c = &jacket.coolant;
    if !(wall.thickness_m > 0.0
        && wall.conductivity_w_mk > 0.0
        && jacket.mass_flow_kg_s > 0.0
        && jacket.channels > 0
        && jacket.channel_width_m > 0.0
        && jacket.channel_height_m > 0.0
        && c.density_kg_m3 > 0.0
        && c.cp_j_kgk > 0.0
        && c.viscosity_pa_s > 0.0
        && c.conductivity_w_mk > 0.0)
    {
        return Err(CoreError::OutOfRange(
            "cooling jacket: every dimension, property and flow must be positive".into(),
        ));
    }
    let p = &m.profile;
    let n = p.len();
    let rt = m.contour.throat_radius_m();
    let dt_throat = 2.0 * rt;
    let r_curv = 0.5 * (1.5 + 0.382) * rt;
    let pr_gas = gas.prandtl();
    let recovery = pr_gas.cbrt();
    // channel hydraulics (constant section)
    let (w, h) = (jacket.channel_width_m, jacket.channel_height_m);
    let a_ch = w * h;
    let dh = 2.0 * w * h / (w + h);
    let mdot_ch = jacket.mass_flow_kg_s / jacket.channels as f64;
    let re = mdot_ch * dh / (a_ch * c.viscosity_pa_s);
    let pr_c = c.cp_j_kgk * c.viscosity_pa_s / c.conductivity_w_mk;
    let h_c = 0.023 * re.powf(0.8) * pr_c.powf(0.4) * c.conductivity_w_mk / dh;
    let f_darcy = 0.316 * re.powf(-0.25);
    let v_c = mdot_ch / (c.density_kg_m3 * a_ch);

    let mut out = ThermalProfile {
        x_m: p.x_m.clone(),
        gas_h_w_m2k: vec![0.0; n],
        heat_flux_w_m2: vec![0.0; n],
        adiabatic_wall_k: vec![0.0; n],
        wall_gas_side_k: vec![0.0; n],
        wall_coolant_side_k: vec![0.0; n],
        coolant_k: vec![0.0; n],
        coolant_pressure_pa: vec![0.0; n],
        total_heat_w: 0.0,
    };
    let mut t_cool = jacket.inlet_temperature_k;
    let mut p_cool = jacket.inlet_pressure_pa;
    for k in (0..n).rev() {
        let mach = p.mach[k];
        let g = gas.gamma;
        let kk = 1.0 + (g - 1.0) / 2.0 * mach * mach;
        let t_aw =
            gas.chamber_temperature_k * (1.0 + recovery * (g - 1.0) / 2.0 * mach * mach) / kk;
        let mut t_wg = 0.5 * (t_aw + t_cool);
        let (mut hg, mut q) = (0.0, 0.0);
        for _ in 0..6 {
            hg = bartz(gas, dt_throat, r_curv, p.area_ratio[k], mach, t_wg);
            q = (t_aw - t_cool)
                / (1.0 / hg + wall.thickness_m / wall.conductivity_w_mk + 1.0 / h_c);
            t_wg = t_aw - q / hg;
        }
        out.gas_h_w_m2k[k] = hg;
        out.heat_flux_w_m2[k] = q;
        out.adiabatic_wall_k[k] = t_aw;
        out.wall_gas_side_k[k] = t_wg;
        out.wall_coolant_side_k[k] = t_cool + q / h_c;
        out.coolant_k[k] = t_cool;
        out.coolant_pressure_pa[k] = p_cool;
        if k > 0 {
            // heat picked up over the wall element between stations k-1 and k
            let (dx, r0, r1) = (p.x_m[k] - p.x_m[k - 1], p.r_m[k - 1], p.r_m[k]);
            let ds = (dx * dx + (r1 - r0).powi(2)).sqrt();
            let da = PI * (r0 + r1) * ds;
            let dq = q * da;
            out.total_heat_w += dq;
            t_cool += dq / (jacket.mass_flow_kg_s * c.cp_j_kgk);
            p_cool -= f_darcy * ds / dh * 0.5 * c.density_kg_m3 * v_c * v_c;
        }
    }
    Ok(out)
}

/// Where wall or coolant limits are exceeded (one entry per contiguous zone).
pub fn warnings(t: &ThermalProfile, wall: &Wall, jacket: &Jacket) -> Vec<ThermalWarning> {
    let mut out = Vec::new();
    let mut zone = |pred: &dyn Fn(usize) -> bool, msg: &dyn Fn(usize) -> String| {
        let mut k = 0;
        while k < t.x_m.len() {
            if pred(k) {
                let mut worst = k;
                while k < t.x_m.len() && pred(k) {
                    if t.wall_gas_side_k[k] > t.wall_gas_side_k[worst] {
                        worst = k;
                    }
                    k += 1;
                }
                out.push(ThermalWarning {
                    x_m: t.x_m[worst],
                    message: msg(worst),
                });
            }
            k += 1;
        }
    };
    zone(&|k| t.wall_gas_side_k[k] > wall.max_temperature_k, &|k| {
        format!(
            "{} wall reaches {:.0} K at x = {:.3} m (limit {:.0} K)",
            wall.name, t.wall_gas_side_k[k], t.x_m[k], wall.max_temperature_k
        )
    });
    zone(
        &|k| t.coolant_k[k] > jacket.coolant.max_temperature_k,
        &|k| {
            format!(
                "{} reaches {:.0} K at x = {:.3} m (limit {:.0} K)",
                jacket.coolant.name, t.coolant_k[k], t.x_m[k], jacket.coolant.max_temperature_k
            )
        },
    );
    if t.coolant_pressure_pa.iter().any(|&p| p <= 0.0) {
        out.push(ThermalWarning {
            x_m: t.x_m[0],
            message: "coolant pressure drop exceeds the inlet pressure".into(),
        });
    }
    out
}

/// Materials and coolants offered in the app (room-temperature properties).
pub mod presets {
    use super::{Coolant, Wall};
    /// CuCrZr (copper alloy liner, as in most regen chambers).
    pub const CUCRZR: Wall = Wall {
        thickness_m: 1.0e-3,
        conductivity_w_mk: 320.0,
        max_temperature_k: 800.0,
        name: "CuCrZr",
    };
    /// Inconel 718.
    pub const INCONEL_718: Wall = Wall {
        thickness_m: 1.0e-3,
        conductivity_w_mk: 11.4,
        max_temperature_k: 1000.0,
        name: "Inconel 718",
    };
    /// Stainless steel 316L.
    pub const SS316L: Wall = Wall {
        thickness_m: 1.0e-3,
        conductivity_w_mk: 16.3,
        max_temperature_k: 900.0,
        name: "SS 316L",
    };
    /// RP-1 (kerosene); coking limit ~ 560 K.
    pub const RP1: Coolant = Coolant {
        density_kg_m3: 810.0,
        cp_j_kgk: 2010.0,
        viscosity_pa_s: 1.6e-3,
        conductivity_w_mk: 0.12,
        max_temperature_k: 560.0,
        name: "RP-1",
    };
    /// Water (test stands); boiling at ~10 bar ≈ 453 K.
    pub const WATER: Coolant = Coolant {
        density_kg_m3: 997.0,
        cp_j_kgk: 4180.0,
        viscosity_pa_s: 8.9e-4,
        conductivity_w_mk: 0.6,
        max_temperature_k: 453.0,
        name: "Water",
    };
    /// Ethanol (75–100 %); boiling at ~20 bar ≈ 470 K.
    pub const ETHANOL: Coolant = Coolant {
        density_kg_m3: 789.0,
        cp_j_kgk: 2440.0,
        viscosity_pa_s: 1.07e-3,
        conductivity_w_mk: 0.17,
        max_temperature_k: 470.0,
        name: "Ethanol",
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// σ = 1 when the wall is at the free-stream stagnation temperature and M = 0;
    /// h scales with pc^0.8 and with (At/A)^0.9.
    #[test]
    fn bartz_scaling_laws() {
        let gas = HotGas {
            gamma: 1.2,
            molecular_weight_kg_per_kmol: 22.0,
            chamber_temperature_k: 3500.0,
            chamber_pressure_pa: 7e6,
            c_star_m_s: 1780.0,
        };
        let h1 = bartz(&gas, 0.1, 0.094, 1.0, 1.0, 800.0);
        let g2 = HotGas {
            chamber_pressure_pa: 14e6,
            ..gas
        };
        let h2 = bartz(&g2, 0.1, 0.094, 1.0, 1.0, 800.0);
        assert!((h2 / h1 - 2f64.powf(0.8)).abs() < 1e-12);
        let h3 = bartz(&gas, 0.1, 0.094, 4.0, 1.0, 800.0);
        assert!((h1 / h3 - 4f64.powf(0.9)).abs() < 1e-12);
        let k = 1.0f64;
        let sigma_ref = 1.0 / ((0.5 * k + 0.5f64).powf(0.68) * k.powf(0.12));
        assert!((sigma_ref - 1.0).abs() < 1e-15);
    }
}
