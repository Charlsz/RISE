//! RISE desktop simulator (Phases 3–6 of docs/simulator/04-roadmap.md).
//!
//! ```text
//! rise-app [--config FILE] [--thermo auto|cea|tables] [--tab 3d|transient|nozzle|altitude|feed|thermal]
//!          [--bench SECONDS OUT.json] [--screenshot SECONDS OUT.png] [--time S] [--altitude KM]
//! ```
//!
//! `--screenshot` captures the window after SECONDS and exits; `--time` and
//! `--altitude` set the playback time and the 3D view's altitude.
//!
//! `--bench` plays the 3D view with particles while nudging the chamber
//! pressure every 0.5 s, then writes frame-time and slider-latency statistics
//! and exits (used for budgets B6, B8 and B12).

#![windows_subsystem = "windows"]

mod app;
mod pid;
mod plot;
mod plume;
mod png;
mod sim;
mod view3d;

use eframe::egui;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

/// Process start (as near as `main` gets), for the cold-start measurement (B7).
pub static START: OnceLock<Instant> = OnceLock::new();

fn parse_args() -> Result<app::Args, String> {
    let mut a = app::Args {
        config: None,
        thermo: sim::ThermoChoice::Auto,
        tab: None,
        bench: None,
        screenshot: None,
        time: None,
        altitude_km: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--config" => a.config = Some(PathBuf::from(val("--config")?)),
            "--thermo" => {
                a.thermo = match val("--thermo")?.as_str() {
                    "auto" => sim::ThermoChoice::Auto,
                    "cea" => sim::ThermoChoice::Cea,
                    "tables" => sim::ThermoChoice::Tables,
                    o => return Err(format!("--thermo: unknown '{o}'")),
                }
            }
            "--tab" => {
                let v = val("--tab")?;
                a.tab = Some(app::Tab::parse(&v).ok_or(format!("--tab: unknown '{v}'"))?);
            }
            "--bench" => {
                let secs: f64 = val("--bench")?.parse().map_err(|_| "--bench SECONDS OUT.json")?;
                a.bench = Some((secs, PathBuf::from(val("--bench")?)));
            }
            "--screenshot" => {
                let secs: f64 = val("--screenshot")?.parse().map_err(|_| "--screenshot SECONDS OUT.png")?;
                a.screenshot = Some((secs, PathBuf::from(val("--screenshot")?)));
            }
            "--time" => a.time = Some(val("--time")?.parse().map_err(|_| "--time SECONDS")?),
            "--altitude" => a.altitude_km = Some(val("--altitude")?.parse().map_err(|_| "--altitude KM")?),
            "-h" | "--help" => return Err("usage: rise-app [--config FILE] [--thermo auto|cea|tables] [--tab 3d|transient|nozzle|altitude|feed|thermal] [--bench SECONDS OUT.json] [--screenshot SECONDS OUT.png] [--time S] [--altitude KM]".into()),
            o => return Err(format!("unknown argument '{o}'")),
        }
    }
    Ok(a)
}

fn main() -> eframe::Result {
    START.get_or_init(Instant::now);
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RISE — rocket engine simulator")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([900.0, 600.0]),
        renderer: eframe::Renderer::Glow,
        depth_buffer: 24,
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native(
        "RISE",
        options,
        Box::new(|cc| Ok(Box::new(app::RiseApp::new(cc, args)))),
    )
}
