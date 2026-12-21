//! End-to-end parity with RISE 1.x for every golden case:
//! YAML → validation → simulation → console text.
//!
//! The thermochemistry Python resolved (CEA and overrides) is fed in
//! directly with `run_with_thermo`, so this test checks everything except
//! the CEA tables, which `rise-thermo/tests/accuracy.rs` covers.

use rise_core::simulation::{resolve_thermo, run_with_thermo, NoThermo, ResolvedThermo};
use rise_io::config::{load_engine_config, ConfigError};
use rise_io::presenter::present;
use serde_json::Value;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn golden() -> Vec<(String, Value)> {
    let dir = root().join("research/reference_cases/golden");
    let mut out: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
            (p.file_stem().unwrap().to_string_lossy().into_owned(), v)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    a == b || (a - b).abs() <= tol * a.abs().max(b.abs())
}

/// Python's message without the path and with Pydantic's tuple locations
/// turned into plain names: "('x',): msg" → "x: msg", "(): msg" → "msg".
fn python_items(message: &str) -> Vec<String> {
    message
        .lines()
        .skip(1)
        .map(|l| {
            let item = l.trim_start_matches("  - ");
            if let Some(rest) = item.strip_prefix("(): ") {
                rest.to_owned()
            } else if let Some(rest) = item.strip_prefix("('") {
                rest.replacen("',): ", ": ", 1)
            } else {
                item.to_owned()
            }
        })
        .collect()
}

#[test]
fn every_golden_case_matches_python() {
    let cases = golden();
    assert!(cases.len() >= 10, "expected the full golden set");
    let mut matched = 0;
    let mut worst = 0.0_f64;
    for (name, g) in cases {
        let path = root().join(g["config"].as_str().unwrap());
        let loaded = load_engine_config(&path);

        if let Some(err) = g.get("error") {
            let msg = err["message"].as_str().unwrap();
            if msg.starts_with("Invalid engine config") {
                let e = loaded.expect_err(&name);
                let ConfigError::Invalid { errors, .. } = &e else {
                    panic!("{name}: {e}")
                };
                let ours: Vec<String> = errors
                    .iter()
                    .map(|fe| match fe.field {
                        Some(f) => format!("{f}: {}", fe.message),
                        None => fe.message.clone(),
                    })
                    .collect();
                assert_eq!(ours, python_items(msg), "{name}");
            } else {
                // Fails in the use case, after the config loaded fine.
                let input = loaded.unwrap();
                let e = resolve_thermo(&input, &NoThermo).expect_err(&name);
                assert_eq!(e.to_string(), msg, "{name}");
            }
            eprintln!("{name}: error matches");
            continue;
        }

        let input = loaded.unwrap_or_else(|e| panic!("{name}: {e}"));
        let r = &g["resolved"];
        let resolved = ResolvedThermo {
            gamma: r["gamma"].as_f64().or(input.gamma).unwrap_or(1.0),
            molecular_weight_kg_per_kmol: r["molecular_weight_kg_per_kmol"]
                .as_f64()
                .or(input.molecular_weight_kg_per_kmol)
                .unwrap_or(1.0),
            chamber_temperature_k: r["chamber_temperature_k"]
                .as_f64()
                .or(input.chamber_temperature_k)
                .unwrap_or(1.0),
            exit_velocity_m_s: r["exit_velocity_m_s"].as_f64().unwrap(),
            exit_pressure_pa: r["exit_pressure_pa"].as_f64().unwrap(),
            note: None,
            exit_mach: None,
        };
        let result = run_with_thermo(&input, &resolved).unwrap();

        let st = &g["steady"];
        for (k, ours) in [
            ("expansion_ratio", result.expansion_ratio),
            ("thrust_n", result.thrust_n),
            ("specific_impulse_s", result.specific_impulse_s),
        ] {
            let theirs = st[k].as_f64().unwrap();
            worst = worst.max((ours - theirs).abs() / theirs.abs().max(f64::MIN_POSITIVE));
            assert!(
                close(ours, theirs, 1e-13),
                "{name}: {k} rust={ours} python={theirs}"
            );
        }
        let geo = &g["geometry"];
        let gr = result.geometry;
        for (k, ours) in [
            ("throat_diameter_m", gr.throat_diameter_m),
            ("throat_radius_m", gr.throat_radius_m),
            ("chamber_volume_m3", gr.chamber_volume_m3),
            ("chamber_diameter_m", gr.chamber_diameter_m),
            ("chamber_length_m", gr.chamber_length_m),
            ("converging_length_m", gr.converging_length_m),
            ("diverging_length_m", gr.diverging_length_m),
            ("exit_diameter_m", gr.exit_diameter_m),
            ("expansion_ratio", gr.expansion_ratio),
        ] {
            let theirs = geo[k].as_f64().unwrap();
            worst = worst.max((ours - theirs).abs() / theirs.abs().max(f64::MIN_POSITIVE));
            assert!(
                close(ours, theirs, 1e-13),
                "{name}: geometry {k} rust={ours} python={theirs}"
            );
        }
        assert_eq!(
            present(&result),
            g["console"].as_str().unwrap(),
            "{name}: console text"
        );
        eprintln!("{name}: steady, geometry and console text match");
        matched += 1;
    }
    eprintln!("VALIDATION|1.x steady point, geometry, config validation and console text|RISE 1.0.0 (Python) golden runs|{matched} cases match; console text and error messages identical|{worst:.1e}|1e-13 rel.|{}", worst < 1e-13);
}
