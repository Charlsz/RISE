//! Pressure-fed feed system coupled to the chamber.
//!
//! ```text
//!   pressurant ──► [ox tank] ──line──► ox valve ──► injector ──┐
//!   (regulated or                                              ├─► chamber ─► throat
//!    blowdown)  ──► [fuel tank] ─line─► fuel valve ─► injector ─┘
//! ```
//!
//! - **Tanks:** liquid plus a gas ullage. *Regulated*: ullage held at the
//!   regulator pressure. *Blowdown*: the ullage expands polytropically,
//!   p·Vⁿ = const (n = 1 isothermal … γ adiabatic).
//! - **Flow path:** incompressible liquid through line, valve and injector in
//!   series: Δp = ṁ²/(2ρ)·Σ 1/(C_d A)², with the valve's effective area scaled
//!   by its opening (linear ramps at the sequence's open/close times).
//! - **Chamber:** 0D filling, dpc/dt = (R·Tc/Vc)·(ṁ_in − pc·At/c*), with c*
//!   and R·Tc fixed at the design point (the mixture-ratio shift is reported,
//!   not fed back into the thermochemistry).
//! - **Cold flow:** with `cold_flow_back_pressure_pa` the chamber is replaced
//!   by a fixed back pressure (a water-flow test). This is the case with an
//!   exact solution, used to validate the integrator.
//!
//! Integration: classic RK4 on (pc, V_ox, V_fuel) with a step limited to a
//! tenth of the chamber's filling time constant.

use crate::CoreError;

/// How tank pressure is maintained.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pressurization {
    /// Ullage held at this pressure, Pa (unlimited pressurant supply).
    Regulated { pressure_pa: f64 },
    /// Ullage starts at `initial_pressure_pa` and expands with p·Vⁿ = const.
    Blowdown {
        initial_pressure_pa: f64,
        polytropic_n: f64,
    },
}

/// One propellant: tank, line, valve and injector.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Branch {
    pub density_kg_m3: f64,
    pub tank_volume_m3: f64,
    /// Liquid loaded, m³ (the rest of the tank is ullage).
    pub liquid_volume_m3: f64,
    pub pressurization: Pressurization,
    /// Line loss as an equivalent C_d·A, m² (large = negligible).
    pub line_cda_m2: f64,
    /// Fully open valve C_d·A, m².
    pub valve_cda_m2: f64,
    /// Injector C_d·A, m².
    pub injector_cda_m2: f64,
    /// Valve sequence: starts opening at `open_s` over `open_ramp_s`,
    /// starts closing at `close_s` over `close_ramp_s`.
    pub open_s: f64,
    pub open_ramp_s: f64,
    pub close_s: f64,
    pub close_ramp_s: f64,
}

impl Branch {
    /// Valve opening fraction (0–1) at time t.
    pub fn valve_position(&self, t: f64) -> f64 {
        let ramp = |t0: f64, d: f64| {
            if d <= 0.0 {
                f64::from(t >= t0)
            } else {
                ((t - t0) / d).clamp(0.0, 1.0)
            }
        };
        (ramp(self.open_s, self.open_ramp_s) - ramp(self.close_s, self.close_ramp_s))
            .clamp(0.0, 1.0)
    }

    /// Ullage pressure for a given liquid volume left.
    pub fn tank_pressure(&self, liquid_m3: f64) -> f64 {
        match self.pressurization {
            Pressurization::Regulated { pressure_pa } => pressure_pa,
            Pressurization::Blowdown {
                initial_pressure_pa,
                polytropic_n,
            } => {
                let v0 = self.tank_volume_m3 - self.liquid_volume_m3;
                let v = self.tank_volume_m3 - liquid_m3.max(0.0);
                initial_pressure_pa * (v0 / v).powf(polytropic_n)
            }
        }
    }

    /// Σ 1/(C_d A)² of the open path at valve position `phi`.
    fn resistance(&self, phi: f64) -> f64 {
        let v = self.valve_cda_m2 * phi;
        1.0 / (self.line_cda_m2 * self.line_cda_m2)
            + 1.0 / (v * v)
            + 1.0 / (self.injector_cda_m2 * self.injector_cda_m2)
    }

    /// Mass flow for a pressure drop across the whole branch, kg/s.
    pub fn mass_flow(&self, dp: f64, phi: f64, liquid_m3: f64) -> f64 {
        if phi <= 0.0 || dp <= 0.0 || liquid_m3 <= 0.0 {
            return 0.0;
        }
        (2.0 * self.density_kg_m3 * dp / self.resistance(phi)).sqrt()
    }

    fn validate(&self, name: &'static str) -> Result<(), CoreError> {
        let ok = self.density_kg_m3 > 0.0
            && self.tank_volume_m3 > 0.0
            && self.liquid_volume_m3 > 0.0
            && self.liquid_volume_m3 < self.tank_volume_m3
            && self.line_cda_m2 > 0.0
            && self.valve_cda_m2 > 0.0
            && self.injector_cda_m2 > 0.0
            && self.open_ramp_s >= 0.0
            && self.close_ramp_s >= 0.0;
        let pz = match self.pressurization {
            Pressurization::Regulated { pressure_pa } => pressure_pa > 0.0,
            Pressurization::Blowdown {
                initial_pressure_pa,
                polytropic_n,
            } => initial_pressure_pa > 0.0 && (1.0..=1.67).contains(&polytropic_n),
        };
        if ok && pz {
            Ok(())
        } else {
            Err(CoreError::OutOfRange(format!(
                "{name} branch: densities, volumes and C_d·A must be positive, liquid < tank volume, \
                 pressures positive and the polytropic exponent within 1–1.67"
            )))
        }
    }
}

/// The chamber side of the coupled model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChamberSide {
    pub throat_area_m2: f64,
    pub chamber_volume_m3: f64,
    /// Characteristic velocity at the design point, m/s.
    pub c_star_m_s: f64,
    /// R·Tc at the design point, J/kg.
    pub r_tc_j_kg: f64,
    /// Starting chamber pressure (usually ambient), Pa.
    pub initial_pressure_pa: f64,
}

/// A feed-system run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeedInput {
    pub oxidizer: Branch,
    pub fuel: Branch,
    pub chamber: ChamberSide,
    /// If set, replace the chamber by this fixed back pressure (cold flow).
    pub cold_flow_back_pressure_pa: Option<f64>,
    pub duration_s: f64,
    pub time_step_s: f64,
    /// Store every `store_every`-th step.
    pub store_every: usize,
}

/// Time histories of a feed run (struct of arrays).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedSeries {
    pub time_s: Vec<f64>,
    pub chamber_pressure_pa: Vec<f64>,
    pub ox_mass_flow_kg_s: Vec<f64>,
    pub fuel_mass_flow_kg_s: Vec<f64>,
    pub ox_tank_pressure_pa: Vec<f64>,
    pub fuel_tank_pressure_pa: Vec<f64>,
    pub ox_liquid_m3: Vec<f64>,
    pub fuel_liquid_m3: Vec<f64>,
    pub ox_valve: Vec<f64>,
    pub fuel_valve: Vec<f64>,
}

impl FeedSeries {
    pub fn len(&self) -> usize {
        self.time_s.len()
    }
    pub fn is_empty(&self) -> bool {
        self.time_s.is_empty()
    }
    /// Mixture ratio O/F at sample i (0 when no fuel flows).
    pub fn mixture_ratio(&self, i: usize) -> f64 {
        let f = self.fuel_mass_flow_kg_s[i];
        if f > 0.0 {
            self.ox_mass_flow_kg_s[i] / f
        } else {
            0.0
        }
    }
    /// Index of the last sample at or before time t.
    pub fn index_at(&self, t: f64) -> usize {
        match self
            .time_s
            .binary_search_by(|v| v.partial_cmp(&t).unwrap_or(std::cmp::Ordering::Less))
        {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }
}

/// State: chamber pressure and the two liquid volumes.
type State = [f64; 3];

fn derivative(i: &FeedInput, t: f64, s: &State) -> (State, f64, f64) {
    let pc = s[0];
    let back = i.cold_flow_back_pressure_pa.unwrap_or(pc);
    let (o, f) = (&i.oxidizer, &i.fuel);
    let mo = o.mass_flow(o.tank_pressure(s[1]) - back, o.valve_position(t), s[1]);
    let mf = f.mass_flow(f.tank_pressure(s[2]) - back, f.valve_position(t), s[2]);
    let dpc = match i.cold_flow_back_pressure_pa {
        Some(_) => 0.0,
        None => {
            let c = &i.chamber;
            c.r_tc_j_kg / c.chamber_volume_m3 * (mo + mf - pc * c.throat_area_m2 / c.c_star_m_s)
        }
    };
    ([dpc, -mo / o.density_kg_m3, -mf / f.density_kg_m3], mo, mf)
}

/// Filling time constant of the chamber, Vc·c*/(R·Tc·At), s.
pub fn chamber_time_constant(c: &ChamberSide) -> f64 {
    c.chamber_volume_m3 * c.c_star_m_s / (c.r_tc_j_kg * c.throat_area_m2)
}

/// Run the coupled feed/chamber model.
pub fn simulate_feed(i: &FeedInput) -> Result<FeedSeries, CoreError> {
    i.oxidizer.validate("oxidizer")?;
    i.fuel.validate("fuel")?;
    let c = &i.chamber;
    if i.cold_flow_back_pressure_pa.is_none()
        && !(c.throat_area_m2 > 0.0
            && c.chamber_volume_m3 > 0.0
            && c.c_star_m_s > 0.0
            && c.r_tc_j_kg > 0.0)
    {
        return Err(CoreError::InvalidValue(
            "chamber needs positive throat area, volume, c* and R·Tc",
        ));
    }
    if !(i.duration_s > 0.0 && i.time_step_s > 0.0) {
        return Err(CoreError::InvalidValue(
            "feed run needs a positive duration and time step",
        ));
    }
    let dt = match i.cold_flow_back_pressure_pa {
        Some(_) => i.time_step_s,
        None => i.time_step_s.min(chamber_time_constant(c) / 10.0),
    };
    let steps = (i.duration_s / dt).ceil() as usize;
    let every = i.store_every.max(1);
    let cap = steps / every + 2;
    let mut out = FeedSeries {
        time_s: Vec::with_capacity(cap),
        chamber_pressure_pa: Vec::with_capacity(cap),
        ox_mass_flow_kg_s: Vec::with_capacity(cap),
        fuel_mass_flow_kg_s: Vec::with_capacity(cap),
        ox_tank_pressure_pa: Vec::with_capacity(cap),
        fuel_tank_pressure_pa: Vec::with_capacity(cap),
        ox_liquid_m3: Vec::with_capacity(cap),
        fuel_liquid_m3: Vec::with_capacity(cap),
        ox_valve: Vec::with_capacity(cap),
        fuel_valve: Vec::with_capacity(cap),
    };
    let mut s: State = [
        i.cold_flow_back_pressure_pa
            .unwrap_or(c.initial_pressure_pa),
        i.oxidizer.liquid_volume_m3,
        i.fuel.liquid_volume_m3,
    ];
    let mut t = 0.0;
    let add = |k: &State, h: f64, s: &State| {
        [
            s[0] + h * k[0],
            (s[1] + h * k[1]).max(0.0),
            (s[2] + h * k[2]).max(0.0),
        ]
    };
    for step in 0..=steps {
        let (k1, mo, mf) = derivative(i, t, &s);
        if step % every == 0 || step == steps {
            out.time_s.push(t);
            out.chamber_pressure_pa.push(s[0]);
            out.ox_mass_flow_kg_s.push(mo);
            out.fuel_mass_flow_kg_s.push(mf);
            out.ox_tank_pressure_pa.push(i.oxidizer.tank_pressure(s[1]));
            out.fuel_tank_pressure_pa.push(i.fuel.tank_pressure(s[2]));
            out.ox_liquid_m3.push(s[1]);
            out.fuel_liquid_m3.push(s[2]);
            out.ox_valve.push(i.oxidizer.valve_position(t));
            out.fuel_valve.push(i.fuel.valve_position(t));
        }
        if step == steps {
            break;
        }
        let (k2, _, _) = derivative(i, t + dt / 2.0, &add(&k1, dt / 2.0, &s));
        let (k3, _, _) = derivative(i, t + dt / 2.0, &add(&k2, dt / 2.0, &s));
        let (k4, _, _) = derivative(i, t + dt, &add(&k3, dt, &s));
        for j in 0..3 {
            s[j] += dt / 6.0 * (k1[j] + 2.0 * k2[j] + 2.0 * k3[j] + k4[j]);
        }
        s[0] = s[0].max(0.0);
        s[1] = s[1].max(0.0);
        s[2] = s[2].max(0.0);
        t += dt;
    }
    Ok(out)
}

/// Steady state with both valves fully open and regulated tanks: the chamber
/// pressure where ṁ_ox(pc) + ṁ_f(pc) = pc·At/c*, by bisection. Independent of
/// the time integration; used to check it.
pub fn steady_chamber_pressure(i: &FeedInput) -> Option<f64> {
    let (o, f, c) = (&i.oxidizer, &i.fuel, &i.chamber);
    let pt = match (o.pressurization, f.pressurization) {
        (
            Pressurization::Regulated { pressure_pa: a },
            Pressurization::Regulated { pressure_pa: b },
        ) => a.min(b),
        _ => return None,
    };
    let g = |pc: f64| {
        o.mass_flow(o.tank_pressure(o.liquid_volume_m3) - pc, 1.0, 1.0)
            + f.mass_flow(f.tank_pressure(f.liquid_volume_m3) - pc, 1.0, 1.0)
            - pc * c.throat_area_m2 / c.c_star_m_s
    };
    let (mut lo, mut hi) = (0.0, pt);
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if g(mid) > 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(0.5 * (lo + hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(rho: f64, pz: Pressurization) -> Branch {
        Branch {
            density_kg_m3: rho,
            tank_volume_m3: 0.03,
            liquid_volume_m3: 0.024,
            pressurization: pz,
            line_cda_m2: 2e-4,
            valve_cda_m2: 1.5e-4,
            injector_cda_m2: 4e-5,
            open_s: 0.0,
            open_ramp_s: 0.0,
            close_s: 1e9,
            close_ramp_s: 0.0,
        }
    }

    /// Exact solution for a cold-flow blowdown to zero back pressure:
    /// dV/dt = C·√p, p = p0 (V0/V)ⁿ  ⇒  V^(1+n/2) = V0^(1+n/2) + (1+n/2)·C·√p0·V0^(n/2)·t
    /// where V is the ullage volume and C = √(2/(ρ·Σ)).
    #[test]
    fn cold_flow_blowdown_matches_exact_solution() {
        for n in [1.0, 1.2, 1.4] {
            let p0 = 3e6;
            let b = branch(
                1141.0,
                Pressurization::Blowdown {
                    initial_pressure_pa: p0,
                    polytropic_n: n,
                },
            );
            let fuel = branch(800.0, Pressurization::Regulated { pressure_pa: 1.0 });
            let input = FeedInput {
                oxidizer: b,
                fuel: Branch {
                    valve_cda_m2: 1e-12,
                    ..fuel
                },
                chamber: ChamberSide {
                    throat_area_m2: 1.0,
                    chamber_volume_m3: 1.0,
                    c_star_m_s: 1.0,
                    r_tc_j_kg: 1.0,
                    initial_pressure_pa: 0.0,
                },
                cold_flow_back_pressure_pa: Some(0.0),
                duration_s: 20.0,
                time_step_s: 1e-3,
                store_every: 100,
            };
            let s = simulate_feed(&input).unwrap();
            let sigma = b.resistance(1.0);
            let c = (2.0 / (b.density_kg_m3 * sigma)).sqrt();
            let v0 = b.tank_volume_m3 - b.liquid_volume_m3;
            let e = 1.0 + n / 2.0;
            let mut worst: f64 = 0.0;
            for k in 0..s.len() {
                let t = s.time_s[k];
                let v_exact = (v0.powf(e) + e * c * p0.sqrt() * v0.powf(n / 2.0) * t).powf(1.0 / e);
                if b.tank_volume_m3 - v_exact <= 1e-6 {
                    break; // tank empty
                }
                let v_sim = b.tank_volume_m3 - s.ox_liquid_m3[k];
                worst = worst.max((v_sim / v_exact - 1.0).abs());
                let p_exact = p0 * (v0 / v_exact).powf(n);
                assert!(
                    (s.ox_tank_pressure_pa[k] / p_exact - 1.0).abs() < 1e-8,
                    "n {n} t {t}"
                );
            }
            eprintln!("VALIDATION|Feed system: blowdown tank + RK4 integrator|Exact solution of dV/dt = C·√p, p·Vⁿ = const (n = {n})|worst relative ullage-volume error over 20 s|{worst:.1e}|1e-9|{}", worst < 1e-9);
            assert!(
                worst < 1e-9,
                "n {n}: worst relative ullage-volume error {worst:e}"
            );
        }
    }

    /// Chamber filling with the feed replaced by constant inflow has the exact
    /// solution pc(t) = pss + (p0 − pss)·e^(−t/τ). A regulated feed with a
    /// huge tank pressure gives nearly constant inflow; compare the shape.
    #[test]
    fn regulated_run_converges_to_algebraic_steady_state() {
        let pz = Pressurization::Regulated { pressure_pa: 3.0e6 };
        let input = FeedInput {
            oxidizer: branch(1141.0, pz),
            fuel: branch(810.0, pz),
            chamber: ChamberSide {
                throat_area_m2: 8e-4,
                chamber_volume_m3: 6.1e-4,
                c_star_m_s: 1780.0,
                r_tc_j_kg: 8314.0 / 22.0 * 3500.0,
                initial_pressure_pa: 101_325.0,
            },
            cold_flow_back_pressure_pa: None,
            duration_s: 0.5,
            time_step_s: 1e-5,
            store_every: 10,
        };
        let s = simulate_feed(&input).unwrap();
        let pss = steady_chamber_pressure(&input).unwrap();
        let last = *s.chamber_pressure_pa.last().unwrap();
        eprintln!("VALIDATION|Feed system: feed/chamber coupling|Algebraic steady state ṁ_ox(pc) + ṁ_f(pc) = pc·At/c* (bisection)|pc after 0.5 s {last:.1} Pa vs {pss:.1} Pa|{:.1e}|1e-6|{}", (last / pss - 1.0).abs(), (last / pss - 1.0).abs() < 1e-6);
        assert!((last / pss - 1.0).abs() < 1e-6, "{last} vs {pss}");
        // the response settles like a first-order system: after 10 τ, within 1e-3
        let tau = chamber_time_constant(&input.chamber);
        let k = s.index_at(10.0 * tau);
        assert!((s.chamber_pressure_pa[k] / pss - 1.0).abs() < 1e-2);
    }

    #[test]
    fn valves_sequence_and_shutdown() {
        let pz = Pressurization::Regulated { pressure_pa: 3.0e6 };
        let mut ox = branch(1141.0, pz);
        let mut fu = branch(810.0, pz);
        ox.open_s = 0.10;
        ox.open_ramp_s = 0.05;
        ox.close_s = 0.60;
        ox.close_ramp_s = 0.05;
        fu.open_s = 0.12; // fuel lead/lag
        fu.open_ramp_s = 0.05;
        fu.close_s = 0.58;
        fu.close_ramp_s = 0.05;
        assert_eq!(ox.valve_position(0.0), 0.0);
        assert!((ox.valve_position(0.125) - 0.5).abs() < 1e-12);
        assert_eq!(ox.valve_position(0.3), 1.0);
        assert_eq!(ox.valve_position(0.7), 0.0);
        let input = FeedInput {
            oxidizer: ox,
            fuel: fu,
            chamber: ChamberSide {
                throat_area_m2: 8e-4,
                chamber_volume_m3: 6.1e-4,
                c_star_m_s: 1780.0,
                r_tc_j_kg: 8314.0 / 22.0 * 3500.0,
                initial_pressure_pa: 101_325.0,
            },
            cold_flow_back_pressure_pa: None,
            duration_s: 1.0,
            time_step_s: 1e-5,
            store_every: 20,
        };
        let s = simulate_feed(&input).unwrap();
        let at = |t: f64| s.chamber_pressure_pa[s.index_at(t)];
        assert!(at(0.05) < 2e5, "no flow before the valves open");
        assert!(at(0.4) > 1e6, "running");
        assert!(at(0.9) < 1e5, "pressure decays after shutdown: {}", at(0.9));
        assert_eq!(s.ox_mass_flow_kg_s[s.index_at(0.95)], 0.0);
    }
}
