//! The NASA and SpaceX engine files against published performance.
//!
//! RISE computes an ideal engine: complete combustion, no wall friction, no
//! propellant spent on turbines. Real engines are below that, so every
//! prediction should be a little *high*: by a few percent for engines that burn
//! all their propellant in the main chamber, and more for gas-generator engines.

use rise_core::engine::EngineModel;
use rise_core::simulation::run_simulation;
use rise_io::config::load_engine_config;
use rise_thermo::TableThermo;
use std::path::PathBuf;

struct Published {
    file: &'static str,
    name: &'static str,
    /// Ambient pressure of the published figures, Pa.
    ambient: f64,
    /// Thrust, N (`None`: published for another rating than the file's).
    thrust: Option<f64>,
    isp: f64,
    /// Largest accepted Isp excess: ideal minus real.
    limit: f64,
}

const SEA_LEVEL: f64 = 101_325.0;
const LBF: f64 = 4.448_222;

const ENGINES: &[Published] = &[
    Published {
        file: "nasa_rs25",
        name: "RS-25, vacuum",
        ambient: 0.0,
        thrust: Some(512_300.0 * LBF),
        isp: 452.3,
        limit: 0.05,
    },
    Published {
        file: "nasa_rs25",
        name: "RS-25, sea level",
        ambient: SEA_LEVEL,
        thrust: Some(418_000.0 * LBF),
        isp: 366.0,
        limit: 0.08,
    },
    Published {
        file: "nasa_rl10a_3_3a",
        name: "RL10A-3-3A, vacuum",
        ambient: 0.0,
        thrust: Some(16_500.0 * LBF),
        isp: 444.4,
        limit: 0.08,
    },
    Published {
        file: "nasa_j2",
        name: "J-2 (gas generator), vacuum",
        ambient: 0.0,
        thrust: Some(230_000.0 * LBF),
        isp: 421.0,
        limit: 0.16,
    },
    Published {
        file: "nasa_f1",
        name: "F-1 (gas generator), vacuum",
        ambient: 0.0,
        thrust: Some(1_746_000.0 * LBF),
        isp: 304.0,
        limit: 0.16,
    },
    Published {
        file: "nasa_f1",
        name: "F-1 (gas generator), sea level",
        ambient: SEA_LEVEL,
        thrust: Some(1_522_000.0 * LBF),
        isp: 263.0,
        limit: 0.16,
    },
    Published {
        file: "spacex_merlin_1d",
        name: "Merlin 1D 2013 (gas generator), vacuum",
        ambient: 0.0,
        thrust: Some(6_672_000.0 / 9.0),
        isp: 311.0,
        limit: 0.16,
    },
    Published {
        file: "spacex_merlin_1d",
        name: "Merlin 1D 2013 (gas generator), sea level",
        ambient: SEA_LEVEL,
        thrust: Some(5_885_000.0 / 9.0),
        isp: 282.0,
        limit: 0.16,
    },
    Published {
        file: "spacex_merlin_vacuum",
        name: "Merlin Vacuum (gas generator), vacuum",
        ambient: 0.0,
        thrust: None,
        isp: 348.0,
        limit: 0.16,
    },
    Published {
        file: "spacex_raptor",
        name: "Raptor 2019, sea level",
        ambient: SEA_LEVEL,
        thrust: Some(185_000.0 * 9.80665),
        isp: 330.0,
        limit: 0.08,
    },
];

fn model(file: &str) -> EngineModel {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../configs/engines")
        .join(format!("{file}.yaml"));
    let request = load_engine_config(&path).unwrap();
    let result = run_simulation(&request, &TableThermo::default()).unwrap();
    EngineModel::build(&request, &result.resolved, 200).unwrap()
}

#[test]
fn predictions_are_ideal_and_close_to_published_figures() {
    let mut failures = Vec::new();
    for e in ENGINES {
        let p = model(e.file).performance(e.ambient);
        let excess = p.specific_impulse_s / e.isp - 1.0;
        let thrust = match e.thrust {
            Some(t) => format!(
                "thrust {:.0} vs {:.0} kN ({:+.1} %)",
                p.thrust_n / 1e3,
                t / 1e3,
                (p.thrust_n / t - 1.0) * 100.0
            ),
            None => "thrust not comparable".into(),
        };
        let thrust_ok = e.thrust.is_none_or(|t| (p.thrust_n / t - 1.0).abs() < 0.10);
        let ok = excess > 0.0 && excess < e.limit && thrust_ok && !p.separated;
        eprintln!(
            "VALIDATION|Real engines|{}|Isp {:.1} vs {:.1} s, {thrust}|{:+.3}|0 to +{}|{ok}",
            e.name, p.specific_impulse_s, e.isp, excess, e.limit
        );
        if !ok {
            failures.push(e.name);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// Upper-stage nozzles separate at sea level; booster and sustainer engines,
/// which are started on the ground, must not.
#[test]
fn separation_at_sea_level_matches_practice() {
    for (file, separates) in [
        ("nasa_rs25", false),
        ("nasa_f1", false),
        ("spacex_merlin_1d", false),
        ("spacex_raptor", false),
        ("nasa_j2", true),
        ("nasa_rl10a_3_3a", true),
        ("spacex_merlin_vacuum", true),
    ] {
        assert_eq!(
            model(file).performance(SEA_LEVEL).separated,
            separates,
            "{file}"
        );
    }
}

/// The 2D nozzle solution on every engine: it exists on a coarse and a fine
/// grid, passes the choked mass flow, and loses about 1 % of the ideal thrust
/// because the flow does not leave exactly along the axis.
#[test]
fn nozzle_solution_works_for_every_engine() {
    let mut losses = Vec::new();
    for file in [
        "nasa_rs25",
        "nasa_f1",
        "nasa_j2",
        "nasa_rl10a_3_3a",
        "spacex_merlin_1d",
        "spacex_merlin_vacuum",
        "spacex_raptor",
    ] {
        let m = model(file);
        let ideal = rise_core::performance::performance(&m.profile, &m.contour, &m.gas, 0.0);
        for cells in [16, 64] {
            let f = rise_core::jet::march_nozzle(&m.contour, &m.gas, cells).unwrap();
            let (mdot, thrust) = f.integrals(f.x_m.len() - 1);
            assert!((mdot / ideal.mass_flow_kg_s - 1.0).abs() < 1e-4, "{file}");
            losses.push(1.0 - thrust / ideal.thrust_n);
        }
    }
    let lo = losses.iter().copied().fold(f64::MAX, f64::min);
    let hi = losses.iter().copied().fold(f64::MIN, f64::max);
    let ok = lo > 0.003 && hi < 0.015;
    eprintln!("VALIDATION|Exhaust: 2D nozzle marching|Thrust loss of 80 % bells to flow divergence, seven engines (typically about 1 %)|{:.2} to {:.2} %|{hi:.4}|0.003 to 0.015|{ok}", lo * 100.0, hi * 100.0);
    assert!(ok, "{lo} {hi}");
}
