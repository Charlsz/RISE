//! Lists the sample points where the tables disagree most with CEA.
//! `cargo run -p rise-thermo --example worst_points --release`
use rise_thermo::TableThermo;
fn main() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/cea_samples.json"
    ))
    .unwrap();
    let data: serde_json::Value = serde_json::from_str(&text).unwrap();
    let th = TableThermo::default();
    for (key, idx) in [("exit_mach", 4usize), ("gamma", 0), ("tc_k", 2)] {
        let mut rows: Vec<(f64, String)> = data["samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let p = th
                    .lookup(
                        s["oxidizer"].as_str().unwrap(),
                        s["fuel"].as_str().unwrap(),
                        s["mr"].as_f64(),
                        s["pc_pa"].as_f64().unwrap(),
                        s["eps"].as_f64().unwrap(),
                    )
                    .unwrap();
                let flag = if p.note.is_some() { "FLAG" } else { "    " };
                let ours = [
                    p.gamma,
                    p.molecular_weight_kg_per_kmol,
                    p.chamber_temperature_k,
                    p.isp_vac_s,
                    p.exit_mach,
                ][idx];
                let cea = s[key].as_f64().unwrap();
                (
                    (ours - cea).abs() / cea * 100.0,
                    format!(
                        "{flag} {}/{} Pc={:.3}MPa MR={:.3} eps={:.1} ours={ours:.4} cea={cea:.4}",
                        s["oxidizer"].as_str().unwrap(),
                        s["fuel"].as_str().unwrap(),
                        s["pc_pa"].as_f64().unwrap() / 1e6,
                        s["mr"].as_f64().unwrap(),
                        s["eps"].as_f64().unwrap()
                    ),
                )
            })
            .collect();
        rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        println!("worst {key}:");
        for (e, r) in rows.iter().take(8) {
            println!("  {e:7.3}%  {r}");
        }
    }
}
