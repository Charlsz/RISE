//! `rise study …`: research commands.
//!
//! ```text
//! rise study sweep      --config F --param pc|mr|eps|at|pa --from A --to B [--steps N] [--csv OUT]
//! rise study montecarlo --config F --sigma pc=0.02,mr=0.03 [--n N] [--seed S] [--csv OUT]
//! rise study optimize   --config F [--top-km H] [--lo 2] [--hi 200] [--csv OUT]
//! rise study sensitivity --config F
//! ```
//! Common: `--thermo auto|cea|tables` (default auto).

use rise_core::simulation::{SimulationInput, ThermoProvider};
use rise_core::study::{self, Metrics, Param, Trajectory};
use rise_io::config::load_engine_config;
use rise_thermo::cea::CeaThermo;
use rise_thermo::TableThermo;
use std::fmt::Write as _;
use std::path::PathBuf;

pub const USAGE: &str =
    "usage: rise study {sweep,montecarlo,optimize,sensitivity} --config CONFIG [options]

  sweep        --param {pc,mr,eps,at,pa} --from A --to B [--steps 11]
  montecarlo   --sigma NAME=REL[,NAME=REL...] [--n 1000] [--seed 1]
  optimize     [--top-km 40] [--lo 2] [--hi 200]   (ε for the best average Isp over an ascent)
  sensitivity  elasticities of thrust and Isp to every input
common: --thermo {auto,cea,tables}  --csv FILE";

struct Opts {
    cmd: String,
    kv: Vec<(String, String)>,
}

impl Opts {
    fn get(&self, k: &str) -> Option<&str> {
        self.kv
            .iter()
            .rev()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v.as_str())
    }
    fn num(&self, k: &str, default: f64) -> Result<f64, String> {
        self.get(k).map_or(Ok(default), |v| {
            v.parse().map_err(|_| format!("--{k}: not a number: {v}"))
        })
    }
}

fn parse(args: &[String]) -> Result<Opts, String> {
    let cmd = args.first().cloned().ok_or(USAGE)?;
    let mut kv = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let k = args[i]
            .strip_prefix("--")
            .ok_or(format!("unexpected argument '{}'\n{USAGE}", args[i]))?;
        let v = args.get(i + 1).ok_or(format!("--{k} needs a value"))?;
        kv.push((k.to_owned(), v.clone()));
        i += 2;
    }
    Ok(Opts { cmd, kv })
}

fn write_out(o: &Opts, text: &str) -> Result<(), String> {
    match o.get("csv") {
        Some(p) => {
            let p = PathBuf::from(p);
            if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
            println!("wrote {}", p.display());
            Ok(())
        }
        None => {
            print!("{text}");
            Ok(())
        }
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        println!("{USAGE}");
        return Ok(());
    }
    let o = parse(args)?;
    let req: SimulationInput = load_engine_config(&PathBuf::from(
        o.get("config").ok_or("--config is required")?,
    ))
    .map_err(|e| e.to_string())?;
    let tables = TableThermo::default();
    let cea = match o.get("thermo").unwrap_or("auto") {
        "tables" => None,
        "auto" => CeaThermo::discover().unwrap_or(None),
        "cea" => Some(CeaThermo::discover()?.ok_or("NASA CEA files not found")?),
        x => return Err(format!("--thermo: unknown '{x}'")),
    };
    let thermo: &dyn ThermoProvider = match &cea {
        Some(c) => c,
        None => &tables,
    };
    eprintln!(
        "thermochemistry: {}",
        if cea.is_some() {
            "NASA CEA"
        } else {
            "built-in tables"
        }
    );
    let header = Metrics::NAMES.join(",");
    match o.cmd.as_str() {
        "sweep" => {
            let p = Param::parse(o.get("param").ok_or("--param is required")?)
                .ok_or("--param: use pc, mr, eps, at or pa")?;
            let values = study::linspace(
                o.num("from", f64::NAN)?,
                o.num("to", f64::NAN)?,
                o.num("steps", 11.0)? as usize,
            );
            if values.iter().any(|v| !v.is_finite()) {
                return Err("--from and --to are required".into());
            }
            let mut s = format!("{},{header},error\n", p.name());
            for (v, r) in study::sweep(&req, p, &values, thermo) {
                match r {
                    Ok(m) => {
                        let _ = writeln!(s, "{v},{},", m.values().map(|x| x.to_string()).join(","));
                    }
                    Err(e) => {
                        let _ = writeln!(
                            s,
                            "{v},{}\"{}\"",
                            ",".repeat(Metrics::NAMES.len()),
                            e.to_string().replace('"', "'")
                        );
                    }
                }
            }
            write_out(&o, &s)
        }
        "montecarlo" => {
            let mut sig = Vec::new();
            for part in o
                .get("sigma")
                .ok_or("--sigma is required, e.g. pc=0.02,mr=0.03")?
                .split(',')
            {
                let (k, v) = part.split_once('=').ok_or("--sigma: NAME=REL")?;
                let p =
                    Param::parse(k.trim()).ok_or(format!("--sigma: unknown parameter '{k}'"))?;
                sig.push((
                    p,
                    v.trim()
                        .parse::<f64>()
                        .map_err(|_| format!("--sigma: bad value '{v}'"))?,
                ));
            }
            let n = o.num("n", 1000.0)? as usize;
            let seed = o.num("seed", 1.0)? as u64;
            let t0 = std::time::Instant::now();
            let mc = study::monte_carlo(&req, &sig, n, seed, thermo);
            eprintln!(
                "{} samples ({} rejected) in {:.0} ms",
                mc.outputs.len(),
                mc.rejected,
                t0.elapsed().as_secs_f64() * 1e3
            );
            eprintln!(
                "{:<30} {:>14} {:>12} {:>14} {:>14}",
                "output", "mean", "std", "p05", "p95"
            );
            for (k, name) in Metrics::NAMES.iter().enumerate().take(10) {
                let st = study::stats(&mc.column(k));
                eprintln!(
                    "{name:<30} {:>14.6} {:>12.4e} {:>14.6} {:>14.6}",
                    st.mean, st.std, st.p05, st.p95
                );
            }
            let names: Vec<&str> = sig.iter().map(|(p, _)| p.name()).collect();
            let mut s = format!("{},{header}\n", names.join(","));
            for (i, m) in mc.inputs.iter().zip(&mc.outputs) {
                let _ = writeln!(
                    s,
                    "{},{}",
                    i.iter()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                        .join(","),
                    m.values().map(|x| x.to_string()).join(",")
                );
            }
            if o.get("csv").is_some() {
                write_out(&o, &s)
            } else {
                Ok(())
            }
        }
        "optimize" => {
            let top = o.num("top-km", 40.0)? * 1e3;
            let traj = Trajectory::ascent(top, 40);
            let opt = study::optimize_expansion(
                &req,
                &traj,
                o.num("lo", 2.0)?,
                o.num("hi", 200.0)?,
                thermo,
            )
            .map_err(|e| e.to_string())?;
            let now = Param::ExpansionRatio.get(&req);
            let current = study::model_for(&req, thermo, 120)
                .map(|m| traj.average_isp(&m))
                .map_err(|e| e.to_string())?;
            println!(
                "ascent 0 → {:.0} km (constant acceleration, {} points)",
                top / 1e3,
                traj.points.len()
            );
            println!("current ε = {now:.2}: average Isp {current:.2} s");
            println!(
                "optimum ε = {:.2}: average Isp {:.2} s ({:+.2} %), {} evaluations",
                opt.expansion_ratio,
                opt.average_isp_s,
                (opt.average_isp_s / current - 1.0) * 100.0,
                opt.evaluations
            );
            let valid: Vec<f64> = opt
                .history
                .iter()
                .filter(|h| h.1.is_finite())
                .map(|h| h.0)
                .collect();
            let (vmin, vmax) = (
                valid.iter().cloned().fold(f64::MAX, f64::min),
                valid.iter().cloned().fold(f64::MIN, f64::max),
            );
            if opt.expansion_ratio <= vmin * 1.02 || opt.expansion_ratio >= vmax * 0.98 {
                println!("note: the optimum is at the edge of the range the models accept (ε {vmin:.2}–{vmax:.2}); the true optimum may lie outside it");
            }
            let mut s = String::from("expansion_ratio,average_isp_s\n");
            for (e, v) in &opt.history {
                let _ = writeln!(s, "{e},{v}");
            }
            if o.get("csv").is_some() {
                write_out(&o, &s)
            } else {
                Ok(())
            }
        }
        "sensitivity" => {
            let ks = [1usize, 3, 0];
            println!("elasticity (% change of output per % change of input)");
            println!(
                "{:<24} {:>12} {:>12} {:>12}",
                "input", "Isp", "Isp vac", "thrust"
            );
            let mut s = String::from("input,isp,isp_vac,thrust\n");
            for p in Param::ALL {
                if p == Param::MixtureRatio && req.mixture_ratio.is_none() {
                    continue;
                }
                let e: Vec<f64> = ks
                    .iter()
                    .map(|&k| study::elasticity(&req, p, k, thermo).unwrap_or(f64::NAN))
                    .collect();
                println!(
                    "{:<24} {:>12.4} {:>12.4} {:>12.4}",
                    p.name(),
                    e[0],
                    e[1],
                    e[2]
                );
                let _ = writeln!(s, "{},{},{},{}", p.name(), e[0], e[1], e[2]);
            }
            if o.get("csv").is_some() {
                write_out(&o, &s)
            } else {
                Ok(())
            }
        }
        x => Err(format!("unknown study '{x}'\n{USAGE}")),
    }
}
