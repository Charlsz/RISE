//! Spike: call NASA CEA (v3.3.4, C API, prebuilt Windows DLL) from Rust and
//! measure it against the embedded tables (ADR-002).
//!
//! Usage: cea-ffi-spike <dir with cea_bindc.dll + thermo.lib> <mode> [samples.json]
//!   mode = load     load the DLL only
//!          init     load + read thermo.lib
//!          solve    load + init + one LOX/LH2 rocket solve, printed
//!          compare  solve every LOX/LH2 sample point and compare with RocketCEA
//!          bench    1000 solves, timed
//! Run each mode under research/spikes/measure/peak_exit.py for its memory.

use libloading::{Library, Symbol};
use std::ffi::{c_char, c_int, CString};
use std::time::Instant;

type Ptr = *mut std::ffi::c_void;
type Err = c_int;

const CEA_LOG_NONE: c_int = 0;
const CEA_ENTHALPY: c_int = 6;
const ROCKET_TEMPERATURE: c_int = 0;
const ROCKET_M: c_int = 4;
const ROCKET_MW: c_int = 5;
const ROCKET_GAMMA_S: c_int = 10;
const MACH: c_int = 15;
const AE_AT: c_int = 17;
const ISP_VACUUM: c_int = 21;
const R: f64 = 8314.51; // as in NASA's rp1311_example8.c
const G0: f64 = 9.80665;

struct Cea {
    lib: Library,
}

macro_rules! sym {
    ($s:expr, $name:literal, $ty:ty) => {{
        let f: Symbol<$ty> = unsafe { $s.lib.get($name).expect($name.escape_ascii().to_string().as_str()) };
        f
    }};
}

fn check(what: &str, e: Err) {
    assert_eq!(e, 0, "{what} failed with CEA error code {e}");
}

struct Rocket {
    reac: Ptr,
    solver: Ptr,
    soln: Ptr,
}

impl Cea {
    fn load(dir: &str) -> Cea {
        let lib = unsafe { Library::new(format!("{dir}\\cea_bindc.dll")) }.expect("load cea_bindc.dll");
        let c = Cea { lib };
        let set_log = sym!(c, b"cea_set_log_level", unsafe extern "C" fn(c_int) -> Err);
        check("set_log_level", unsafe { set_log(CEA_LOG_NONE) });
        c
    }

    fn init(&self, dir: &str) {
        let f = sym!(self, b"cea_init_thermo", unsafe extern "C" fn(*const c_char) -> Err);
        let path = CString::new(format!("{dir}\\thermo.lib")).unwrap();
        check("init_thermo", unsafe { f(path.as_ptr()) });
    }

    fn rocket(&self, fuel: &str, ox: &str) -> Rocket {
        let names = [CString::new(fuel).unwrap(), CString::new(ox).unwrap()];
        let ptrs = [names[0].as_ptr(), names[1].as_ptr()];
        let empty = CString::new("").unwrap();
        let omit = [empty.as_ptr()];
        let mix_create = sym!(self, b"cea_mixture_create", unsafe extern "C" fn(*mut Ptr, c_int, *const *const c_char) -> Err);
        let prod_create = sym!(self, b"cea_mixture_create_from_reactants",
            unsafe extern "C" fn(*mut Ptr, c_int, *const *const c_char, c_int, *const *const c_char) -> Err);
        let solver_create = sym!(self, b"cea_rocket_solver_create_with_reactants", unsafe extern "C" fn(*mut Ptr, Ptr, Ptr) -> Err);
        let soln_create = sym!(self, b"cea_rocket_solution_create", unsafe extern "C" fn(*mut Ptr, Ptr) -> Err);
        let (mut reac, mut prod, mut solver, mut soln) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        unsafe {
            check("mixture_create", mix_create(&mut reac, 2, ptrs.as_ptr()));
            check("products_create", prod_create(&mut prod, 2, ptrs.as_ptr(), 0, omit.as_ptr()));
            check("solver_create", solver_create(&mut solver, prod, reac));
            check("solution_create", soln_create(&mut soln, solver));
        }
        Rocket { reac, solver, soln }
    }

    /// Returns (chamber gamma_s, chamber M(1/n), chamber MW, Tc K, exit Mach, Isp_vac s, Ae/At at exit)
    fn solve(&self, r: &Rocket, temps: [f64; 2], mr: f64, pc_pa: f64, eps: f64) -> [f64; 7] {
        let of_to_w = sym!(self, b"cea_mixture_of_ratio_to_weights",
            unsafe extern "C" fn(Ptr, c_int, *const f64, *const f64, f64, *mut f64) -> Err);
        let calc_h = sym!(self, b"cea_mixture_calc_property_multitemp",
            unsafe extern "C" fn(Ptr, c_int, c_int, *const f64, c_int, *const f64, *mut f64) -> Err);
        let solve = sym!(self, b"cea_rocket_solver_solve_iac",
            unsafe extern "C" fn(Ptr, Ptr, *const f64, f64, *const f64, c_int, *const f64, c_int, *const f64, c_int, c_int, f64, bool, f64, bool) -> Err);
        let size = sym!(self, b"cea_rocket_solution_get_size", unsafe extern "C" fn(Ptr, *mut c_int) -> Err);
        let prop = sym!(self, b"cea_rocket_solution_get_property", unsafe extern "C" fn(Ptr, c_int, c_int, *mut f64) -> Err);

        let (fuel_w, ox_w) = ([1.0, 0.0], [0.0, 1.0]);
        let mut w = [0.0; 2];
        let mut hc = 0.0;
        let supar = [eps];
        unsafe {
            check("of_to_weights", of_to_w(r.reac, 2, ox_w.as_ptr(), fuel_w.as_ptr(), mr, w.as_mut_ptr()));
            check("calc_h", calc_h(r.reac, CEA_ENTHALPY, 2, w.as_ptr(), 2, temps.as_ptr(), &mut hc));
            hc /= R;
            check("solve_iac", solve(r.solver, r.soln, w.as_ptr(), pc_pa / 1e5,
                std::ptr::null(), 0, std::ptr::null(), 0, supar.as_ptr(), 1, 0, hc, true, 0.0, false));
        }
        let mut n: c_int = 0;
        unsafe { check("get_size", size(r.soln, &mut n)) };
        let n = n as usize;
        let get = |t: c_int| {
            let mut v = vec![0.0; n];
            unsafe { check("get_property", prop(r.soln, t, n as c_int, v.as_mut_ptr())) };
            v
        };
        let (temp, m, mw, gam, mach, isp, ae) = (get(ROCKET_TEMPERATURE), get(ROCKET_M), get(ROCKET_MW),
            get(ROCKET_GAMMA_S), get(MACH), get(ISP_VACUUM), get(AE_AT));
        [gam[0], m[0], mw[0], temp[0], mach[n - 1], isp[n - 1] / G0, ae[n - 1]]
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (dir, mode) = (a[0].as_str(), a[1].as_str());
    let lox_lh2_temps = [20.27, 90.17]; // H2(L), O2(L), as RocketCEA's LH2/LOX

    let t = Instant::now();
    let cea = Cea::load(dir);
    let t_load = t.elapsed();
    if mode == "load" {
        println!("load {:.2} ms", t_load.as_secs_f64() * 1e3);
        return;
    }
    let t = Instant::now();
    cea.init(dir);
    let t_init = t.elapsed();
    if mode == "init" {
        println!("load {:.2} ms, init_thermo {:.2} ms", t_load.as_secs_f64() * 1e3, t_init.as_secs_f64() * 1e3);
        return;
    }
    let t = Instant::now();
    let r = cea.rocket("H2(L)", "O2(L)");
    let t_setup = t.elapsed();
    let t = Instant::now();
    let v = cea.solve(&r, lox_lh2_temps, 4.0, 2e6, 6.0);
    let t_first = t.elapsed();
    match mode {
        "solve" => {
            println!("load {:.2} ms, init_thermo {:.2} ms, setup {:.2} ms, first solve {:.3} ms",
                t_load.as_secs_f64() * 1e3, t_init.as_secs_f64() * 1e3, t_setup.as_secs_f64() * 1e3, t_first.as_secs_f64() * 1e3);
            println!("LOX/LH2 MR 4, Pc 2 MPa, eps 6: gamma_s {:.5}  M(1/n) {:.4}  MW {:.4}  Tc {:.2} K  exit Mach {:.5}  Isp_vac {:.4} s  (Ae/At {:.4})",
                v[0], v[1], v[2], v[3], v[4], v[5], v[6]);
        }
        "bench" => {
            let t = Instant::now();
            let n = 1000;
            let mut acc = 0.0;
            for i in 0..n {
                let mr = 3.0 + (i % 50) as f64 * 0.05;
                acc += cea.solve(&r, lox_lh2_temps, mr, 2e6 + i as f64 * 1e3, 6.0 + (i % 7) as f64)[5];
            }
            println!("{n} solves: {:.4} ms each (checksum {acc:.3})", t.elapsed().as_secs_f64() * 1e3 / n as f64);
        }
        "compare" => {
            let text = std::fs::read_to_string(&a[2]).unwrap();
            let data: serde_json::Value = serde_json::from_str(&text).unwrap();
            let keys = ["gamma", "mw", "tc_k", "exit_mach", "isp_vac_s"];
            let idx = [0usize, 2, 3, 4, 5];
            let mut max = [0.0f64; 5];
            let mut sum = [0.0f64; 5];
            let mut n = 0;
            let mut worst_line = String::new();
            for s in data["samples"].as_array().unwrap() {
                if s["oxidizer"] != "LOX" || s["fuel"] != "LH2" {
                    continue;
                }
                let (mr, pc, eps) = (s["mr"].as_f64().unwrap(), s["pc_pa"].as_f64().unwrap(), s["eps"].as_f64().unwrap());
                let v = cea.solve(&r, lox_lh2_temps, mr, pc, eps);
                for k in 0..5 {
                    let theirs = s[keys[k]].as_f64().unwrap();
                    let e = ((v[idx[k]] - theirs) / theirs).abs() * 100.0;
                    if !e.is_finite() {
                        println!("  non-finite {}: MR {mr:.3} Pc {:.3} MPa eps {eps:.1}: CEA 3.3.4 {} vs RocketCEA {theirs}", keys[k], pc / 1e6, v[idx[k]]);
                        continue;
                    }
                    sum[k] += e;
                    if e > max[k] {
                        max[k] = e;
                        if k == 4 {
                            worst_line = format!("worst Isp: MR {mr:.3} Pc {:.3} MPa eps {eps:.1}: CEA 3.3.4 {:.3} s vs RocketCEA {theirs:.3} s", pc / 1e6, v[5]);
                        }
                    }
                }
                n += 1;
            }
            println!("NASA CEA 3.3.4 (C API) vs RocketCEA 1.2.2 (CEA2), {n} LOX/LH2 points, % difference (mean / max):");
            for k in 0..5 {
                println!("  {:10} {:.4} / {:.4}", keys[k], sum[k] / n as f64, max[k]);
            }
            println!("  {worst_line}");
        }
        _ => panic!("unknown mode {mode}"),
    }
}
