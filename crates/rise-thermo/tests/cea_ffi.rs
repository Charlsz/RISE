//! NASA CEA 3.3.4 (C API) against RocketCEA 1.2.2 (CEA2) at the same 2000
//! sample points the tables are tested on, for all five propellant pairs.
//!
//! Needs NASA's files (tools/cea/fetch_cea.py). Looked for in $RISE_CEA_DIR,
//! then <repo>/vendor/cea. Skipped, with a message, when they're absent (CI).
#![cfg(feature = "cea")]

use rise_core::simulation::ThermoProvider;
use rise_thermo::cea::CeaThermo;
use serde_json::Value;
use std::path::PathBuf;

fn cea() -> Option<CeaThermo> {
    let dir = std::env::var_os("RISE_CEA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/cea")));
    if !dir.join("thermo.lib").is_file() {
        eprintln!("SKIPPED: NASA CEA files not found in {}", dir.display());
        return None;
    }
    Some(CeaThermo::load(&dir).expect("load NASA CEA"))
}

#[test]
fn matches_rocketcea_for_all_pairs() {
    let Some(cea) = cea() else { return };
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/cea_samples.json"
    ))
    .unwrap();
    let data: Value = serde_json::from_str(&text).unwrap();
    let keys = ["gamma", "mw", "tc_k", "isp_vac_s", "exit_mach"];
    let mut max = [0.0f64; 5];
    let (mut n, mut noted) = (0, 0);
    let mut worst = vec![String::new(); 5];
    for s in data["samples"].as_array().unwrap() {
        let (ox, fu) = (s["oxidizer"].as_str().unwrap(), s["fuel"].as_str().unwrap());
        let (pc, mr, eps) = (
            s["pc_pa"].as_f64().unwrap(),
            s["mr"].as_f64().unwrap(),
            s["eps"].as_f64().unwrap(),
        );
        let p = cea
            .evaluate(ox, fu, Some(mr), pc, eps)
            .unwrap_or_else(|e| panic!("{ox}/{fu}: {e}"));
        let ours = [
            p.gamma,
            p.molecular_weight_kg_per_kmol,
            p.chamber_temperature_k,
            p.isp_vac_s,
            p.exit_mach,
        ];
        if p.note.is_some() {
            noted += 1;
        }
        for k in 0..5 {
            if k == 4 && p.note.is_some() {
                continue; // exit Mach undefined at the ice/liquid point
            }
            let theirs = s[keys[k]].as_f64().unwrap();
            let e = ((ours[k] - theirs) / theirs).abs() * 100.0;
            if e > max[k] {
                max[k] = e;
                worst[k] = format!(
                    "{ox}/{fu} MR {mr:.3} Pc {:.2} MPa eps {eps:.1}: {:.5} vs {theirs:.5}",
                    pc / 1e6,
                    ours[k]
                );
            }
        }
        n += 1;
    }
    eprintln!("NASA CEA 3.3.4 vs RocketCEA, {n} points ({noted} with undefined exit Mach), max % difference:");
    for k in 0..5 {
        eprintln!("  {:10} {:.5}   ({})", keys[k], max[k], worst[k]);
    }
    assert_eq!(n, 2000);
    for (k, limit) in [0.01, 0.01, 0.01, 0.01, 0.05].iter().enumerate() {
        eprintln!(
            "VALIDATION|Thermochemistry: NASA CEA 3.3.4 C API|RocketCEA 1.2 (CEA Fortran), {n} random points, 8 propellant pairs|max % difference in {}|{:.5}|{limit}|{}",
            keys[k], max[k], max[k] <= *limit
        );
        assert!(
            max[k] <= *limit,
            "{} differs by {:.4}% > {limit}%: {}",
            keys[k],
            max[k],
            worst[k]
        );
    }
}

#[test]
fn bad_names_and_points_are_errors() {
    let Some(cea) = cea() else { return };
    assert!(cea
        .evaluate("LOX", "Unobtainium", Some(2.0), 2e6, 10.0)
        .unwrap_err()
        .contains("unknown propellant"));
    assert!(cea.evaluate("LOX", "LH2", Some(-1.0), 2e6, 10.0).is_err());
}
