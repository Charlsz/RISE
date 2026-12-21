//! The RISE desktop simulator UI.

use crate::plot::{self, HLine, Plot, Series};
use crate::plume::{self, PlumeWorker, Tracers};
use crate::sim::{FeedSettings, Job, Output, PressMode, ThermalSettings, ThermoChoice, Worker};
use crate::view3d::{self, Camera, Renderer};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke, Vec2};
use rise_core::atmosphere::{standard_atmosphere, TOP_M};
use rise_core::simulation::SimulationInput;
use rise_core::thermal::presets;
use rise_io::config::{load_engine_config, parse_engine_config, to_yaml};
use rise_io::mesh::{revolve_wall, to_gltf, to_stl, Mesh};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const C1: Color32 = Color32::from_rgb(86, 156, 214);
const C2: Color32 = Color32::from_rgb(230, 145, 56);
const C3: Color32 = Color32::from_rgb(106, 190, 110);
const C4: Color32 = Color32::from_rgb(200, 100, 200);
const RED: Color32 = Color32::from_rgb(235, 87, 87);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Performance,
    Nozzle,
    Altitude,
    Engine3D,
    Feed,
    Thermal,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::Engine3D,
        Tab::Performance,
        Tab::Nozzle,
        Tab::Altitude,
        Tab::Feed,
        Tab::Thermal,
    ];
    fn label(self) -> &'static str {
        match self {
            Tab::Performance => "Transient",
            Tab::Nozzle => "Nozzle flow",
            Tab::Altitude => "Altitude",
            Tab::Engine3D => "3D engine",
            Tab::Feed => "Feed system",
            Tab::Thermal => "Heat transfer",
        }
    }
    pub fn parse(s: &str) -> Option<Tab> {
        Some(match s {
            "transient" | "performance" => Tab::Performance,
            "nozzle" => Tab::Nozzle,
            "altitude" => Tab::Altitude,
            "3d" | "engine" => Tab::Engine3D,
            "feed" => Tab::Feed,
            "thermal" => Tab::Thermal,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Metal,
    Mach,
    Pressure,
    Temperature,
    WallTemperature,
    HeatFlux,
}

impl Field {
    const ALL: [Field; 6] = [
        Field::Mach,
        Field::Pressure,
        Field::Temperature,
        Field::WallTemperature,
        Field::HeatFlux,
        Field::Metal,
    ];
    fn label(self) -> &'static str {
        match self {
            Field::Metal => "Plain metal",
            Field::Mach => "Mach number",
            Field::Pressure => "Pressure (log)",
            Field::Temperature => "Gas temperature",
            Field::WallTemperature => "Wall temperature",
            Field::HeatFlux => "Heat flux",
        }
    }
}

pub struct Args {
    pub config: Option<PathBuf>,
    pub thermo: ThermoChoice,
    pub tab: Option<Tab>,
    pub bench: Option<(f64, PathBuf)>,
    pub screenshot: Option<(f64, PathBuf)>,
    pub time: Option<f64>,
    pub altitude_km: Option<f64>,
}

struct Bench {
    start: Instant,
    seconds: f64,
    out: PathBuf,
    last: Option<Instant>,
    /// first half: pure playback (B12); second half: parameter edits every 0.5 s (B8)
    intervals_ms: Vec<f64>,
    editing_intervals_ms: Vec<f64>,
    cpu_ms: Vec<f64>,
    first_ui_ms: f64,
    next_poke: f64,
    poke: Option<(u64, Instant)>,
    latencies_ms: Vec<f64>,
    compute_ms: Vec<f64>,
    flip: bool,
}

pub struct RiseApp {
    req: SimulationInput,
    path: String,
    configs: Vec<PathBuf>,
    errors: Vec<String>,
    status: String,
    thermo: ThermoChoice,
    feed: FeedSettings,
    thermal: ThermalSettings,
    worker: Worker,
    next_id: u64,
    pending: Option<(u64, Instant)>,
    out: Option<Arc<Output>>,
    sim_error: Option<String>,
    tab: Tab,
    t: f64,
    playing: bool,
    speed: f64,
    last_frame: Instant,
    wall_clock: f32,
    renderer: Arc<Mutex<Option<Renderer>>>,
    camera: Option<Camera>,
    field: Field,
    cutaway: bool,
    show_particles: bool,
    altitude_m: f64,
    tracers: Tracers,
    plume: PlumeWorker,
    particle_buf: Vec<f32>,
    mesh: Arc<Mesh>,
    mesh_gen: u64,
    mesh_key: Option<(u64, Field, bool)>,
    field_range: (f64, f64, &'static str, f64),
    bench: Option<Bench>,
    screenshot: Option<(Instant, f64, PathBuf)>,
}

/// Engines built into the program: name, file name, contents.
const ENGINES: [(&str, &str, &str); 7] = [
    (
        "NASA RS-25 (Space Shuttle, SLS)",
        "nasa_rs25.yaml",
        include_str!("../../../configs/engines/nasa_rs25.yaml"),
    ),
    (
        "NASA F-1 (Saturn V, first stage)",
        "nasa_f1.yaml",
        include_str!("../../../configs/engines/nasa_f1.yaml"),
    ),
    (
        "NASA J-2 (Saturn V, upper stages)",
        "nasa_j2.yaml",
        include_str!("../../../configs/engines/nasa_j2.yaml"),
    ),
    (
        "NASA RL10A-3-3A (Centaur)",
        "nasa_rl10a_3_3a.yaml",
        include_str!("../../../configs/engines/nasa_rl10a_3_3a.yaml"),
    ),
    (
        "SpaceX Merlin 1D (Falcon 9)",
        "spacex_merlin_1d.yaml",
        include_str!("../../../configs/engines/spacex_merlin_1d.yaml"),
    ),
    (
        "SpaceX Merlin Vacuum (Falcon 9, second stage)",
        "spacex_merlin_vacuum.yaml",
        include_str!("../../../configs/engines/spacex_merlin_vacuum.yaml"),
    ),
    (
        "SpaceX Raptor (Super Heavy, 2019)",
        "spacex_raptor.yaml",
        include_str!("../../../configs/engines/spacex_raptor.yaml"),
    ),
];

/// Engine files of the user's own in `configs/engines`.
fn list_configs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir("configs/engines")
        .map(|d| {
            d.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    let name = p.file_name().unwrap_or_default();
                    ENGINES.iter().all(|e| name != e.1)
                })
                .filter(|p| p.extension().is_some_and(|x| x == "yaml" || x == "yml"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

impl RiseApp {
    pub fn new(cc: &eframe::CreationContext<'_>, args: Args) -> Self {
        let ctx = cc.egui_ctx.clone();
        let worker = Worker::spawn(move || ctx.request_repaint());
        let ctx = cc.egui_ctx.clone();
        let plume = PlumeWorker::spawn(move || ctx.request_repaint());
        let configs = list_configs();
        let (name, file, yaml) = ENGINES[0];
        let built_in = parse_engine_config(yaml, file).expect("built-in engines are valid");
        let built_in_path = format!("configs/engines/{file}");
        let (req, path, status) = match args.config.clone() {
            Some(p) => match load_engine_config(&p) {
                Ok(r) => (
                    r,
                    p.display().to_string(),
                    format!("Loaded {}", p.display()),
                ),
                Err(e) => (built_in, p.display().to_string(), e.to_string()),
            },
            None => (built_in, built_in_path, name.to_owned()),
        };
        let thermal = ThermalSettings {
            coolant: coolant_for(req.fuel.as_deref()),
            ..ThermalSettings::default()
        };
        let bench = args.bench.map(|(seconds, out)| Bench {
            start: Instant::now(),
            seconds,
            out,
            last: None,
            intervals_ms: Vec::new(),
            editing_intervals_ms: Vec::new(),
            cpu_ms: Vec::new(),
            first_ui_ms: f64::NAN,
            next_poke: seconds / 2.0,
            poke: None,
            latencies_ms: Vec::new(),
            compute_ms: Vec::new(),
            flip: false,
        });
        let mut app = Self {
            req,
            path,
            configs,
            errors: Vec::new(),
            status,
            thermo: args.thermo,
            feed: FeedSettings::default(),
            thermal,
            worker,
            next_id: 0,
            pending: None,
            out: None,
            sim_error: None,
            tab: args.tab.unwrap_or(Tab::Engine3D),
            t: 0.0,
            playing: bench.is_some(),
            speed: 1.0,
            last_frame: Instant::now(),
            wall_clock: 0.0,
            renderer: Arc::new(Mutex::new(None)),
            camera: None,
            field: Field::Mach,
            cutaway: true,
            show_particles: true,
            altitude_m: 0.0,
            tracers: Tracers::new(),
            plume,
            particle_buf: Vec::new(),
            mesh: Arc::new(Mesh::default()),
            mesh_gen: 0,
            mesh_key: None,
            field_range: (0.0, 1.0, "", 1.0),
            bench,
            screenshot: args.screenshot.map(|(s, p)| (Instant::now(), s, p)),
        };
        if let Some(t) = args.time {
            app.t = t;
        }
        if let Some(h) = args.altitude_km {
            app.altitude_m = h * 1e3;
        }
        app.submit();
        app
    }

    fn submit(&mut self) {
        // validate exactly as the CLI does: through the YAML schema
        match parse_engine_config(&to_yaml(&self.req), "parameters") {
            Ok(r) => {
                self.errors.clear();
                self.next_id += 1;
                self.pending = Some((self.next_id, Instant::now()));
                self.worker.submit(Job {
                    id: self.next_id,
                    request: r,
                    thermo: self.thermo,
                    feed: self.feed,
                    thermal: self.thermal,
                });
            }
            Err(e) => {
                self.errors = e
                    .to_string()
                    .lines()
                    .skip(1)
                    .map(|l| l.trim().to_owned())
                    .filter(|l| !l.is_empty())
                    .collect();
                if self.errors.is_empty() {
                    self.errors.push(e.to_string());
                }
            }
        }
    }

    fn receive(&mut self) {
        while let Ok((id, res)) = self.worker.rx.try_recv() {
            if let Some(b) = self.bench.as_mut() {
                if let Some((pid, t0)) = b.poke {
                    if id >= pid {
                        b.latencies_ms.push(t0.elapsed().as_secs_f64() * 1e3);
                        b.poke = None;
                    }
                }
            }
            if self.pending.is_some_and(|(p, _)| p == id) {
                self.pending = None;
            }
            match res {
                Ok(o) => {
                    if let Some(b) = self.bench.as_mut() {
                        b.compute_ms.push(o.compute_ms);
                    }
                    if self.camera.is_none() {
                        let p = &o.model.profile;
                        let r = p.r_m.iter().cloned().fold(0.0, f64::max) as f32;
                        let de = 2.0 * p.r_m[p.len() - 1] as f32;
                        self.camera = Some(Camera::fit(
                            p.x_m[0] as f32,
                            p.x_m[p.len() - 1] as f32,
                            r,
                            plume::SHOWN_RADII as f32 * 0.5 * de,
                        ));
                    }
                    self.sim_error = None;
                    self.out = Some(o);
                }
                Err(e) => self.sim_error = Some(e),
            }
        }
    }

    fn timeline_end(&self) -> f64 {
        let Some(o) = &self.out else { return 1.0 };
        match (self.tab, &o.feed) {
            (Tab::Feed, Ok((_, f))) => *f.time_s.last().unwrap_or(&1.0),
            _ => o
                .result
                .transient
                .as_ref()
                .and_then(|t| t.series.time_s.last().copied())
                .unwrap_or(1.0),
        }
    }

    fn load(&mut self, p: &Path) {
        match load_engine_config(p) {
            Ok(r) => self.open(
                r,
                p.display().to_string(),
                format!("Loaded {}", p.display()),
            ),
            Err(e) => self.status = e.to_string(),
        }
    }

    /// Show another engine.
    fn open(&mut self, r: SimulationInput, path: String, status: String) {
        self.thermal.coolant = coolant_for(r.fuel.as_deref());
        self.req = r;
        self.path = path;
        self.status = status;
        self.camera = None;
        self.t = 0.0;
        self.submit();
    }

    fn save(&mut self) {
        let p = PathBuf::from(&self.path);
        if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(d);
        }
        self.status = match std::fs::write(&p, to_yaml(&self.req)) {
            Ok(()) => {
                self.configs = list_configs();
                format!("Saved {}", p.display())
            }
            Err(e) => format!("Could not save {}: {e}", p.display()),
        };
    }

    fn export(&mut self) {
        let Some(o) = self.out.clone() else { return };
        let dir = PathBuf::from("output").join("app");
        let r = (|| -> std::io::Result<usize> {
            std::fs::create_dir_all(&dir)?;
            let mut n = 0;
            let mut put = |name: &str, data: &[u8]| -> std::io::Result<()> {
                std::fs::write(dir.join(name), data)?;
                n += 1;
                Ok(())
            };
            put(
                "result.json",
                rise_io::report::result_json(&o.result, Some(&o.model)).as_bytes(),
            )?;
            if let Some(t) = &o.result.transient {
                put(
                    "transient.csv",
                    rise_io::report::transient_csv(&t.series).as_bytes(),
                )?;
            }
            put(
                "axial_profile.csv",
                rise_io::report::profile_csv(&o.model).as_bytes(),
            )?;
            put(
                "altitude.csv",
                rise_io::report::altitude_csv(&o.model, TOP_M, 87).as_bytes(),
            )?;
            if let Ok((_, f)) = &o.feed {
                put("feed.csv", rise_io::report::feed_csv(f).as_bytes())?;
            }
            if let Ok((t, _, _)) = &o.thermal {
                put("thermal.csv", rise_io::report::thermal_csv(t).as_bytes())?;
            }
            let p = &o.model.profile;
            let thick =
                (0.1 * o.model.contour.throat_radius_m()).max(self.thermal.wall.thickness_m);
            let solid = revolve_wall(&p.x_m, &p.r_m, thick, 128, 0.0, std::f32::consts::TAU, None);
            put("engine.stl", &to_stl(&solid, &o.result.engine_name))?;
            put(
                "engine.gltf",
                to_gltf(&solid, &o.result.engine_name).as_bytes(),
            )?;
            drop(put);
            n += rise_io::report::write_nozzle_plots(&o.model, &dir)?.len();
            Ok(n)
        })();
        self.status = match r {
            Ok(n) => format!("Exported {n} files to {}", dir.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    // ---------------------------------------------------------------- panels

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading(RichText::new("RISE").strong());
            ui.separator();
            ui.label("Engine");
            let mut pick = None;
            egui::ComboBox::from_id_salt("engines")
                .selected_text("choose…")
                .height(320.0)
                .show_ui(ui, |ui| {
                    for (i, (name, file, _)) in ENGINES.iter().enumerate() {
                        if ui
                            .selectable_label(self.path.ends_with(file), *name)
                            .clicked()
                        {
                            pick = Some(i);
                        }
                    }
                    if !self.configs.is_empty() {
                        ui.separator();
                    }
                    for (i, c) in self.configs.iter().enumerate() {
                        let file = c.file_name().unwrap_or_default().to_string_lossy();
                        if ui.selectable_label(false, file).clicked() {
                            pick = Some(ENGINES.len() + i);
                        }
                    }
                });
            if let Some(i) = pick {
                if let Some((name, file, yaml)) = ENGINES.get(i) {
                    let r = parse_engine_config(yaml, file).expect("built-in engines are valid");
                    self.open(r, format!("configs/engines/{file}"), (*name).to_owned());
                } else {
                    let p = self.configs[i - ENGINES.len()].clone();
                    self.load(&p);
                }
            }
            ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(230.0));
            if ui.button("Load").clicked() {
                let p = PathBuf::from(&self.path);
                self.load(&p);
            }
            if ui.button("Save").clicked() {
                self.save();
            }
            if ui
                .button("Export all")
                .on_hover_text("CSV, JSON, SVG plots, STL and glTF into output/app/")
                .clicked()
            {
                self.export();
            }
            ui.separator();
            ui.label("Thermo");
            let before = self.thermo;
            egui::ComboBox::from_id_salt("thermo")
                .selected_text(match self.thermo {
                    ThermoChoice::Auto => "auto",
                    ThermoChoice::Cea => "NASA CEA",
                    ThermoChoice::Tables => "tables",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.thermo,
                        ThermoChoice::Auto,
                        "auto (CEA if found)",
                    );
                    ui.selectable_value(&mut self.thermo, ThermoChoice::Cea, "NASA CEA");
                    ui.selectable_value(&mut self.thermo, ThermoChoice::Tables, "built-in tables");
                });
            if before != self.thermo {
                self.submit();
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(o) = &self.out {
                ui.label(RichText::new(&o.thermo_source).color(C3));
                ui.label(format!("pipeline {:.1} ms", o.compute_ms));
            }
            if self.pending.is_some() {
                ui.spinner();
            }
            ui.separator();
            ui.label(&self.status);
        });
    }

    fn params(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let r = &mut self.req;
        ui.horizontal(|ui| {
            ui.label("Name");
            changed |= ui.text_edit_singleline(&mut r.engine_name).lost_focus();
        });
        egui::CollapsingHeader::new("Propellants")
            .default_open(true)
            .show(ui, |ui| {
                changed |= opt_combo(ui, "Oxidizer", &mut r.oxidizer, &["LOX", "N2O4", "N2O"]);
                changed |= opt_combo(
                    ui,
                    "Fuel",
                    &mut r.fuel,
                    &["RP1", "LH2", "CH4", "MMH", "Ethanol"],
                );
                changed |= opt_num(
                    ui,
                    "Mixture ratio O/F",
                    &mut r.mixture_ratio,
                    1.0,
                    "",
                    0.01,
                    2.0,
                );
            });
        egui::CollapsingHeader::new("Chamber")
            .default_open(true)
            .show(ui, |ui| {
                changed |= num(
                    ui,
                    "Chamber pressure",
                    &mut r.chamber_pressure_pa,
                    1e-6,
                    "MPa",
                    0.01,
                );
                changed |= num(
                    ui,
                    "Ambient pressure",
                    &mut r.ambient_pressure_pa,
                    1e-3,
                    "kPa",
                    0.5,
                );
                changed |= num(
                    ui,
                    "Mass flow (1.x)",
                    &mut r.mass_flow_kg_s,
                    1.0,
                    "kg/s",
                    0.01,
                );
                changed |= num(ui, "L*", &mut r.characteristic_length_m, 1.0, "m", 0.005);
                changed |= num(
                    ui,
                    "Contraction ratio",
                    &mut r.contraction_ratio,
                    1.0,
                    "",
                    0.05,
                );
                changed |= num(
                    ui,
                    "Convergent half-angle",
                    &mut r.convergent_half_angle_deg,
                    1.0,
                    "°",
                    0.2,
                );
            });
        egui::CollapsingHeader::new("Nozzle")
            .default_open(true)
            .show(ui, |ui| {
                changed |= num(ui, "Throat area", &mut r.throat_area_m2, 1e4, "cm²", 0.05);
                changed |= num(ui, "Exit area", &mut r.exit_area_m2, 1e4, "cm²", 0.2);
                ui.label(
                    RichText::new(format!(
                        "ε = Ae/At = {:.2}",
                        r.exit_area_m2 / r.throat_area_m2
                    ))
                    .weak(),
                );
                let methods = [
                    "60_percent_bell",
                    "70_percent_bell",
                    "80_percent_bell",
                    "90_percent_bell",
                    "conical",
                ];
                ui.horizontal(|ui| {
                    ui.label("Contour");
                    egui::ComboBox::from_id_salt("method")
                        .selected_text(r.nozzle_length_method.clone())
                        .show_ui(ui, |ui| {
                            for m in methods {
                                changed |= ui
                                    .selectable_value(&mut r.nozzle_length_method, m.to_owned(), m)
                                    .changed();
                            }
                        });
                });
                changed |= num(
                    ui,
                    "Divergent half-angle",
                    &mut r.divergent_half_angle_deg,
                    1.0,
                    "°",
                    0.2,
                );
            });
        egui::CollapsingHeader::new("Transient (1.x model)")
            .default_open(false)
            .show(ui, |ui| {
                changed |= opt_num(ui, "Burn time", &mut r.burn_time_s, 1.0, "s", 0.05, 5.0);
                changed |= opt_num(ui, "Time step", &mut r.time_step_s, 1e3, "ms", 0.01, 5e-4);
                changed |= opt_num(
                    ui,
                    "Initial pc",
                    &mut r.initial_chamber_pressure_pa,
                    1e-6,
                    "MPa",
                    0.01,
                    r.chamber_pressure_pa,
                );
                changed |= opt_num(
                    ui,
                    "Propellant mass",
                    &mut r.propellant_mass_kg,
                    1.0,
                    "kg",
                    0.1,
                    10.0,
                );
                changed |= opt_num(
                    ui,
                    "Min pc",
                    &mut r.min_chamber_pressure_pa,
                    1e-6,
                    "MPa",
                    0.01,
                    5e5,
                );
            });
        egui::CollapsingHeader::new("Manual thermochemistry")
            .default_open(false)
            .show(ui, |ui| {
                ui.label(RichText::new("Overrides the selected source when set.").weak());
                changed |= opt_num(ui, "γ", &mut r.gamma, 1.0, "", 0.001, 1.2);
                changed |= opt_num(
                    ui,
                    "Molecular weight",
                    &mut r.molecular_weight_kg_per_kmol,
                    1.0,
                    "kg/kmol",
                    0.05,
                    22.0,
                );
                changed |= opt_num(
                    ui,
                    "Chamber temperature",
                    &mut r.chamber_temperature_k,
                    1.0,
                    "K",
                    5.0,
                    3000.0,
                );
                changed |= opt_num(
                    ui,
                    "Exit velocity",
                    &mut r.exit_velocity_m_s,
                    1.0,
                    "m/s",
                    5.0,
                    2500.0,
                );
                changed |= opt_num(
                    ui,
                    "Exit pressure",
                    &mut r.exit_pressure_pa,
                    1e-3,
                    "kPa",
                    0.5,
                    101325.0,
                );
            });
        egui::CollapsingHeader::new("Feed system")
            .default_open(false)
            .show(ui, |ui| {
                let f = &mut self.feed;
                ui.horizontal(|ui| {
                    changed |= ui
                        .selectable_value(&mut f.mode, PressMode::Blowdown, "Blowdown")
                        .changed();
                    changed |= ui
                        .selectable_value(&mut f.mode, PressMode::Regulated, "Regulated")
                        .changed();
                });
                changed |= num(
                    ui,
                    "Tank / chamber pressure",
                    &mut f.tank_to_chamber,
                    1.0,
                    "×",
                    0.01,
                );
                if f.mode == PressMode::Blowdown {
                    changed |= num(ui, "Polytropic n", &mut f.polytropic_n, 1.0, "", 0.01);
                    changed |= num(ui, "Initial ullage", &mut f.ullage, 100.0, "%", 0.5);
                }
                changed |= num(ui, "Burn", &mut f.burn_s, 1.0, "s", 0.05);
                changed |= num(ui, "Fuel valve lag", &mut f.fuel_lag_s, 1e3, "ms", 1.0);
                changed |= num(ui, "Valve ramp", &mut f.ramp_s, 1e3, "ms", 1.0);
                f.polytropic_n = f.polytropic_n.clamp(1.0, 1.67);
                f.ullage = f.ullage.clamp(0.02, 0.95);
                f.ramp_s = f.ramp_s.max(0.0);
                f.burn_s = f.burn_s.clamp(0.05, 120.0);
            });
        egui::CollapsingHeader::new("Cooling jacket")
            .default_open(false)
            .show(ui, |ui| {
                let t = &mut self.thermal;
                ui.horizontal(|ui| {
                    ui.label("Wall");
                    for w in [presets::CUCRZR, presets::INCONEL_718, presets::SS316L] {
                        if ui.selectable_label(t.wall.name == w.name, w.name).clicked() {
                            t.wall = Wall {
                                thickness_m: t.wall.thickness_m,
                                ..w
                            };
                            changed = true;
                        }
                    }
                });
                changed |= num(
                    ui,
                    "Wall thickness",
                    &mut t.wall.thickness_m,
                    1e3,
                    "mm",
                    0.05,
                );
                ui.horizontal(|ui| {
                    ui.label("Coolant");
                    for c in [presets::RP1, presets::ETHANOL, presets::WATER] {
                        if ui
                            .selectable_label(t.coolant.name == c.name, c.name)
                            .clicked()
                        {
                            t.coolant = c;
                            changed = true;
                        }
                    }
                });
                changed |= num(
                    ui,
                    "Coolant flow / fuel flow",
                    &mut t.coolant_fraction,
                    100.0,
                    "%",
                    1.0,
                );
                let mut ch = t.channels as f64;
                if num(ui, "Channels", &mut ch, 1.0, "", 1.0) {
                    t.channels = ch.round().clamp(1.0, 2000.0) as usize;
                    changed = true;
                }
                changed |= num(ui, "Channel width", &mut t.channel_width_m, 1e3, "mm", 0.05);
                changed |= num(
                    ui,
                    "Channel height",
                    &mut t.channel_height_m,
                    1e3,
                    "mm",
                    0.05,
                );
                changed |= num(ui, "Coolant inlet", &mut t.inlet_k, 1.0, "K", 1.0);
                t.wall.thickness_m = t.wall.thickness_m.max(1e-5);
                t.channel_width_m = t.channel_width_m.max(1e-5);
                t.channel_height_m = t.channel_height_m.max(1e-5);
                t.coolant_fraction = t.coolant_fraction.max(0.01);
            });
        for e in &self.errors {
            ui.colored_label(RED, e);
        }
        if changed {
            self.submit();
        }
    }

    fn timeline(&mut self, ui: &mut egui::Ui) {
        let end = self.timeline_end();
        ui.horizontal(|ui| {
            if ui
                .button(if self.playing { "Pause" } else { "Play" })
                .clicked()
            {
                self.playing = !self.playing;
                if self.t >= end {
                    self.t = 0.0;
                }
            }
            if ui
                .button("Restart")
                .on_hover_text("Back to t = 0")
                .clicked()
            {
                self.t = 0.0;
            }
            ui.label("Speed");
            egui::ComboBox::from_id_salt("speed")
                .selected_text(format!("{}×", self.speed))
                .width(60.0)
                .show_ui(ui, |ui| {
                    for s in [0.1, 0.25, 0.5, 1.0, 2.0, 5.0] {
                        ui.selectable_value(&mut self.speed, s, format!("{s}×"));
                    }
                });
            ui.spacing_mut().slider_width = (ui.available_width() - 120.0).max(100.0);
            ui.add(
                egui::Slider::new(&mut self.t, 0.0..=end)
                    .suffix(" s")
                    .max_decimals(3),
            );
        });
    }

    // ----------------------------------------------------------------- views

    fn view_transient(&mut self, ui: &mut egui::Ui, o: &Output) {
        let Some(tr) = &o.result.transient else {
            ui.label("This config has no transient section (burn_time_s / time_step_s).");
            return;
        };
        let s = &tr.series;
        let h = ((ui.available_height() - 20.0) / 2.0).clamp(160.0, 320.0);
        let cur = Some(self.t);
        ui.columns(2, |c| {
            plot::show(
                &mut c[0],
                &Plot {
                    cursor_x: cur,
                    y_scale: 1e-6,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Chamber pressure", "t [s]", "MPa")
                },
                &[Series {
                    name: "pc",
                    x: &s.time_s,
                    y: &s.chamber_pressure_pa,
                    color: C1,
                }],
            );
            plot::show(
                &mut c[1],
                &Plot {
                    cursor_x: cur,
                    y_scale: 1e-3,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Thrust", "t [s]", "kN")
                },
                &[Series {
                    name: "F",
                    x: &s.time_s,
                    y: &s.thrust_n,
                    color: C2,
                }],
            );
        });
        ui.columns(2, |c| {
            plot::show(
                &mut c[0],
                &Plot {
                    cursor_x: cur,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Specific impulse", "t [s]", "s")
                },
                &[Series {
                    name: "Isp",
                    x: &s.time_s,
                    y: &s.specific_impulse_s,
                    color: C3,
                }],
            );
            plot::show(
                &mut c[1],
                &Plot {
                    cursor_x: cur,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Mass flow and propellant left", "t [s]", "kg/s, kg")
                },
                &[
                    Series {
                        name: "mass flow [kg/s]",
                        x: &s.time_s,
                        y: &s.mass_flow_kg_s,
                        color: C4,
                    },
                    Series {
                        name: "remaining [kg]",
                        x: &s.time_s,
                        y: &s.remaining_propellant_kg,
                        color: C1,
                    },
                ],
            );
        });
        let g = &o.result.geometry;
        ui.label(
            RichText::new(format!(
                "1.x steady point: F = {:.1} N, Isp = {:.1} s, ε = {:.2}, Dt = {:.2} mm, chamber L = {:.1} mm",
                o.result.thrust_n,
                o.result.specific_impulse_s,
                o.result.expansion_ratio,
                g.throat_diameter_m * 1e3,
                g.chamber_length_m * 1e3
            ))
            .weak(),
        );
    }

    fn view_nozzle(&mut self, ui: &mut egui::Ui, o: &Output) {
        let m = &o.model;
        let p = &m.profile;
        let c = &m.contour;
        let neg: Vec<f64> = p.r_m.iter().map(|r| -r).collect();
        let h = ((ui.available_height() - 60.0) / 3.0).clamp(150.0, 260.0);
        plot::show(
            ui,
            &Plot {
                x_scale: 1e3,
                y_scale: 1e3,
                height: h,
                equal_aspect: true,
                ..Plot::new("Contour (to scale)", "x [mm] (throat at 0)", "r [mm]")
            },
            &[
                Series {
                    name: "wall",
                    x: &p.x_m,
                    y: &p.r_m,
                    color: C2,
                },
                Series {
                    name: "",
                    x: &p.x_m,
                    y: &neg,
                    color: C2,
                },
            ],
        );
        let amb = [HLine {
            y: o.request.ambient_pressure_pa,
            label: "ambient",
            color: RED,
        }];
        ui.columns(2, |c| {
            plot::show(
                &mut c[0],
                &Plot {
                    x_scale: 1e3,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Mach number", "x [mm]", "")
                },
                &[Series {
                    name: "M",
                    x: &p.x_m,
                    y: &p.mach,
                    color: C1,
                }],
            );
            plot::show(
                &mut c[1],
                &Plot {
                    x_scale: 1e3,
                    y_scale: 1e-6,
                    height: h,
                    hlines: &amb,
                    y_from_zero: true,
                    ..Plot::new("Static pressure", "x [mm]", "MPa")
                },
                &[Series {
                    name: "p",
                    x: &p.x_m,
                    y: &p.pressure_pa,
                    color: C3,
                }],
            );
        });
        ui.columns(2, |c| {
            plot::show(
                &mut c[0],
                &Plot {
                    x_scale: 1e3,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Static temperature", "x [mm]", "K")
                },
                &[Series {
                    name: "T",
                    x: &p.x_m,
                    y: &p.temperature_k,
                    color: C2,
                }],
            );
            plot::show(
                &mut c[1],
                &Plot {
                    x_scale: 1e3,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Velocity", "x [mm]", "m/s")
                },
                &[Series {
                    name: "u",
                    x: &p.x_m,
                    y: &p.velocity_m_s,
                    color: C4,
                }],
            );
        });
        let n = p.len() - 1;
        ui.label(
            RichText::new(format!(
                "{}  θn {:.1}°, θe {:.1}°, γ_eff {:.4} (chamber {:.4})  exit: M {:.3}, {:.0} Pa, {:.0} K, {:.0} m/s  choked mass flow {:.4} kg/s",
                match m.kind {
                    rise_core::nozzle::NozzleKind::Bell { fraction } => format!("{:.0}% Rao bell", fraction * 100.0),
                    rise_core::nozzle::NozzleKind::Conical { half_angle_deg } => format!("{half_angle_deg:.1}° cone"),
                },
                c.theta_n_rad.to_degrees(),
                c.theta_e_rad.to_degrees(),
                m.gas.gamma,
                m.chamber_gamma,
                p.mach[n],
                p.pressure_pa[n],
                p.temperature_k[n],
                p.velocity_m_s[n],
                m.mass_flow_kg_s
            ))
            .weak(),
        );
    }

    fn view_altitude(&mut self, ui: &mut egui::Ui, o: &Output) {
        let h: Vec<f64> = o.altitude.iter().map(|a| a.0).collect();
        let f: Vec<f64> = o.altitude.iter().map(|a| a.1.thrust_n).collect();
        let isp: Vec<f64> = o.altitude.iter().map(|a| a.1.specific_impulse_s).collect();
        let pr: Vec<f64> = o
            .altitude
            .iter()
            .map(|a| a.2.exit_to_ambient.min(1e3))
            .collect();
        let ht = ((ui.available_height() - 40.0) / 3.0).clamp(150.0, 260.0);
        let mark = Some(self.altitude_m);
        plot::show(
            ui,
            &Plot {
                x_scale: 1e-3,
                y_scale: 1e-3,
                cursor_x: mark,
                height: ht,
                ..Plot::new(
                    "Thrust vs altitude (US Std. Atmosphere 1976)",
                    "h [km]",
                    "kN",
                )
            },
            &[Series {
                name: "F",
                x: &h,
                y: &f,
                color: C2,
            }],
        );
        plot::show(
            ui,
            &Plot {
                x_scale: 1e-3,
                cursor_x: mark,
                height: ht,
                ..Plot::new("Specific impulse", "h [km]", "s")
            },
            &[Series {
                name: "Isp",
                x: &h,
                y: &isp,
                color: C3,
            }],
        );
        let one = [HLine {
            y: 1.0,
            label: "pe = pa",
            color: RED,
        }];
        if let Some(hx) = plot::show(
            ui,
            &Plot {
                x_scale: 1e-3,
                cursor_x: mark,
                hlines: &one,
                height: ht,
                ..Plot::new(
                    "Exit / ambient pressure (capped at 1000)",
                    "h [km]",
                    "pe/pa",
                )
            },
            &[Series {
                name: "pe/pa",
                x: &h,
                y: &pr,
                color: C1,
            }],
        ) {
            if ui.input(|i| i.pointer.primary_down()) {
                self.altitude_m = hx.clamp(0.0, TOP_M);
            }
        }
        if let Some(cross) = o
            .altitude
            .windows(2)
            .find(|w| w[0].2.exit_to_ambient < 1.0 && w[1].2.exit_to_ambient >= 1.0)
        {
            ui.label(RichText::new(format!("Ideal expansion (pe = pa) near {:.1} km. Click the lower plot to move the 3D view's altitude.", cross[1].0 / 1e3)).weak());
        }
    }

    fn view_feed(&mut self, ui: &mut egui::Ui, o: &Output) {
        let (input, s) = match &o.feed {
            Ok(v) => (&v.0, &v.1),
            Err(e) => {
                ui.colored_label(RED, e);
                return;
            }
        };
        let k = s.index_at(self.t);
        crate::pid::show(ui, input, s, k, self.wall_clock);
        let h = ((ui.available_height() - 10.0) / 2.0).clamp(140.0, 240.0);
        let cur = Some(self.t);
        ui.columns(2, |c| {
            {
                plot::show(
                    &mut c[0],
                    &Plot {
                        cursor_x: cur,
                        y_scale: 1e-5,
                        height: h,
                        y_from_zero: true,
                        ..Plot::new("Pressures", "t [s]", "bar")
                    },
                    &[
                        Series {
                            name: "chamber",
                            x: &s.time_s,
                            y: &s.chamber_pressure_pa,
                            color: C2,
                        },
                        Series {
                            name: "ox tank",
                            x: &s.time_s,
                            y: &s.ox_tank_pressure_pa,
                            color: C1,
                        },
                        Series {
                            name: "fuel tank",
                            x: &s.time_s,
                            y: &s.fuel_tank_pressure_pa,
                            color: C4,
                        },
                    ],
                );
            }
            plot::show(
                &mut c[1],
                &Plot {
                    cursor_x: cur,
                    height: h,
                    y_from_zero: true,
                    ..Plot::new("Mass flows", "t [s]", "kg/s")
                },
                &[
                    Series {
                        name: "oxidizer",
                        x: &s.time_s,
                        y: &s.ox_mass_flow_kg_s,
                        color: C1,
                    },
                    Series {
                        name: "fuel",
                        x: &s.time_s,
                        y: &s.fuel_mass_flow_kg_s,
                        color: C4,
                    },
                ],
            );
        });
        let mr: Vec<f64> = (0..s.len()).map(|i| s.mixture_ratio(i)).collect();
        let mr_design = o.request.mixture_ratio.unwrap_or(1.0);
        let design = [HLine {
            y: mr_design,
            label: "design O/F",
            color: RED,
        }];
        plot::show(ui, &Plot { cursor_x: cur, hlines: &design, height: h * 0.8, y_max: Some(2.0 * mr_design), y_from_zero: true, ..Plot::new("Mixture ratio (start/stop spikes clipped; thermochemistry held at the design O/F)", "t [s]", "") }, &[Series { name: "O/F", x: &s.time_s, y: &mr, color: C3 }]);
    }

    fn view_thermal(&mut self, ui: &mut egui::Ui, o: &Output) {
        let (t, warns, jacket) = match &o.thermal {
            Ok(v) => (&v.0, &v.1, &v.2),
            Err(e) => {
                ui.colored_label(RED, e);
                return;
            }
        };
        for w in warns {
            ui.colored_label(RED, format!("Warning: {}", w.message));
        }
        if warns.is_empty() {
            ui.colored_label(C3, "Wall and coolant stay within their limits.");
        }
        let h = ((ui.available_height() - 50.0) / 3.0).clamp(140.0, 260.0);
        let lim = [
            HLine {
                y: self.thermal.wall.max_temperature_k,
                label: "wall limit",
                color: RED,
            },
            HLine {
                y: jacket.coolant.max_temperature_k,
                label: "coolant limit",
                color: C4,
            },
        ];
        plot::show(
            ui,
            &Plot {
                x_scale: 1e3,
                hlines: &lim,
                height: h,
                y_from_zero: true,
                ..Plot::new(
                    "Temperatures (coolant flows from the exit to the injector)",
                    "x [mm] (throat at 0)",
                    "K",
                )
            },
            &[
                Series {
                    name: "wall, gas side",
                    x: &t.x_m,
                    y: &t.wall_gas_side_k,
                    color: C2,
                },
                Series {
                    name: "wall, coolant side",
                    x: &t.x_m,
                    y: &t.wall_coolant_side_k,
                    color: C3,
                },
                Series {
                    name: "coolant",
                    x: &t.x_m,
                    y: &t.coolant_k,
                    color: C1,
                },
            ],
        );
        plot::show(
            ui,
            &Plot {
                x_scale: 1e3,
                y_scale: 1e-6,
                height: h,
                y_from_zero: true,
                ..Plot::new("Heat flux (Bartz)", "x [mm]", "MW/m²")
            },
            &[Series {
                name: "q",
                x: &t.x_m,
                y: &t.heat_flux_w_m2,
                color: C2,
            }],
        );
        plot::show(
            ui,
            &Plot {
                x_scale: 1e3,
                y_scale: 1e-5,
                height: h * 0.8,
                ..Plot::new("Coolant pressure", "x [mm]", "bar")
            },
            &[Series {
                name: "p",
                x: &t.x_m,
                y: &t.coolant_pressure_pa,
                color: C1,
            }],
        );
        let n = t.x_m.len();
        ui.label(
            RichText::new(format!(
                "Q = {:.1} kW into {} at {:.3} kg/s: {:.0} K in, {:.0} K out, Δp {:.2} bar. Bartz is an engineering correlation (typically ±30 %, often high).",
                t.total_heat_w / 1e3,
                jacket.coolant.name,
                jacket.mass_flow_kg_s,
                t.coolant_k[n - 1],
                t.coolant_k[0],
                (t.coolant_pressure_pa[n - 1] - t.coolant_pressure_pa[0]) / 1e5
            ))
            .weak(),
        );
    }

    fn field_values(&self, o: &Output) -> Option<(Vec<f64>, &'static str, f64)> {
        let p = &o.model.profile;
        Some(match self.field {
            Field::Metal => return None,
            Field::Mach => (p.mach.clone(), "", 1.0),
            Field::Pressure => (
                p.pressure_pa.iter().map(|v| v.max(1.0).log10()).collect(),
                "log10 Pa",
                1.0,
            ),
            Field::Temperature => (p.temperature_k.clone(), "K", 1.0),
            Field::WallTemperature => {
                (o.thermal.as_ref().ok()?.0.wall_gas_side_k.clone(), "K", 1.0)
            }
            Field::HeatFlux => (
                o.thermal.as_ref().ok()?.0.heat_flux_w_m2.clone(),
                "MW/m²",
                1e-6,
            ),
        })
    }

    fn view_3d(&mut self, ui: &mut egui::Ui, o: &Arc<Output>, dt: f32) {
        ui.horizontal(|ui| {
            ui.label("Colour");
            egui::ComboBox::from_id_salt("field")
                .selected_text(self.field.label())
                .show_ui(ui, |ui| {
                    for f in Field::ALL {
                        ui.selectable_value(&mut self.field, f, f.label());
                    }
                });
            ui.checkbox(&mut self.cutaway, "Cutaway");
            ui.checkbox(&mut self.show_particles, "Flow and plume");
            ui.separator();
            ui.label("Altitude");
            let mut km = self.altitude_m / 1e3;
            if ui
                .add(
                    egui::Slider::new(&mut km, 0.0..=TOP_M / 1e3)
                        .suffix(" km")
                        .max_decimals(1),
                )
                .changed()
            {
                self.altitude_m = km * 1e3;
            }
            if ui.button("Reset view").clicked() {
                self.camera = None;
            }
        });

        // mesh (rebuilt only when the engine, the field or the cutaway changes)
        let key = (o.id, self.field, self.cutaway);
        if self.mesh_key != Some(key) {
            let p = &o.model.profile;
            let vals = self.field_values(o);
            let norm = vals.as_ref().map(|(v, unit, scale)| {
                let lo = v.iter().cloned().fold(f64::MAX, f64::min);
                let hi = v.iter().cloned().fold(f64::MIN, f64::max);
                self.field_range = (lo, hi, unit, *scale);
                v.iter()
                    .map(|x| if hi > lo { (x - lo) / (hi - lo) } else { 0.5 })
                    .collect::<Vec<f64>>()
            });
            let (t0, t1) = if self.cutaway {
                (std::f32::consts::FRAC_PI_2, std::f32::consts::TAU)
            } else {
                (0.0, std::f32::consts::TAU)
            };
            let thick = 0.12 * o.model.contour.throat_radius_m();
            self.mesh = Arc::new(revolve_wall(
                &p.x_m,
                &p.r_m,
                thick,
                96,
                t0,
                t1,
                norm.as_deref(),
            ));
            self.mesh_gen += 1;
            self.mesh_key = Some(key);
        }
        if self.camera.is_none() {
            let p = &o.model.profile;
            let r = p.r_m.iter().cloned().fold(0.0, f64::max) as f32;
            let de = 2.0 * p.r_m[p.len() - 1] as f32;
            self.camera = Some(Camera::fit(
                p.x_m[0] as f32,
                p.x_m[p.len() - 1] as f32,
                r,
                plume::SHOWN_RADII as f32 * 0.5 * de,
            ));
        }

        let avail = ui.available_size() - Vec2::new(0.0, 4.0);
        let (rect, resp) =
            ui.allocate_exact_size(avail.max(Vec2::new(200.0, 200.0)), Sense::click_and_drag());
        let cam = self.camera.as_mut().expect("set above");
        if resp.dragged() {
            let d = resp.drag_delta();
            cam.yaw -= d.x * 0.008;
            cam.pitch = (cam.pitch + d.y * 0.008).clamp(-1.45, 1.45);
        }
        let reset = resp.double_clicked();
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                cam.zoom = (cam.zoom * (-scroll * 0.002).exp()).clamp(0.3, 8.0);
            }
        }
        if bench_active(&self.bench) {
            cam.yaw += dt * 0.4;
        }
        let cam = *cam;
        if reset {
            self.camera = None;
        }
        let (mvp, view) = cam.matrices(rect.width() / rect.height());

        // engine state at the playback time and altitude
        let model = &o.model;
        let pc_design = model.gas.chamber_pressure_pa;
        let pc_t = o
            .result
            .transient
            .as_ref()
            .and_then(|t| plot::sample(&t.series.time_s, &t.series.chamber_pressure_pa, self.t))
            .unwrap_or(pc_design);
        let throttle = (pc_t / pc_design).clamp(0.0, 2.0) as f32;
        let pa = standard_atmosphere(self.altitude_m).pressure_pa;
        let pa_eff = if throttle > 0.0 {
            pa / f64::from(throttle)
        } else {
            pa
        };
        let plume = model.plume(pa_eff);
        let perf = model.performance(pa);
        // the exhaust needs roughly twice the ambient pressure to be supersonic
        let running = pc_t > 2.0 * pa.max(1.0);
        let mut solved = None;
        if self.show_particles && running {
            let air = standard_atmosphere(self.altitude_m).density_kg_m3;
            solved = self
                .plume
                .get(o, pa_eff, air / f64::from(throttle.max(1e-3)));
            let mach = &model.profile.mach;
            let flow = plume::Flow {
                engine: plume::engine_key(o),
                profile: &model.profile,
                throat: model.contour.throat_index,
                nozzle: model.field.as_ref(),
                jet: solved.as_ref().map(|s| &s.jet),
                gamma: model.gas.gamma,
                mach_range: (mach[0], mach[mach.len() - 1]),
            };
            self.tracers
                .step(f64::from(dt.min(0.05)), &flow, &mut self.particle_buf);
        } else {
            self.tracers.clear();
            self.particle_buf.clear();
        }
        let ppp = ui.ctx().pixels_per_point();
        let point_px = rect.height() * ppp / (2.0 * (0.75f32 / 2.0).tan());
        let frame = view3d::Frame {
            mesh: self.mesh.clone(),
            mesh_generation: self.mesh_gen,
            mvp,
            view,
            particles: self.particle_buf.clone(),
            point_px,
            plume: solved.clone().map(|s| (s, throttle.min(1.0))),
            eye: cam.eye(),
            target_x: cam.target[0],
        };
        ui.painter()
            .add(view3d::callback(rect, self.renderer.clone(), frame));

        // overlays: legend and readout
        let painter = ui.painter_at(rect);
        let font = FontId::proportional(12.0);
        if self.field != Field::Metal && self.mesh_key.is_some() {
            let (lo, hi, unit, scale) = self.field_range;
            let bar = egui::Rect::from_min_size(
                rect.right_top() + Vec2::new(-46.0, 40.0),
                Vec2::new(14.0, 160.0),
            );
            let n = 32;
            for i in 0..n {
                let c = view3d::viridis(1.0 - i as f32 / (n - 1) as f32);
                let y0 = bar.top() + bar.height() * i as f32 / n as f32;
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(bar.left(), y0),
                        Vec2::new(bar.width(), bar.height() / n as f32 + 1.0),
                    ),
                    0.0,
                    Color32::from_rgb(
                        (c[0] * 255.0) as u8,
                        (c[1] * 255.0) as u8,
                        (c[2] * 255.0) as u8,
                    ),
                );
            }
            painter.text(
                bar.left_top() - Vec2::new(4.0, 0.0),
                Align2::RIGHT_TOP,
                plot::fmt_tick(hi * scale),
                font.clone(),
                Color32::WHITE,
            );
            painter.text(
                bar.left_bottom() - Vec2::new(4.0, 0.0),
                Align2::RIGHT_BOTTOM,
                plot::fmt_tick(lo * scale),
                font.clone(),
                Color32::WHITE,
            );
            painter.text(
                bar.center_top() - Vec2::new(0.0, 6.0),
                Align2::CENTER_BOTTOM,
                format!("{} {}", self.field.label(), unit),
                font.clone(),
                Color32::WHITE,
            );
        }
        let lines = [
            format!(
                "t = {:.2} s   pc = {:.2} MPa ({:.0}% of design, 1.x transient)",
                self.t,
                pc_t / 1e6,
                pc_t / pc_design * 100.0
            ),
            format!("h = {:.1} km   pa = {:.0} Pa", self.altitude_m / 1e3, pa),
            {
                // thrust at pc(t): the vacuum part scales with pc, the pressure term doesn't
                let ratio = pc_t / pc_design;
                let f = if perf.separated {
                    perf.thrust_n * ratio
                } else {
                    model.vacuum_thrust_n * ratio - pa * model.exit_area_m2
                };
                let isp = if ratio > 0.0 {
                    f / (model.mass_flow_kg_s * ratio * 9.80665)
                } else {
                    0.0
                };
                format!(
                    "F = {:.0} N   Isp = {:.1} s{}",
                    f,
                    isp,
                    if perf.separated {
                        "   (flow separated)"
                    } else {
                        ""
                    }
                )
            },
            format!(
                "exit: {}   pe/pa = {}",
                plume.state.label(),
                if plume.exit_to_ambient.is_finite() {
                    format!("{:.2}", plume.exit_to_ambient)
                } else {
                    "∞ (vacuum)".into()
                }
            ),
        ];
        for (i, l) in lines.iter().enumerate() {
            painter.text(
                rect.left_top() + Vec2::new(10.0, 10.0 + 17.0 * i as f32),
                Align2::LEFT_TOP,
                l,
                font.clone(),
                Color32::from_gray(230),
            );
        }
        let status = if solved.is_none() && self.plume.busy() {
            "computing the exhaust flow · "
        } else if solved.as_ref().is_some_and(|s| !s.refined) || self.plume.busy() {
            "refining the exhaust flow · "
        } else {
            ""
        };
        painter.text(
            rect.left_bottom() + Vec2::new(10.0, -8.0),
            Align2::LEFT_BOTTOM,
            format!(
                "drag: orbit · wheel: zoom · double-click: reset · {status}tracers move with the \
                 computed gas velocity, {:.0}× slower than real",
                Tracers::slowdown(&model.profile)
            ),
            FontId::proportional(11.0),
            Color32::from_gray(150),
        );
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, Color32::from_gray(60)),
            egui::StrokeKind::Inside,
        );
    }

    fn bench_tick(&mut self, ctx: &egui::Context, cpu: Option<f32>) {
        let Some(b) = self.bench.as_mut() else { return };
        let now = Instant::now();
        if b.first_ui_ms.is_nan() {
            b.first_ui_ms = crate::START
                .get()
                .map_or(f64::NAN, |s| s.elapsed().as_secs_f64() * 1e3);
        }
        let editing = b.start.elapsed().as_secs_f64() >= b.seconds / 2.0;
        if let Some(l) = b.last {
            let v = (now - l).as_secs_f64() * 1e3;
            if editing {
                b.editing_intervals_ms.push(v);
            } else {
                b.intervals_ms.push(v);
            }
        }
        b.last = Some(now);
        if let Some(c) = cpu {
            b.cpu_ms.push(f64::from(c) * 1e3);
        }
        let el = b.start.elapsed().as_secs_f64();
        let mut poke = false;
        if el >= b.next_poke && b.poke.is_none() {
            b.next_poke = el + 0.5;
            poke = true;
        }
        if el >= b.seconds {
            let json = bench_json(b, &self.plume.solve_ms);
            let _ = std::fs::write(&b.out, json);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
        if poke {
            let b = self.bench.as_mut().expect("checked");
            b.flip = !b.flip;
            self.req.chamber_pressure_pa *= if b.flip { 1.01 } else { 1.0 / 1.01 };
            self.submit();
            if let (Some(b), Some((id, t))) = (self.bench.as_mut(), self.pending) {
                b.poke = Some((id, t));
            }
        }
    }
}

fn bench_active(b: &Option<Bench>) -> bool {
    b.is_some()
}

fn pct(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() - 1) as f64 * q).round() as usize]
}

fn bench_json(b: &Bench, plume_ms: &[f64]) -> String {
    let frames = |v: &[f64], skip: usize| -> String {
        let iv = &v[skip.min(v.len())..];
        let mean = iv.iter().sum::<f64>() / iv.len().max(1) as f64;
        let over = iv.iter().filter(|x| **x > 1e3 / 60.0 * 1.5).count();
        format!(
            "{{\"frames\":{},\"fps_mean\":{:.2},\"interval_ms\":{{\"mean\":{:.3},\"p50\":{:.3},\"p99\":{:.3},\"max\":{:.3}}},\"missed_vsync\":{}}}",
            iv.len(),
            1e3 / mean,
            mean,
            pct(iv, 0.5),
            pct(iv, 0.99),
            pct(iv, 1.0),
            over
        )
    };
    format!(
        "{{\"seconds\":{:.2},\"first_ui_ms\":{:.1},\"playback\":{},\"editing\":{},\"cpu_per_frame_ms\":{{\"mean\":{:.3},\"p99\":{:.3}}},\"slider_to_result_ms\":{{\"n\":{},\"p50\":{:.2},\"p99\":{:.2},\"max\":{:.2}}},\"pipeline_compute_ms\":{{\"p50\":{:.2},\"max\":{:.2}}},\"plume_solve_ms\":{{\"n\":{},\"p50\":{:.0},\"max\":{:.0}}}}}\n",
        b.start.elapsed().as_secs_f64(),
        b.first_ui_ms,
        frames(&b.intervals_ms, 60),
        frames(&b.editing_intervals_ms, 0),
        b.cpu_ms.iter().sum::<f64>() / b.cpu_ms.len().max(1) as f64,
        pct(&b.cpu_ms, 0.99),
        b.latencies_ms.len(),
        pct(&b.latencies_ms, 0.5),
        pct(&b.latencies_ms, 0.99),
        pct(&b.latencies_ms, 1.0),
        pct(&b.compute_ms, 0.5),
        pct(&b.compute_ms, 1.0),
        plume_ms.len(),
        pct(plume_ms, 0.5),
        pct(plume_ms, 1.0),
    )
}

use rise_core::thermal::{Coolant, Wall};

fn coolant_for(fuel: Option<&str>) -> Coolant {
    match fuel.map(str::to_ascii_uppercase).as_deref() {
        Some("RP1") => presets::RP1,
        Some("ETHANOL") => presets::ETHANOL,
        _ => presets::WATER,
    }
}

/// A number edited in display units (value × scale).
fn num(ui: &mut egui::Ui, label: &str, v: &mut f64, scale: f64, unit: &str, speed: f64) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(unit).weak());
            let mut d = *v * scale;
            let r = ui.add(egui::DragValue::new(&mut d).speed(speed).max_decimals(6));
            if r.changed() && d.is_finite() {
                *v = d / scale;
                true
            } else {
                false
            }
        })
        .inner
    })
    .inner
}

fn opt_num(
    ui: &mut egui::Ui,
    label: &str,
    v: &mut Option<f64>,
    scale: f64,
    unit: &str,
    speed: f64,
    default: f64,
) -> bool {
    ui.horizontal(|ui| {
        let mut on = v.is_some();
        let mut changed = ui.checkbox(&mut on, label).changed();
        if changed {
            *v = if on { Some(default) } else { None };
        }
        if let Some(x) = v.as_mut() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(unit).weak());
                let mut d = *x * scale;
                if ui
                    .add(egui::DragValue::new(&mut d).speed(speed).max_decimals(6))
                    .changed()
                    && d.is_finite()
                {
                    *x = d / scale;
                    changed = true;
                }
            });
        }
        changed
    })
    .inner
}

fn opt_combo(ui: &mut egui::Ui, label: &str, v: &mut Option<String>, options: &[&str]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(label)
            .selected_text(v.clone().unwrap_or_else(|| "(manual)".into()))
            .show_ui(ui, |ui| {
                changed |= ui.selectable_value(v, None, "(manual)").changed();
                for o in options {
                    changed |= ui.selectable_value(v, Some((*o).to_owned()), *o).changed();
                }
            });
    });
    changed
}

impl eframe::App for RiseApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.receive();
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.wall_clock += dt;
        let end = self.timeline_end();
        if self.playing {
            self.t += f64::from(dt) * self.speed;
            if self.t > end {
                if self.bench.is_some() {
                    self.t = 0.0;
                } else {
                    self.t = end;
                    self.playing = false;
                }
            }
            ui.ctx().request_repaint();
        }
        self.t = self.t.clamp(0.0, end);

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("timeline").show(ui, |ui| self.timeline(ui));
        egui::Panel::left("params")
            .resizable(true)
            .default_size(330.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.params(ui));
            });
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.horizontal(|ui| {
                for t in Tab::ALL {
                    ui.selectable_value(&mut self.tab, t, t.label());
                }
            });
            ui.separator();
            if let Some(e) = &self.sim_error {
                ui.colored_label(RED, e);
            }
            let Some(o) = self.out.clone() else {
                ui.centered_and_justified(|ui| ui.spinner());
                return;
            };
            match self.tab {
                Tab::Performance => self.view_transient(ui, &o),
                Tab::Nozzle => self.view_nozzle(ui, &o),
                Tab::Altitude => self.view_altitude(ui, &o),
                Tab::Feed => {
                    egui::ScrollArea::vertical().show(ui, |ui| self.view_feed(ui, &o));
                    if self.playing {
                        ui.ctx().request_repaint();
                    }
                }
                Tab::Thermal => {
                    egui::ScrollArea::vertical().show(ui, |ui| self.view_thermal(ui, &o));
                }
                Tab::Engine3D => {
                    self.view_3d(ui, &o, dt);
                    if self.show_particles {
                        ui.ctx().request_repaint(); // particles animate; other tabs stay idle
                    }
                }
            }
        });
        if let Some((t0, secs, path)) = &self.screenshot {
            ui.ctx().request_repaint();
            if t0.elapsed().as_secs_f64() >= *secs && self.out.is_some() {
                let path = path.clone();
                let ctx = ui.ctx().clone();
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Screenshot(
                        egui::ScreenshotCallback::new(move |img| {
                            let [w, h] = img.resolution();
                            let rgba: Vec<u8> =
                                img.pixels().iter().flat_map(|c| c.to_array()).collect();
                            if let Err(e) =
                                std::fs::write(&path, crate::png::encode_rgba(w, h, &rgba))
                            {
                                eprintln!("screenshot: {e}");
                            }
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            ctx.request_repaint();
                        }),
                    ));
                self.screenshot = None;
            }
        }
        let cpu = frame.info().cpu_usage;
        let ctx = ui.ctx().clone();
        self.bench_tick(&ctx, cpu);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let (Some(gl), Ok(r)) = (gl, self.renderer.lock()) {
            if let Some(r) = r.as_ref() {
                r.destroy(gl);
            }
        }
    }
}
