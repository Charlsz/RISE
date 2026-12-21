//! Speed budget: contour + quasi-1D flow at 200 stations in under 1 ms.
use rise_core::nozzle::{build_contour, ContourInput, NozzleKind};
use rise_core::performance::{altitude_sweep, axial_flow, Gas};
use std::time::Instant;

#[test]
fn contour_and_flow_at_200_stations_under_1_ms() {
    let input = ContourInput {
        throat_radius_m: 0.0159,
        expansion_ratio: 6.0,
        contraction_ratio: 5.0,
        chamber_volume_m3: 0.762 * 0.0008,
        convergent_half_angle_deg: 30.0,
        kind: NozzleKind::Bell { fraction: 0.8 },
    };
    let gas = Gas {
        gamma: 1.15,
        molecular_weight_kg_per_kmol: 10.0,
        chamber_temperature_k: 2900.0,
        chamber_pressure_pa: 2e6,
    };
    let runs = 2000;
    let t = Instant::now();
    let mut acc = 0.0;
    for _ in 0..runs {
        let c = build_contour(&input, 200).unwrap();
        let p = axial_flow(&c, &gas).unwrap();
        acc += p.mach[p.len() - 1];
    }
    let per_run_ms = t.elapsed().as_secs_f64() * 1e3 / runs as f64;
    let c = build_contour(&input, 200).unwrap();
    eprintln!(
        "contour + flow: {per_run_ms:.4} ms per run, {} stations (checksum {acc:.3})",
        c.len()
    );
    assert!((195..=215).contains(&c.len()), "{}", c.len());
    if !cfg!(debug_assertions) {
        assert!(per_run_ms < 1.0, "{per_run_ms} ms");
    }
    let p = axial_flow(&c, &gas).unwrap();
    assert_eq!(altitude_sweep(&p, &c, &gas, 100_000.0, 101).len(), 101);
}
