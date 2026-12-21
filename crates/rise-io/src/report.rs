//! Nozzle outputs: nozzle/flow summary text, CSV and JSON export, and the
//! contour / axial-profile / altitude plots. Shared by the CLI and the app.
//!
//! JSON is written by hand (a few flat objects and arrays), so this crate
//! needs no serialization library.

use crate::plot::{render_svg, LinePlot};
use rise_core::engine::EngineModel;
use rise_core::nozzle::NozzleKind;
use rise_core::performance::ExpansionState;
use rise_core::simulation::SimulationResult;
use rise_core::transient::TransientSeries;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

/// Sea-level ambient pressure used in the summary, Pa.
pub const SEA_LEVEL_PA: f64 = 101_325.0;

fn kind_label(k: NozzleKind) -> String {
    match k {
        NozzleKind::Bell { fraction } => format!("Rao TOP bell, {:.0} % length", fraction * 100.0),
        NozzleKind::Conical { half_angle_deg } => {
            format!("conical, {half_angle_deg:.1}° half angle")
        }
    }
}

/// Text summary of the nozzle, its flow and its altitude behaviour.
pub fn present_nozzle(m: &EngineModel) -> String {
    let c = &m.contour;
    let p = &m.profile;
    let n = p.len() - 1;
    let mut s = String::new();
    let _ = writeln!(s, "Nozzle:");
    let _ = writeln!(s, "  Contour:            {}", kind_label(m.kind));
    let _ = writeln!(s, "  Stations:           {}", c.len());
    let _ = writeln!(
        s,
        "  Injector to throat: {:.4} m",
        c.chamber_to_throat_length_m
    );
    let _ = writeln!(s, "  Throat to exit:     {:.4} m", c.divergent_length_m);
    let _ = writeln!(
        s,
        "  Wall angles:        {:.1}° at inflection, {:.1}° at exit",
        c.theta_n_rad.to_degrees(),
        c.theta_e_rad.to_degrees()
    );
    let _ = writeln!(
        s,
        "  Effective gamma:    {:.4} (chamber {:.4})",
        m.gas.gamma, m.chamber_gamma
    );
    let _ = writeln!(
        s,
        "  Exit:               Mach {:.3}, {:.0} Pa, {:.0} K, {:.0} m/s",
        p.mach[n], p.pressure_pa[n], p.temperature_k[n], p.velocity_m_s[n]
    );
    let _ = writeln!(
        s,
        "  Choked mass flow:   {:.4} kg/s at {:.3} MPa",
        m.mass_flow_kg_s,
        m.gas.chamber_pressure_pa / 1e6
    );
    let _ = writeln!(s);
    let _ = writeln!(s, "Altitude (U.S. Standard Atmosphere 1976):");
    let _ = writeln!(
        s,
        "  {:>8} {:>12} {:>9} {:>7}  exhaust",
        "alt (km)", "thrust (N)", "Isp (s)", "Cf"
    );
    for (h, perf, pl) in m.altitude_sweep(80_000.0, 9) {
        let mut state = pl.state.label().to_owned();
        if let Some(x) = pl.separation_x_m {
            let _ = write!(state, ", separates at x = {x:.3} m (Summerfield)");
        }
        if pl.state != ExpansionState::Ideal || pl.ambient_pressure_pa == 0.0 {
            let _ = write!(state, ", plume edge {:+.0}°", pl.boundary_angle_deg);
        }
        let _ = writeln!(
            s,
            "  {:>8.0} {:>12.1} {:>9.1} {:>7.3}  {}",
            h / 1000.0,
            perf.thrust_n,
            perf.specific_impulse_s,
            perf.thrust_coefficient,
            state
        );
    }
    let v = m.performance(0.0);
    let _ = write!(
        s,
        "  {:>8} {:>12.1} {:>9.1} {:>7.3}  vacuum",
        "vac", v.thrust_n, v.specific_impulse_s, v.thrust_coefficient
    );
    s
}

fn csv(header: &str, cols: &[&[f64]]) -> String {
    let n = cols.iter().map(|c| c.len()).min().unwrap_or(0);
    let mut s = String::with_capacity(n * cols.len() * 14 + header.len() + 1);
    s.push_str(header);
    s.push('\n');
    for i in 0..n {
        for (j, c) in cols.iter().enumerate() {
            if j > 0 {
                s.push(',');
            }
            let _ = write!(s, "{}", c[i]);
        }
        s.push('\n');
    }
    s
}

/// Transient time series as CSV.
pub fn transient_csv(t: &TransientSeries) -> String {
    csv(
        "time_s,chamber_pressure_pa,mass_flow_kg_s,thrust_n,specific_impulse_s,remaining_propellant_kg",
        &[&t.time_s, &t.chamber_pressure_pa, &t.mass_flow_kg_s, &t.thrust_n, &t.specific_impulse_s, &t.remaining_propellant_kg],
    )
}

/// Axial flow profile as CSV.
pub fn profile_csv(m: &EngineModel) -> String {
    let p = &m.profile;
    csv(
        "x_m,r_m,area_ratio,mach,pressure_pa,temperature_k,velocity_m_s,density_kg_m3",
        &[
            &p.x_m,
            &p.r_m,
            &p.area_ratio,
            &p.mach,
            &p.pressure_pa,
            &p.temperature_k,
            &p.velocity_m_s,
            &p.density_kg_m3,
        ],
    )
}

/// Altitude sweep as CSV.
pub fn altitude_csv(m: &EngineModel, top_m: f64, n: usize) -> String {
    let mut s = String::from("altitude_m,ambient_pressure_pa,thrust_n,specific_impulse_s,thrust_coefficient,separated,expansion_state\n");
    for (h, perf, pl) in m.altitude_sweep(top_m, n) {
        let _ = writeln!(
            s,
            "{h},{},{},{},{},{},{}",
            perf.ambient_pressure_pa,
            perf.thrust_n,
            perf.specific_impulse_s,
            perf.thrust_coefficient,
            perf.separated,
            pl.state.label()
        );
    }
    s
}

fn json_num(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "null".into()
    }
}

fn json_str(v: &str) -> String {
    let mut s = String::with_capacity(v.len() + 2);
    s.push('"');
    for ch in v.chars() {
        match ch {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(s, "\\u{:04x}", c as u32);
            }
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

fn json_array(v: &[f64]) -> String {
    let mut s = String::with_capacity(v.len() * 12 + 2);
    s.push('[');
    for (i, x) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&json_num(*x));
    }
    s.push(']');
    s
}

/// The whole run as one JSON document (steady point, geometry, thermo,
/// transient, and the nozzle model if given).
/// Feed-system run as CSV (SI units).
pub fn feed_csv(f: &rise_core::feed::FeedSeries) -> String {
    let mut s = String::from(
        "time_s,chamber_pressure_pa,ox_mass_flow_kg_s,fuel_mass_flow_kg_s,mixture_ratio,ox_tank_pressure_pa,fuel_tank_pressure_pa,ox_liquid_m3,fuel_liquid_m3,ox_valve,fuel_valve\n",
    );
    for i in 0..f.len() {
        let _ = writeln!(
            s,
            "{},{},{},{},{},{},{},{},{},{},{}",
            f.time_s[i],
            f.chamber_pressure_pa[i],
            f.ox_mass_flow_kg_s[i],
            f.fuel_mass_flow_kg_s[i],
            f.mixture_ratio(i),
            f.ox_tank_pressure_pa[i],
            f.fuel_tank_pressure_pa[i],
            f.ox_liquid_m3[i],
            f.fuel_liquid_m3[i],
            f.ox_valve[i],
            f.fuel_valve[i]
        );
    }
    s
}

/// Wall thermal profile as CSV (SI units).
pub fn thermal_csv(t: &rise_core::thermal::ThermalProfile) -> String {
    let mut s = String::from(
        "x_m,gas_h_w_m2k,heat_flux_w_m2,adiabatic_wall_k,wall_gas_side_k,wall_coolant_side_k,coolant_k,coolant_pressure_pa\n",
    );
    for i in 0..t.x_m.len() {
        let _ = writeln!(
            s,
            "{},{},{},{},{},{},{},{}",
            t.x_m[i],
            t.gas_h_w_m2k[i],
            t.heat_flux_w_m2[i],
            t.adiabatic_wall_k[i],
            t.wall_gas_side_k[i],
            t.wall_coolant_side_k[i],
            t.coolant_k[i],
            t.coolant_pressure_pa[i]
        );
    }
    s
}

pub fn result_json(r: &SimulationResult, model: Option<&EngineModel>) -> String {
    let g = &r.geometry;
    let th = &r.resolved;
    let mut s = String::from("{\n");
    let _ = writeln!(s, "  \"engine_name\": {},", json_str(&r.engine_name));
    let _ = writeln!(
        s,
        "  \"rise_version\": {},",
        json_str(env!("CARGO_PKG_VERSION"))
    );
    let _ = writeln!(
        s,
        "  \"steady\": {{\"expansion_ratio\": {}, \"thrust_n\": {}, \"specific_impulse_s\": {}}},",
        json_num(r.expansion_ratio),
        json_num(r.thrust_n),
        json_num(r.specific_impulse_s)
    );
    let _ = writeln!(
        s,
        "  \"thermo\": {{\"gamma\": {}, \"molecular_weight_kg_per_kmol\": {}, \"chamber_temperature_k\": {}, \"exit_velocity_m_s\": {}, \"exit_pressure_pa\": {}, \"note\": {}}},",
        json_num(th.gamma),
        json_num(th.molecular_weight_kg_per_kmol),
        json_num(th.chamber_temperature_k),
        json_num(th.exit_velocity_m_s),
        json_num(th.exit_pressure_pa),
        th.note.map_or("null".into(), json_str)
    );
    let _ = writeln!(
        s,
        "  \"geometry\": {{\"throat_diameter_m\": {}, \"chamber_diameter_m\": {}, \"chamber_length_m\": {}, \"exit_diameter_m\": {}, \"chamber_volume_m3\": {}}},",
        json_num(g.throat_diameter_m),
        json_num(g.chamber_diameter_m),
        json_num(g.chamber_length_m),
        json_num(g.exit_diameter_m),
        json_num(g.chamber_volume_m3)
    );
    if let Some(m) = model {
        let p = &m.profile;
        let _ = writeln!(
            s,
            "  \"nozzle\": {{\"kind\": {}, \"effective_gamma\": {}, \"mass_flow_kg_s\": {}, \"vacuum_thrust_n\": {}, \"x_m\": {}, \"r_m\": {}, \"mach\": {}, \"pressure_pa\": {}, \"temperature_k\": {}}},",
            json_str(&kind_label(m.kind)),
            json_num(m.gas.gamma),
            json_num(m.mass_flow_kg_s),
            json_num(m.vacuum_thrust_n),
            json_array(&p.x_m),
            json_array(&p.r_m),
            json_array(&p.mach),
            json_array(&p.pressure_pa),
            json_array(&p.temperature_k)
        );
    }
    match &r.transient {
        Some(t) => {
            let ts = &t.series;
            let _ = writeln!(
                s,
                "  \"transient\": {{\"burn_time_s\": {}, \"time_s\": {}, \"chamber_pressure_pa\": {}, \"thrust_n\": {}, \"mass_flow_kg_s\": {}}}",
                json_num(t.burn_time_s),
                json_array(&ts.time_s),
                json_array(&ts.chamber_pressure_pa),
                json_array(&ts.thrust_n),
                json_array(&ts.mass_flow_kg_s)
            );
        }
        None => s.push_str("  \"transient\": null\n"),
    }
    s.push('}');
    s.push('\n');
    s
}

/// Contour, Mach/pressure/temperature profiles and the altitude sweep as SVG.
pub fn write_nozzle_plots(m: &EngineModel, dir: &Path) -> io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let p = &m.profile;
    let sweep = m.altitude_sweep(80_000.0, 161);
    let alt_km: Vec<f64> = sweep.iter().map(|(h, _, _)| h / 1000.0).collect();
    let thrust: Vec<f64> = sweep.iter().map(|(_, f, _)| f.thrust_n).collect();
    let isp: Vec<f64> = sweep.iter().map(|(_, f, _)| f.specific_impulse_s).collect();
    /// file, title, x label, y label, x, y, y scale
    type PlotSpec<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        &'a [f64],
        &'a [f64],
        f64,
    );
    let plots: [PlotSpec<'_>; 6] = [
        (
            "nozzle_contour.svg",
            "Wall Contour",
            "x (m)",
            "Radius (m)",
            &p.x_m,
            &p.r_m,
            1.0,
        ),
        (
            "axial_mach.svg",
            "Mach Number along the Nozzle",
            "x (m)",
            "Mach",
            &p.x_m,
            &p.mach,
            1.0,
        ),
        (
            "axial_pressure.svg",
            "Static Pressure along the Nozzle",
            "x (m)",
            "Pressure (MPa)",
            &p.x_m,
            &p.pressure_pa,
            1e6,
        ),
        (
            "axial_temperature.svg",
            "Static Temperature along the Nozzle",
            "x (m)",
            "Temperature (K)",
            &p.x_m,
            &p.temperature_k,
            1.0,
        ),
        (
            "altitude_thrust.svg",
            "Thrust vs Altitude",
            "Altitude (km)",
            "Thrust (N)",
            &alt_km,
            &thrust,
            1.0,
        ),
        (
            "altitude_isp.svg",
            "Specific Impulse vs Altitude",
            "Altitude (km)",
            "Isp (s)",
            &alt_km,
            &isp,
            1.0,
        ),
    ];
    let mut out = Vec::new();
    for (file, title, xl, yl, x, y, ys) in plots {
        let path = dir.join(file);
        std::fs::write(
            &path,
            render_svg(&LinePlot {
                title,
                x_label: xl,
                y_label: yl,
                x,
                y,
                y_scale: ys,
            }),
        )?;
        out.push(path);
    }
    let path = dir.join("axial_profile.csv");
    std::fs::write(&path, profile_csv(m))?;
    out.push(path);
    let path = dir.join("altitude.csv");
    std::fs::write(&path, altitude_csv(m, 80_000.0, 161))?;
    out.push(path);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_escapes_and_nonfinite() {
        assert_eq!(json_str("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        assert_eq!(json_num(f64::INFINITY), "null");
        assert_eq!(json_array(&[1.0, 2.5]), "[1,2.5]");
    }

    #[test]
    fn csv_has_header_and_rows() {
        let s = csv("a,b", &[&[1.0, 2.0], &[3.0, 4.0]]);
        assert_eq!(s, "a,b\n1,3\n2,4\n");
    }
}
