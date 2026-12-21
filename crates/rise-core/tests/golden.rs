//! Parity with RISE 1.x (Python): run each recorded transient through the Rust
//! port with exactly the inputs Python used, and compare every sampled state.
//!
//! Golden files: research/reference_cases/golden/*.json
//! (made by tools/golden/export_golden.py).

use rise_core::transient::{compute_transient, TransientInput};
use serde_json::Value;
use std::path::PathBuf;

/// Relative tolerance for transient values. Python and Rust both call the
/// platform's libm, so results are expected to agree to the last few bits;
/// 1e-9 leaves room for a different libm without hiding real bugs.
const REL_TOL: f64 = 1e-9;

pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../research/reference_cases/golden")
}

fn golden_files() -> Vec<(String, Value)> {
    let mut out: Vec<_> = std::fs::read_dir(golden_dir())
        .expect("golden dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                serde_json::from_str(&text).unwrap(),
            )
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(out.len() >= 5, "golden files missing in {:?}", golden_dir());
    out
}

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64()
        .unwrap_or_else(|| panic!("missing number {k}"))
}

fn opt(v: &Value, k: &str) -> Option<f64> {
    v[k].as_f64()
}

fn close(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= REL_TOL * a.abs().max(b.abs()).max(1e-12)
}

#[test]
fn transients_match_python() {
    let mut checked = 0;
    let mut overall = 0.0_f64;
    for (name, g) in golden_files() {
        let t = &g["transient"];
        if t.is_null() {
            continue;
        }
        let i = &t["inputs"];
        let input = TransientInput {
            initial_chamber_pressure_pa: f(i, "initial_chamber_pressure_pa"),
            mass_flow_in_kg_s: f(i, "mass_flow_in_kg_s"),
            ambient_pressure_pa: f(i, "ambient_pressure_pa"),
            throat_area_m2: f(i, "throat_area_m2"),
            exit_area_m2: f(i, "exit_area_m2"),
            chamber_volume_m3: f(i, "chamber_volume_m3"),
            gamma: f(i, "gamma"),
            molecular_weight_kg_per_kmol: f(i, "molecular_weight_kg_per_kmol"),
            chamber_temperature_k: f(i, "chamber_temperature_k"),
            burn_time_s: f(i, "burn_time_s"),
            time_step_s: f(i, "time_step_s"),
            propellant_mass_kg: opt(i, "propellant_mass_kg"),
            min_chamber_pressure_pa: opt(i, "min_chamber_pressure_pa"),
        };
        let s = compute_transient(&input).unwrap();
        assert_eq!(
            s.len() as u64,
            t["n_states"].as_u64().unwrap(),
            "{name}: number of states"
        );

        let series: [(&str, &Vec<f64>); 6] = [
            ("time_s", &s.time_s),
            ("chamber_pressure_pa", &s.chamber_pressure_pa),
            ("mass_flow_kg_s", &s.mass_flow_kg_s),
            ("thrust_n", &s.thrust_n),
            ("specific_impulse_s", &s.specific_impulse_s),
            ("remaining_propellant_kg", &s.remaining_propellant_kg),
        ];
        let indices: Vec<usize> = t["indices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap() as usize)
            .collect();
        let mut worst = 0.0_f64;
        for (key, ours) in series {
            let theirs = t[key].as_array().unwrap();
            for (k, &idx) in indices.iter().enumerate() {
                let (a, b) = (ours[idx], theirs[k].as_f64().unwrap());
                if a != b {
                    worst = worst.max((a - b).abs() / a.abs().max(b.abs()));
                }
                assert!(close(a, b), "{name}: {key}[{idx}] rust={a:e} python={b:e}");
            }
        }
        eprintln!(
            "{name}: {} states, worst relative difference {worst:e}",
            s.len()
        );
        overall = overall.max(worst);
        checked += 1;
    }
    eprintln!("VALIDATION|1.x transient port|RISE 1.0.0 (Python) golden runs|{checked} transient cases, every exported state compared|{overall:.1e}|1e-9 rel.|{}", checked >= 4 && overall < 1e-9);
    assert!(
        checked >= 4,
        "expected at least 4 transient cases, got {checked}"
    );
}
