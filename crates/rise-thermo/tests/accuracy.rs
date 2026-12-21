//! Interpolation error against direct CEA calls at 2000 random off-grid
//! points (tests/data/cea_samples.json, from tools/thermo_tables/sample_check.py).
//!
//! The bounds below are the documented accuracy of the tables. Run with
//! `--nocapture` to print the full error statistics.

use rise_thermo::{Interpolation, TableThermo};
use serde_json::Value;

struct Stats {
    max: f64,
    sum: f64,
    n: usize,
    values: Vec<f64>,
}

impl Stats {
    fn new() -> Self {
        Self {
            max: 0.0,
            sum: 0.0,
            n: 0,
            values: Vec::new(),
        }
    }
    fn add(&mut self, ours: f64, cea: f64) {
        let e = ((ours - cea) / cea).abs() * 100.0;
        self.max = self.max.max(e);
        self.sum += e;
        self.n += 1;
        self.values.push(e);
    }
    fn p99(&mut self) -> f64 {
        self.values.sort_by(|a, b| a.partial_cmp(b).unwrap());
        self.values[(self.values.len() as f64 * 0.99) as usize - 1]
    }
}

fn run(kind: Interpolation) -> (Vec<(&'static str, Stats)>, Stats) {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/cea_samples.json"
    ))
    .unwrap();
    let data: Value = serde_json::from_str(&text).unwrap();
    let th = TableThermo::new(kind);
    let mut stats = vec![
        ("gamma", Stats::new()),
        ("mw", Stats::new()),
        ("tc_k", Stats::new()),
        ("isp_vac_s", Stats::new()),
        ("exit_mach", Stats::new()),
    ];
    // Exit-Mach error at points the table flags as crossing a condensation step.
    let mut flagged = Stats::new();
    for s in data["samples"].as_array().unwrap() {
        let p = th
            .lookup(
                s["oxidizer"].as_str().unwrap(),
                s["fuel"].as_str().unwrap(),
                s["mr"].as_f64(),
                s["pc_pa"].as_f64().unwrap(),
                s["eps"].as_f64().unwrap(),
            )
            .unwrap();
        let ours = [
            p.gamma,
            p.molecular_weight_kg_per_kmol,
            p.chamber_temperature_k,
            p.isp_vac_s,
            p.exit_mach,
        ];
        for (k, (name, st)) in stats.iter_mut().enumerate() {
            let cea = s[*name].as_f64().unwrap();
            if *name == "exit_mach" && p.note.is_some() {
                flagged.add(ours[k], cea);
            } else {
                st.add(ours[k], cea);
            }
        }
    }
    (stats, flagged)
}

fn report(label: &str, stats: &mut [(&'static str, Stats)]) {
    eprintln!("{label}: percent error vs CEA (mean / p99 / max)");
    for (name, st) in stats.iter_mut() {
        let mean = st.sum / st.n as f64;
        let p99 = st.p99();
        eprintln!("  {name:10} {mean:.4} / {p99:.4} / {:.4}", st.max);
    }
}

#[test]
fn table_accuracy_within_documented_bounds() {
    let (mut linear, _) = run(Interpolation::Linear);
    report("linear", &mut linear);
    let (mut cubic, mut flagged) = run(Interpolation::Cubic);
    report(
        "cubic (default), exit_mach only where not flagged",
        &mut cubic,
    );
    let total = cubic[0].1.n;
    let p99_flagged = if flagged.n > 0 { flagged.p99() } else { 0.0 };
    eprintln!(
        "condensation-flagged: {} of {total} samples; their exit_mach error mean {:.3}% / max {:.3}% (p99 {:.3}%)",
        flagged.n,
        if flagged.n > 0 { flagged.sum / flagged.n as f64 } else { 0.0 },
        flagged.max,
        p99_flagged
    );
    // The flag must stay rare, or it stops meaning anything.
    assert!(
        flagged.n * 100 <= total * 5,
        "too many flagged samples: {}",
        flagged.n
    );

    // Documented bounds for the default (cubic) scheme, in percent:
    // (name, p99 bound, max bound). Set from measured values with margin.
    //
    // CEA itself is discontinuous at phase changes, and no smooth table can
    // follow a step:
    // - exit Mach jumps where water starts to condense (exit T ~300 K) and
    //   spikes where ice and liquid coexist (273.15 K), e.g. LOX/LH2 Pc 4.33 MPa,
    //   MR 1.6: M = 5.79 at eps 56, 6.71 at eps 56.7, 5.82 at eps 58. The table
    //   flags those points (ThermoPoint::note), so the exit-Mach bound applies
    //   only where it doesn't.
    // - gamma steps where solid carbon stops forming in very fuel-rich
    //   mixtures, e.g. N2O/Ethanol MR 1.22 -> 1.25: gamma 1.161 -> 1.196,
    //   hence its wider max bound.
    // Details in docs/simulator/research-log.md.
    let bounds = [
        ("gamma", 0.2, 2.0),
        ("mw", 0.15, 0.6),
        ("tc_k", 0.15, 0.4),
        ("isp_vac_s", 0.1, 0.2),
        // Only where the table does not flag a condensation step.
        ("exit_mach", 0.5, 1.0),
    ];
    for ((name, st), (bname, p99_bound, max_bound)) in cubic.iter_mut().zip(bounds) {
        assert_eq!(*name, bname);
        let p99 = st.p99();
        eprintln!(
            "VALIDATION|Thermochemistry: embedded CEA tables (cubic)|RocketCEA, random points off the grid|p99 / max % error in {name}: {p99:.4} / {:.4}|{:.4}|{max_bound}|{}",
            st.max, st.max, p99 <= p99_bound && st.max <= max_bound
        );
        assert!(
            p99 <= p99_bound,
            "{name}: p99 error {p99:.4}% exceeds {p99_bound}%"
        );
        assert!(
            st.max <= max_bound,
            "{name}: max error {:.4}% exceeds {max_bound}%",
            st.max
        );
    }
}
