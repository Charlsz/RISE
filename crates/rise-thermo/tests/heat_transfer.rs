//! Heat-transfer validation: Bartz throat heat flux for the Space Shuttle Main
//! Engine main combustion chamber against published values.
//!
//! Published SSME MCC throat heat flux: a review of Cu–Cr–Nb liners (Minneci
//! et al. 2021) gives a range of 114–164 MW/m²; a CFD-RTE model validated
//! against SSME data gives 93 Btu/(in²·s) = 152 MW/m². The single value is the
//! reference here and the range is the context.
//! Bartz is an engineering correlation, usually quoted within ±30 % and
//! often over-predicting; the test requires the throat value within ±30 % of
//! 152 MW/m² (106–198 MW/m²).
//!
//! SSME design values (public): LOX/LH2, MR 6.0, chamber pressure ≈ 20.6 MPa
//! (≈ 3000 psia at 104.5 % power), throat diameter ≈ 0.262 m, nozzle area
//! ratio 69, chamber contraction ratio ≈ 2.96. Liner (NARloy-Z) hot-wall
//! temperature at the throat taken as 800 K.
//! Thermochemistry from the embedded tables (no NASA files needed).

use rise_core::engine::EngineModel;
use rise_core::simulation::{resolve_thermo, SimulationInput};
use rise_core::thermal::{gas_side_flux, hot_gas};
use rise_thermo::TableThermo;
use std::f64::consts::PI;

#[test]
fn ssme_throat_heat_flux_within_bartz_uncertainty() {
    let dt: f64 = 0.262;
    let at = PI * dt * dt / 4.0;
    let req = SimulationInput {
        engine_name: "SSME MCC".into(),
        throat_area_m2: at,
        exit_area_m2: 69.0 * at,
        chamber_pressure_pa: 20.6e6,
        ambient_pressure_pa: 0.0,
        mass_flow_kg_s: 470.0,
        characteristic_length_m: 0.9,
        contraction_ratio: 2.96,
        convergent_half_angle_deg: 25.0,
        divergent_half_angle_deg: 15.0,
        nozzle_length_method: "80_percent_bell".into(),
        oxidizer: Some("LOX".into()),
        fuel: Some("LH2".into()),
        mixture_ratio: Some(6.0),
        ..Default::default()
    };
    let resolved = resolve_thermo(&req, &TableThermo::default()).unwrap();
    let model = EngineModel::build(&req, &resolved, 400).unwrap();
    let gas = hot_gas(&model);
    let (h, q) = gas_side_flux(&model, &gas, 800.0);
    let k = model.contour.throat_index;
    let peak = q.iter().cloned().fold(0.0, f64::max);
    let kpeak = q.iter().position(|&v| v == peak).unwrap();
    let mw = |v: f64| v / 1e6;
    eprintln!(
        "SSME: Tc {:.0} K, c* {:.0} m/s, throat h_g {:.0} W/m²K, throat q {:.1} MW/m², peak q {:.1} MW/m² at x = {:.3} m (throat at 0)",
        gas.chamber_temperature_k, gas.c_star_m_s, h[k], mw(q[k]), mw(peak), model.contour.x_m[kpeak]
    );
    let reference = 152e6;
    let (lo, hi) = (0.7 * reference, 1.3 * reference);
    let dev = (q[k] / reference - 1.0).abs();
    eprintln!(
        "VALIDATION|Heat transfer: Bartz gas-side heat flux|SSME MCC throat: 152 MW/m² (CFD-RTE model; published range 114–164 MW/m²)|throat q = {:.1} MW/m² (LOX/LH2, MR 6, pc 20.6 MPa, Dt 0.262 m, wall 800 K)|{:.3}|0.30|{}",
        mw(q[k]), dev, dev < 0.30
    );
    assert!(
        q[k] > lo && q[k] < hi,
        "throat q {:.1} MW/m² outside [{:.0}, {:.0}]",
        mw(q[k]),
        mw(lo),
        mw(hi)
    );
    // the peak sits at or just upstream of the throat, as measured on real engines
    assert!(model.contour.x_m[kpeak] <= 0.0 && model.contour.x_m[kpeak] > -0.5 * dt);
}

/// Regenerative cooling of a small LOX/RP-1 engine with its RP-1 fuel: the
/// heat the coolant picks up equals ṁ·cp·ΔT (energy conservation), the
/// coolant warms monotonically towards the injector, and the hottest wall is
/// near the throat.
#[test]
fn regen_cooling_conserves_energy() {
    use rise_core::thermal::{presets, regen_cooling, warnings, Jacket};
    let at: f64 = 8e-4;
    let req = SimulationInput {
        engine_name: "small LOX/RP-1".into(),
        throat_area_m2: at,
        exit_area_m2: 8.0 * at,
        chamber_pressure_pa: 3e6,
        ambient_pressure_pa: 101_325.0,
        mass_flow_kg_s: 2.5,
        characteristic_length_m: 1.1,
        contraction_ratio: 4.0,
        convergent_half_angle_deg: 30.0,
        divergent_half_angle_deg: 15.0,
        nozzle_length_method: "80_percent_bell".into(),
        oxidizer: Some("LOX".into()),
        fuel: Some("RP1".into()),
        mixture_ratio: Some(2.3),
        ..Default::default()
    };
    let resolved = resolve_thermo(&req, &TableThermo::default()).unwrap();
    let model = EngineModel::build(&req, &resolved, 300).unwrap();
    let gas = hot_gas(&model);
    let fuel_flow = model.mass_flow_kg_s / (1.0 + 2.3);
    let jacket = Jacket {
        coolant: presets::RP1,
        mass_flow_kg_s: fuel_flow,
        inlet_temperature_k: 300.0,
        inlet_pressure_pa: 5e6,
        channels: 40,
        channel_width_m: 1.5e-3,
        channel_height_m: 2.5e-3,
    };
    let t = regen_cooling(&model, &gas, &presets::CUCRZR, &jacket).unwrap();
    let t_out = t.coolant_k[0];
    let balance = fuel_flow * presets::RP1.cp_j_kgk * (t_out - 300.0);
    eprintln!("VALIDATION|Heat transfer: regenerative-cooling march|Energy balance Q = ṁ·cp·ΔT|Q {:.1} kW vs {:.1} kW|{:.1e}|1e-9|{}", t.total_heat_w / 1e3, balance / 1e3, (t.total_heat_w / balance - 1.0).abs(), (t.total_heat_w / balance - 1.0).abs() < 1e-9);
    assert!(
        (t.total_heat_w / balance - 1.0).abs() < 1e-9,
        "{} vs {balance}",
        t.total_heat_w
    );
    for k in 1..t.x_m.len() {
        assert!(
            t.coolant_k[k - 1] >= t.coolant_k[k],
            "coolant flows from exit to injector"
        );
    }
    let hottest = (0..t.x_m.len())
        .max_by(|&a, &b| t.wall_gas_side_k[a].total_cmp(&t.wall_gas_side_k[b]))
        .unwrap();
    let rt = model.contour.throat_radius_m();
    eprintln!(
        "LOX/RP-1 regen: Q = {:.1} kW, coolant {:.0} → {:.0} K, Δp {:.2} bar, hottest wall {:.0} K at x = {:.4} m, warnings: {:?}",
        t.total_heat_w / 1e3, 300.0, t_out, (t.coolant_pressure_pa[t.x_m.len() - 1] - t.coolant_pressure_pa[0]) / 1e5,
        t.wall_gas_side_k[hottest], t.x_m[hottest], warnings(&t, &presets::CUCRZR, &jacket)
    );
    assert!(
        t.x_m[hottest].abs() < 2.0 * rt,
        "hottest wall at x = {}",
        t.x_m[hottest]
    );
}
