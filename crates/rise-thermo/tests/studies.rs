//! Study-tool checks against textbook results, using the embedded tables.

use rise_core::atmosphere::standard_atmosphere;
use rise_core::simulation::SimulationInput;
use rise_core::study::{monte_carlo, optimize_expansion, sweep, Metrics, Param, Trajectory};
use rise_thermo::TableThermo;

fn base() -> SimulationInput {
    SimulationInput {
        engine_name: "study".into(),
        throat_area_m2: 8e-4,
        exit_area_m2: 8.0 * 8e-4,
        chamber_pressure_pa: 7e6,
        ambient_pressure_pa: 101_325.0,
        mass_flow_kg_s: 5.0,
        characteristic_length_m: 1.0,
        contraction_ratio: 4.0,
        convergent_half_angle_deg: 30.0,
        divergent_half_angle_deg: 15.0,
        nozzle_length_method: "80_percent_bell".into(),
        oxidizer: Some("LOX".into()),
        fuel: Some("RP1".into()),
        mixture_ratio: Some(2.3),
        ..Default::default()
    }
}

/// Classical result: at a fixed altitude, thrust (and Isp) peak when the exit
/// pressure equals the ambient pressure. The optimizer must find that ε.
///
/// RISE's thrust is F_vac(ε) − pa·Ae with F_vac from the thermochemistry
/// source, while pe comes from the nozzle-flow profile (γ calibrated to the exit
/// Mach), so the two are not perfectly consistent: the optimum lands a few
/// percent from pe = pa. The Isp curve is flat there, so the test also checks
/// that the Isp given up by that offset is negligible (< 0.05 %).
#[test]
fn optimum_at_one_altitude_is_ideal_expansion() {
    let t = TableThermo::default();
    for h in [0.0, 5_000.0, 10_000.0] {
        let traj = Trajectory {
            points: vec![(h, 1.0)],
        };
        let o = optimize_expansion(&base(), &traj, 2.0, 200.0, &t).unwrap();
        let mut r = base();
        Param::ExpansionRatio.set(&mut r, o.expansion_ratio);
        let pe = rise_core::study::evaluate(&r, &t).unwrap().exit_pressure_pa;
        let pa = standard_atmosphere(h).pressure_pa;
        // the ε where the profile's pe equals pa exactly (bisection in ln ε)
        let pe_at = |eps: f64| {
            let mut r = base();
            Param::ExpansionRatio.set(&mut r, eps);
            rise_core::study::evaluate(&r, &t).unwrap()
        };
        let (mut lo, mut hi) = (2f64.ln(), 200f64.ln());
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if pe_at(mid.exp()).exit_pressure_pa > pa {
                lo = mid
            } else {
                hi = mid
            }
        }
        let ideal = pe_at(lo.exp());
        let rr = rise_core::study::model_for(
            &{
                let mut r = base();
                Param::ExpansionRatio.set(&mut r, lo.exp());
                r
            },
            &t,
            120,
        )
        .unwrap();
        let isp_ideal = traj.average_isp(&rr);
        let loss = (o.average_isp_s - isp_ideal) / isp_ideal;
        let _ = ideal;
        eprintln!(
            "VALIDATION|Studies: expansion-ratio optimizer|optimum at pe = pa for one altitude (Sutton ch. 3)|h = {:.0} km: eps* = {:.2} vs pe=pa at {:.2}; pe/pa = {:.4}; Isp gain over the pe=pa design {:+.4}%|{:.4}|0.05|{}",
            h / 1e3, o.expansion_ratio, lo.exp(), pe / pa, loss * 100.0, (pe / pa - 1.0).abs(), (pe / pa - 1.0).abs() < 0.05
        );
        assert!((pe / pa - 1.0).abs() < 0.05, "h {h}: pe/pa = {}", pe / pa);
        assert!(
            (-1e-9..5e-4).contains(&loss),
            "the optimum must be at least as good and the difference tiny: {loss}"
        );
    }
}

#[test]
fn ascent_optimum_lies_between_sea_level_and_vacuum_designs() {
    let t = TableThermo::default();
    let sl = optimize_expansion(
        &base(),
        &Trajectory {
            points: vec![(0.0, 1.0)],
        },
        2.0,
        200.0,
        &t,
    )
    .unwrap();
    let asc =
        optimize_expansion(&base(), &Trajectory::ascent(40_000.0, 40), 2.0, 200.0, &t).unwrap();
    eprintln!(
        "ascent optimum eps {:.2} (avg Isp {:.1} s) vs sea-level optimum {:.2}",
        asc.expansion_ratio, asc.average_isp_s, sl.expansion_ratio
    );
    assert!(asc.expansion_ratio > sl.expansion_ratio);
    assert!(asc.evaluations < 70);
}

/// Regression: a low-pressure LOX/LH2 engine whose flow separates at sea
/// level a little above its ideal ε. The separated-flow Isp is flat in ε, which fooled a plain
/// golden-section search into a plateau; the sea-level optimum must still be
/// the pe = pa design.
#[test]
fn optimizer_is_not_fooled_by_the_separated_plateau() {
    let t = TableThermo::default();
    let mut r = base();
    r.oxidizer = Some("LOX".into());
    r.fuel = Some("LH2".into());
    r.mixture_ratio = Some(4.0);
    r.chamber_pressure_pa = 3.5e6; // ideal ε inside the Rao table (4–100)
    let o = optimize_expansion(
        &r,
        &Trajectory {
            points: vec![(0.0, 1.0)],
        },
        2.0,
        200.0,
        &t,
    )
    .unwrap();
    Param::ExpansionRatio.set(&mut r, o.expansion_ratio);
    let pe = rise_core::study::evaluate(&r, &t).unwrap().exit_pressure_pa;
    assert!(
        (pe / 101_325.0 - 1.0).abs() < 0.05,
        "eps {} pe/pa {}",
        o.expansion_ratio,
        pe / 101_325.0
    );
}

#[test]
fn sweep_and_monte_carlo_behave() {
    let t = TableThermo::default();
    // vacuum Isp rises with ε
    let s = sweep(&base(), Param::ExpansionRatio, &[5.0, 10.0, 20.0, 40.0], &t);
    let isp: Vec<f64> = s
        .iter()
        .map(|(_, m)| m.as_ref().unwrap().vacuum_specific_impulse_s)
        .collect();
    assert!(isp.windows(2).all(|w| w[1] > w[0]), "{isp:?}");
    // Monte Carlo: reproducible with a seed, and a 1 % pc scatter gives ~1 % thrust scatter
    let a = monte_carlo(&base(), &[(Param::ChamberPressure, 0.01)], 300, 7, &t);
    let b = monte_carlo(&base(), &[(Param::ChamberPressure, 0.01)], 300, 7, &t);
    assert_eq!(a, b);
    let k = Metrics::NAMES
        .iter()
        .position(|n| *n == "vacuum_thrust_n")
        .unwrap();
    let st = rise_core::study::stats(&a.column(k));
    let cv = st.std / st.mean;
    eprintln!("VALIDATION|Studies: Monte Carlo|Linear propagation: 1 % σ on pc → 1 % σ on vacuum thrust|coefficient of variation {:.4} %|{:.4}|0.002|{}", cv * 100.0, (cv - 0.01).abs(), (cv - 0.01).abs() < 0.002);
    assert!((cv - 0.01).abs() < 0.002, "coefficient of variation {cv}");
}
