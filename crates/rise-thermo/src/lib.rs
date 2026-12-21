//! Thermochemistry for RISE from pre-computed NASA CEA tables.
//!
//! The tables were generated offline with RocketCEA (the same library RISE 1.x
//! calls at run time) by `tools/thermo_tables/gen_tables.py`, and are embedded
//! in the binary. Lookups are zero-copy: values are read straight from the
//! embedded bytes, so this crate allocates nothing at run time and adds about
//! 1.4 MB to the binary.
//!
//! Interpolation is tensor-product cubic (Catmull-Rom) in
//! (ln Pc, MR, ln ε). The measured error against direct CEA calls is
//! documented in docs/simulator/research-log.md and enforced by
//! `tests/accuracy.rs`.
//!
//! The tables work without any NASA files. The `cea` module calls NASA CEA
//! itself when its files are present; both implement
//! [`rise_core::simulation::ThermoProvider`] (ADR-002 and ADR-003).

#![deny(missing_docs)]

#[cfg(feature = "cea")]
pub mod cea;

use rise_core::simulation::{ThermoPoint, ThermoProvider};

struct Embedded {
    oxidizer: &'static str,
    fuel: &'static str,
    bytes: &'static [u8],
}

const TABLES: &[Embedded] = &[
    Embedded {
        oxidizer: "LOX",
        fuel: "LH2",
        bytes: include_bytes!("../data/lox_lh2.bin"),
    },
    Embedded {
        oxidizer: "LOX",
        fuel: "RP1",
        bytes: include_bytes!("../data/lox_rp1.bin"),
    },
    Embedded {
        oxidizer: "LOX",
        fuel: "CH4",
        bytes: include_bytes!("../data/lox_ch4.bin"),
    },
    Embedded {
        oxidizer: "N2O4",
        fuel: "MMH",
        bytes: include_bytes!("../data/n2o4_mmh.bin"),
    },
    Embedded {
        oxidizer: "N2O",
        fuel: "Ethanol",
        bytes: include_bytes!("../data/n2o_ethanol.bin"),
    },
];

/// RocketCEA's mixture ratio when none is given.
pub const DEFAULT_MIXTURE_RATIO: f64 = 1.0;

/// How to interpolate between table points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    /// Trilinear. Cheaper, less accurate; kept for comparison.
    Linear,
    /// Tensor-product Catmull-Rom cubic. The default.
    Cubic,
}

/// A view over one embedded table (header parsed, data left in place).
#[derive(Clone, Copy)]
struct Table {
    n_pc: usize,
    n_mr: usize,
    n_eps: usize,
    pc_off: usize,
    mr_off: usize,
    eps_off: usize,
    gamma_off: usize,
    mw_off: usize,
    tc_off: usize,
    isp_off: usize,
    mach_off: usize,
    bytes: &'static [u8],
}

fn u16_at(b: &[u8], o: usize) -> usize {
    u16::from_le_bytes([b[o], b[o + 1]]) as usize
}
fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize
}
fn f64_at(b: &[u8], o: usize) -> f64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[o..o + 8]);
    f64::from_le_bytes(a)
}
fn f32_at(b: &[u8], o: usize) -> f64 {
    f64::from(f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]))
}

impl Table {
    fn parse(bytes: &'static [u8]) -> Table {
        assert_eq!(&bytes[0..4], b"RTHM", "bad thermo table magic");
        assert_eq!(u32_at(bytes, 4), 1, "unsupported thermo table version");
        let mut o = 8;
        o += 2 + u16_at(bytes, o); // oxidizer name
        o += 2 + u16_at(bytes, o); // fuel name
        let (n_pc, n_mr, n_eps) = (u32_at(bytes, o), u32_at(bytes, o + 4), u32_at(bytes, o + 8));
        o += 12;
        let pc_off = o;
        let mr_off = pc_off + 8 * n_pc;
        let eps_off = mr_off + 8 * n_mr;
        let chamber = 4 * n_pc * n_mr;
        let nozzle = chamber * n_eps;
        let gamma_off = eps_off + 8 * n_eps;
        let mw_off = gamma_off + chamber;
        let tc_off = mw_off + chamber;
        let isp_off = tc_off + chamber;
        let mach_off = isp_off + nozzle;
        assert_eq!(mach_off + nozzle, bytes.len(), "thermo table size mismatch");
        Table {
            n_pc,
            n_mr,
            n_eps,
            pc_off,
            mr_off,
            eps_off,
            gamma_off,
            mw_off,
            tc_off,
            isp_off,
            mach_off,
            bytes,
        }
    }

    fn pc(&self, i: usize) -> f64 {
        f64_at(self.bytes, self.pc_off + 8 * i)
    }
    fn mr(&self, i: usize) -> f64 {
        f64_at(self.bytes, self.mr_off + 8 * i)
    }
    fn eps(&self, i: usize) -> f64 {
        f64_at(self.bytes, self.eps_off + 8 * i)
    }
    fn chamber(&self, off: usize, ip: usize, im: usize) -> f64 {
        f32_at(self.bytes, off + 4 * (ip * self.n_mr + im))
    }
    fn nozzle(&self, off: usize, ip: usize, im: usize, ie: usize) -> f64 {
        f32_at(
            self.bytes,
            off + 4 * ((ip * self.n_mr + im) * self.n_eps + ie),
        )
    }
}

/// Note attached to points where the exit-Mach table crosses a condensation step.
pub const CONDENSATION_NOTE: &str = "The exhaust starts to condense (e.g. water) near this \
expansion ratio. CEA's equilibrium exit Mach jumps there, so the table's exit Mach, and the \
exit pressure RISE derives from it, can be off by several percent. Set exit_pressure_pa \
manually if this case matters.";

/// A jump between consecutive exit-Mach nodes this many times larger than
/// the *smaller* of the two neighbouring jumps counts as a step or spike.
/// Using the smaller neighbour catches both shapes CEA produces:
/// - a step where water starts to condense (exit T near 300 K), after which
///   Mach stays on a higher branch;
/// - a one-node spike where ice and liquid coexist (exit T = 273.15 K),
///   where both cells next to the node jump, in opposite directions.
///
/// Mach must also never fall as the expansion ratio grows.
/// Calibrated on the 2000 CEA samples; see research-log.md.
const STEP_RATIO: f64 = 2.0;

impl Table {
    /// Does the exit-Mach row (ip, im) have a step or spike in any eps cell
    /// from `first` to `last` (inclusive)?
    fn mach_step(&self, ip: usize, im: usize, first: isize, last: isize) -> bool {
        let n = self.n_eps as isize;
        let d = |c: isize| -> Option<f64> {
            (c >= 0 && c + 1 < n).then(|| {
                self.nozzle(self.mach_off, ip, im, (c + 1) as usize)
                    - self.nozzle(self.mach_off, ip, im, c as usize)
            })
        };
        (first..=last).any(|c| {
            let Some(dc) = d(c) else { return false };
            if dc < 0.0 {
                return true;
            }
            let reference = [d(c - 1), d(c + 1)]
                .iter()
                .flatten()
                .map(|v| v.abs())
                .fold(f64::INFINITY, f64::min);
            reference.is_finite() && dc > STEP_RATIO * reference
        })
    }
}

/// Position of `x` on a uniform axis: (cell index, fraction in [0, 1]).
fn locate(x: f64, first: f64, last: f64, n: usize) -> (usize, f64) {
    let u = (x - first) / (last - first) * (n - 1) as f64;
    let i = (u.floor() as usize).min(n - 2);
    (i, u - i as f64)
}

/// Interpolation weights for the 4 nodes i-1, i, i+1, i+2 around cell i.
/// At the edges the missing node is replaced by linear extrapolation,
/// which keeps the scheme exact for linear data.
fn weights(kind: Interpolation, i: usize, t: f64, n: usize) -> [(isize, f64); 4] {
    let i = i as isize;
    match kind {
        Interpolation::Linear => [(i, 1.0 - t), (i + 1, t), (i, 0.0), (i, 0.0)],
        Interpolation::Cubic => {
            let (t2, t3) = (t * t, t * t * t);
            let w = [
                -0.5 * t3 + t2 - 0.5 * t,
                1.5 * t3 - 2.5 * t2 + 1.0,
                -1.5 * t3 + 2.0 * t2 + 0.5 * t,
                0.5 * t3 - 0.5 * t2,
            ];
            let mut out = [(i - 1, w[0]), (i, w[1]), (i + 1, w[2]), (i + 2, w[3])];
            // p[-1] = 2 p0 - p1 ; p[n] = 2 p[n-1] - p[n-2]
            if i == 0 {
                out = [
                    (0, w[1] + 2.0 * w[0]),
                    (1, w[2] - w[0]),
                    (2, w[3]),
                    (0, 0.0),
                ];
            } else if i + 2 >= n as isize {
                out = [
                    (i - 1, w[0]),
                    (i, w[1] - w[3]),
                    (i + 1, w[2] + 2.0 * w[3]),
                    (i, 0.0),
                ];
            }
            out
        }
    }
}

/// Thermochemistry from the embedded CEA tables.
#[derive(Debug, Clone, Copy)]
pub struct TableThermo {
    interpolation: Interpolation,
}

impl Default for TableThermo {
    fn default() -> Self {
        Self {
            interpolation: Interpolation::Cubic,
        }
    }
}

/// The ranges one table covers, for error messages and documentation.
#[derive(Debug, Clone, PartialEq)]
pub struct Coverage {
    /// Oxidizer name, as RocketCEA spells it.
    pub oxidizer: &'static str,
    /// Fuel name, as RocketCEA spells it.
    pub fuel: &'static str,
    /// Chamber pressure range, Pa.
    pub pc_pa: (f64, f64),
    /// Mixture ratio range.
    pub mixture_ratio: (f64, f64),
    /// Expansion ratio range.
    pub expansion_ratio: (f64, f64),
}

/// Every propellant pair with an embedded table.
pub fn coverage() -> Vec<Coverage> {
    TABLES
        .iter()
        .map(|e| {
            let t = Table::parse(e.bytes);
            Coverage {
                oxidizer: e.oxidizer,
                fuel: e.fuel,
                pc_pa: (t.pc(0), t.pc(t.n_pc - 1)),
                mixture_ratio: (t.mr(0), t.mr(t.n_mr - 1)),
                expansion_ratio: (t.eps(0), t.eps(t.n_eps - 1)),
            }
        })
        .collect()
}

impl TableThermo {
    /// A provider with the given interpolation scheme.
    pub fn new(interpolation: Interpolation) -> Self {
        Self { interpolation }
    }

    fn find(oxidizer: &str, fuel: &str) -> Option<(&'static Embedded, Table)> {
        TABLES
            .iter()
            .find(|e| {
                e.oxidizer.eq_ignore_ascii_case(oxidizer) && e.fuel.eq_ignore_ascii_case(fuel)
            })
            .map(|e| (e, Table::parse(e.bytes)))
    }

    /// Interpolate one operating point.
    pub fn lookup(
        &self,
        oxidizer: &str,
        fuel: &str,
        mixture_ratio: Option<f64>,
        chamber_pressure_pa: f64,
        expansion_ratio: f64,
    ) -> Result<ThermoPoint, String> {
        let Some((e, t)) = Self::find(oxidizer, fuel) else {
            let pairs: Vec<String> = TABLES
                .iter()
                .map(|e| format!("{}/{}", e.oxidizer, e.fuel))
                .collect();
            return Err(format!(
                "No thermochemistry table for {oxidizer}/{fuel}. Available: {}. \
                 Or set gamma, molecular_weight_kg_per_kmol, chamber_temperature_k, \
                 exit_velocity_m_s and exit_pressure_pa manually.",
                pairs.join(", ")
            ));
        };
        let mr = mixture_ratio.unwrap_or(DEFAULT_MIXTURE_RATIO);
        let (pc0, pc1) = (t.pc(0), t.pc(t.n_pc - 1));
        let (mr0, mr1) = (t.mr(0), t.mr(t.n_mr - 1));
        let (ep0, ep1) = (t.eps(0), t.eps(t.n_eps - 1));
        let inside = |x: f64, lo: f64, hi: f64| x >= lo * (1.0 - 1e-12) && x <= hi * (1.0 + 1e-12);
        if !(inside(chamber_pressure_pa, pc0, pc1)
            && inside(mr, mr0, mr1)
            && inside(expansion_ratio, ep0, ep1))
        {
            return Err(format!(
                "{}/{} table covers chamber pressure {:.3}-{:.1} MPa, mixture ratio {mr0}-{mr1}, \
                 expansion ratio {ep0}-{ep1:.0}; got {:.4} MPa, MR {mr}, expansion ratio {expansion_ratio}. \
                 Set gamma, molecular_weight_kg_per_kmol, chamber_temperature_k, \
                 exit_velocity_m_s and exit_pressure_pa manually for this case.",
                e.oxidizer,
                e.fuel,
                pc0 / 1e6,
                pc1 / 1e6,
                chamber_pressure_pa / 1e6
            ));
        }

        let (ip, tp) = locate(chamber_pressure_pa.ln(), pc0.ln(), pc1.ln(), t.n_pc);
        let (im, tm) = locate(mr, mr0, mr1, t.n_mr);
        let (ie, te) = locate(expansion_ratio.ln(), ep0.ln(), ep1.ln(), t.n_eps);
        let wp = weights(self.interpolation, ip, tp.clamp(0.0, 1.0), t.n_pc);
        let wm = weights(self.interpolation, im, tm.clamp(0.0, 1.0), t.n_mr);
        let we = weights(self.interpolation, ie, te.clamp(0.0, 1.0), t.n_eps);

        let (mut gamma, mut mw, mut tc, mut isp, mut mach) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for &(p, a) in &wp {
            if a == 0.0 {
                continue;
            }
            for &(m, b) in &wm {
                if b == 0.0 {
                    continue;
                }
                let (p, m) = (p as usize, m as usize);
                let ab = a * b;
                gamma += ab * t.chamber(t.gamma_off, p, m);
                mw += ab * t.chamber(t.mw_off, p, m);
                tc += ab * t.chamber(t.tc_off, p, m);
                for &(x, c) in &we {
                    if c == 0.0 {
                        continue;
                    }
                    let abc = ab * c;
                    isp += abc * t.nozzle(t.isp_off, p, m, x as usize);
                    mach += abc * t.nozzle(t.mach_off, p, m, x as usize);
                }
            }
        }
        // Condensation steps in any exit-Mach row the stencil touches.
        let ie = ie as isize;
        let mut note = None;
        'rows: for &(p, a) in &wp {
            for &(m, b) in &wm {
                if a != 0.0 && b != 0.0 && t.mach_step(p as usize, m as usize, ie - 1, ie + 1) {
                    note = Some(CONDENSATION_NOTE);
                    break 'rows;
                }
            }
        }

        if !(gamma.is_finite()
            && mw.is_finite()
            && tc.is_finite()
            && isp.is_finite()
            && mach.is_finite())
        {
            return Err(format!(
                "CEA table has no data near this point for {}/{}",
                e.oxidizer, e.fuel
            ));
        }
        Ok(ThermoPoint {
            gamma,
            molecular_weight_kg_per_kmol: mw,
            chamber_temperature_k: tc,
            isp_vac_s: isp,
            exit_mach: mach,
            note,
        })
    }
}

impl ThermoProvider for TableThermo {
    fn evaluate(
        &self,
        oxidizer: &str,
        fuel: &str,
        mixture_ratio: Option<f64>,
        chamber_pressure_pa: f64,
        expansion_ratio: f64,
    ) -> Result<ThermoPoint, String> {
        self.lookup(
            oxidizer,
            fuel,
            mixture_ratio,
            chamber_pressure_pa,
            expansion_ratio,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_tables_parse() {
        let c = coverage();
        assert_eq!(c.len(), 5);
        for t in &c {
            assert!(
                t.mixture_ratio.0 <= DEFAULT_MIXTURE_RATIO,
                "{t:?} must cover MR=1.0"
            );
        }
    }

    #[test]
    fn cubic_weights_reproduce_linear_data() {
        for (i, n) in [(0usize, 10usize), (4, 10), (8, 10)] {
            for t in [0.0, 0.3, 0.9] {
                let s: f64 = weights(Interpolation::Cubic, i, t, n)
                    .iter()
                    .map(|&(k, w)| w * k as f64)
                    .sum();
                assert!((s - (i as f64 + t)).abs() < 1e-12, "i={i} t={t} s={s}");
            }
        }
    }

    #[test]
    fn unknown_pair_and_out_of_range_are_errors() {
        let th = TableThermo::default();
        assert!(th
            .lookup("LF2", "LH2", Some(6.0), 2e6, 10.0)
            .unwrap_err()
            .contains("Available"));
        assert!(th
            .lookup("LOX", "LH2", Some(4.0), 50e6, 10.0)
            .unwrap_err()
            .contains("table covers"));
        assert!(
            th.lookup("lox", "lh2", Some(4.0), 2e6, 10.0).is_ok(),
            "names are case-insensitive"
        );
    }
}
