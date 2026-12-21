//! Console text. Port of `ConsolePresenter.present`.
//!
//! The output is byte-for-byte the same as RISE 1.x for the same result,
//! including two RISE 1.x quirks that are kept for parity and listed as
//! known issues in docs/simulator/research-log.md:
//! - With no `propellant_mass_kg`, remaining propellant is 0, so the text says
//!   "Burn complete at" even though nothing ran out.
//! - When propellant runs out, the last recorded state is the one *before*
//!   the final subtraction, so the text shows "Remaining propellant: 0.000 kg"
//!   rather than "Burn complete".
//!
//! One deliberate difference: a transient with zero states (pressure already
//! below the cutoff at t = 0) prints a note instead of crashing, where
//! RISE 1.x raised an IndexError.

use rise_core::simulation::SimulationResult;
use std::fmt::Write;

pub fn present(result: &SimulationResult) -> String {
    let g = &result.geometry;
    let mut s = String::with_capacity(1024);
    // `write!` to a String cannot fail.
    let _ = write!(
        s,
        "RISE - Rocket Integrated Simulation Environment\n\
         Engine: {}\n\
         Expansion ratio: {:.3}\n\
         Thrust: {:.3} N\n\
         Specific impulse: {:.3} s\n\
         \n\
         Geometry:\n\
         \x20 Throat diameter:    {:.6} m\n\
         \x20 Chamber diameter:   {:.6} m\n\
         \x20 Chamber length:     {:.6} m\n\
         \x20 Nozzle exit diameter: {:.6} m\n\
         \x20 Expansion ratio:    {:.3}",
        result.engine_name,
        result.expansion_ratio,
        result.thrust_n,
        result.specific_impulse_s,
        g.throat_diameter_m,
        g.chamber_diameter_m,
        g.chamber_length_m,
        g.exit_diameter_m,
        g.expansion_ratio,
    );

    if let Some(tr) = &result.transient {
        let t = &tr.series;
        if t.is_empty() {
            s.push_str(
                "\n\nTransient (0D chamber pressure):\n  No states: chamber pressure started below the minimum cutoff.",
            );
            return s;
        }
        // Same summation order as Python's sum() on 3.11: left to right.
        let avg_thrust = t.thrust_n.iter().sum::<f64>() / t.thrust_n.len() as f64;
        let peak_pressure = t
            .chamber_pressure_pa
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let burn_time = if t.len() > 1 {
            t.time_s[t.len() - 1] - t.time_s[0]
        } else {
            0.0
        };
        let _ = write!(
            s,
            "\n\nTransient (0D chamber pressure):\n\
             \x20 Initial pressure: {:.3} Pa\n\
             \x20 Peak pressure:    {:.3} Pa\n\
             \x20 Final pressure:   {:.3} Pa\n\
             \x20 Average thrust:   {:.3} N\n\
             \x20 Burn time:        {:.3} s",
            t.chamber_pressure_pa[0],
            peak_pressure,
            t.chamber_pressure_pa[t.len() - 1],
            avg_thrust,
            burn_time,
        );
        let remaining = t.remaining_propellant_kg[t.len() - 1];
        if remaining <= 0.0 {
            let _ = write!(s, "\n  Burn complete at: {:.3} s", t.time_s[t.len() - 1]);
        } else {
            let _ = write!(s, "\n  Remaining propellant: {remaining:.3} kg");
        }
    }
    s
}
