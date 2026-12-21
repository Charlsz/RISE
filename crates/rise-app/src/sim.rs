//! Background worker: every parameter change becomes a [`Job`]; the worker
//! runs the whole pipeline (thermochemistry → 1.x steady point and transient →
//! nozzle model → altitude sweep → feed system → wall heat transfer) and
//! sends one [`Output`] back. Jobs that pile up while one runs are coalesced:
//! only the newest is computed, so dragging a slider never queues work.

use rise_core::constants::R_UNIVERSAL_J_PER_KMOL_K;
use rise_core::engine::EngineModel;
use rise_core::feed::{simulate_feed, Branch, ChamberSide, FeedInput, FeedSeries, Pressurization};
use rise_core::performance::{Performance, Plume};
use rise_core::simulation::{run_simulation, SimulationInput, SimulationResult, ThermoProvider};
use rise_core::thermal::{
    hot_gas, presets, regen_cooling, warnings, Coolant, Jacket, ThermalProfile, ThermalWarning,
    Wall,
};
use rise_thermo::cea::CeaThermo;
use rise_thermo::TableThermo;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermoChoice {
    Auto,
    Cea,
    Tables,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PressMode {
    Regulated,
    Blowdown,
}

/// Feed-system settings the user controls (the rest is sized from the engine).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeedSettings {
    pub mode: PressMode,
    /// Tank pressure as a multiple of the design chamber pressure.
    pub tank_to_chamber: f64,
    pub polytropic_n: f64,
    /// Ullage fraction of each tank at start.
    pub ullage: f64,
    pub burn_s: f64,
    /// Fuel valve opens this long after the oxidizer valve (negative = fuel lead).
    pub fuel_lag_s: f64,
    pub ramp_s: f64,
}

impl Default for FeedSettings {
    fn default() -> Self {
        Self {
            mode: PressMode::Blowdown,
            tank_to_chamber: 1.8,
            polytropic_n: 1.2,
            ullage: 0.35,
            burn_s: 4.0,
            fuel_lag_s: 0.02,
            ramp_s: 0.05,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalSettings {
    pub wall: Wall,
    pub coolant: Coolant,
    /// Coolant flow as a fraction of the fuel flow.
    pub coolant_fraction: f64,
    pub channels: usize,
    pub channel_width_m: f64,
    pub channel_height_m: f64,
    pub inlet_k: f64,
}

impl Default for ThermalSettings {
    fn default() -> Self {
        Self {
            wall: presets::CUCRZR,
            coolant: presets::WATER,
            coolant_fraction: 1.0,
            channels: 24,
            channel_width_m: 1.5e-3,
            channel_height_m: 2.5e-3,
            inlet_k: 300.0,
        }
    }
}

pub struct Job {
    pub id: u64,
    pub request: SimulationInput,
    pub thermo: ThermoChoice,
    pub feed: FeedSettings,
    pub thermal: ThermalSettings,
}

pub struct Output {
    pub id: u64,
    pub request: SimulationInput,
    pub result: SimulationResult,
    pub model: EngineModel,
    pub altitude: Vec<(f64, Performance, Plume)>,
    pub feed: Result<(FeedInput, FeedSeries), String>,
    pub thermal: Result<(ThermalProfile, Vec<ThermalWarning>, Jacket), String>,
    pub thermo_source: String,
    pub compute_ms: f64,
}

pub struct Worker {
    tx: Sender<Job>,
    pub rx: Receiver<(u64, Result<Arc<Output>, String>)>,
}

impl Worker {
    pub fn spawn(repaint: impl Fn() + Send + 'static) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (done, rx) = channel();
        std::thread::Builder::new()
            .name("rise-sim".into())
            .spawn(move || {
                let tables = TableThermo::default();
                let mut cea: Option<Result<Option<CeaThermo>, String>> = None;
                while let Ok(mut job) = jobs.recv() {
                    while let Ok(newer) = jobs.try_recv() {
                        job = newer;
                    }
                    let id = job.id;
                    let out = run(&job, &tables, &mut cea);
                    if done.send((id, out.map(Arc::new))).is_err() {
                        break;
                    }
                    repaint();
                }
            })
            .expect("spawn the simulation thread");
        Self { tx, rx }
    }

    pub fn submit(&self, job: Job) {
        let _ = self.tx.send(job);
    }
}

/// Liquid densities near storage conditions, kg/m³.
pub fn liquid_density(name: &str) -> Option<f64> {
    Some(match name.to_ascii_uppercase().as_str() {
        "LOX" => 1141.0,
        "LH2" => 70.8,
        "RP1" => 810.0,
        "CH4" => 422.6,
        "N2O4" => 1443.0,
        "MMH" => 875.0,
        "N2O" => 786.0,
        "ETHANOL" => 789.0,
        _ => return None,
    })
}

fn run(
    job: &Job,
    tables: &TableThermo,
    cea: &mut Option<Result<Option<CeaThermo>, String>>,
) -> Result<Output, String> {
    let t0 = Instant::now();
    let want_cea = job.thermo != ThermoChoice::Tables && job.request.oxidizer.is_some();
    if want_cea && cea.is_none() {
        *cea = Some(CeaThermo::discover());
    }
    let cea_ok = match (want_cea, cea.as_ref()) {
        (true, Some(Ok(Some(c)))) => Some(*c),
        _ => None,
    };
    if job.thermo == ThermoChoice::Cea && cea_ok.is_none() {
        return Err(match cea {
            Some(Err(e)) => format!("NASA CEA: {e}"),
            _ => "NASA CEA files not found: set RISE_CEA_DIR or put them in cea/ next to rise-app (python tools/cea/fetch_cea.py)".into(),
        });
    }
    let (thermo, source): (&dyn ThermoProvider, String) =
        match (&cea_ok, job.request.oxidizer.is_some()) {
            (_, false) => (tables, "manual thermochemistry".into()),
            (Some(c), true) => (c, format!("NASA CEA {}", rise_thermo::cea::CEA_VERSION)),
            (None, true) => (tables, "built-in CEA tables".into()),
        };
    let request = job.request.clone();
    let result = run_simulation(&request, thermo).map_err(|e| e.to_string())?;
    let model = EngineModel::build(&request, &result.resolved, 200).map_err(|e| e.to_string())?;
    let altitude = model.altitude_sweep(rise_core::atmosphere::TOP_M, 87);
    let feed = feed_for(&request, &model, &job.feed);
    let thermal = thermal_for(&request, &model, &job.thermal);
    Ok(Output {
        id: job.id,
        request,
        result,
        model,
        altitude,
        feed,
        thermal,
        thermo_source: source,
        compute_ms: t0.elapsed().as_secs_f64() * 1e3,
    })
}

/// Size a pressure-fed system for this engine: injector C_d·A so the design
/// flow split passes at the design tank pressure, line and valve 3× the
/// injector area, tanks holding the burn's propellant plus 10 %.
pub fn feed_for(
    req: &SimulationInput,
    m: &EngineModel,
    s: &FeedSettings,
) -> Result<(FeedInput, FeedSeries), String> {
    let (Some(ox), Some(fu)) = (req.oxidizer.as_deref(), req.fuel.as_deref()) else {
        return Err("The feed system needs named propellants (oxidizer and fuel).".into());
    };
    let (Some(rho_o), Some(rho_f)) = (liquid_density(ox), liquid_density(fu)) else {
        return Err(format!("No liquid density for {ox}/{fu}."));
    };
    let mr = req
        .mixture_ratio
        .unwrap_or(rise_thermo::DEFAULT_MIXTURE_RATIO);
    let pc = req.chamber_pressure_pa;
    let mdot = m.mass_flow_kg_s;
    let (mo, mf) = (mdot * mr / (1.0 + mr), mdot / (1.0 + mr));
    let pt = s.tank_to_chamber * pc;
    if pt <= pc {
        return Err("Tank pressure must be above the chamber pressure.".into());
    }
    let size = |rho: f64, md: f64| {
        let sigma = 2.0 * rho * (pt - pc) / (md * md);
        let a_inj = ((1.0 + 2.0 / 9.0) / sigma).sqrt();
        let liquid = md * s.burn_s * 1.1 / rho;
        (a_inj, liquid, liquid / (1.0 - s.ullage))
    };
    let (ai_o, lo, vo) = size(rho_o, mo);
    let (ai_f, lf, vf) = size(rho_f, mf);
    let pz = match s.mode {
        PressMode::Regulated => Pressurization::Regulated { pressure_pa: pt },
        PressMode::Blowdown => Pressurization::Blowdown {
            initial_pressure_pa: pt,
            polytropic_n: s.polytropic_n,
        },
    };
    let t_open = 0.1;
    let branch = |rho, a_inj: f64, liquid, tank, open: f64| Branch {
        density_kg_m3: rho,
        tank_volume_m3: tank,
        liquid_volume_m3: liquid,
        pressurization: pz,
        line_cda_m2: 3.0 * a_inj,
        valve_cda_m2: 3.0 * a_inj,
        injector_cda_m2: a_inj,
        open_s: open,
        open_ramp_s: s.ramp_s,
        close_s: open + s.burn_s,
        close_ramp_s: s.ramp_s,
    };
    let input = FeedInput {
        oxidizer: branch(rho_o, ai_o, lo, vo, t_open),
        fuel: branch(rho_f, ai_f, lf, vf, t_open + s.fuel_lag_s),
        chamber: ChamberSide {
            throat_area_m2: m.throat_area_m2,
            chamber_volume_m3: req.characteristic_length_m * m.throat_area_m2,
            c_star_m_s: pc * m.throat_area_m2 / mdot,
            r_tc_j_kg: R_UNIVERSAL_J_PER_KMOL_K / m.gas.molecular_weight_kg_per_kmol
                * m.gas.chamber_temperature_k,
            initial_pressure_pa: req.ambient_pressure_pa.max(1.0),
        },
        cold_flow_back_pressure_pa: None,
        duration_s: t_open + s.burn_s + 0.6,
        time_step_s: 2e-4,
        store_every: 5,
    };
    let series = simulate_feed(&input).map_err(|e| e.to_string())?;
    Ok((input, series))
}

pub fn thermal_for(
    req: &SimulationInput,
    m: &EngineModel,
    s: &ThermalSettings,
) -> Result<(ThermalProfile, Vec<ThermalWarning>, Jacket), String> {
    let mr = req
        .mixture_ratio
        .unwrap_or(rise_thermo::DEFAULT_MIXTURE_RATIO);
    let fuel_flow = m.mass_flow_kg_s / (1.0 + mr);
    let jacket = Jacket {
        coolant: s.coolant,
        mass_flow_kg_s: (fuel_flow * s.coolant_fraction).max(1e-6),
        inlet_temperature_k: s.inlet_k,
        inlet_pressure_pa: 1.5 * req.chamber_pressure_pa,
        channels: s.channels.max(1),
        channel_width_m: s.channel_width_m,
        channel_height_m: s.channel_height_m,
    };
    let gas = hot_gas(m);
    let t = regen_cooling(m, &gas, &s.wall, &jacket).map_err(|e| e.to_string())?;
    let w = warnings(&t, &s.wall, &jacket);
    Ok((t, w, jacket))
}
