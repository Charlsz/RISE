//! Runs the real `rise` binary.
//!
//! - Manual-thermochemistry cases: stdout must equal RISE 1.x's byte for byte.
//! - CEA cases: thrust and Isp must agree with RISE 1.x (live RocketCEA)
//!   within the table accuracy budget.
//! - Plots, flags and errors behave as documented.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rise(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rise"))
        .args(args)
        .output()
        .unwrap()
}

fn golden(name: &str) -> Value {
    let p = root().join(format!("research/reference_cases/golden/{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn config(g: &Value) -> String {
    root()
        .join(g["config"].as_str().unwrap())
        .to_string_lossy()
        .into_owned()
}

fn number_after(text: &str, label: &str) -> f64 {
    let line = text
        .lines()
        .find(|l| l.starts_with(label))
        .unwrap_or_else(|| panic!("no {label}"));
    line[label.len()..]
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn manual_cases_print_exactly_what_python_printed() {
    for name in [
        "manual_steady_only",
        "manual_thermo_depletion",
        "manual_thermo_min_pressure",
    ] {
        let g = golden(name);
        let out = rise(&["--config", &config(&g), "--no-plots"]);
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let expected = format!("{}\n", g["console"].as_str().unwrap());
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected, "{name}");
    }
}

#[test]
fn cea_cases_agree_with_live_cea_within_table_accuracy() {
    // name, max % difference for thrust and Isp, whether a condensation warning is expected.
    // LOX/LH2 at the default MR = 1.0 is very fuel-rich: its exhaust cools to
    // ~316 K, right at the onset of water condensation, where CEA's exit Mach
    // jumps (see research-log.md). The table must say so, and is allowed a
    // larger error there.
    for (name, tol, warns) in [
        ("pressure_fed_test", 0.2, false),
        ("cea_lox_rp1_overrides", 0.2, false),
        ("cea_lox_lh2_default_mr", 2.0, true),
    ] {
        let g = golden(name);
        let out = rise(&["--config", &config(&g), "--no-plots", "--thermo", "tables"]);
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stderr.contains("warning: The exhaust starts to condense"),
            warns,
            "{name}: {stderr}"
        );
        let ours = String::from_utf8(out.stdout).unwrap();
        let theirs = g["console"].as_str().unwrap();
        for label in ["Thrust:", "Specific impulse:"] {
            let (a, b) = (number_after(&ours, label), number_after(theirs, label));
            let pct = ((a - b) / b * 100.0).abs();
            eprintln!("{name} {label} rust(tables)={a} python(live CEA)={b} diff={pct:.4}%");
            assert!(pct <= tol, "{name} {label} differs by {pct:.4}%");
        }
    }
}

/// With NASA CEA (ADR-003) the CEA cases print what RISE 1.x printed: the same
/// text, and every number within 1e-6 relative (CEA 3.3.4 vs CEA2 differ at
/// about 1e-8 here). Skipped when NASA's files aren't in vendor/cea (CI).
#[test]
fn cea_cases_print_exactly_what_python_printed_with_nasa_cea() {
    let dir = root().join("vendor/cea");
    if !dir.join("thermo.lib").is_file() {
        eprintln!("SKIPPED: no NASA CEA files in {}", dir.display());
        return;
    }
    for name in [
        "pressure_fed_test",
        "cea_lox_rp1_overrides",
        "cea_lox_lh2_default_mr",
    ] {
        let g = golden(name);
        let out = Command::new(env!("CARGO_BIN_EXE_rise"))
            .args(["--config", &config(&g), "--no-plots", "--thermo", "cea"])
            .env("RISE_CEA_DIR", &dir)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}: {stderr}");
        assert!(stderr.is_empty(), "{name}: unexpected warning: {stderr}");
        let ours = String::from_utf8(out.stdout).unwrap();
        let theirs = g["console"].as_str().unwrap();
        let (a, b): (Vec<&str>, Vec<&str>) = (
            ours.split_whitespace().collect(),
            theirs.split_whitespace().collect(),
        );
        assert_eq!(a.len(), b.len(), "{name}:\n{ours}");
        for (x, y) in a.iter().zip(&b) {
            match (x.parse::<f64>(), y.parse::<f64>()) {
                (Ok(u), Ok(v)) => assert!(
                    (u - v).abs() <= 1e-6 * v.abs().max(1e-3),
                    "{name}: {x} vs {y}"
                ),
                _ => assert_eq!(x, y, "{name}"),
            }
        }
    }
}

#[test]
fn writes_three_svg_plots() {
    let dir = std::env::temp_dir().join(format!("rise-cli-test-{}", std::process::id()));
    let g = golden("pressure_fed_test");
    let out = rise(&[
        "--config",
        &config(&g),
        "--output-dir",
        dir.to_str().unwrap(),
    ]);
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.ends_with(&format!("\nPlots saved to: {}\n", dir.display())));
    for f in ["chamber_pressure.svg", "thrust.svg", "mass_flow.svg"] {
        let p: &Path = &dir.join(f);
        let svg = std::fs::read_to_string(p).unwrap();
        assert!(
            svg.starts_with("<svg") && svg.len() < 200_000,
            "{f}: {} bytes",
            svg.len()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn usage_and_errors() {
    let out = rise(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("required: --config"));

    let out = rise(&["--help"]);
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("--no-plots"));

    let g = golden("invalid_negative_pressure");
    let out = rise(&["--config", &config(&g)]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("chamber_pressure_pa: Input should be greater than 0"));

    let out = rise(&["--config", "does/not/exist.yaml"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Cannot read engine config"));
}
