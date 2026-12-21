//! Nozzle-flow validation: the ideal-rocket model (constant γ, frozen
//! composition) against NASA CEA 3.3.4's frozen and shifting-equilibrium
//! expansion, at the nozzle exit. Needs NASA's files (skipped otherwise).
//!
//! The model takes γ, MW and Tc from CEA's chamber. With frozen chemistry the
//! only modelling difference left is γ(T) varying through the nozzle; with
//! equilibrium chemistry, recombination also releases heat. The tolerances
//! below are the measured spread plus margin, and are quoted in the
//! validation report.
#![cfg(feature = "cea")]

use rise_core::nozzle::{build_contour, ContourInput, NozzleKind};
use rise_core::performance::{
    axial_flow, effective_gamma, effective_gamma_from_mach, performance, Gas,
};
use rise_thermo::cea::CeaThermo;
use std::f64::consts::PI;
use std::path::PathBuf;

fn cea() -> Option<CeaThermo> {
    let dir = std::env::var_os("RISE_CEA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/cea")));
    if !dir.join("thermo.lib").is_file() {
        eprintln!("SKIPPED: NASA CEA files not found in {}", dir.display());
        return None;
    }
    Some(CeaThermo::load(&dir).unwrap())
}

const CASES: &[(&str, &str, f64)] = &[
    ("LOX", "LH2", 6.0),
    ("LOX", "RP1", 2.6),
    ("LOX", "CH4", 3.4),
    ("N2O4", "MMH", 2.0),
    ("N2O", "Ethanol", 5.0),
];

#[test]
fn ideal_model_vs_cea_exit_conditions() {
    let Some(cea) = cea() else { return };
    let mut worst = [[0.0f64; 4]; 6]; // [frozen, equilibrium, frozen calibrated, equilibrium calibrated] × [pe, Te, Me, Isp_vac]
    for &(ox, fu, mr) in CASES {
        for pc in [1e6, 5e6, 15e6] {
            for eps in [5.0, 15.0, 40.0, 90.0] {
                let rt = 0.05;
                let contour = build_contour(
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
                for (j, frozen) in [true, false].into_iter().enumerate() {
                    let r = cea.rocket(ox, fu, mr, pc, eps, frozen).unwrap();
                    for calibrated in [0usize, 1, 2] {
                        if calibrated == 2 && !r.exit.mach.is_finite() {
                            continue;
                        }
                        let gamma = if calibrated == 2 {
                            effective_gamma_from_mach(eps, r.exit.mach).unwrap()
                        } else if calibrated == 1 {
                            effective_gamma(eps, r.exit.pressure_pa / pc).unwrap()
                        } else if frozen {
                            r.chamber.gamma_frozen
                        } else {
                            r.chamber.gamma
                        };
                        let j = j + 2 * calibrated;
                        let gas = Gas {
                            gamma,
                            molecular_weight_kg_per_kmol: r.chamber.molecular_weight_kg_per_kmol,
                            chamber_temperature_k: r.chamber.temperature_k,
                            chamber_pressure_pa: pc,
                        };
                        let p = axial_flow(&contour, &gas).unwrap();
                        let n = p.len() - 1;
                        let isp = performance(&p, &contour, &gas, 0.0).specific_impulse_s;
                        let ours = [p.pressure_pa[n], p.temperature_k[n], p.mach[n], isp];
                        let theirs = [
                            r.exit.pressure_pa,
                            r.exit.temperature_k,
                            r.exit.mach,
                            r.isp_vac_s,
                        ];
                        for k in 0..4 {
                            if !theirs[k].is_finite() {
                                continue;
                            }
                            let e = ((ours[k] - theirs[k]) / theirs[k]).abs() * 100.0;
                            worst[j][k] = worst[j][k].max(e);
                        }
                    }
                }
            }
        }
    }
    let names = ["exit p", "exit T", "exit Mach", "Isp vac"];
    for (j, label) in [
        "frozen (chamber γ)",
        "equilibrium (chamber γs)",
        "frozen (exit-calibrated γ)",
        "equilibrium (exit-calibrated γ)",
        "frozen (Mach-calibrated γ)",
        "equilibrium (Mach-calibrated γ)",
    ]
    .iter()
    .enumerate()
    {
        eprintln!("ideal model vs CEA {label}, max % difference over 60 points:");
        for k in 0..4 {
            eprintln!("  {:10} {:.2}", names[k], worst[j][k]);
        }
    }
    // Bounds = measured maxima (2026-12-20) plus margin; see validation-report.md.
    let limits = [
        [35.0, 35.0, 9.0, 2.5],
        [50.0, 45.0, 13.0, 4.5],
        [0.01, 6.0, 2.5, 3.5],
        [0.01, 16.0, 3.0, 5.5],
        [5.5, 2.5, 0.01, 3.0],
        [8.5, 11.5, 0.01, 5.5],
    ];
    for (j, label) in [(4usize, "frozen"), (5, "equilibrium")] {
        for k in [0usize, 1, 3] {
            eprintln!(
                "VALIDATION|Nozzle: quasi-1D flow, γ calibrated to exit Mach ({label} CEA)|NASA CEA 3.3.4 rocket problem, 120 points (5 pairs × 3 pc × 4 ε)|max % difference in {}|{:.2}|{}|{}",
                names[k], worst[j][k], limits[j][k], worst[j][k] <= limits[j][k]
            );
        }
    }
    for j in 0..6 {
        for k in 0..4 {
            assert!(
                worst[j][k] <= limits[j][k],
                "case {j} {}: {:.3}% > {}%",
                names[k],
                worst[j][k],
                limits[j][k]
            );
        }
    }
    std::fs::write(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/nozzle_flow_vs_cea.txt"
        ),
        format!("{worst:?}"),
    )
    .ok();
}
