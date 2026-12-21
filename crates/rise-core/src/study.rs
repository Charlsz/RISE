//! Research studies on top of the engine model.
//!
//! - [`sweep`]: one input varied over a list of values.
//! - [`monte_carlo`]: inputs perturbed with Gaussian noise (own PRNG, so a
//!   seed reproduces a run on every platform), with summary statistics.
//! - [`optimize_expansion`]: golden-section search for the expansion ratio
//!   that maximizes the time-averaged Isp over an ascent trajectory.
//!
//! Every evaluation re-resolves the thermochemistry (exit conditions depend on
//! ε, pc and O/F) and rebuilds the nozzle model, so studies use exactly the
//! physics the CLI and the app show.

use crate::atmosphere::standard_atmosphere;
use crate::engine::EngineModel;
use crate::simulation::{resolve_thermo, SimulationInput, ThermoProvider};
use crate::CoreError;

/// An input a study can vary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    ChamberPressure,
    MixtureRatio,
    /// Ae/At (changes the exit area).
    ExpansionRatio,
    ThroatArea,
    AmbientPressure,
}

impl Param {
    pub const ALL: [Param; 5] = [
        Param::ChamberPressure,
        Param::MixtureRatio,
        Param::ExpansionRatio,
        Param::ThroatArea,
        Param::AmbientPressure,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Param::ChamberPressure => "chamber_pressure_pa",
            Param::MixtureRatio => "mixture_ratio",
            Param::ExpansionRatio => "expansion_ratio",
            Param::ThroatArea => "throat_area_m2",
            Param::AmbientPressure => "ambient_pressure_pa",
        }
    }

    /// Short names accepted on the command line and in Python.
    pub fn parse(s: &str) -> Option<Param> {
        Some(match s {
            "pc" | "chamber_pressure_pa" => Param::ChamberPressure,
            "mr" | "mixture_ratio" => Param::MixtureRatio,
            "eps" | "expansion_ratio" => Param::ExpansionRatio,
            "at" | "throat_area_m2" => Param::ThroatArea,
            "pa" | "ambient_pressure_pa" => Param::AmbientPressure,
            _ => return None,
        })
    }

    pub fn get(self, r: &SimulationInput) -> f64 {
        match self {
            Param::ChamberPressure => r.chamber_pressure_pa,
            Param::MixtureRatio => r.mixture_ratio.unwrap_or(1.0),
            Param::ExpansionRatio => r.exit_area_m2 / r.throat_area_m2,
            Param::ThroatArea => r.throat_area_m2,
            Param::AmbientPressure => r.ambient_pressure_pa,
        }
    }

    /// Set the value (keeping ε when the throat area changes).
    pub fn set(self, r: &mut SimulationInput, v: f64) {
        match self {
            Param::ChamberPressure => r.chamber_pressure_pa = v,
            Param::MixtureRatio => r.mixture_ratio = Some(v),
            Param::ExpansionRatio => r.exit_area_m2 = v * r.throat_area_m2,
            Param::ThroatArea => {
                let eps = r.exit_area_m2 / r.throat_area_m2;
                r.throat_area_m2 = v;
                r.exit_area_m2 = eps * v;
            }
            Param::AmbientPressure => r.ambient_pressure_pa = v,
        }
    }
}

/// What a study records for each evaluated design.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Thrust and Isp at the request's ambient pressure (nozzle-flow model).
    pub thrust_n: f64,
    pub specific_impulse_s: f64,
    pub vacuum_thrust_n: f64,
    pub vacuum_specific_impulse_s: f64,
    pub sea_level_thrust_n: f64,
    pub sea_level_specific_impulse_s: f64,
    pub mass_flow_kg_s: f64,
    pub exit_pressure_pa: f64,
    pub exit_mach: f64,
    pub chamber_temperature_k: f64,
    /// Flow separates at the request's ambient pressure.
    pub separated: bool,
}

impl Metrics {
    pub const NAMES: [&'static str; 11] = [
        "thrust_n",
        "specific_impulse_s",
        "vacuum_thrust_n",
        "vacuum_specific_impulse_s",
        "sea_level_thrust_n",
        "sea_level_specific_impulse_s",
        "mass_flow_kg_s",
        "exit_pressure_pa",
        "exit_mach",
        "chamber_temperature_k",
        "separated",
    ];

    pub fn values(&self) -> [f64; 11] {
        [
            self.thrust_n,
            self.specific_impulse_s,
            self.vacuum_thrust_n,
            self.vacuum_specific_impulse_s,
            self.sea_level_thrust_n,
            self.sea_level_specific_impulse_s,
            self.mass_flow_kg_s,
            self.exit_pressure_pa,
            self.exit_mach,
            self.chamber_temperature_k,
            f64::from(u8::from(self.separated)),
        ]
    }
}

/// Model for one design (thermochemistry resolved for it).
pub fn model_for(
    r: &SimulationInput,
    thermo: &dyn ThermoProvider,
    stations: usize,
) -> Result<EngineModel, CoreError> {
    let resolved = resolve_thermo(r, thermo)?;
    EngineModel::build(r, &resolved, stations)
}

/// Evaluate one design.
pub fn evaluate(r: &SimulationInput, thermo: &dyn ThermoProvider) -> Result<Metrics, CoreError> {
    let m = model_for(r, thermo, 120)?;
    let here = m.performance(r.ambient_pressure_pa);
    let vac = m.performance(0.0);
    let sl = m.performance(101_325.0);
    let n = m.profile.len() - 1;
    Ok(Metrics {
        thrust_n: here.thrust_n,
        specific_impulse_s: here.specific_impulse_s,
        vacuum_thrust_n: vac.thrust_n,
        vacuum_specific_impulse_s: vac.specific_impulse_s,
        sea_level_thrust_n: sl.thrust_n,
        sea_level_specific_impulse_s: sl.specific_impulse_s,
        mass_flow_kg_s: m.mass_flow_kg_s,
        exit_pressure_pa: m.profile.pressure_pa[n],
        exit_mach: m.profile.mach[n],
        chamber_temperature_k: m.gas.chamber_temperature_k,
        separated: here.separated,
    })
}

/// Evenly spaced values (inclusive).
pub fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
    match n {
        0 => vec![],
        1 => vec![a],
        _ => (0..n)
            .map(|i| a + (b - a) * i as f64 / (n - 1) as f64)
            .collect(),
    }
}

/// Vary one parameter. A value the models reject gives an `Err` for that
/// point only, so a sweep can run into an invalid region and keep going.
pub fn sweep(
    base: &SimulationInput,
    p: Param,
    values: &[f64],
    thermo: &dyn ThermoProvider,
) -> Vec<(f64, Result<Metrics, CoreError>)> {
    values
        .iter()
        .map(|&v| {
            let mut r = base.clone();
            p.set(&mut r, v);
            (v, evaluate(&r, thermo))
        })
        .collect()
}

/// SplitMix64: small, fast, and identical on every platform.
#[derive(Debug, Clone)]
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in (0, 1).
    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    /// Standard normal (Box–Muller).
    pub fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

/// Summary of one output over the Monte Carlo samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub mean: f64,
    pub std: f64,
    pub p05: f64,
    pub p50: f64,
    pub p95: f64,
    pub min: f64,
    pub max: f64,
}

pub fn stats(v: &[f64]) -> Stats {
    let n = v.len().max(1) as f64;
    let mean = v.iter().sum::<f64>() / n;
    let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let q = |p: f64| {
        if s.is_empty() {
            f64::NAN
        } else {
            s[((s.len() - 1) as f64 * p).round() as usize]
        }
    };
    Stats {
        mean,
        std: var.sqrt(),
        p05: q(0.05),
        p50: q(0.5),
        p95: q(0.95),
        min: q(0.0),
        max: q(1.0),
    }
}

/// Result of a Monte Carlo run.
#[derive(Debug, Clone, PartialEq)]
pub struct MonteCarlo {
    /// Sampled input values, one row per accepted sample, columns as `params`.
    pub inputs: Vec<Vec<f64>>,
    pub outputs: Vec<Metrics>,
    /// Samples the models rejected (e.g. a negative perturbed value).
    pub rejected: usize,
}

impl MonteCarlo {
    pub fn column(&self, k: usize) -> Vec<f64> {
        self.outputs.iter().map(|m| m.values()[k]).collect()
    }
}

/// Perturb each parameter with a relative 1σ (`v·(1 + σ·N(0,1))`) and
/// evaluate `n` samples.
pub fn monte_carlo(
    base: &SimulationInput,
    sigmas: &[(Param, f64)],
    n: usize,
    seed: u64,
    thermo: &dyn ThermoProvider,
) -> MonteCarlo {
    let mut rng = SplitMix64(seed);
    let mut out = MonteCarlo {
        inputs: Vec::with_capacity(n),
        outputs: Vec::with_capacity(n),
        rejected: 0,
    };
    for _ in 0..n {
        let mut r = base.clone();
        let mut row = Vec::with_capacity(sigmas.len());
        for &(p, s) in sigmas {
            let v = p.get(base) * (1.0 + s * rng.normal());
            p.set(&mut r, v);
            row.push(v);
        }
        match evaluate(&r, thermo) {
            Ok(m) => {
                out.inputs.push(row);
                out.outputs.push(m);
            }
            Err(_) => out.rejected += 1,
        }
    }
    out
}

/// Sensitivity d(output)/d(input) × input/output (elasticity) by central differences.
pub fn elasticity(
    base: &SimulationInput,
    p: Param,
    metric: usize,
    thermo: &dyn ThermoProvider,
) -> Result<f64, CoreError> {
    let v = p.get(base);
    let h = 0.01 * v;
    let f = |x: f64| -> Result<f64, CoreError> {
        let mut r = base.clone();
        p.set(&mut r, x);
        Ok(evaluate(&r, thermo)?.values()[metric])
    };
    let (fp, fm, f0) = (f(v + h)?, f(v - h)?, f(v)?);
    Ok((fp - fm) / (2.0 * h) * v / f0)
}

/// Ascent trajectory as (altitude, weight) points; weights are time fractions.
#[derive(Debug, Clone, PartialEq)]
pub struct Trajectory {
    pub points: Vec<(f64, f64)>,
}

impl Trajectory {
    /// Constant-acceleration ascent from the ground to `top_m`
    /// (h = top·(t/T)², equal time weights).
    pub fn ascent(top_m: f64, n: usize) -> Self {
        let n = n.max(2);
        Self {
            points: (0..n)
                .map(|i| {
                    (
                        top_m * ((i as f64 + 0.5) / n as f64).powi(2),
                        1.0 / n as f64,
                    )
                })
                .collect(),
        }
    }

    /// Time-averaged Isp of a model along this trajectory.
    pub fn average_isp(&self, m: &EngineModel) -> f64 {
        let w: f64 = self.points.iter().map(|p| p.1).sum();
        self.points
            .iter()
            .map(|&(h, wt)| {
                wt * m
                    .performance(standard_atmosphere(h).pressure_pa)
                    .specific_impulse_s
            })
            .sum::<f64>()
            / w
    }
}

/// Maximize `f` on [a, b] by golden-section search (f unimodal); returns (x, f(x), evaluations).
pub fn golden_max(
    mut f: impl FnMut(f64) -> f64,
    mut a: f64,
    mut b: f64,
    tol: f64,
) -> (f64, f64, usize) {
    let g = (5f64.sqrt() - 1.0) / 2.0;
    let mut c = b - g * (b - a);
    let mut d = a + g * (b - a);
    let (mut fc, mut fd) = (f(c), f(d));
    let mut evals = 2;
    while (b - a).abs() > tol * (c.abs() + d.abs()).max(1e-12) && evals < 200 {
        if fc > fd {
            b = d;
            d = c;
            fd = fc;
            c = b - g * (b - a);
            fc = f(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + g * (b - a);
            fd = f(d);
        }
        evals += 1;
    }
    let x = 0.5 * (a + b);
    let fx = f(x);
    (x, fx, evals + 1)
}

/// Result of [`optimize_expansion`].
#[derive(Debug, Clone, PartialEq)]
pub struct Optimum {
    pub expansion_ratio: f64,
    pub average_isp_s: f64,
    pub evaluations: usize,
    /// (ε, average Isp) for every evaluation, in order.
    pub history: Vec<(f64, f64)>,
}

/// The expansion ratio in [lo, hi] that maximizes the average Isp along
/// `traj`. Average Isp is not unimodal in ε once the flow separates (the
/// separated-flow Isp is nearly flat), so a coarse scan of 17 log-spaced
/// points finds the best bracket first and golden-section search (in ln ε)
/// refines inside it. Designs the models reject score −∞.
pub fn optimize_expansion(
    base: &SimulationInput,
    traj: &Trajectory,
    lo: f64,
    hi: f64,
    thermo: &dyn ThermoProvider,
) -> Result<Optimum, CoreError> {
    if !(lo > 1.0 && hi > lo) {
        return Err(CoreError::OutOfRange(
            "expansion ratio bounds must satisfy 1 < lo < hi".into(),
        ));
    }
    let mut history = Vec::new();
    let mut score = |ln_eps: f64| {
        let eps = ln_eps.exp();
        let mut r = base.clone();
        Param::ExpansionRatio.set(&mut r, eps);
        let v = model_for(&r, thermo, 120)
            .map(|m| traj.average_isp(&m))
            .unwrap_or(f64::NEG_INFINITY);
        history.push((eps, v));
        v
    };
    const SCAN: usize = 17;
    let grid = linspace(lo.ln(), hi.ln(), SCAN);
    let vals: Vec<f64> = grid.iter().map(|&x| score(x)).collect();
    let best = (0..SCAN)
        .max_by(|&a, &b| vals[a].total_cmp(&vals[b]))
        .unwrap_or(0);
    if !vals[best].is_finite() {
        return Err(CoreError::OutOfRange(
            "no valid design in the expansion-ratio range".into(),
        ));
    }
    let (a, b) = (grid[best.saturating_sub(1)], grid[(best + 1).min(SCAN - 1)]);
    let (x, fx, evals) = golden_max(&mut score, a, b, 1e-4);
    let (x, fx) = if fx >= vals[best] {
        (x, fx)
    } else {
        (grid[best], vals[best])
    };
    Ok(Optimum {
        expansion_ratio: x.exp(),
        average_isp_s: fx,
        evaluations: SCAN + evals,
        history,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_section_finds_a_parabola_peak() {
        let (x, fx, n) = golden_max(|x| -(x - 2.5).powi(2) + 3.0, 0.0, 10.0, 1e-8);
        assert!(
            (x - 2.5).abs() < 1e-6 && (fx - 3.0).abs() < 1e-10 && n < 80,
            "{x} {fx} {n}"
        );
    }

    #[test]
    fn prng_is_reproducible_and_normal() {
        let mut a = SplitMix64(42);
        let mut b = SplitMix64(42);
        assert_eq!(a.next_u64(), b.next_u64());
        // first output of SplitMix64 seeded with 0 (reference value)
        assert_eq!(SplitMix64(0).next_u64(), 0xE220_A839_7B1D_CDAF);
        let v: Vec<f64> = (0..200_000).map(|_| a.normal()).collect();
        let s = stats(&v);
        assert!(s.mean.abs() < 0.01 && (s.std - 1.0).abs() < 0.01, "{s:?}");
        assert!((s.p95 - 1.645).abs() < 0.02, "{}", s.p95);
    }

    #[test]
    fn params_round_trip() {
        let mut r = SimulationInput {
            throat_area_m2: 1e-3,
            exit_area_m2: 8e-3,
            ..Default::default()
        };
        Param::ThroatArea.set(&mut r, 2e-3);
        assert!((Param::ExpansionRatio.get(&r) - 8.0).abs() < 1e-12);
        Param::ExpansionRatio.set(&mut r, 20.0);
        assert!((r.exit_area_m2 - 0.04).abs() < 1e-15);
        for p in Param::ALL {
            assert_eq!(Param::parse(p.name()), Some(p));
        }
    }
}
