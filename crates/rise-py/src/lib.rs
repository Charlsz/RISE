//! Python bindings: `import rise`.
//!
//! ```python
//! import rise
//! r = rise.simulate("configs/engines/pressure_fed_test.yaml")       # dict
//! s = rise.sweep("configs/engines/pressure_fed_test.yaml", "eps", [4, 8, 16, 32])
//! mc = rise.monte_carlo(cfg, {"pc": 0.02, "mr": 0.03}, n=2000, seed=1)
//! opt = rise.optimize_expansion(cfg, top_km=30)
//! ```
//!
//! `config` is a path to an engine YAML file, or YAML text (anything that
//! contains a newline). `thermo` is "auto" (NASA CEA if `RISE_CEA_DIR` or a
//! `cea/` folder next to the Python executable holds its files, else the
//! built-in tables), "cea" or "tables". Heavy work releases the GIL.
//!
//! Results are plain dicts of floats and lists, ready for numpy/pandas.

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use rise_core::engine::EngineModel;
use rise_core::simulation::{run_simulation, SimulationInput, ThermoProvider};
use rise_core::study::{self, Metrics, Param, Trajectory};
use rise_io::config::{load_engine_config, parse_engine_config};
use rise_thermo::cea::CeaThermo;
use rise_thermo::TableThermo;
use std::path::Path;

fn load(config: &str) -> PyResult<SimulationInput> {
    let r = if config.contains('\n') {
        parse_engine_config(config, "<yaml>")
    } else {
        load_engine_config(Path::new(config))
    };
    r.map_err(|e| PyValueError::new_err(e.to_string()))
}

enum Thermo {
    Cea(CeaThermo),
    Tables(TableThermo),
}

impl Thermo {
    fn get(name: &str) -> PyResult<Self> {
        match name {
            "tables" => Ok(Thermo::Tables(TableThermo::default())),
            "auto" => Ok(match CeaThermo::discover() {
                Ok(Some(c)) => Thermo::Cea(c),
                _ => Thermo::Tables(TableThermo::default()),
            }),
            "cea" => match CeaThermo::discover() {
                Ok(Some(c)) => Ok(Thermo::Cea(c)),
                Ok(None) => Err(PyRuntimeError::new_err(
                    "NASA CEA files not found: set RISE_CEA_DIR",
                )),
                Err(e) => Err(PyRuntimeError::new_err(e)),
            },
            x => Err(PyValueError::new_err(format!(
                "thermo must be 'auto', 'cea' or 'tables', not '{x}'"
            ))),
        }
    }
    fn provider(&self) -> &dyn ThermoProvider {
        match self {
            Thermo::Cea(c) => c,
            Thermo::Tables(t) => t,
        }
    }
    fn name(&self) -> &'static str {
        match self {
            Thermo::Cea(_) => "NASA CEA 3.3.4",
            Thermo::Tables(_) => "built-in CEA tables",
        }
    }
}

fn param(name: &str) -> PyResult<Param> {
    Param::parse(name).ok_or_else(|| {
        PyValueError::new_err(format!(
            "unknown parameter '{name}': use pc, mr, eps, at or pa"
        ))
    })
}

fn metrics_dict<'py>(py: Python<'py>, rows: &[Metrics]) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    for (k, name) in Metrics::NAMES.iter().enumerate() {
        let col: Vec<f64> = rows.iter().map(|m| m.values()[k]).collect();
        d.set_item(*name, col)?;
    }
    Ok(d)
}

/// Run one engine: the 1.x steady point and transient, plus the nozzle-flow
/// nozzle model. Returns the same structure as `rise --json`.
#[pyfunction]
#[pyo3(signature = (config, thermo = "auto"))]
fn simulate<'py>(py: Python<'py>, config: &str, thermo: &str) -> PyResult<Bound<'py, PyAny>> {
    let req = load(config)?;
    let th = Thermo::get(thermo)?;
    let json = py
        .detach(|| -> Result<String, String> {
            let r = run_simulation(&req, th.provider()).map_err(|e| e.to_string())?;
            let m = EngineModel::build(&req, &r.resolved, 200).map_err(|e| e.to_string())?;
            Ok(rise_io::report::result_json(&r, Some(&m)))
        })
        .map_err(PyRuntimeError::new_err)?;
    let d = py.import("json")?.call_method1("loads", (json,))?;
    d.set_item("thermo_source", th.name())?;
    Ok(d)
}

/// Thrust and Isp from sea level to `top_km` (US Standard Atmosphere 1976).
#[pyfunction]
#[pyo3(signature = (config, top_km = 86.0, n = 87, thermo = "auto"))]
fn altitude<'py>(
    py: Python<'py>,
    config: &str,
    top_km: f64,
    n: usize,
    thermo: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let req = load(config)?;
    let th = Thermo::get(thermo)?;
    let rows = py
        .detach(|| {
            study::model_for(&req, th.provider(), 200)
                .map(|m| m.altitude_sweep(top_km.min(86.0) * 1e3, n))
        })
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
    let d = PyDict::new(py);
    d.set_item("altitude_m", rows.iter().map(|r| r.0).collect::<Vec<_>>())?;
    d.set_item(
        "ambient_pressure_pa",
        rows.iter()
            .map(|r| r.1.ambient_pressure_pa)
            .collect::<Vec<_>>(),
    )?;
    d.set_item(
        "thrust_n",
        rows.iter().map(|r| r.1.thrust_n).collect::<Vec<_>>(),
    )?;
    d.set_item(
        "specific_impulse_s",
        rows.iter()
            .map(|r| r.1.specific_impulse_s)
            .collect::<Vec<_>>(),
    )?;
    d.set_item(
        "separated",
        rows.iter().map(|r| r.1.separated).collect::<Vec<_>>(),
    )?;
    d.set_item(
        "exit_to_ambient",
        rows.iter().map(|r| r.2.exit_to_ambient).collect::<Vec<_>>(),
    )?;
    d.set_item(
        "state",
        rows.iter().map(|r| r.2.state.label()).collect::<Vec<_>>(),
    )?;
    Ok(d)
}

/// Vary one input ("pc", "mr", "eps", "at" or "pa") over `values`.
/// Points the models reject come back as NaN with the message in "errors".
#[pyfunction]
#[pyo3(signature = (config, param, values, thermo = "auto"))]
fn sweep<'py>(
    py: Python<'py>,
    config: &str,
    param: &str,
    values: Vec<f64>,
    thermo: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let req = load(config)?;
    let p = self::param(param)?;
    let th = Thermo::get(thermo)?;
    let res = py.detach(|| study::sweep(&req, p, &values, th.provider()));
    let nan = Metrics {
        thrust_n: f64::NAN,
        specific_impulse_s: f64::NAN,
        vacuum_thrust_n: f64::NAN,
        vacuum_specific_impulse_s: f64::NAN,
        sea_level_thrust_n: f64::NAN,
        sea_level_specific_impulse_s: f64::NAN,
        mass_flow_kg_s: f64::NAN,
        exit_pressure_pa: f64::NAN,
        exit_mach: f64::NAN,
        chamber_temperature_k: f64::NAN,
        separated: false,
    };
    let rows: Vec<Metrics> = res
        .iter()
        .map(|(_, r)| r.as_ref().map_or(nan, |m| *m))
        .collect();
    let errors: Vec<Option<String>> = res
        .iter()
        .map(|(_, r)| r.as_ref().err().map(|e| e.to_string()))
        .collect();
    let d = metrics_dict(py, &rows)?;
    d.set_item(p.name(), values)?;
    d.set_item("errors", errors)?;
    d.set_item("thermo_source", th.name())?;
    Ok(d)
}

/// Monte Carlo: `sigmas` maps a parameter to its relative 1σ, e.g.
/// {"pc": 0.02, "mr": 0.03}. Reproducible for a given seed.
#[pyfunction]
#[pyo3(signature = (config, sigmas, n = 1000, seed = 1, thermo = "auto"))]
fn monte_carlo<'py>(
    py: Python<'py>,
    config: &str,
    sigmas: Vec<(String, f64)>,
    n: usize,
    seed: u64,
    thermo: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let req = load(config)?;
    let sig: Vec<(Param, f64)> = sigmas
        .iter()
        .map(|(k, v)| Ok((param(k)?, *v)))
        .collect::<PyResult<_>>()?;
    let th = Thermo::get(thermo)?;
    let mc = py.detach(|| study::monte_carlo(&req, &sig, n, seed, th.provider()));
    let d = metrics_dict(py, &mc.outputs)?;
    for (j, (p, _)) in sig.iter().enumerate() {
        d.set_item(
            format!("input_{}", p.name()),
            mc.inputs.iter().map(|r| r[j]).collect::<Vec<_>>(),
        )?;
    }
    d.set_item("rejected", mc.rejected)?;
    d.set_item("thermo_source", th.name())?;
    Ok(d)
}

/// The expansion ratio in [lo, hi] with the best time-averaged Isp over a
/// constant-acceleration ascent to `top_km` (golden-section search).
#[pyfunction]
#[pyo3(signature = (config, top_km = 40.0, lo = 2.0, hi = 200.0, points = 40, thermo = "auto"))]
fn optimize_expansion<'py>(
    py: Python<'py>,
    config: &str,
    top_km: f64,
    lo: f64,
    hi: f64,
    points: usize,
    thermo: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let req = load(config)?;
    let th = Thermo::get(thermo)?;
    let traj = Trajectory::ascent(top_km * 1e3, points);
    let o = py
        .detach(|| study::optimize_expansion(&req, &traj, lo, hi, th.provider()))
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
    let d = PyDict::new(py);
    d.set_item("expansion_ratio", o.expansion_ratio)?;
    d.set_item("average_isp_s", o.average_isp_s)?;
    d.set_item("evaluations", o.evaluations)?;
    d.set_item(
        "history_expansion_ratio",
        o.history.iter().map(|h| h.0).collect::<Vec<_>>(),
    )?;
    d.set_item(
        "history_average_isp_s",
        o.history.iter().map(|h| h.1).collect::<Vec<_>>(),
    )?;
    d.set_item(
        "trajectory_altitude_m",
        traj.points.iter().map(|p| p.0).collect::<Vec<_>>(),
    )?;
    Ok(d)
}

/// Standard atmosphere at an altitude: (pressure Pa, temperature K, density kg/m³).
#[pyfunction]
fn atmosphere(altitude_m: f64) -> (f64, f64, f64) {
    let a = rise_core::atmosphere::standard_atmosphere(altitude_m);
    (a.pressure_pa, a.temperature_k, a.density_kg_m3)
}

#[pymodule]
fn rise(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add_function(wrap_pyfunction!(simulate, m)?)?;
    m.add_function(wrap_pyfunction!(altitude, m)?)?;
    m.add_function(wrap_pyfunction!(sweep, m)?)?;
    m.add_function(wrap_pyfunction!(monte_carlo, m)?)?;
    m.add_function(wrap_pyfunction!(optimize_expansion, m)?)?;
    m.add_function(wrap_pyfunction!(atmosphere, m)?)?;
    Ok(())
}
