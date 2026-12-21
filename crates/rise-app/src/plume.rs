//! The moving exhaust in the 3D view, driven by the solved flow.
//!
//! - [`PlumeWorker`] solves the free jet ([`rise_core::jet`]) on its own thread
//!   for the current engine and ambient pressure, and keeps recent solutions.
//! - [`Tracers`] are massless particles carried by the gas: dx/dt = u(x), with
//!   u from the quasi-1D flow before the throat, the 2D nozzle solution after
//!   it, and the free-jet solution behind the exit. Nothing about their paths is
//!   prescribed. Time runs slower by one factor everywhere, shown on screen.
//! - [`Glow`] is the light a camera would integrate along each line of sight
//!   through the hot exhaust: emission ∝ exhaust density · exp(−c₂/λT) (Wien's
//!   law at 600 nm), with automatic exposure.

use crate::sim::Output;
use crate::view3d::viridis;
use rise_core::constants::R_UNIVERSAL_J_PER_KMOL_K;
use rise_core::jet::{solve_jet, JetField, NozzleField};
use rise_core::performance::AxialProfile;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

/// Exit radii of plume shown (the solved region is a little longer).
pub const SHOWN_RADII: f64 = 12.0;

/// Ambient-pressure steps per decade: solutions within about 8 % are shared.
const STEPS_PER_DECADE: f64 = 30.0;
const CACHE: usize = 12;

/// Which solution: a fingerprint of the engine and the pressure step.
type Key = (u64, i32);

fn fingerprint(o: &Output) -> u64 {
    let m = &o.model;
    let n = m.profile.len();
    // FNV-1a over what the exhaust depends on
    [
        m.gas.gamma,
        m.gas.chamber_pressure_pa,
        m.gas.chamber_temperature_k,
        m.gas.molecular_weight_kg_per_kmol,
        m.throat_area_m2,
        m.exit_area_m2,
        m.profile.x_m[n - 1],
        m.contour.theta_e_rad,
    ]
    .iter()
    .fold(0xcbf2_9ce4_8422_2325, |h, v| {
        (h ^ v.to_bits()).wrapping_mul(0x0100_0000_01b3)
    })
}

struct Request {
    key: Key,
    output: Arc<Output>,
    ambient_pa: f64,
    air_density: f64,
}

/// One solved exhaust and its projected light.
pub struct Solved {
    key: Key,
    pub jet: JetField,
    pub glow: Glow,
    /// Unique number, to upload the glow to the GPU only once.
    pub serial: u64,
    /// False for the coarse previews.
    pub refined: bool,
}

pub struct PlumeWorker {
    tx: Sender<Request>,
    rx: Receiver<(f64, Solved)>,
    wanted_engine: Arc<AtomicU64>,
    cache: Vec<Arc<Solved>>,
    asked: Option<Key>,
    /// Time each full solution took (for the benchmark).
    pub solve_ms: Vec<f64>,
}

impl PlumeWorker {
    pub fn spawn(repaint: impl Fn() + Send + 'static) -> Self {
        let (tx, requests) = channel::<Request>();
        let (done, rx) = channel();
        let wanted_engine = Arc::new(AtomicU64::new(0));
        let wanted = wanted_engine.clone();
        std::thread::Builder::new()
            .name("rise-plume".into())
            .spawn(move || {
                let mut serial = 0;
                while let Ok(mut r) = requests.recv() {
                    while let Ok(newer) = requests.try_recv() {
                        r = newer;
                    }
                    let t0 = Instant::now();
                    let input = r.output.model.jet_input(r.ambient_pa, r.air_density);
                    let specific_gas_constant =
                        R_UNIVERSAL_J_PER_KMOL_K / r.output.model.gas.molecular_weight_kg_per_kmol;
                    let mut send = |jet: JetField, refined: bool| {
                        serial += 1;
                        let ms = t0.elapsed().as_secs_f64() * 1e3;
                        let solved = Solved {
                            key: r.key,
                            glow: Glow::project(&jet, specific_gas_constant),
                            jet,
                            serial,
                            refined,
                        };
                        let _ = done.send((ms, solved));
                        repaint();
                    };
                    // stop early when another engine is on screen
                    let cancelled = || wanted.load(Ordering::Relaxed) != r.key.0;
                    if let Some(jet) = solve_jet(&input, &cancelled, &mut |p| send(p, false)) {
                        send(jet, true);
                    }
                }
            })
            .expect("spawn the plume thread");
        Self {
            tx,
            rx,
            wanted_engine,
            cache: Vec::new(),
            asked: None,
            solve_ms: Vec::new(),
        }
    }

    /// The best solution available now for this engine and surroundings; asks
    /// the worker for the right one if it isn't there yet. Pressures and
    /// densities are the ambient values divided by the throttle.
    pub fn get(
        &mut self,
        output: &Arc<Output>,
        ambient_pa: f64,
        air_density: f64,
    ) -> Option<Arc<Solved>> {
        let engine = fingerprint(output);
        // Beyond the solver's largest pressure ratio nothing changes any more:
        // ask for one solution, a little below the limit so it is marked as such
        let pe = output.model.profile.pressure_pa[output.model.profile.len() - 1];
        let floor = 0.5 * pe / rise_core::jet::MAX_PRESSURE_RATIO;
        let (pa, rho) = if ambient_pa < floor {
            // air at 250 K
            (floor, floor / (287.05 * 250.0))
        } else {
            (ambient_pa, air_density)
        };
        let step = (pa.log10() * STEPS_PER_DECADE).round() as i32;
        let key = (engine, step);
        self.wanted_engine.store(engine, Ordering::Relaxed);
        while let Ok((ms, s)) = self.rx.try_recv() {
            self.cache.retain(|c| c.key != s.key);
            if self.cache.len() >= CACHE {
                self.cache.remove(0);
            }
            if s.refined && self.asked == Some(s.key) {
                self.asked = None;
            }
            if s.refined {
                self.solve_ms.push(ms);
            }
            self.cache.push(Arc::new(s));
        }
        let ready = self.cache.iter().any(|c| c.key == key && c.refined);
        if !ready && self.asked != Some(key) {
            self.asked = Some(key);
            let _ = self.tx.send(Request {
                key,
                output: output.clone(),
                ambient_pa: pa,
                air_density: rho,
            });
        }
        self.cache
            .iter()
            .filter(|c| c.key.0 == engine)
            .min_by_key(|c| ((c.key.1 - step).abs(), !c.refined))
            .cloned()
    }

    /// Whether a solution is being computed.
    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }
}

/// Light from the exhaust as seen from the side: a strip along the axis, `cols`
/// stations × `rows` offsets, with a colour (premultiplied) at each vertex.
#[derive(Default)]
pub struct Glow {
    /// x, offset, r, g, b per vertex.
    pub vertices: Vec<f32>,
    pub indices: Vec<u32>,
}

/// Colour of a black body, roughly, for display.
fn incandescent(t: f64) -> [f64; 3] {
    const STOPS: [(f64, [f64; 3]); 6] = [
        (900.0, [1.0, 0.18, 0.02]),
        (1500.0, [1.0, 0.38, 0.08]),
        (2000.0, [1.0, 0.52, 0.17]),
        (2500.0, [1.0, 0.63, 0.30]),
        (3000.0, [1.0, 0.71, 0.42]),
        (4000.0, [1.0, 0.82, 0.65]),
    ];
    let i = STOPS
        .iter()
        .position(|s| t < s.0)
        .unwrap_or(STOPS.len() - 1)
        .clamp(1, STOPS.len() - 1);
    let (a, b) = (STOPS[i - 1], STOPS[i]);
    let f = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    std::array::from_fn(|k| a.1[k] + (b.1[k] - a.1[k]) * f)
}

impl Glow {
    fn project(jet: &JetField, gas_constant: f64) -> Self {
        /// c₂/λ for λ = 600 nm, K.
        const WIEN: f64 = 0.014388 / 600e-9;
        const OFFSETS: usize = 28;
        const DEPTH: usize = 28;
        let r0 = jet.inlet_radius_m;
        let nx = jet.x_m.len();
        let top = jet.r_m[jet.r_m.len() - 1];
        let first = jet.at(0, 0);
        let t_ref = first.p / (first.rho * gas_constant);
        let emission = |x: f64, r: f64| -> (f64, f64) {
            let Some(s) = jet.sample(x, r).filter(|s| jet.is_real(s)) else {
                return (0.0, t_ref);
            };
            let t = s.p / (s.rho * gas_constant);
            let e = s.y * s.rho / first.rho * (WIEN * (1.0 / t_ref - 1.0 / t)).min(20.0).exp();
            (e, t)
        };
        // line-of-sight integrals; offsets are denser near the axis
        let offset = |k: usize| top * (k as f64 / (OFFSETS - 1) as f64).powf(1.5);
        let mut light = vec![(0.0, 0.0); nx * OFFSETS];
        for i in 0..nx {
            for k in 0..OFFSETS {
                let s = offset(k);
                let depth = (top * top - s * s).max(0.0).sqrt();
                let (mut sum, mut heat) = (0.0, 0.0);
                for m in 0..DEPTH {
                    // quadratic spacing: fine steps near the axis
                    let (a, b) = (m as f64 / DEPTH as f64, (m + 1) as f64 / DEPTH as f64);
                    let z = depth * (0.5 * (a + b)).powi(2);
                    let dz = depth * (b * b - a * a);
                    let (e, t) = emission(jet.x_m[i], (s * s + z * z).sqrt());
                    sum += e * dz;
                    heat += e * t * dz;
                }
                light[i * OFFSETS + k] = (2.0 * sum / r0, heat / sum.max(1e-300));
            }
        }
        // exposure: the brighter tenth of the axis is nearly saturated
        let mut axis: Vec<f64> = (0..nx).map(|i| light[i * OFFSETS].0).collect();
        axis.sort_by(f64::total_cmp);
        let exposure = 1.6 / axis[nx * 9 / 10].max(1e-12);

        let rows = 2 * OFFSETS - 1;
        let end = jet.x_m[0] + SHOWN_RADII * r0;
        let mut vertices = Vec::with_capacity(nx * rows * 5);
        for i in 0..nx {
            // soft ends: the strip is flat, the exit is not
            let fade = ((end - jet.x_m[i]) / (2.5 * r0)).clamp(0.0, 1.0)
                * ((jet.x_m[i] - jet.x_m[0]) / (0.5 * r0)).clamp(0.0, 1.0);
            // start the strip exactly at the exit plane
            let x = if i == 0 {
                jet.x_m[0] - 0.5 * (jet.x_m[1] - jet.x_m[0])
            } else {
                jet.x_m[i]
            };
            for row in 0..rows {
                let k = row.abs_diff(OFFSETS - 1);
                let sign = if row < OFFSETS - 1 { -1.0 } else { 1.0 };
                let (l, t) = light[i * OFFSETS + k];
                let v = 1.0 - (-exposure * l).exp();
                let c = incandescent(t);
                vertices.extend_from_slice(&[x as f32, (sign * offset(k)) as f32]);
                // bright parts wash out towards white, as on film
                let white = 0.55 * v * v;
                vertices.extend(c.map(|c| ((c + (1.0 - c) * white) * v * fade) as f32));
            }
        }
        let mut indices = Vec::with_capacity((nx - 1) * (rows - 1) * 6);
        for i in 0..nx - 1 {
            for j in 0..rows - 1 {
                let a = (i * rows + j) as u32;
                let b = a + rows as u32;
                indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
            }
        }
        Self { vertices, indices }
    }
}

/// Tiny xorshift PRNG (tracers only).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Clone, Copy)]
struct Tracer {
    x: f64,
    r: f64,
    phi: f64,
    /// Display seconds before it is released.
    wait: f64,
}

/// The gas the tracers move in.
pub struct Flow<'a> {
    pub engine: u64,
    pub profile: &'a AxialProfile,
    pub throat: usize,
    pub nozzle: Option<&'a NozzleField>,
    pub jet: Option<&'a JetField>,
    pub gamma: f64,
    /// Mach numbers at the ends of the colour map.
    pub mach_range: (f64, f64),
}

impl Flow<'_> {
    /// Axial and radial velocity (m/s) and Mach number; `None` outside.
    fn at(&self, x: f64, r: f64) -> Option<(f64, f64, f64)> {
        let p = self.profile;
        let xt = p.x_m[self.throat];
        if let Some(j) = self.jet {
            let h = j.x_m[1] - j.x_m[0];
            if x >= j.x_m[0] - 0.5 * h {
                return j
                    .sample(x, r)
                    .filter(|s| j.is_real(s))
                    .map(|s| (s.u, s.v, s.mach(self.gamma)));
            }
        }
        if x > xt {
            if let Some(s) = self.nozzle.and_then(|n| n.sample(x, r)) {
                return Some((s.u, s.v, s.mach(self.gamma)));
            }
        }
        // quasi-1D: the radius of a streamline stays the same share of the wall's
        let n = p.len();
        if x < p.x_m[0] || x >= p.x_m[n - 1] {
            return None;
        }
        let i = p.x_m.partition_point(|v| *v <= x).clamp(1, n - 1) - 1;
        let dx = p.x_m[i + 1] - p.x_m[i];
        let t = (x - p.x_m[i]) / dx;
        let mix = |v: &[f64]| v[i] + (v[i + 1] - v[i]) * t;
        let u = mix(&p.velocity_m_s);
        let slope = (p.r_m[i + 1] - p.r_m[i]) / dx;
        Some((u, u * slope * r / mix(&p.r_m), mix(&p.mach)))
    }
}

const CHAMBER_TRACERS: usize = 450;
const NOZZLE_TRACERS: usize = 1900;
/// Display seconds a tracer needs from the exit to the end of the plume.
const PLUME_SECONDS: f64 = 1.5;

pub struct Tracers {
    rng: Rng,
    /// The first [`CHAMBER_TRACERS`] run from the injector to the throat, the
    /// rest from the throat to the end of the plume.
    tracers: Vec<Tracer>,
    engine: Option<u64>,
}

impl Tracers {
    pub fn new() -> Self {
        Self {
            rng: Rng(0x9E37_79B9_7F4A_7C15),
            tracers: Vec::new(),
            engine: None,
        }
    }

    pub fn clear(&mut self) {
        self.engine = None;
    }

    /// How many times slower than reality the animation runs.
    pub fn slowdown(p: &AxialProfile) -> f64 {
        let n = p.len() - 1;
        PLUME_SECONDS * p.velocity_m_s[n] / (SHOWN_RADII * p.r_m[n])
    }

    /// Move the tracers by `dt` display seconds and write their vertices
    /// (x y z r g b a size).
    pub fn step(&mut self, dt: f64, f: &Flow, out: &mut Vec<f32>) {
        out.clear();
        let p = f.profile;
        let n = p.len();
        let slow = Self::slowdown(p);
        let (x0, xt, xe) = (p.x_m[0], p.x_m[f.throat], p.x_m[n - 1]);
        let start = xt + 1e-6 * (xe - x0);
        if self.engine != Some(f.engine) {
            self.engine = Some(f.engine);
            self.seed(p, f.throat, slow);
        }
        let end = f
            .jet
            .map_or(xe, |j| j.x_m[0] + SHOWN_RADII * j.inlet_radius_m);
        let size = 0.045 * p.r_m[n - 1].max(p.r_m[0]) as f32;
        let half = 0.5 * dt / slow / SUBSTEPS as f64;
        const SUBSTEPS: usize = 2;
        for (i, t) in self.tracers.iter_mut().enumerate() {
            if t.wait > 0.0 {
                t.wait -= dt;
                continue;
            }
            let chamber = i < CHAMBER_TRACERS;
            let mut mach = None;
            for _ in 0..SUBSTEPS {
                // midpoint rule
                mach = f.at(t.x, t.r).and_then(|(u, v, _)| {
                    let (u, v, m) = f.at(t.x + half * u, (t.r + half * v).abs())?;
                    t.x += 2.0 * half * u;
                    t.r = (t.r + 2.0 * half * v).abs();
                    Some(m)
                });
                if mach.is_none() {
                    break;
                }
            }
            let done = if chamber { t.x >= start } else { t.x >= end };
            let Some(m) = mach.filter(|_| !done) else {
                // back to the start; equal shares of the mass flow
                let k = if chamber { 0 } else { f.throat };
                t.x = if chamber { x0 } else { start };
                t.r = 0.995 * self.rng.next().sqrt() * p.r_m[k];
                t.phi = self.rng.next() * std::f64::consts::TAU;
                // blur the release times so the tracers don't travel in groups
                t.wait = if chamber { 0.0 } else { 0.3 * self.rng.next() };
                continue;
            };
            let (lo, hi) = f.mach_range;
            let c = viridis(((m - lo) / (hi - lo).max(1e-9)) as f32);
            let fade = ((end - t.x) / (0.2 * (end - xe).max(1e-9))).clamp(0.0, 1.0);
            let alpha = if chamber { 0.8 } else { 0.75 * fade };
            out.extend_from_slice(&[
                t.x as f32,
                (t.r * t.phi.cos()) as f32,
                (t.r * t.phi.sin()) as f32,
                c[0],
                c[1],
                c[2],
                alpha as f32,
                size,
            ]);
        }
    }

    /// Fill the chamber as steady flow would (more tracers where the gas is
    /// slow) and release the others over one passage time.
    fn seed(&mut self, p: &AxialProfile, throat: usize, slow: f64) {
        let mut time = vec![0.0];
        for k in 1..=throat {
            let u = 0.5 * (p.velocity_m_s[k] + p.velocity_m_s[k - 1]);
            time.push(time[k - 1] + (p.x_m[k] - p.x_m[k - 1]) / u.max(1e-9));
        }
        let nozzle_seconds: f64 = (throat + 1..p.len())
            .map(|k| (p.x_m[k] - p.x_m[k - 1]) / p.velocity_m_s[k] * slow)
            .sum();
        self.tracers.clear();
        for i in 0..CHAMBER_TRACERS + NOZZLE_TRACERS {
            let share = self.rng.next().sqrt() * 0.995;
            let phi = self.rng.next() * std::f64::consts::TAU;
            let t = self.rng.next();
            self.tracers.push(if i < CHAMBER_TRACERS {
                let q = t * time[throat];
                let k = time.partition_point(|v| *v <= q).clamp(1, throat) - 1;
                let f = (q - time[k]) / (time[k + 1] - time[k]);
                Tracer {
                    x: p.x_m[k] + f * (p.x_m[k + 1] - p.x_m[k]),
                    r: share * (p.r_m[k] + f * (p.r_m[k + 1] - p.r_m[k])),
                    phi,
                    wait: 0.0,
                }
            } else {
                Tracer {
                    x: p.x_m[throat] + 1e-6 * (p.x_m[p.len() - 1] - p.x_m[0]),
                    r: share * p.r_m[throat],
                    phi,
                    wait: t * (nozzle_seconds + PLUME_SECONDS),
                }
            });
        }
    }
}

/// Identifies the engine for the tracers and the plume cache.
pub fn engine_key(o: &Output) -> u64 {
    fingerprint(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rise_core::performance::{axial_flow, Gas};

    /// A tracer must take exactly ∫dx/u to cross the chamber, and stay on its
    /// streamline (a fixed share of the wall radius).
    #[test]
    fn tracers_follow_the_gas() {
        let contour = rise_core::nozzle::build_contour(
            &rise_core::nozzle::ContourInput {
                throat_radius_m: 0.05,
                expansion_ratio: 8.0,
                contraction_ratio: 4.0,
                chamber_volume_m3: 0.008,
                convergent_half_angle_deg: 30.0,
                kind: rise_core::nozzle::NozzleKind::Bell { fraction: 0.8 },
            },
            300,
        )
        .unwrap();
        let gas = Gas {
            gamma: 1.2,
            molecular_weight_kg_per_kmol: 22.0,
            chamber_temperature_k: 3500.0,
            chamber_pressure_pa: 7e6,
        };
        let p = axial_flow(&contour, &gas).unwrap();
        let th = contour.throat_index;
        let f = Flow {
            engine: 1,
            profile: &p,
            throat: th,
            nozzle: None,
            jet: None,
            gamma: 1.2,
            mach_range: (0.0, 3.0),
        };
        let exact: f64 = (1..=th)
            .map(|k| 2.0 * (p.x_m[k] - p.x_m[k - 1]) / (p.velocity_m_s[k] + p.velocity_m_s[k - 1]))
            .sum();
        let (mut x, mut r, mut t) = (p.x_m[0], 0.5 * p.r_m[0], 0.0);
        let h = exact / 4000.0;
        while x < p.x_m[th] {
            let (u, v, _) = f.at(x, r).unwrap();
            let (u, v, _) = f.at(x + 0.5 * h * u, r + 0.5 * h * v).unwrap();
            (x, r, t) = (x + h * u, r + h * v, t + h);
        }
        let share = r / p.r_m[th];
        eprintln!("VALIDATION|Exhaust: tracers|Chamber transit time ∫dx/u, and streamline r/R constant|{:.4} of exact, r/R {share:.4} vs 0.5|{:.1e}|1e-2|{}", t / exact, (share - 0.5).abs().max((t / exact - 1.0).abs()), (share - 0.5).abs() < 5e-3);
        assert!((t / exact - 1.0).abs() < 5e-3, "{}", t / exact);
        assert!((share - 0.5).abs() < 5e-3, "{share}");
    }
}
