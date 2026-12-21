//! NASA CEA (v3.3.4) through its C API, loaded at run time (ADR-003).
//!
//! The library is not linked: `cea_bindc.dll` / `libcea_bindc.so` /
//! `libcea_bindc.dylib` and `thermo.lib` are looked up at run time, so builds
//! and CI never need NASA's files. When they are missing, callers fall back
//! to [`crate::TableThermo`].
//!
//! This is the only module in the workspace that uses `unsafe`: every call
//! into the C API is here, behind a safe API. CEA's global state is not
//! thread-safe, so every call holds one process-wide mutex.

#![allow(unsafe_code)]

use libloading::Library;
use rise_core::simulation::{ThermoPoint, ThermoProvider};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// CEA version the pinned files come from. Other versions may change the C API.
pub const CEA_VERSION: &str = "3.3.4";

/// Shown when CEA reports an infinite exit Mach number: the equilibrium speed
/// of sound goes to zero where ice and liquid water coexist (exit T ≈ 273 K).
pub const PHASE_CHANGE_NOTE: &str = "NASA CEA reports an undefined exit Mach number here \
(ice and liquid water coexist at the nozzle exit, about 273 K). The exit pressure is taken \
directly from CEA instead.";

#[cfg(windows)]
const LIB_NAME: &str = "cea_bindc.dll";
#[cfg(target_os = "macos")]
const LIB_NAME: &str = "libcea_bindc.dylib";
#[cfg(all(unix, not(target_os = "macos")))]
const LIB_NAME: &str = "libcea_bindc.so";

type Ptr = *mut c_void;
type Err = c_int;

// C API constants (cea_enum.h, v3.3.4).
const LOG_NONE: c_int = 0;
const ENTHALPY: c_int = 6;
const R_TEMPERATURE: c_int = 0;
const R_PRESSURE: c_int = 1;
const R_MW: c_int = 5;
const R_GAMMA_S: c_int = 10;
const R_FROZEN_CP: c_int = 11;
const R_FROZEN_CV: c_int = 12;
const R_MACH: c_int = 15;
const R_C_STAR: c_int = 18;
const R_CF: c_int = 19;
const R_ISP_VACUUM: c_int = 21;
const R_SONIC_VELOCITY: c_int = 16;
/// R used by NASA's own samples to pass chamber enthalpy as h/R.
const R_CEA: f64 = 8314.51;
const G0: f64 = 9.80665;

/// A propellant exactly as RocketCEA defines it (its `fuelCards`/`oxCards`), so
/// that a name means the same chemistry in RISE 1.x and 2.x. RocketCEA's RP1,
/// for example, is CH1.9423 with its own heat of formation, not CEA's RP-1.
struct Species {
    rise: &'static str,
    elements: &'static [(&'static str, f64)],
    /// Heat of formation, cal/mole.
    enthalpy_cal_mol: f64,
    temperature_k: f64,
}

const SPECIES: &[Species] = &[
    Species {
        rise: "LOX",
        elements: &[("O", 2.0)],
        enthalpy_cal_mol: -3102.0,
        temperature_k: 90.18,
    },
    Species {
        rise: "LH2",
        elements: &[("H", 2.0)],
        enthalpy_cal_mol: -2154.0,
        temperature_k: 20.27,
    },
    Species {
        rise: "RP1",
        elements: &[("C", 1.0), ("H", 1.9423)],
        enthalpy_cal_mol: -5430.0,
        temperature_k: 298.15,
    },
    Species {
        rise: "CH4",
        elements: &[("C", 1.0), ("H", 4.0)],
        enthalpy_cal_mol: -21390.0,
        temperature_k: 111.66,
    },
    Species {
        rise: "N2O4",
        elements: &[("N", 2.0), ("O", 4.0)],
        enthalpy_cal_mol: -4676.0,
        temperature_k: 298.15,
    },
    Species {
        rise: "MMH",
        elements: &[("C", 1.0), ("H", 6.0), ("N", 2.0)],
        enthalpy_cal_mol: 12900.0,
        temperature_k: 298.15,
    },
    Species {
        rise: "N2O",
        elements: &[("N", 2.0), ("O", 1.0)],
        enthalpy_cal_mol: 19467.0,
        temperature_k: 298.15,
    },
    Species {
        rise: "Ethanol",
        elements: &[("C", 2.0), ("H", 6.0), ("O", 1.0)],
        enthalpy_cal_mol: -66370.0,
        temperature_k: 298.15,
    },
];

fn species(name: &str) -> Option<&'static Species> {
    SPECIES.iter().find(|s| s.rise.eq_ignore_ascii_case(name))
}

/// `cea_reactant_input` from cea.h.
#[repr(C)]
struct ReactantInput {
    name: *const c_char,
    num_elements: c_int,
    elements: *const *const c_char,
    coefficients: *const f64,
    has_molecular_weight: bool,
    molecular_weight: f64,
    has_enthalpy: bool,
    enthalpy: f64,
    enthalpy_units: *const c_char,
    has_temperature: bool,
    temperature: f64,
    temperature_units: *const c_char,
}

/// Gas state at one nozzle station.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Station {
    /// Static temperature, K.
    pub temperature_k: f64,
    /// Static pressure, Pa.
    pub pressure_pa: f64,
    /// Molecular weight, kg/kmol.
    pub molecular_weight_kg_per_kmol: f64,
    /// Isentropic exponent γs (CEA's "GAMMAs").
    pub gamma: f64,
    /// Frozen ratio of specific heats cp/cv.
    pub gamma_frozen: f64,
    /// Mach number (infinite where CEA's equilibrium sound speed is zero).
    pub mach: f64,
    /// Speed of sound, m/s.
    pub sonic_velocity_m_s: f64,
}

/// A full CEA rocket solution: chamber, throat and exit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rocket {
    /// Chamber (injector face, infinite-area combustor).
    pub chamber: Station,
    /// Throat.
    pub throat: Station,
    /// Nozzle exit at the requested area ratio.
    pub exit: Station,
    /// Characteristic velocity, m/s.
    pub c_star_m_s: f64,
    /// Vacuum thrust coefficient at the exit.
    pub cf_vac: f64,
    /// Vacuum specific impulse at the exit, s.
    pub isp_vac_s: f64,
}

#[allow(clippy::type_complexity)]
struct Api {
    _lib: Library,
    mix_create: unsafe extern "C" fn(*mut Ptr, c_int, *const ReactantInput) -> Err,
    prod_create: unsafe extern "C" fn(
        *mut Ptr,
        c_int,
        *const ReactantInput,
        c_int,
        *const *const c_char,
    ) -> Err,
    solver_create: unsafe extern "C" fn(*mut Ptr, Ptr, Ptr) -> Err,
    soln_create: unsafe extern "C" fn(*mut Ptr, Ptr) -> Err,
    of_to_w: unsafe extern "C" fn(Ptr, c_int, *const f64, *const f64, f64, *mut f64) -> Err,
    calc_h: unsafe extern "C" fn(Ptr, c_int, c_int, *const f64, c_int, *const f64, *mut f64) -> Err,
    solve: unsafe extern "C" fn(
        Ptr,
        Ptr,
        *const f64,
        f64,
        *const f64,
        c_int,
        *const f64,
        c_int,
        *const f64,
        c_int,
        c_int,
        f64,
        bool,
        f64,
        bool,
    ) -> Err,
    size: unsafe extern "C" fn(Ptr, *mut c_int) -> Err,
    prop: unsafe extern "C" fn(Ptr, c_int, c_int, *mut f64) -> Err,
    converged: unsafe extern "C" fn(Ptr, *mut c_int) -> Err,
}

struct Pair {
    reac: Ptr,
    solver: Ptr,
    soln: Ptr,
    temps: [f64; 2],
}

struct Inner {
    api: Api,
    pairs: HashMap<(String, String), Pair>,
}

// SAFETY: the raw CEA handles are only ever used while holding the mutex in
// `STATE`, so they are never touched by two threads at once.
unsafe impl Send for Inner {}

static STATE: OnceLock<Result<(PathBuf, Mutex<Inner>), String>> = OnceLock::new();

fn check(what: &str, e: Err) -> Result<(), String> {
    if e == 0 {
        Ok(())
    } else {
        Err(format!("NASA CEA: {what} failed (error code {e})"))
    }
}

fn load(dir: &Path) -> Result<Inner, String> {
    let lib_path = dir.join(LIB_NAME);
    let thermo_path = dir.join("thermo.lib");
    if !thermo_path.is_file() {
        return Err(format!("NASA CEA: {} not found", thermo_path.display()));
    }
    // SAFETY: loading NASA's library runs its initialisers; the file is the
    // pinned release (see ADR-003 for its hashes).
    let lib = unsafe { Library::new(&lib_path) }
        .map_err(|e| format!("NASA CEA: cannot load {}: {e}", lib_path.display()))?;
    macro_rules! sym {
        ($name:literal) => {
            // SAFETY: the signature matches cea.h v3.3.4.
            *unsafe { lib.get($name) }
                .map_err(|e| format!("NASA CEA: missing {}: {e}", String::from_utf8_lossy($name)))?
        };
    }
    let set_log: unsafe extern "C" fn(c_int) -> Err = sym!(b"cea_set_log_level");
    let init_thermo: unsafe extern "C" fn(*const c_char) -> Err = sym!(b"cea_init_thermo");
    let api = Api {
        mix_create: sym!(b"cea_mixture_create_from_input_reactants"),
        prod_create: sym!(b"cea_mixture_create_products_from_input_reactants"),
        solver_create: sym!(b"cea_rocket_solver_create_with_reactants"),
        soln_create: sym!(b"cea_rocket_solution_create"),
        of_to_w: sym!(b"cea_mixture_of_ratio_to_weights"),
        calc_h: sym!(b"cea_mixture_calc_property_multitemp"),
        solve: sym!(b"cea_rocket_solver_solve_iac"),
        size: sym!(b"cea_rocket_solution_get_size"),
        prop: sym!(b"cea_rocket_solution_get_property"),
        converged: sym!(b"cea_rocket_solution_get_converged"),
        _lib: lib,
    };
    let path = CString::new(thermo_path.to_string_lossy().as_bytes())
        .map_err(|_| "NASA CEA: path contains a NUL byte".to_owned())?;
    // SAFETY: plain C calls with valid arguments.
    unsafe {
        check("set_log_level", set_log(LOG_NONE))?;
        check("init_thermo", init_thermo(path.as_ptr()))?;
    }
    Ok(Inner {
        api,
        pairs: HashMap::new(),
    })
}

/// Where to look for NASA's files: `$RISE_CEA_DIR`, then `cea/` next to the
/// running executable.
pub fn default_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("RISE_CEA_DIR") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        dirs.push(exe_dir.join("cea"));
    }
    dirs
}

/// Thermochemistry computed by NASA CEA for every request.
#[derive(Debug, Clone, Copy)]
pub struct CeaThermo {
    _private: (),
}

impl CeaThermo {
    /// Load CEA from the first of [`default_dirs`] that holds its files.
    /// `Ok(None)` means no files were found (use the tables).
    pub fn discover() -> Result<Option<Self>, String> {
        for dir in default_dirs() {
            if dir.join(LIB_NAME).is_file() {
                return Self::load(&dir).map(Some);
            }
        }
        Ok(None)
    }

    /// Load CEA from `dir`. CEA can be loaded once per process; later calls
    /// with a different folder are an error.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let state = STATE.get_or_init(|| load(dir).map(|i| (dir.to_path_buf(), Mutex::new(i))));
        match state {
            Ok((loaded, _)) if loaded == dir => Ok(Self { _private: () }),
            Ok((loaded, _)) => Err(format!(
                "NASA CEA is already loaded from {}",
                loaded.display()
            )),
            Err(e) => Err(e.clone()),
        }
    }

    /// The folder CEA was loaded from.
    pub fn dir(&self) -> PathBuf {
        match STATE.get() {
            Some(Ok((d, _))) => d.clone(),
            _ => PathBuf::new(),
        }
    }

    /// Solve one rocket problem (infinite-area combustor), equilibrium or frozen
    /// at the chamber.
    pub fn rocket(
        &self,
        oxidizer: &str,
        fuel: &str,
        mixture_ratio: f64,
        chamber_pressure_pa: f64,
        expansion_ratio: f64,
        frozen: bool,
    ) -> Result<Rocket, String> {
        let Some(Ok((_, m))) = STATE.get() else {
            return Err("NASA CEA is not loaded".into());
        };
        let mut inner = m.lock().map_err(|_| "NASA CEA: lock poisoned".to_owned())?;
        let Inner { api, pairs } = &mut *inner;

        let key = (oxidizer.to_ascii_uppercase(), fuel.to_ascii_uppercase());
        if !pairs.contains_key(&key) {
            let (Some(ox), Some(fu)) = (species(oxidizer), species(fuel)) else {
                let known: Vec<_> = SPECIES.iter().map(|s| s.rise).collect();
                return Err(format!(
                    "NASA CEA: unknown propellant {oxidizer}/{fuel}. Known names: {}",
                    known.join(", ")
                ));
            };
            pairs.insert(key.clone(), new_pair(api, fu, ox)?);
        }
        let pair = &pairs[&key];
        solve(
            api,
            pair,
            mixture_ratio,
            chamber_pressure_pa,
            expansion_ratio,
            frozen,
        )
    }
}

fn new_pair(api: &Api, fuel: &Species, ox: &Species) -> Result<Pair, String> {
    let cs = |t: &str| CString::new(t).unwrap();
    let (cal, kelvin, empty) = (cs("cal/mole"), cs("K"), cs(""));
    let names = [
        cs(&format!("RISE_{}", fuel.rise)),
        cs(&format!("RISE_{}", ox.rise)),
    ];
    let elems: Vec<Vec<CString>> = [fuel, ox]
        .iter()
        .map(|s| s.elements.iter().map(|(e, _)| cs(e)).collect())
        .collect();
    let elem_ptrs: Vec<Vec<*const c_char>> = elems
        .iter()
        .map(|v| v.iter().map(|c| c.as_ptr()).collect())
        .collect();
    let coeffs: Vec<Vec<f64>> = [fuel, ox]
        .iter()
        .map(|s| s.elements.iter().map(|(_, n)| *n).collect())
        .collect();
    let inputs: Vec<ReactantInput> = [fuel, ox]
        .iter()
        .enumerate()
        .map(|(i, s)| ReactantInput {
            name: names[i].as_ptr(),
            num_elements: s.elements.len() as c_int,
            elements: elem_ptrs[i].as_ptr(),
            coefficients: coeffs[i].as_ptr(),
            has_molecular_weight: false,
            molecular_weight: 0.0,
            has_enthalpy: true,
            enthalpy: s.enthalpy_cal_mol,
            enthalpy_units: cal.as_ptr(),
            has_temperature: true,
            temperature: s.temperature_k,
            temperature_units: kelvin.as_ptr(),
        })
        .collect();
    let omit = [empty.as_ptr()];
    let null = std::ptr::null_mut;
    let (mut reac, mut prod, mut solver, mut soln) = (null(), null(), null(), null());
    // SAFETY: every pointer in `inputs` outlives the calls; CEA copies the data.
    unsafe {
        check(
            "reactant mixture",
            (api.mix_create)(&mut reac, 2, inputs.as_ptr()),
        )?;
        check(
            "product mixture",
            (api.prod_create)(&mut prod, 2, inputs.as_ptr(), 0, omit.as_ptr()),
        )?;
        check(
            "solver_create",
            (api.solver_create)(&mut solver, prod, reac),
        )?;
        check("solution_create", (api.soln_create)(&mut soln, solver))?;
    }
    Ok(Pair {
        reac,
        solver,
        soln,
        temps: [fuel.temperature_k, ox.temperature_k],
    })
}

fn solve(
    api: &Api,
    p: &Pair,
    mr: f64,
    pc_pa: f64,
    eps: f64,
    frozen: bool,
) -> Result<Rocket, String> {
    if !(mr > 0.0 && pc_pa > 0.0 && eps >= 1.0) {
        return Err(format!(
            "NASA CEA: invalid point MR {mr}, Pc {pc_pa} Pa, area ratio {eps}"
        ));
    }
    let (fuel_w, ox_w) = ([1.0, 0.0], [0.0, 1.0]);
    let mut w = [0.0; 2];
    let mut hc = 0.0;
    let supar = [eps];
    let mut n: c_int = 0;
    let mut conv: c_int = 0;
    // SAFETY: all buffers have the lengths passed with them.
    unsafe {
        check(
            "of_ratio_to_weights",
            (api.of_to_w)(
                p.reac,
                2,
                ox_w.as_ptr(),
                fuel_w.as_ptr(),
                mr,
                w.as_mut_ptr(),
            ),
        )?;
        check(
            "reactant enthalpy",
            (api.calc_h)(
                p.reac,
                ENTHALPY,
                2,
                w.as_ptr(),
                2,
                p.temps.as_ptr(),
                &mut hc,
            ),
        )?;
        let e = (api.solve)(
            p.solver,
            p.soln,
            w.as_ptr(),
            pc_pa / 1e5,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            supar.as_ptr(),
            1,
            c_int::from(frozen),
            hc / R_CEA,
            true,
            0.0,
            false,
        );
        // 9 = CEA_LAST_VALID_SOLUTION: usable, CEA kept the last good point.
        if e != 0 && e != 9 {
            return Err(format!(
                "NASA CEA did not solve MR {mr}, Pc {:.3} MPa, area ratio {eps} (error code {e})",
                pc_pa / 1e6
            ));
        }
        check("get_size", (api.size)(p.soln, &mut n))?;
        check("get_converged", (api.converged)(p.soln, &mut conv))?;
    }
    if conv == 0 {
        return Err(format!(
            "NASA CEA did not converge at MR {mr}, Pc {:.3} MPa, area ratio {eps}",
            pc_pa / 1e6
        ));
    }
    let n = n as usize;
    if n < 3 {
        return Err(format!("NASA CEA returned {n} stations, expected 3"));
    }
    let get = |t: c_int| -> Result<Vec<f64>, String> {
        let mut v = vec![0.0; n];
        // SAFETY: `v` holds `n` values, as passed.
        check("get_property", unsafe {
            (api.prop)(p.soln, t, n as c_int, v.as_mut_ptr())
        })?;
        Ok(v)
    };
    let (t, pr, mw, g, mach, a) = (
        get(R_TEMPERATURE)?,
        get(R_PRESSURE)?,
        get(R_MW)?,
        get(R_GAMMA_S)?,
        get(R_MACH)?,
        get(R_SONIC_VELOCITY)?,
    );
    let (cstar, cf, isp) = (get(R_C_STAR)?, get(R_CF)?, get(R_ISP_VACUUM)?);
    let (cpf, cvf) = (get(R_FROZEN_CP)?, get(R_FROZEN_CV)?);
    let st = |i: usize| Station {
        temperature_k: t[i],
        pressure_pa: pr[i] * 1e5,
        molecular_weight_kg_per_kmol: mw[i],
        gamma: g[i],
        gamma_frozen: cpf[i] / cvf[i],
        mach: mach[i],
        sonic_velocity_m_s: a[i],
    };
    let e = n - 1;
    Ok(Rocket {
        chamber: st(0),
        throat: st(1),
        exit: st(e),
        c_star_m_s: cstar[e],
        cf_vac: cf[e],
        isp_vac_s: isp[e] / G0,
    })
}

impl ThermoProvider for CeaThermo {
    fn evaluate(
        &self,
        oxidizer: &str,
        fuel: &str,
        mixture_ratio: Option<f64>,
        chamber_pressure_pa: f64,
        expansion_ratio: f64,
    ) -> Result<ThermoPoint, String> {
        let mr = mixture_ratio.unwrap_or(crate::DEFAULT_MIXTURE_RATIO);
        let r = self.rocket(
            oxidizer,
            fuel,
            mr,
            chamber_pressure_pa,
            expansion_ratio,
            false,
        )?;
        let c = r.chamber;
        let (exit_mach, note) = if r.exit.mach.is_finite() {
            (r.exit.mach, None)
        } else {
            // Back out the Mach number that gives CEA's exit pressure through the
            // isentropic relation RISE uses with the chamber gamma.
            let g = c.gamma;
            let ratio = (c.pressure_pa / r.exit.pressure_pa).powf((g - 1.0) / g);
            (
                (2.0 / (g - 1.0) * (ratio - 1.0)).sqrt(),
                Some(PHASE_CHANGE_NOTE),
            )
        };
        Ok(ThermoPoint {
            gamma: c.gamma,
            molecular_weight_kg_per_kmol: c.molecular_weight_kg_per_kmol,
            chamber_temperature_k: c.temperature_k,
            isp_vac_s: r.isp_vac_s,
            exit_mach,
            note,
        })
    }
}
