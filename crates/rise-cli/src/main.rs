//! `rise`: the command-line simulator. Port of `interfaces/cli/main.py`.
//!
//! Same flags as RISE 1.x (`--config`, `--output-dir`, `--no-plots`) and the
//! same console text. Differences: plots are SVG instead of PNG + HTML, and
//! thermochemistry comes from NASA CEA 3.3.4 through its C API when its files
//! are found (ADR-003), otherwise from embedded CEA tables (ADR-002).
//!
//! Arguments are parsed by hand: three flags don't justify a dependency.

mod study;

use rise_core::engine::EngineModel;
use rise_core::simulation::run_simulation;
use rise_core::simulation::ThermoProvider;
use rise_io::config::load_engine_config;
use rise_io::plot::write_transient_plots;
use rise_io::presenter::present;
use rise_io::report::{present_nozzle, result_json, write_nozzle_plots};
use rise_thermo::cea::CeaThermo;
use rise_thermo::TableThermo;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str =
    "usage: rise [-h] [--version] --config CONFIG [--output-dir OUTPUT_DIR] [--no-plots] [--thermo {auto,cea,tables}] [--nozzle] [--json FILE]";

const HELP: &str = "RISE - Rocket Integrated Simulation Environment

options:
  -h, --help            show this help message and exit
  --version             show the version and exit
  --config CONFIG       Path to the engine YAML config file
  --output-dir OUTPUT_DIR
                        Directory for plot output (default: output)
  --no-plots            Skip plot generation
  --thermo {auto,cea,tables}
                        Thermochemistry source (default: auto). auto uses NASA
                        CEA if its files are in $RISE_CEA_DIR or in cea/ next
                        to this program, otherwise the built-in tables
  --nozzle              Also print the nozzle contour, flow and altitude
                        summary, and write its plots and CSVs
  --json FILE           Write the full result as JSON

studies:
  rise study --help     Sweeps, Monte Carlo, sensitivities and an
                        expansion-ratio optimizer";

#[derive(Clone, Copy, PartialEq)]
enum Thermo {
    Auto,
    Cea,
    Tables,
}

struct Args {
    config: PathBuf,
    output_dir: PathBuf,
    no_plots: bool,
    thermo: Thermo,
    nozzle: bool,
    json: Option<PathBuf>,
}

enum Parsed {
    Run(Args),
    Exit(ExitCode),
}

fn usage_error(msg: &str) -> Parsed {
    eprintln!("{USAGE}\nrise: error: {msg}");
    Parsed::Exit(ExitCode::from(2))
}

fn parse_args(mut it: impl Iterator<Item = String>) -> Parsed {
    let (mut config, mut output_dir, mut no_plots) = (None, PathBuf::from("output"), false);
    let mut thermo = Thermo::Auto;
    let (mut nozzle, mut json) = (false, None);
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ => (arg.clone(), None),
        };
        match flag.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}\n\n{HELP}");
                return Parsed::Exit(ExitCode::SUCCESS);
            }
            "--version" => {
                println!("rise {}", env!("CARGO_PKG_VERSION"));
                return Parsed::Exit(ExitCode::SUCCESS);
            }
            "--no-plots" => no_plots = true,
            "--nozzle" => nozzle = true,
            "--config" | "--output-dir" | "--thermo" | "--json" => {
                let Some(value) = inline.or_else(|| it.next()) else {
                    return usage_error(&format!("argument {flag}: expected one argument"));
                };
                match flag.as_str() {
                    "--config" => config = Some(PathBuf::from(value)),
                    "--output-dir" => output_dir = PathBuf::from(value),
                    "--json" => json = Some(PathBuf::from(value)),
                    _ => {
                        thermo = match value.as_str() {
                            "auto" => Thermo::Auto,
                            "cea" => Thermo::Cea,
                            "tables" => Thermo::Tables,
                            _ => {
                                return usage_error(&format!(
                                    "argument --thermo: invalid choice: '{value}' (choose from 'auto', 'cea', 'tables')"
                                ))
                            }
                        }
                    }
                }
            }
            _ => return usage_error(&format!("unrecognized arguments: {arg}")),
        }
    }
    match config {
        Some(config) => Parsed::Run(Args {
            config,
            output_dir,
            no_plots,
            thermo,
            nozzle,
            json,
        }),
        None => usage_error("the following arguments are required: --config"),
    }
}

fn run(args: &Args) -> Result<(), String> {
    let request = load_engine_config(&args.config).map_err(|e| e.to_string())?;
    let tables = TableThermo::default();
    let cea = match args.thermo {
        Thermo::Tables => None,
        Thermo::Auto => CeaThermo::discover().unwrap_or_else(|e| {
            eprintln!("warning: {e}; using the built-in tables");
            None
        }),
        Thermo::Cea => Some(CeaThermo::discover()?.ok_or(
            "NASA CEA files not found: set RISE_CEA_DIR or put them in cea/ next to rise \
             (python tools/cea/fetch_cea.py)",
        )?),
    };
    let thermo: &dyn ThermoProvider = match &cea {
        Some(c) => c,
        None => &tables,
    };
    let result = run_simulation(&request, thermo).map_err(|e| e.to_string())?;

    if let Some(note) = result.resolved.note {
        eprintln!("warning: {note}");
    }

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let _ = writeln!(out, "{}", present(&result));

    let model = if args.nozzle || args.json.is_some() {
        match EngineModel::build(&request, &result.resolved, 200) {
            Ok(m) => Some(m),
            Err(e) if args.nozzle => return Err(e.to_string()),
            Err(_) => None,
        }
    } else {
        None
    };
    if args.nozzle {
        if let Some(m) = &model {
            let _ = writeln!(out, "\n{}", present_nozzle(m));
        }
    }
    if let Some(path) = &args.json {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        std::fs::write(path, result_json(&result, model.as_ref()))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }

    if !args.no_plots {
        if let (true, Some(m)) = (args.nozzle, &model) {
            write_nozzle_plots(m, &args.output_dir)
                .map_err(|e| format!("cannot write plots to {}: {e}", args.output_dir.display()))?;
        }
        if let Some(t) = &result.transient {
            write_transient_plots(&t.series, &args.output_dir)
                .map_err(|e| format!("cannot write plots to {}: {e}", args.output_dir.display()))?;
            let _ = writeln!(out, "\nPlots saved to: {}", args.output_dir.display());
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let all: Vec<String> = std::env::args().skip(1).collect();
    if all.first().is_some_and(|a| a == "study") {
        return match study::run(&all[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("error: {msg}");
                ExitCode::FAILURE
            }
        };
    }
    match parse_args(std::env::args().skip(1)) {
        Parsed::Exit(code) => code,
        Parsed::Run(args) => match run(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("error: {msg}");
                ExitCode::FAILURE
            }
        },
    }
}
