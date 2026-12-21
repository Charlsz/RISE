//! Two-dimensional (axisymmetric) exhaust flow: the supersonic part of the
//! nozzle and the free jet behind it.
//!
//! Both solve the Euler equations for a calorically perfect gas with a finite
//! volume method (HLLC fluxes, limited second-order reconstruction):
//!
//! - [`march_nozzle`] marches the *steady* equations downstream from the
//!   throat. Supersonic flow only depends on what is upstream, so one pass is
//!   the answer. It gives the real, non-uniform flow at the nozzle exit and the
//!   wall pressure.
//! - [`solve_jet`] iterates the *time-dependent* equations to a steady state in
//!   the region behind the exit. Shock cells, the barrel shock and the Mach
//!   disk come out of the equations; none of them is prescribed.
//!
//! Limits: no viscosity or turbulence (real shock cells fade with distance as
//! the shear layer mixes), no afterburning with air, one γ for exhaust and air,
//! and a sonic start line that is flat instead of curved.

use crate::flow::mach_from_area;
use crate::nozzle::Contour;
use crate::performance::Gas;
use crate::CoreError;

/// Gas state: density, axial velocity, radial velocity, pressure and the mass
/// fraction of exhaust gas (1 in the nozzle, 0 in still air).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct State {
    pub rho: f64,
    pub u: f64,
    pub v: f64,
    pub p: f64,
    pub y: f64,
}

impl State {
    /// Mach number.
    pub fn mach(&self, gamma: f64) -> f64 {
        ((self.u * self.u + self.v * self.v) * self.rho / (gamma * self.p)).sqrt()
    }
    fn lerp(a: State, b: State, t: f64) -> State {
        let f = |x: f64, y: f64| x + (y - x) * t;
        State {
            rho: f(a.rho, b.rho),
            u: f(a.u, b.u),
            v: f(a.v, b.v),
            p: f(a.p, b.p),
            y: f(a.y, b.y),
        }
    }
    fn arr(self) -> Flux {
        [self.rho, self.u, self.v, self.p, self.y]
    }
    fn from_arr(a: Flux) -> State {
        State {
            rho: a[0],
            u: a[1],
            v: a[2],
            p: a[3],
            y: a[4],
        }
    }
}

/// Goertler's eddy viscosity for a turbulent mixing layer: ν = x·U/(4σ²), σ = 11.
const MIXING_LAYER: f64 = 1.0 / (4.0 * 11.0 * 11.0);
/// Prandtl's mixing length per distance, used on slip lines inside the exhaust.
const MIXING_LENGTH: f64 = 0.07 * 0.16;
const TURBULENT_PRANDTL: f64 = 0.9;

type Flux = [f64; 5]; // mass, axial momentum, radial momentum, energy, exhaust mass

/// HLLC flux through a face with unit normal (nx, nr), left to right.
#[inline]
fn hllc(l: &State, r: &State, nx: f64, nr: f64, g: f64) -> Flux {
    flux(l, r, nx, nr, g, false)
}

/// HLLC flux, or the more diffusive two-wave HLL flux when `hll` is set.
#[inline]
fn flux(l: &State, r: &State, nx: f64, nr: f64, g: f64, hll: bool) -> Flux {
    let (ql, qr) = (l.u * nx + l.v * nr, r.u * nx + r.v * nr);
    let (al, ar) = ((g * l.p / l.rho).sqrt(), (g * r.p / r.rho).sqrt());
    // Einfeldt wave speeds (Roe averages)
    let (wl, wr) = (l.rho.sqrt(), r.rho.sqrt());
    let iw = 1.0 / (wl + wr);
    let q = (wl * ql + wr * qr) * iw;
    let a2 = (wl * al * al + wr * ar * ar) * iw
        + 0.5 * (g - 1.0) * wl * wr * iw * iw * (qr - ql) * (qr - ql);
    let a = a2.sqrt();
    let (sl, sr) = ((ql - al).min(q - a), (qr + ar).max(q + a));
    let side = |s: &State, qn: f64| -> (Flux, Flux) {
        let e = s.p / (g - 1.0) + 0.5 * s.rho * (s.u * s.u + s.v * s.v);
        let m = s.rho * qn;
        (
            [s.rho, s.rho * s.u, s.rho * s.v, e, s.rho * s.y],
            [
                m,
                m * s.u + s.p * nx,
                m * s.v + s.p * nr,
                (e + s.p) * qn,
                m * s.y,
            ],
        )
    };
    if sl >= 0.0 {
        return side(l, ql).1;
    }
    if sr <= 0.0 {
        return side(r, qr).1;
    }
    if hll {
        let ((ul, fl), (ur, fr)) = (side(l, ql), side(r, qr));
        return std::array::from_fn(|k| {
            (sr * fl[k] - sl * fr[k] + sl * sr * (ur[k] - ul[k])) / (sr - sl)
        });
    }
    let (dl, dr) = (l.rho * (sl - ql), r.rho * (sr - qr));
    let sm = (r.p - l.p + dl * ql - dr * qr) / (dl - dr);
    let (s, qn, sk, d) = if sm >= 0.0 {
        (l, ql, sl, dl)
    } else {
        (r, qr, sr, dr)
    };
    let (u, f) = side(s, qn);
    let rs = d / (sk - sm);
    let us = [
        rs,
        rs * (s.u + (sm - qn) * nx),
        rs * (s.v + (sm - qn) * nr),
        rs * (u[3] / s.rho + (sm - qn) * (sm + s.p / d)),
        rs * s.y,
    ];
    std::array::from_fn(|k| f[k] + sk * (us[k] - u[k]))
}

/// van Leer limited slope.
#[inline]
fn limited(a: f64, b: f64) -> f64 {
    let p = a * b;
    if p > 0.0 {
        2.0 * p / (a + b)
    } else {
        0.0
    }
}

/// Face values either side of the face between `b` and `c`.
#[inline]
fn reconstruct(a: &State, b: &State, c: &State, d: &State) -> (State, State) {
    let (a4, b4, c4, d4) = (a.arr(), b.arr(), c.arr(), d.arr());
    let l = State::from_arr(std::array::from_fn(|k| {
        b4[k] + 0.5 * limited(b4[k] - a4[k], c4[k] - b4[k])
    }));
    let r = State::from_arr(std::array::from_fn(|k| {
        c4[k] - 0.5 * limited(c4[k] - b4[k], d4[k] - c4[k])
    }));
    let ok = |s: &State| s.rho > 0.0 && s.p > 0.0;
    (if ok(&l) { l } else { *b }, if ok(&r) { r } else { *c })
}

/// The 2D supersonic flow between the throat and the exit.
#[derive(Debug, Clone, PartialEq)]
pub struct NozzleField {
    pub gamma: f64,
    /// Axial stations, m (first just behind the throat, last at the exit).
    pub x_m: Vec<f64>,
    /// Wall radius at each station, m.
    pub r_wall_m: Vec<f64>,
    /// Cells across the radius.
    pub cells: usize,
    /// `x_m.len() × cells` states, axis to wall (SI units).
    pub states: Vec<State>,
}

impl NozzleField {
    /// States from the axis to the wall at station `i`.
    pub fn section(&self, i: usize) -> &[State] {
        &self.states[i * self.cells..(i + 1) * self.cells]
    }

    /// Wall pressure at station `i`, Pa (the cell next to the wall).
    pub fn wall_pressure(&self, i: usize) -> f64 {
        self.section(i)[self.cells - 1].p
    }

    /// Interpolated state at (x, r); `None` outside the stations' range.
    pub fn sample(&self, x: f64, r: f64) -> Option<State> {
        let n = self.x_m.len();
        if n < 2 || x < self.x_m[0] || x > self.x_m[n - 1] {
            return None;
        }
        let i = self.x_m.partition_point(|v| *v <= x).clamp(1, n - 1) - 1;
        let t = (x - self.x_m[i]) / (self.x_m[i + 1] - self.x_m[i]);
        let rw = self.r_wall_m[i] + (self.r_wall_m[i + 1] - self.r_wall_m[i]) * t;
        let e = ((r / rw).clamp(0.0, 1.0) * self.cells as f64 - 0.5)
            .clamp(0.0, (self.cells - 1) as f64);
        let j = (e as usize).min(self.cells - 2);
        let f = e - j as f64;
        let (a, b) = (self.section(i), self.section(i + 1));
        Some(State::lerp(
            State::lerp(a[j], a[j + 1], f),
            State::lerp(b[j], b[j + 1], f),
            t,
        ))
    }

    /// Integrals over a section: mass flow (kg/s) and axial momentum flux plus
    /// pressure force ∫(ρu² + p) dA (N).
    pub fn integrals(&self, i: usize) -> (f64, f64) {
        let dr = self.r_wall_m[i] / self.cells as f64;
        let mut out = (0.0, 0.0);
        for (j, s) in self.section(i).iter().enumerate() {
            let da = std::f64::consts::PI * dr * dr * ((j + 1).pow(2) - j * j) as f64;
            out.0 += s.rho * s.u * da;
            out.1 += (s.rho * s.u * s.u + s.p) * da;
        }
        out
    }
}

/// Mach numbers to start marching from, in order of preference. Marching needs
/// flow that stays supersonic; too close to Mach 1, weak waves can break that.
const START_MACH: [f64; 3] = [1.1, 1.2, 1.35];

/// March the steady Euler equations from just behind the throat to the exit of
/// `contour`, with `cells` cells across the radius.
///
/// The start section lies where the quasi-1D flow reaches the start Mach number
/// (0.8 % above the throat area), so the mass flow is the choked one. The flow
/// direction there varies linearly from the axis to the wall.
pub fn march_nozzle(contour: &Contour, gas: &Gas, cells: usize) -> Result<NozzleField, CoreError> {
    let cells = cells.max(8);
    let (x, r) = (&contour.x_m, &contour.r_m);
    let mut last = CoreError::OutOfRange("the nozzle has no divergent part".into());
    for mach in START_MACH {
        let r0 = contour.throat_radius_m() * crate::flow::area_mach_ratio(mach, gas.gamma).sqrt();
        let Some(k) = (contour.throat_index + 1..r.len()).find(|&k| r[k] > r0) else {
            break;
        };
        let slope = (r[k] - r[k - 1]) / (x[k] - x[k - 1]);
        let x0 = x[k - 1] + (r0 - r[k - 1]) / slope;
        let (mut xs, mut rs) = (vec![x0], vec![r0]);
        xs.extend_from_slice(&x[k..]);
        rs.extend_from_slice(&r[k..]);
        let s = isentropic(gas, mach);
        let start: Vec<State> = (0..cells)
            .map(|j| State {
                v: s.u * slope * (j as f64 + 0.5) / cells as f64,
                ..s
            })
            .collect();
        match march(&xs, &rs, &start, gas.gamma) {
            Ok(f) => return Ok(f),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Exhaust state at a Mach number, from the chamber conditions.
pub(crate) fn isentropic(gas: &Gas, mach: f64) -> State {
    let g = gas.gamma;
    let r = crate::constants::R_UNIVERSAL_J_PER_KMOL_K / gas.molecular_weight_kg_per_kmol;
    let t = gas.chamber_temperature_k * crate::flow::temperature_ratio(mach, g);
    let p = gas.chamber_pressure_pa * crate::flow::pressure_ratio(mach, g);
    State {
        rho: p / (r * t),
        u: mach * (g * r * t).sqrt(),
        v: 0.0,
        p,
        y: 1.0,
    }
}

/// March from a given start section along the wall (xs, rs).
fn march(xs: &[f64], rs: &[f64], start: &[State], g: f64) -> Result<NozzleField, CoreError> {
    let n = start.len();
    let mut w: Vec<State> = start.to_vec();
    let mut out = NozzleField {
        gamma: g,
        x_m: vec![xs[0]],
        r_wall_m: vec![rs[0]],
        cells: n,
        states: w.clone(),
    };
    let wall = |x: f64| {
        let i = xs.partition_point(|v| *v <= x).clamp(1, xs.len() - 1) - 1;
        rs[i] + (rs[i + 1] - rs[i]) * (x - xs[i]) / (xs[i + 1] - xs[i])
    };
    // axial fluxes per unit area of one cell
    let axial = |s: &State| -> Flux {
        let m = s.rho * s.u;
        let h = g / (g - 1.0) * s.p / s.rho + 0.5 * (s.u * s.u + s.v * s.v);
        [m, m * s.u + s.p, m * s.v, m * h, m * s.y]
    };
    // supersonic root of the axial fluxes
    let decode = |f: &Flux| -> Option<State> {
        let (m, v, h) = (f[0], f[2] / f[0], f[3] / f[0]);
        let a = (g + 1.0) / (2.0 * (g - 1.0));
        let b = g * f[1] / ((g - 1.0) * m);
        let c = h - 0.5 * v * v;
        let disc = b * b - 4.0 * a * c;
        if !(m > 0.0 && disc >= 0.0) {
            return None;
        }
        let u = (b + disc.sqrt()) / (2.0 * a);
        let p = f[1] - m * u;
        (p > 0.0 && u > 0.0).then_some(State {
            rho: m / u,
            u,
            v,
            p,
            y: f[4] / m,
        })
    };
    // lateral fluxes for a step from wall radius r0 to r1 over dx
    let lateral = |w: &[State], r0: f64, r1: f64, dx: f64, f: &mut Vec<Flux>| {
        f.clear();
        f.push([0.0; 5]); // axis
        for j in 1..=n {
            let eta = j as f64 / n as f64;
            let slope = eta * (r1 - r0) / dx;
            let len = (1.0 + slope * slope).sqrt();
            let (nx, nr) = (-slope / len, 1.0 / len);
            let mirror_axis = |s: State| State { v: -s.v, ..s };
            let at = |k: isize| -> State {
                if k < 0 {
                    mirror_axis(w[(-k - 1) as usize])
                } else {
                    w[k as usize]
                }
            };
            let jj = j as isize;
            let fl = if j < n {
                let d = if j + 1 < n { at(jj + 1) } else { at(jj) };
                let (l, r) = reconstruct(&at(jj - 2), &at(jj - 1), &at(jj), &d);
                hllc(&l, &r, nx, nr, g)
            } else {
                // solid wall: the reflected state gives a pressure-only flux
                let (c, b) = (w[n - 1].arr(), w[n - 2].arr());
                let e = State::from_arr(std::array::from_fn(|k| 1.5 * c[k] - 0.5 * b[k]));
                let s = if e.rho > 0.0 && e.p > 0.0 {
                    e
                } else {
                    w[n - 1]
                };
                let q = s.u * nx + s.v * nr;
                let r = State {
                    u: s.u - 2.0 * q * nx,
                    v: s.v - 2.0 * q * nr,
                    ..s
                };
                hllc(&s, &r, nx, nr, g)
            };
            let area = eta * 0.5 * (r0 + r1) * len * dx;
            f.push(fl.map(|v| v * area));
        }
    };
    let cell_area =
        |j: usize, r: f64| 0.5 * (r / n as f64).powi(2) * ((j + 1).pow(2) - j * j) as f64;
    let x_end = xs[xs.len() - 1];
    let mut x = xs[0];
    let every = (x_end - x) / 120.0;
    let mut next_store = x + 0.1 * every;
    let (mut f0, mut f1) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
    let mut w1 = w.clone();
    let fail =
        || CoreError::OutOfRange("the 2D nozzle flow turned subsonic; no marching solution".into());
    for _ in 0..200_000 {
        if x >= x_end * (1.0 - 1e-12) {
            break;
        }
        let r0 = wall(x);
        // step limit from the steepest characteristic (flow angle ± Mach angle)
        let mut steep = 1e-6_f64;
        for s in &w {
            let a2 = g * s.p / s.rho;
            if s.u * s.u <= a2 {
                return Err(fail());
            }
            let root = (a2 * (s.u * s.u + s.v * s.v - a2)).sqrt();
            let d = s.u * s.u - a2;
            steep = steep.max(((s.u * s.v).abs() + root) / d);
        }
        let dx = (0.4 * r0 / n as f64 / steep).min(0.02 * r0).min(x_end - x);
        let r1 = wall(x + dx);
        let hoop = 0.5 * (r0 + r1) / n as f64 * dx; // p·Δr·dx, the radial-momentum source
        lateral(&w, r0, r1, dx, &mut f0);
        let base: Vec<Flux> = (0..n)
            .map(|j| axial(&w[j]).map(|v| v * cell_area(j, r0)))
            .collect();
        for j in 0..n {
            let a = cell_area(j, r1);
            let mut u: Flux = std::array::from_fn(|k| base[j][k] + f0[j][k] - f0[j + 1][k]);
            u[2] += w[j].p * hoop;
            w1[j] = decode(&u.map(|v| v / a)).ok_or_else(fail)?;
        }
        lateral(&w1, r0, r1, dx, &mut f1);
        for j in 0..n {
            let a = cell_area(j, r1);
            let mut u: Flux = std::array::from_fn(|k| {
                base[j][k] + 0.5 * (f0[j][k] - f0[j + 1][k] + f1[j][k] - f1[j + 1][k])
            });
            u[2] += 0.5 * (w[j].p + w1[j].p) * hoop;
            w[j] = decode(&u.map(|v| v / a)).ok_or_else(fail)?;
        }
        x += dx;
        if x >= next_store || x >= x_end * (1.0 - 1e-12) {
            out.x_m.push(x);
            out.r_wall_m.push(r1);
            out.states.extend_from_slice(&w);
            next_store = x + every;
        }
    }
    Ok(out)
}

/// What the free-jet solver needs. Lengths are in inlet radii, and pressures,
/// densities and velocities in the inlet's reference values.
#[derive(Debug, Clone, PartialEq)]
pub struct JetInput {
    pub gamma: f64,
    /// Inlet states from the axis to the lip, evenly spaced (any consistent units).
    pub inlet: Vec<State>,
    pub inlet_radius_m: f64,
    /// Axial position of the inlet, m.
    pub inlet_x_m: f64,
    pub ambient_pressure_pa: f64,
    pub ambient_density_kg_m3: f64,
    /// Length of the region, inlet radii.
    pub length: f64,
    /// Cells per inlet radius.
    pub resolution: usize,
    pub max_iterations: usize,
}

/// Highest inlet-to-ambient pressure ratio the solver runs. Above it (near
/// vacuum) the freely expanding core no longer changes with ambient pressure.
pub const MAX_PRESSURE_RATIO: f64 = 100.0;

/// The jet's flow field on a rectangular grid (SI units).
#[derive(Debug, Clone, PartialEq)]
pub struct JetField {
    pub gamma: f64,
    pub inlet_radius_m: f64,
    /// Cell centres, m.
    pub x_m: Vec<f64>,
    pub r_m: Vec<f64>,
    /// `x_m.len() × r_m.len()` states, ordered by x then r.
    pub states: Vec<State>,
    /// Radius of the streamline that leaves the lip, at each x, m.
    pub boundary_m: Vec<f64>,
    pub iterations: usize,
    /// Relative change of the density field over the last 100 iterations.
    pub residual: f64,
    pub ambient_pressure_pa: f64,
    /// Set when the ambient pressure was raised to keep the pressure ratio
    /// within [`MAX_PRESSURE_RATIO`]: the largest p/ρ^γ of gas that has not met
    /// the shocks and the mixing layer caused by that artificial atmosphere.
    pub vacuum_limit: Option<f64>,
}

impl JetField {
    /// False for gas that only exists because of the raised ambient pressure;
    /// in (near) vacuum there is nothing there but freely expanding exhaust.
    pub fn is_real(&self, s: &State) -> bool {
        self.vacuum_limit
            .is_none_or(|k| s.y > 0.98 && s.p / s.rho.powf(self.gamma) < k)
    }

    pub fn at(&self, i: usize, j: usize) -> &State {
        &self.states[i * self.r_m.len() + j]
    }

    /// Interpolated state; `None` outside the region.
    pub fn sample(&self, x: f64, r: f64) -> Option<State> {
        let (nx, nr) = (self.x_m.len(), self.r_m.len());
        let h = self.x_m[1] - self.x_m[0];
        if x < self.x_m[0] - h || x > self.x_m[nx - 1] || r > self.r_m[nr - 1] {
            return None;
        }
        let find = |v: &[f64], q: f64| -> (usize, f64) {
            let i = v.partition_point(|a| *a <= q).clamp(1, v.len() - 1) - 1;
            (i, ((q - v[i]) / (v[i + 1] - v[i])).clamp(0.0, 1.0))
        };
        let (i, t) = find(&self.x_m, x);
        let (j, f) = find(&self.r_m, r.max(0.0));
        Some(State::lerp(
            State::lerp(*self.at(i, j), *self.at(i, j + 1), f),
            State::lerp(*self.at(i + 1, j), *self.at(i + 1, j + 1), f),
            t,
        ))
    }

    /// Mach number along the axis.
    pub fn axis_mach(&self) -> Vec<f64> {
        (0..self.x_m.len())
            .map(|i| self.at(i, 0).mach(self.gamma))
            .collect()
    }
}

/// One grid of the free-jet solver, in inlet radii.
struct Grid {
    nx: usize,
    nr: usize,
    h: f64,
    /// Radial faces (`nr + 1`) and cell centres (`nr`).
    rf: Vec<f64>,
    rc: Vec<f64>,
    radial: Radial,
}

impl Grid {
    fn new(length: f64, height: f64, resolution: usize) -> Self {
        let h = 1.0 / resolution as f64;
        // radial faces: uniform to 1.6 radii, then growing 4 % per cell
        let (mut rf, mut step) = (vec![0.0], h);
        let mut r = 0.0;
        while r < height {
            if r >= 1.6 {
                step = (step * 1.04).min(4.0 * h);
            }
            r += step;
            rf.push(r);
        }
        let rc = rf
            .windows(2)
            .map(|p| 0.5 * (p[0] + p[1]))
            .collect::<Vec<f64>>();
        Grid {
            nx: (length / h).ceil() as usize,
            nr: rc.len(),
            h,
            radial: Radial::new(&rf, &rc),
            rf,
            rc,
        }
    }
}

/// Conditions around the region, in reference units.
struct Bounds<'a> {
    g: f64,
    inlet: &'a [State],
    ambient: State,
    /// Eddy viscosity of the mixing layer per distance from the nozzle.
    mixing: f64,
}

impl Bounds<'_> {
    /// State entering at x = 0: the nozzle flow inside r = 1, still air outside.
    fn inflow(&self, r: f64) -> State {
        if r >= 1.0 {
            return self.ambient;
        }
        let n = self.inlet.len();
        if n == 1 {
            return self.inlet[0];
        }
        let e = (r * n as f64 - 0.5).clamp(0.0, (n - 1) as f64);
        let j = (e as usize).min(n - 2);
        State::lerp(self.inlet[j], self.inlet[j + 1], e - j as f64)
    }
}

/// The five fields of a [`State`] in separate single-precision arrays, so that
/// the compiler can work on several cells at once.
#[derive(Clone, Default)]
struct Fields([Vec<f32>; 5]);

impl Fields {
    fn zeros(n: usize) -> Self {
        Fields(std::array::from_fn(|_| vec![0.0; n]))
    }
    fn set(&mut self, i: usize, s: &State) {
        for (f, v) in self.0.iter_mut().zip(s.arr()) {
            f[i] = v as f32;
        }
    }
    fn get(&self, i: usize) -> State {
        State::from_arr(std::array::from_fn(|k| f64::from(self.0[k][i])))
    }
}

/// Limited face values between cells `b` and `c` (neighbours `a` and `d`).
#[inline]
fn face_values(a: &[f32], b: &[f32], c: &[f32], d: &[f32], l: &mut [f32], r: &mut [f32]) {
    let n = l.len();
    let (a, b, c, d, r) = (&a[..n], &b[..n], &c[..n], &d[..n], &mut r[..n]);
    // van Leer: harmonic mean of the two differences, zero at extrema
    let half = |p: f32, q: f32| {
        let m = p * q;
        let s = p + q;
        if m > 0.0 {
            m / s
        } else {
            0.0
        }
    };
    for i in 0..n {
        let m = c[i] - b[i];
        l[i] = b[i] + half(b[i] - a[i], m);
        r[i] = c[i] - half(m, d[i] - c[i]);
    }
}

/// HLLC fluxes through many faces at once. `N` is the index of the velocity
/// across the face (1 axial, 2 radial) and `T` that of the other one. Where
/// `diffusive` is 1 the HLL flux is used instead.
fn fluxes<const N: usize, const T: usize>(
    g: f32,
    l: &Fields,
    r: &Fields,
    diffusive: &[f32],
    out: &mut Fields,
) {
    let n = diffusive.len();
    let [lr, lu, lv, lp, ly] = [0, N, T, 3, 4].map(|k| &l.0[k][..n]);
    let [rr, ru, rv, rp, ry] = [0, N, T, 3, 4].map(|k| &r.0[k][..n]);
    let [o0, o1, o2, o3, o4] = &mut out.0;
    let (on, ot) = if N == 1 { (o1, o2) } else { (o2, o1) };
    let (o0, on, ot) = (&mut o0[..n], &mut on[..n], &mut ot[..n]);
    let (o3, o4) = (&mut o3[..n], &mut o4[..n]);
    let ig1 = 1.0 / (g - 1.0);
    for i in 0..n {
        let (rl, ul, vl, pl, yl) = (lr[i], lu[i], lv[i], lp[i], ly[i]);
        let (rt, ut, vt, pt, yt) = (rr[i], ru[i], rv[i], rp[i], ry[i]);
        let (al, at) = (g * pl / rl, g * pt / rt); // speeds of sound squared
        let (wl, wr) = (rl.sqrt(), rt.sqrt());
        let iw = 1.0 / (wl + wr);
        let q = (wl * ul + wr * ut) * iw;
        let du = ut - ul;
        let a = ((wl * al + wr * at) * iw + 0.5 * (g - 1.0) * wl * wr * iw * iw * du * du).sqrt();
        let sl = (ul - al.sqrt()).min(q - a);
        let sr = (ut + at.sqrt()).max(q + a);
        let (dl, dr) = (rl * (sl - ul), rt * (sr - ut));
        let sm = (pt - pl + dl * ul - dr * ut) / (dl - dr);
        let (s0, s1) = (sl.min(0.0), sr.max(0.0));
        let el = pl * ig1 + 0.5 * rl * (ul * ul + vl * vl);
        let er = pt * ig1 + 0.5 * rt * (ut * ut + vt * vt);
        // the side the contact wave leaves on the face
        let left = sm >= 0.0;
        let pick = |a: f32, b: f32| if left { a } else { b };
        let (rho, un, v, p, y) = (
            pick(rl, rt),
            pick(ul, ut),
            pick(vl, vt),
            pick(pl, pt),
            pick(yl, yt),
        );
        let (e, d, sk, s) = (pick(el, er), pick(dl, dr), pick(sl, sr), pick(s0, s1));
        let rs = d / (sk - sm);
        let m = rho * un;
        let hc = [
            m + s * (rs - rho),
            m * un + p + s * (rs * sm - m),
            m * v + s * (rs - rho) * v,
            (e + p) * un + s * (rs * (e / rho + (sm - un) * (sm + p / d)) - e),
            m * y + s * (rs - rho) * y,
        ];
        let (ml, mr) = (rl * ul, rt * ut);
        let is = 1.0 / (s1 - s0);
        let mix =
            |fl: f32, fr: f32, ul: f32, ur: f32| (s1 * fl - s0 * fr + s0 * s1 * (ur - ul)) * is;
        let hl = [
            mix(ml, mr, rl, rt),
            mix(ml * ul + pl, mr * ut + pt, ml, mr),
            mix(ml * vl, mr * vt, rl * vl, rt * vt),
            mix((el + pl) * ul, (er + pt) * ut, el, er),
            mix(ml * yl, mr * yt, rl * yl, rt * yt),
        ];
        let t = diffusive[i];
        o0[i] = hc[0] + t * (hl[0] - hc[0]);
        on[i] = hc[1] + t * (hl[1] - hc[1]);
        ot[i] = hc[2] + t * (hl[2] - hc[2]);
        o3[i] = hc[3] + t * (hl[3] - hc[3]);
        o4[i] = hc[4] + t * (hl[4] - hc[4]);
    }
}

/// Geometry of the radial direction in single precision.
struct Radial {
    /// Face radius over cell volume, for the face below and above each cell.
    below: Vec<f32>,
    above: Vec<f32>,
    /// 1/r and 1/Δr of each cell, and 1/distance to the cell below.
    ir: Vec<f32>,
    idr: Vec<f32>,
    id: Vec<f32>,
}

impl Radial {
    fn new(rf: &[f64], rc: &[f64]) -> Self {
        let f = |g: &dyn Fn(usize) -> f64| (0..rc.len()).map(|j| g(j) as f32).collect::<Vec<f32>>();
        let vol = |j: usize| rc[j] * (rf[j + 1] - rf[j]);
        Radial {
            below: f(&|j| rf[j] / vol(j)),
            above: f(&|j| rf[j + 1] / vol(j)),
            ir: f(&|j| 1.0 / rc[j]),
            idr: f(&|j| 1.0 / (rf[j + 1] - rf[j])),
            id: f(&|j| {
                if j == 0 {
                    0.0
                } else {
                    1.0 / (rc[j] - rc[j - 1])
                }
            }),
        }
    }
}

/// Turbulent viscosity on the face below each cell. In the mixing layer and the
/// air around it: Goertler's model. Inside the exhaust: ρ·l²·|vorticity|, which
/// is zero in the irrotational core and acts on the slip lines behind shocks.
fn eddy_viscosity(gr: &Grid, b: &Bounds, w: &Fields, mu: &mut [f32]) {
    let (nx, nr) = (gr.nx, gr.nr);
    let [rho, u, v, _, y] = &w.0;
    for i in 0..nx {
        let x = (i as f64 + 0.5) * gr.h;
        let l2 = (MIXING_LENGTH * x).powi(2) as f32;
        let layer = (b.mixing * x.max(1.0)) as f32;
        let (im, ip) = (i.saturating_sub(1), (i + 1).min(nx - 1));
        let inv = (0.5 / ((ip - im) as f64 * gr.h)) as f32;
        let row = i * nr..(i + 1) * nr;
        let (rho, u, y, m) = (
            &rho[row.clone()],
            &u[row.clone()],
            &y[row.clone()],
            &mut mu[row],
        );
        let (lo, hi) = (&v[im * nr..(im + 1) * nr], &v[ip * nr..(ip + 1) * nr]);
        let id = &gr.radial.id[..nr];
        for j in 1..nr {
            let dvdx = (hi[j] - lo[j] + hi[j - 1] - lo[j - 1]) * inv;
            let dudr = (u[j] - u[j - 1]) * id[j];
            let air = 1.0 - 0.5 * (y[j] + y[j - 1]);
            let nu = (l2 * (dvdx - dudr).abs()).max(layer * (20.0 * air).min(1.0));
            m[j] = 0.5 * (rho[j] + rho[j - 1]) * nu;
        }
    }
}

/// Line buffers reused between iterations.
struct Scratch {
    q: Fields,
    l: Fields,
    r: Fields,
    f: Fields,
    shock: Vec<f32>,
    sideways: Vec<f32>,
}

/// Time derivative of the conserved variables in every cell.
fn derivative(
    gr: &Grid,
    b: &Bounds,
    ghosts: &[Fields; 2],
    w: &Fields,
    mu: &[f32],
    res: &mut Fields,
    s: &mut Scratch,
) {
    let (nx, nr, g) = (gr.nx, gr.nr, b.g as f32);
    for f in &mut res.0 {
        f.fill(0.0);
    }
    let ih = (1.0 / gr.h) as f32;
    let row = |i: usize| i * nr..(i + 1) * nr;
    s.sideways[..nr].fill(0.0);
    // axial direction: whole rows of faces at once
    for i in 0..=nx {
        for k in 0..5 {
            let at = |m: isize| -> &[f32] {
                if m < 0 {
                    &ghosts[0].0[k]
                } else if m as usize >= nx {
                    &ghosts[1].0[k]
                } else {
                    &w.0[k][row(m as usize)]
                }
            };
            let m = i as isize;
            let (l, r) = (&mut s.l.0[k][..nr], &mut s.r.0[k][..nr]);
            face_values(at(m - 2), at(m - 1), at(m), at(m + 1), l, r);
            if i == 0 {
                l.copy_from_slice(&ghosts[0].0[k]);
            }
        }
        fluxes::<1, 2>(g, &s.l, &s.r, &s.sideways[..nr], &mut s.f);
        for k in 0..5 {
            let f = &s.f.0[k][..nr];
            if i > 0 {
                for (r, f) in res.0[k][row(i - 1)].iter_mut().zip(f) {
                    *r -= f * ih;
                }
            }
            if i < nx {
                for (r, f) in res.0[k][row(i)].iter_mut().zip(f) {
                    *r += f * ih;
                }
            }
        }
    }
    // radial direction
    let heat = g / ((g - 1.0) * TURBULENT_PRANDTL as f32);
    let ambient = b.ambient.arr();
    for i in 0..nx {
        for k in 0..5 {
            let (q, src) = (&mut s.q.0[k], &w.0[k][row(i)]);
            let sign = if k == 2 { -1.0 } else { 1.0 };
            (q[0], q[1]) = (sign * src[1], sign * src[0]);
            q[2..nr + 2].copy_from_slice(src);
            q[nr + 2..nr + 4].fill(ambient[k] as f32);
            let q = &s.q.0[k];
            face_values(
                q,
                &q[1..],
                &q[2..],
                &q[3..],
                &mut s.l.0[k][..=nr],
                &mut s.r.0[k][..=nr],
            );
        }
        // cells inside a strong shock across the jet use the more diffusive
        // flux sideways; HLLC alone is unstable there ("carbuncle")
        {
            let (up, down) = (row(i.saturating_sub(1)), row((i + 1).min(nx - 1)));
            let (pu, pd) = (&w.0[3][up.clone()], &w.0[3][down.clone()]);
            let (uu, ud) = (&w.0[1][up], &w.0[1][down]);
            for j in 0..nr {
                s.shock[j + 1] = if (pd[j] > 1.8 * pu[j]) & (ud[j] < uu[j]) {
                    1.0
                } else {
                    0.0
                };
            }
            for j in 0..=nr {
                s.sideways[j] = s.shock[j].max(s.shock[j + 1]);
            }
        }
        fluxes::<2, 1>(g, &s.l, &s.r, &s.sideways[..=nr], &mut s.f);
        // turbulent mixing, radial gradients only
        {
            let [_, f1, _, f3, f4] = &mut s.f.0;
            let (f1, f3, f4) = (&mut f1[..nr], &mut f3[..nr], &mut f4[..nr]);
            let q = |k: usize| (&s.q.0[k][1..=nr], &s.q.0[k][2..nr + 2]);
            let ((ra, rc), (ua, uc), (pa, pc), (ya, yc)) = (q(0), q(1), q(3), q(4));
            let (m, id) = (&mu[row(i)], &gr.radial.id[..nr]);
            for j in 0..nr {
                let k = m[j] * id[j];
                let tau = k * (uc[j] - ua[j]);
                f1[j] -= tau;
                f3[j] -= tau * 0.5 * (ua[j] + uc[j]) + k * heat * (pc[j] / rc[j] - pa[j] / ra[j]);
                f4[j] -= k / TURBULENT_PRANDTL as f32 * (yc[j] - ya[j]);
            }
        }
        for k in 0..5 {
            let (f, res) = (&s.f.0[k][..=nr], &mut res.0[k][row(i)]);
            let (lo, hi, below, above) = (
                &f[..nr],
                &f[1..],
                &gr.radial.below[..nr],
                &gr.radial.above[..nr],
            );
            for j in 0..nr {
                res[j] += lo[j] * below[j] - hi[j] * above[j];
            }
        }
        let (p, res) = (&w.0[3][row(i)], &mut res.0[2][row(i)]);
        for ((r, p), ir) in res.iter_mut().zip(p).zip(&gr.radial.ir) {
            *r += p * ir;
        }
    }
}

/// New state of every cell: `w` advanced by `dt · res`, averaged with the
/// intermediate state `mid` when given (the second stage of Heun's method).
///
/// Where density or pressure would collapse, only part of the step is taken:
/// that changes the path to the steady state, not the state itself.
fn advance(g: f32, w: &Fields, mid: Option<&Fields>, dt: &[f32], res: &Fields, out: &mut Fields) {
    let n = dt.len();
    let ig1 = 1.0 / (g - 1.0);
    let [w0, w1, w2, w3, w4] = w.0.each_ref().map(|f| &f[..n]);
    let [m0, m1, m2, m3, m4] = mid.unwrap_or(w).0.each_ref().map(|f| &f[..n]);
    let [r0, r1, r2, r3, r4] = res.0.each_ref().map(|f| &f[..n]);
    let [o0, o1, o2, o3, o4] = out.0.each_mut().map(|f| &mut f[..n]);
    let half = if mid.is_some() { 0.5 } else { 1.0 };
    let cons = |r: f32, u: f32, v: f32, p: f32, y: f32| {
        [r, r * u, r * v, p * ig1 + 0.5 * r * (u * u + v * v), r * y]
    };
    let mut failed = 0;
    for c in 0..n {
        let a = cons(w0[c], w1[c], w2[c], w3[c], w4[c]);
        let b = cons(m0[c], m1[c], m2[c], m3[c], m4[c]);
        let d = dt[c];
        let r = [r0[c], r1[c], r2[c], r3[c], r4[c]];
        let u: [f32; 5] = std::array::from_fn(|k| a[k] + half * (b[k] - a[k] + d * r[k]));
        let i = 1.0 / u[0];
        let p = (g - 1.0) * (u[3] - 0.5 * (u[1] * u[1] + u[2] * u[2]) * i);
        o0[c] = u[0];
        o1[c] = u[1] * i;
        o2[c] = u[2] * i;
        o3[c] = p;
        o4[c] = (u[4] * i).clamp(0.0, 1.0);
        failed += u32::from(!((u[0] > 0.2 * w0[c]) & (p > 0.2 * w3[c])));
    }
    if failed == 0 {
        return;
    }
    for c in 0..n {
        if (o0[c] > 0.2 * w0[c]) & (o3[c] > 0.2 * w3[c]) {
            continue;
        }
        let a = cons(w0[c], w1[c], w2[c], w3[c], w4[c]);
        let b = cons(m0[c], m1[c], m2[c], m3[c], m4[c]);
        let r = [r0[c], r1[c], r2[c], r3[c], r4[c]];
        (o0[c], o1[c], o2[c], o3[c], o4[c]) = (w0[c], w1[c], w2[c], w3[c], w4[c]);
        let mut t = half;
        for _ in 0..8 {
            t *= 0.5;
            let u: [f32; 5] = std::array::from_fn(|k| a[k] + t * (b[k] - a[k] + dt[c] * r[k]));
            let p = (g - 1.0) * (u[3] - 0.5 * (u[1] * u[1] + u[2] * u[2]) / u[0]);
            if u[0] > 0.2 * w0[c] && p > 0.2 * w3[c] {
                (o0[c], o1[c], o2[c], o3[c]) = (u[0], u[1] / u[0], u[2] / u[0], p);
                o4[c] = (u[4] / u[0]).clamp(0.0, 1.0);
                break;
            }
        }
    }
}

/// Iterate one grid towards the steady state. Returns the number of iterations
/// and the last relative change, or `None` when cancelled.
fn relax(
    gr: &Grid,
    b: &Bounds,
    w: &mut Fields,
    max_iterations: usize,
    cancelled: &dyn Fn() -> bool,
) -> Option<(usize, f64)> {
    let (nx, nr, g) = (gr.nx, gr.nr, b.g as f32);
    let n = nx * nr;
    let mut ghosts = [Fields::zeros(nr), Fields::zeros(nr)];
    for (j, r) in gr.rc.iter().enumerate() {
        ghosts[0].set(j, &b.inflow(*r));
    }
    let line = nr.max(nx) + 4;
    let mut s = Scratch {
        q: Fields::zeros(line),
        l: Fields::zeros(line),
        r: Fields::zeros(line),
        f: Fields::zeros(line),
        shock: vec![0.0; nr + 2],
        sideways: vec![0.0; nr + 1],
    };
    let (mut w1, mut next, mut res) = (w.clone(), w.clone(), Fields::zeros(n));
    let (mut dt, mut mu) = (vec![0.0_f32; n], vec![0.0_f32; n]);
    let mut check = w.0[0].clone();
    let ih = (1.0 / gr.h) as f32;
    let spread = 2.0 * g / TURBULENT_PRANDTL as f32;
    let outlet = |w: &Fields, ghost: &mut Fields| {
        // supersonic outflow: extrapolate; subsonic: ambient pressure; where
        // the flow points inwards, still air comes in
        for j in 0..nr {
            let last = w.get((nx - 1) * nr + j);
            ghost.set(
                j,
                &if last.u <= 0.0 {
                    b.ambient
                } else if last.u * last.u > b.g * last.p / last.rho {
                    last
                } else {
                    State {
                        p: b.ambient.p,
                        ..last
                    }
                },
            );
        }
    };
    let mut change = f64::MAX;
    for it in 0..max_iterations {
        if cancelled() {
            return None;
        }
        eddy_viscosity(gr, b, w, &mut mu);
        outlet(w, &mut ghosts[1]);
        derivative(gr, b, &ghosts, w, &mu, &mut res, &mut s);
        // local time steps: only the steady state matters
        for i in 0..nx {
            let row = i * nr..(i + 1) * nr;
            let [rho, u, v, p, _] = w.0.each_ref().map(|f| &f[row.clone()]);
            let (m, idr) = (&mu[row.clone()], &gr.radial.idr[..nr]);
            s.q.0[0][..nr].copy_from_slice(m);
            s.q.0[0][nr] = 0.0;
            let above = &s.q.0[0][1..=nr];
            let dt = &mut dt[row];
            for j in 0..nr {
                let a = (g * p[j] / rho[j]).sqrt();
                dt[j] = 0.7
                    / ((u[j].abs() + a) * ih
                        + (v[j].abs() + a) * idr[j]
                        + spread * (m[j] + above[j]) / rho[j] * idr[j] * idr[j]);
            }
        }
        advance(g, w, None, &dt, &res, &mut w1);
        outlet(&w1, &mut ghosts[1]);
        derivative(gr, b, &ghosts, &w1, &mu, &mut res, &mut s);
        advance(g, w, Some(&w1), &dt, &res, &mut next);
        std::mem::swap(w, &mut next);
        if (it + 1) % CHECK_EVERY == 0 {
            let (mut num, mut den) = (0.0, 0.0);
            for c in 0..n {
                // weighted with the exhaust fraction: the air around the jet
                // may keep drifting slowly without changing the jet
                let r = gr.rc[c % nr] * (gr.rf[c % nr + 1] - gr.rf[c % nr]) * f64::from(w.0[4][c]);
                num += f64::from((w.0[0][c] - check[c]).abs()) * r;
                den += f64::from(w.0[0][c]) * r;
            }
            change = num / den;
            if change < TOLERANCE {
                return Some((it + 1, change));
            }
            check.copy_from_slice(&w.0[0]);
        }
    }
    Some((max_iterations, change))
}

/// The jet counts as steady when the density field changes by less than this
/// (relative, weighted with volume and exhaust fraction) over [`CHECK_EVERY`] iterations.
const TOLERANCE: f64 = 1e-3;
const CHECK_EVERY: usize = 100;

/// Solve the free jet.
///
/// The solution is found on a coarse grid first and refined twice.
/// `progress` receives the coarser solutions as previews. `cancelled` is polled
/// between iterations; when it returns true the solver stops and returns `None`.
pub fn solve_jet(
    input: &JetInput,
    cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(JetField),
) -> Option<JetField> {
    let g = input.gamma;
    let nin = input.inlet.len();
    // reference values: area-averaged inlet
    let mean = |f: &dyn Fn(&State) -> f64| -> f64 {
        input
            .inlet
            .iter()
            .enumerate()
            .map(|(j, s)| f(s) * ((j + 1).pow(2) - j * j) as f64)
            .sum::<f64>()
            / (nin * nin) as f64
    };
    let (p0, rho0) = (mean(&|s| s.p), mean(&|s| s.rho));
    let u0 = (p0 / rho0).sqrt();
    let pa = (input.ambient_pressure_pa / p0).max(1.0 / MAX_PRESSURE_RATIO);
    // the ambient temperature is kept when the pressure is limited
    let ta = input.ambient_pressure_pa.max(1e-9) / input.ambient_density_kg_m3.max(1e-12);
    let inlet: Vec<State> = input
        .inlet
        .iter()
        .map(|s| State {
            rho: s.rho / rho0,
            u: s.u / u0,
            v: s.v / u0,
            p: s.p / p0,
            y: s.y,
        })
        .collect();
    // region height from the radius of the fully expanded jet
    let m_in = mean(&|s| s.mach(g)).max(1.01);
    let pt = (1.0 + 0.5 * (g - 1.0) * m_in * m_in).powf(g / (g - 1.0));
    let mj = crate::flow::mach_from_pressure_ratio(pt / pa, g).max(1.0);
    let full = (crate::flow::area_mach_ratio(mj, g) / crate::flow::area_mach_ratio(m_in, g)).sqrt();
    let height = (1.0 + 1.8 * full).clamp(3.0, 9.0);

    // Supersonic jets mix more slowly: the core length grows as 4.2 + 1.1·Mj²
    // diameters (Lau, Morris & Fisher 1979; measured for Mj 0.3 to 1.4,
    // extrapolated here to rocket exhausts)
    let u_in = mean(&|s| s.u) / u0;
    let uj = u_in
        * (mj / m_in)
        * ((1.0 + 0.5 * (g - 1.0) * m_in * m_in) / (1.0 + 0.5 * (g - 1.0) * mj * mj)).sqrt();
    let bounds = Bounds {
        g,
        inlet: &inlet,
        ambient: State {
            rho: pa * p0 / ta / rho0,
            u: 0.0,
            v: 0.0,
            p: pa,
            y: 0.0,
        },
        mixing: MIXING_LAYER * uj / (1.0 + 0.26 * mj * mj),
    };
    let mut previous: Option<(Grid, Vec<State>)> = None;
    let mut iterations = 0;
    for level in 1..=3 {
        let gr = Grid::new(input.length, height, (input.resolution * level / 3).max(3));
        let mut start: Vec<State> = Vec::with_capacity(gr.nx * gr.nr);
        for i in 0..gr.nx {
            for &r in &gr.rc {
                start.push(match &previous {
                    None => bounds.inflow(r),
                    Some((old, v)) => {
                        let fx =
                            ((i as f64 + 0.5) * gr.h / old.h - 0.5).clamp(0.0, (old.nx - 1) as f64);
                        let i0 = (fx as usize).min(old.nx - 2);
                        let j0 = old.rc.partition_point(|a| *a <= r).clamp(1, old.nr - 1) - 1;
                        let t = ((r - old.rc[j0]) / (old.rc[j0 + 1] - old.rc[j0])).clamp(0.0, 1.0);
                        let at =
                            |i: usize| State::lerp(v[i * old.nr + j0], v[i * old.nr + j0 + 1], t);
                        State::lerp(at(i0), at(i0 + 1), fx - i0 as f64)
                    }
                });
            }
        }
        let mut fields = Fields::zeros(start.len());
        for (c, s) in start.iter().enumerate() {
            fields.set(c, s);
        }
        let limit = if level == 3 {
            input.max_iterations
        } else {
            2 * input.max_iterations
        };
        let (its, residual) = relax(&gr, &bounds, &mut fields, limit, cancelled)?;
        let w: Vec<State> = (0..start.len()).map(|c| fields.get(c)).collect();
        iterations += its;
        let rm = input.inlet_radius_m;
        let field = JetField {
            gamma: g,
            inlet_radius_m: rm,
            x_m: (0..gr.nx)
                .map(|i| input.inlet_x_m + (i as f64 + 0.5) * gr.h * rm)
                .collect(),
            r_m: gr.rc.iter().map(|r| r * rm).collect(),
            states: w
                .iter()
                .map(|s| State {
                    rho: s.rho * rho0,
                    u: s.u * u0,
                    v: s.v * u0,
                    p: s.p * p0,
                    y: s.y,
                })
                .collect(),
            boundary_m: lip_streamline(&gr, &bounds, &w)
                .into_iter()
                .map(|r| r * rm)
                .collect(),
            iterations,
            residual,
            ambient_pressure_pa: pa * p0,
            vacuum_limit: (input.ambient_pressure_pa < 0.999 * pa * p0).then(|| {
                1.3 * input
                    .inlet
                    .iter()
                    .map(|s| s.p / s.rho.powf(g))
                    .fold(0.0, f64::max)
            }),
        };
        if level == 3 {
            return Some(field);
        }
        progress(field);
        previous = Some((gr, w));
    }
    None
}

/// Radius that carries the inlet's mass flow, at each x.
fn lip_streamline(gr: &Grid, b: &Bounds, w: &[State]) -> Vec<f64> {
    let area = |j: usize| gr.rc[j] * (gr.rf[j + 1] - gr.rf[j]);
    let target: f64 = (0..gr.nr)
        .filter(|&j| gr.rc[j] < 1.0)
        .map(|j| {
            let s = b.inflow(gr.rc[j]);
            s.rho * s.u * area(j)
        })
        .sum();
    (0..gr.nx)
        .map(|i| {
            let mut m = 0.0;
            for j in 0..gr.nr {
                let s = &w[i * gr.nr + j];
                let dm = s.rho * s.u * area(j);
                if dm > 0.0 && m + dm >= target {
                    return gr.rf[j] + (gr.rf[j + 1] - gr.rf[j]) * (target - m) / dm;
                }
                m += dm;
            }
            gr.rf[gr.nr]
        })
        .collect()
}

/// Mach number at the exit of a straight cone fed by a point source: the exact
/// solution used to check [`march_nozzle`]'s method.
pub fn source_flow_mach(m0: f64, s0: f64, s: f64, gamma: f64) -> Result<f64, CoreError> {
    mach_from_area(
        crate::flow::area_mach_ratio(m0, gamma) * (s / s0).powi(2),
        gamma,
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uniform(mach: f64, p: f64, g: f64) -> Vec<State> {
        vec![
            State {
                rho: 1.0,
                u: mach * (g * p).sqrt(),
                v: 0.0,
                p,
                y: 1.0,
            };
            24
        ]
    }

    fn jet(mach: f64, npr: f64, g: f64, length: f64, res: usize, its: usize) -> JetField {
        // npr = total pressure / ambient pressure
        let p = crate::flow::pressure_ratio(mach, g) * npr;
        solve_jet(
            &JetInput {
                gamma: g,
                inlet: uniform(mach, p, g),
                inlet_radius_m: 1.0,
                inlet_x_m: 0.0,
                ambient_pressure_pa: 1.0,
                // same total temperature as the jet (cold-jet experiments)
                ambient_density_kg_m3: 1.0 / (p / crate::flow::temperature_ratio(mach, g)),
                length,
                resolution: res,
                max_iterations: its,
            },
            &|| false,
            &mut |_| (),
        )
        .unwrap()
    }

    /// A straight cone with radial inflow has an exact solution (source flow).
    #[test]
    fn marching_reproduces_exact_source_flow() {
        let (g, half): (f64, f64) = (1.25, 15f64.to_radians());
        let (n, m0, r0, r1) = (40, 1.6, 1.0, 3.0);
        let (s0, x0) = (r0 / half.sin(), r0 / half.tan());
        // start section: a flat plane, so each point has its own source radius
        let state = |x: f64, r: f64| {
            let s = (x * x + r * r).sqrt();
            let m = source_flow_mach(m0, s0, s, g).unwrap_or(1.0);
            let p = crate::flow::pressure_ratio(m, g);
            let rho = crate::flow::temperature_ratio(m, g).powf(1.0 / (g - 1.0));
            let q = m * (g * p / rho).sqrt();
            State {
                rho,
                u: q * x / s,
                v: q * r / s,
                p,
                y: 1.0,
            }
        };
        let x_start = 1.1 * x0;
        let rw = x_start * half.tan();
        let start: Vec<State> = (0..n)
            .map(|j| state(x_start, (j as f64 + 0.5) / n as f64 * rw))
            .collect();
        let x1 = r1 / half.tan();
        let xs: Vec<f64> = (0..=50)
            .map(|k| x_start + (x1 - x_start) * k as f64 / 50.0)
            .collect();
        let rs: Vec<f64> = xs.iter().map(|x| x * half.tan()).collect();
        let f = march(&xs, &rs, &start, g).unwrap();
        let last = f.x_m.len() - 1;
        let mut worst = 0.0_f64;
        for (j, s) in f.section(last).iter().enumerate() {
            let e = state(x1, (j as f64 + 0.5) / n as f64 * r1);
            worst = worst
                .max((s.mach(g) / e.mach(g) - 1.0).abs())
                .max((s.p / e.p - 1.0).abs());
        }
        for (j, s) in f.section(last).iter().enumerate() {
            if j % 6 == 0 || j > n - 4 {
                let e = state(x1, (j as f64 + 0.5) / n as f64 * r1);
                eprintln!(
                    "CONV j {j} M {:.4} p {:.4}",
                    s.mach(g) / e.mach(g),
                    s.p / e.p
                );
            }
        }
        let (m_in, m_out) = (f.integrals(0).0, f.integrals(last).0);
        eprintln!("VALIDATION|Exhaust: 2D nozzle marching|Exact source flow in a 15° cone (Mach 1.6 → {:.2})|worst Mach or pressure error across the exit|{worst:.1e}|1e-2|{}", f.section(last)[0].mach(g), worst < 1e-2);
        eprintln!("VALIDATION|Exhaust: 2D nozzle marching|Mass conservation|mass flow at the exit vs the start|{:.1e}|1e-10|{}", (m_out / m_in - 1.0).abs(), (m_out / m_in - 1.0).abs() < 1e-10);
        assert!(worst < 1e-2, "{worst}");
        assert!((m_out / m_in - 1.0).abs() < 1e-10);
    }

    /// A cone's flow leaves at an angle, which costs thrust: the momentum factor
    /// is (1 + cos α)/2 (Malina 1940).
    #[test]
    fn cone_divergence_loss() {
        use crate::nozzle::{build_contour, ContourInput, NozzleKind};
        let gas = Gas {
            gamma: 1.2,
            molecular_weight_kg_per_kmol: 22.0,
            chamber_temperature_k: 3500.0,
            chamber_pressure_pa: 7e6,
        };
        let (half, eps) = (15.0_f64, 12.0);
        let contour = build_contour(
            &ContourInput {
                throat_radius_m: 0.05,
                expansion_ratio: eps,
                contraction_ratio: 4.0,
                chamber_volume_m3: 0.008,
                convergent_half_angle_deg: 30.0,
                kind: NozzleKind::Conical {
                    half_angle_deg: half,
                },
            },
            300,
        )
        .unwrap();
        let f = march_nozzle(&contour, &gas, 48).unwrap();
        let (mdot, thrust) = f.integrals(f.x_m.len() - 1);
        let m = crate::flow::mach_from_area(eps, gas.gamma, true).unwrap();
        let e = isentropic(&gas, m);
        let pressure = e.p * std::f64::consts::PI * f.r_wall_m[f.x_m.len() - 1].powi(2);
        let factor = (thrust - pressure) / (mdot * e.u);
        let expect = 0.5 * (1.0 + half.to_radians().cos());
        let dev = (factor - expect).abs();
        eprintln!("VALIDATION|Exhaust: 2D nozzle marching|Divergence loss of a 15° cone, (1 + cos α)/2|{factor:.4} vs {expect:.4}|{dev:.4}|0.005|{}", dev < 0.005);
        assert!(dev < 0.005, "{factor} vs {expect}");
    }

    /// Exit pressure = ambient pressure: nothing should happen in the core.
    #[test]
    fn matched_jet_stays_uniform() {
        let g = 1.3;
        let f = jet(
            2.5,
            1.0 / crate::flow::pressure_ratio(2.5, g),
            g,
            6.0,
            12,
            1500,
        );
        let worst = f
            .axis_mach()
            .iter()
            .map(|m| (m / 2.5 - 1.0).abs())
            .fold(0.0, f64::max);
        eprintln!("VALIDATION|Exhaust: free jet|Perfectly expanded Mach 2.5 jet (uniform core, apart from weak waves from the mixing layer)|worst Mach change on the axis over 6 radii|{worst:.1e}|2e-2|{}", worst < 2e-2);
        assert!(worst < 2e-2, "{worst}");
    }

    /// Turbulent mixing eats into the core of a jet; it survives for about
    /// 4.2 + 1.1·Mj² diameters (Lau, Morris & Fisher 1979, unheated jets).
    #[test]
    fn potential_core_length() {
        let (g, mj) = (1.4, 1.37);
        let f = jet(
            mj,
            1.0 / crate::flow::pressure_ratio(mj, g),
            g,
            26.0,
            9,
            2000,
        );
        let u0 = f.at(0, 0).u;
        let k = (0..f.x_m.len()).find(|&i| f.at(i, 0).u < 0.98 * u0);
        let x = k.map_or(f64::INFINITY, |k| f.x_m[k] / 2.0);
        let expect = 4.2 + 1.1 * mj * mj;
        let dev = (x / expect - 1.0).abs();
        eprintln!("VALIDATION|Exhaust: free jet|Core length (4.2 + 1.1·Mj²)·D of an unheated turbulent jet (Lau, Morris & Fisher)|Mj 1.37: {x:.1} vs {expect:.1} D|{dev:.2}|0.25|{}", dev < 0.25);
        assert!(dev < 0.25, "{x} vs {expect}");
    }

    /// Mach disk of a strongly under-expanded sonic jet:
    /// x/D = 0.67·√(p0/pa) (Ashkenas & Sherman 1966; Crist et al. 1966).
    #[test]
    fn mach_disk_position() {
        for npr in [20.0, 40.0] {
            let f = jet(1.001, npr, 1.4, 16.0, 12, 2000);
            let m = f.axis_mach();
            // the disk: steepest Mach drop on the axis
            let k = (1..m.len())
                .max_by(|&a, &b| (m[a - 1] - m[a]).total_cmp(&(m[b - 1] - m[b])))
                .unwrap();
            let x = 0.5 * (f.x_m[k] + f.x_m[k - 1]) / 2.0;
            let expect = 0.67 * f64::sqrt(npr);
            let dev = (x / expect - 1.0).abs();
            eprintln!("VALIDATION|Exhaust: free jet|Mach disk at x/D = 0.67·√(p0/pa) (Ashkenas & Sherman)|p0/pa = {npr}: x/D = {x:.2} vs {expect:.2}; peak Mach {:.1}|{dev:.3}|0.10|{}", m[k.saturating_sub(3)..=k].iter().cloned().fold(0.0, f64::max), dev < 0.10);
            assert!(dev < 0.10, "npr {npr}: {x} vs {expect}");
        }
    }

    /// First shock cell of a mildly under-expanded jet against the
    /// Prandtl–Pack vortex-sheet solution L = 1.306·√(Mj² − 1)·Dj.
    #[test]
    fn shock_cell_length() {
        let (g, me) = (1.4, 2.0);
        let ratio = 1.2; // pe/pa
        let f = jet(
            me,
            ratio / crate::flow::pressure_ratio(me, g),
            g,
            14.0,
            12,
            1600,
        );
        let mj =
            crate::flow::mach_from_pressure_ratio(ratio / crate::flow::pressure_ratio(me, g), g);
        let dj = 2.0
            * (crate::flow::area_mach_ratio(mj, g) / crate::flow::area_mach_ratio(me, g)).sqrt();
        let expect = 1.306 * (mj * mj - 1.0).sqrt() * dj;
        // axis pressure: distance between the first two minima
        let p: Vec<f64> = (0..f.x_m.len()).map(|i| f.at(i, 0).p).collect();
        let mins: Vec<f64> = (3..p.len() - 3)
            .filter(|&i| f.x_m[i] > 1.0 && (i - 3..=i + 3).all(|k| p[i] <= p[k]))
            .map(|i| f.x_m[i])
            .collect();
        assert!(mins.len() >= 2, "minima at {mins:?}");
        let len = mins[1] - mins[0];
        let dev = (len / expect - 1.0).abs();
        eprintln!("VALIDATION|Exhaust: free jet|Shock-cell length 1.306·√(Mj²−1)·Dj (Prandtl–Pack, weak cells)|pe/pa = {ratio}, Mj = {mj:.2}: {len:.2} vs {expect:.2} radii|{dev:.3}|0.12|{}", dev < 0.12);
        assert!(dev < 0.12, "{len} vs {expect}");
    }

    /// Just behind the lip, an under-expanded jet turns outward by the
    /// Prandtl–Meyer angle ν(Mj) − ν(Me).
    #[test]
    fn lip_expansion_angle() {
        let (g, me, ratio) = (1.4, 2.0, 3.0);
        let pt = 1.0 / crate::flow::pressure_ratio(me, g);
        let f = jet(me, ratio * pt, g, 3.0, 32, 900);
        let mj = crate::flow::mach_from_pressure_ratio(ratio * pt, g);
        let expect =
            (crate::flow::prandtl_meyer(mj, g) - crate::flow::prandtl_meyer(me, g)).to_degrees();
        let at = |x: f64| crate::jet::tests::interp(&f.x_m, &f.boundary_m, x);
        let angle = ((at(0.45) - at(0.15)) / 0.3).atan().to_degrees();
        let dev = (angle - expect).abs();
        eprintln!("VALIDATION|Exhaust: free jet|Lip turning angle ν(Mj) − ν(Me) (Prandtl–Meyer)|Me 2, pe/pa 3: {angle:.1}° vs {expect:.1}°|{dev:.1}|2.5 deg|{}", dev < 2.5);
        assert!(dev < 2.5, "{angle} vs {expect}");
    }

    fn interp(x: &[f64], y: &[f64], q: f64) -> f64 {
        let i = x.partition_point(|v| *v <= q).clamp(1, x.len() - 1) - 1;
        y[i] + (y[i + 1] - y[i]) * (q - x[i]) / (x[i + 1] - x[i])
    }

    #[test]
    fn cancelling_stops_the_solver() {
        let mut i = JetInput {
            gamma: 1.4,
            inlet: uniform(2.0, 1.0, 1.4),
            inlet_radius_m: 1.0,
            inlet_x_m: 0.0,
            ambient_pressure_pa: 0.0,
            ambient_density_kg_m3: 0.0,
            length: 4.0,
            resolution: 8,
            max_iterations: 50,
        };
        assert!(solve_jet(&i, &|| true, &mut |_| ()).is_none());
        // vacuum runs at the capped pressure ratio and stays finite
        i.ambient_density_kg_m3 = 1e-9;
        let f = solve_jet(&i, &|| false, &mut |_| ()).unwrap();
        assert!(f.states.iter().all(|s| s.p.is_finite() && s.p > 0.0));
    }
}
