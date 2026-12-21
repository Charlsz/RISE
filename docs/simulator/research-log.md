# Research Log

A dated record of what was measured, searched and decided. New entries go at
the bottom. A decision that changes a budget or an ADR must have an entry
here.

---

## 2026-12-20 — Plan kickoff

### 1. Reference hardware

Read with PowerShell (`Win32_Processor`, `Win32_ComputerSystem`,
`Win32_VideoController`, `Win32_PhysicalMemory`, `Get-PhysicalDisk`):
i5-1135G7 4C/8T, 8 GB (8 × 1 GB LPDDR4x at 4267 MT/s), **0.8 GB free**,
Intel Iris Xe (shared memory), 512 GB NVMe SSD, Windows 11 build 26300.
Python 3.11.9 and Rust 1.100 (MSVC) were already installed.

**Conclusion:** RAM is the binding constraint, and the GPU shares it. Details
in [01-baseline.md](01-baseline.md).

### 2. Measuring RISE 1.0

- Installed RISE 1.0 into a scratch venv (`pip install .`). Venv size: 360 MB.
- **First attempt was wrong:** polling `PeakWorkingSet64` on the venv's
  `python.exe` gave 4 MB. On Windows, a venv's `python.exe` is a launcher
  that starts the real interpreter as a child process, so this measured the
  launcher.
- **Second attempt was wrong:** reading `GetProcessMemoryInfo` through
  `ctypes` from inside the process returned 0. The handle and argument types
  weren't declared, so the call failed silently.
- **Third attempt (used):** `tree.py` starts the command and adds up the RSS
  of the whole process tree every 10 ms with `psutil`. This also catches
  child processes such as kaleido's Chromium.
- Results: `--no-plots` 1.5–1.7 s / 55 MB. With plots: 13.8 s / 750 MB /
  13 processes. `python -X importtime` puts about 1.4 s in imports.

**Conclusion:** the physics is cheap. The Python runtime, its libraries and
the browser-based plot export are what's expensive.

### 3. Searches

| Question | Finding | Source |
|---|---|---|
| Can we use CEA without Python? | Yes. NASA published a modernized open-source CEA with a C API (`cea.h`, Fortran `bind(c)`), prebuilt `.dll`/`.so` files, and a `pip install cea` package. | github.com/nasa/cea, nasa.github.io/cea |
| Are Tauri or Electron light enough? | On Windows, Tauri uses WebView2 (Chromium): a measured 142 MB vs Electron's 149 MB. | betterstack.com comparison |
| How much does egui use? | No solid public benchmark. Reports of 100+ MB for wgpu-based UIs. The docs say glow makes smaller binaries than wgpu. **→ measure it ourselves.** | docs.rs/eframe, reddit thread |
| Does wgpu work well on Iris Xe? | Mostly, but Intel documents WebGPU/DX12 hangs with indirect draws and no 64-bit atomics on Iris Xe. | intel.com support article |
| Rust vs C++ vs Zig? | Rust and C++ within ~10% of each other. Zig is pre-1.0 with no GUI ecosystem. A C++ → Rust physics port found Rust viable. | JetBrains 2025, arXiv 2410.19146, LogRocket |
| Rao bell nozzle equations? | Rao's 1958 thrust-optimized contour (TOC), approximated by a skewed parabola in his 1960 paper (TOP), within about 0.2% thrust. | Rao 1960 ARS J. 30(6):561, EUCASS 2019 |
| Rust core with Python access? | PyO3 + maturin is the standard pattern (rateslib, mocpy). | github.com/pyo3 |

Full source links are in [ADR-001](02-adr-001-language-and-ui.md#sources).

### 4. GUI renderer spike

Since there were no reliable public numbers, I built the smallest realistic
app (one window, a 20,000-point curve) with eframe 0.36.2 in release mode,
once with each renderer. The source is in
[`research/spikes/gui-renderer/`](../../research/spikes/gui-renderer/).

- The first build failed: eframe 0.36 renamed `App::update(ctx)` to
  `App::ui(ui)`, and `CentralPanel::show` now takes a `Ui`. I fixed it by
  reading the trait in the eframe source.
- Build times on the reference laptop with 2 jobs: glow 43 s, wgpu 4 min 34 s
  (cold).

| Renderer | Private RAM | Working set | Idle CPU | Threads | Binary |
|---|---|---|---|---|---|
| glow | 57 MB | 109 MB | 0.0% | 11 | 5.8 MB |
| wgpu | 274 MB | 336 MB | 0.6% | 23 | 11.0 MB |

**Conclusion:** use glow (OpenGL 3.3). This is recorded in
[ADR-001](02-adr-001-language-and-ui.md).

### 5. Decisions made today

- Rust + egui + glow for the simulator. Python 1.x is frozen as the
  reference.
- An earlier suggestion (web app with Three.js) is dropped, based on the
  measurements above.
- Budgets set in [05-performance-budget.md](05-performance-budget.md).

### Open questions for Phase 0

- CEA DLL size, load time and RAM. FFI or tables?
- Does egui's font atlas plus a 3D mesh and particles stay under B4 (150 MB)?
  Re-measure when the 3D view exists.

---

## 2026-12-20 — Phase 0 and Phase 1: Rust core and CLI

### 1. Golden reference data (Phase 0)

`tools/golden/export_golden.py` runs RISE 1.x on every config and records
what it actually did. It wraps `OperatingPoint` and `compute_transient`
inside `run_simulation` to capture the thermochemistry values passed in after
CEA and overrides. It records the steady point, the geometry, every 50th
transient state plus the last, the exact console text, and error messages.

Cases in `research/reference_cases/golden/cases/` cover every path:

- CEA (`pressure_fed_test`)
- CEA without MR
- CEA with manual overrides
- manual thermochemistry
- the minimum-pressure cutoff
- propellant depletion
- steady point only
- four invalid configs

**A mistake on the way:** the first min-pressure case never reached its
cutoff. Final pressure was 2.08 MPa against a 2.0 MPa limit, so the test
would have proved nothing. I tuned the inflow to 0.575 kg/s so the cutoff
fires after 63 states.

**RISE 1.x quirks found by the export.** They are kept for parity and listed
in CHANGELOG:

- Without `propellant_mass_kg`, remaining propellant is stored as 0.0, so the
  console prints "Burn complete at".
- At depletion, the last stored state comes before the final subtraction, so
  the console prints "Remaining propellant: 0.000 kg".
- Steady thrust is ṁ·(Isp_vac·g₀) + (pₑ − pₐ)·Aₑ. Isp_vac·g₀ already includes
  pₑAₑ/ṁ, so the exit-pressure term is counted twice. This is a physics fix
  for later; it changes results, so it gets its own documented step.
- R = 8314.0 (not 8314.46).
- RocketCEA silently uses MR = 1.0 when `mixture_ratio` is missing.

### 2. Thermochemistry: tables (ADR-002)

Using the NASA CEA C API needs a binary download, and that needs the
project owner's approval. Tables can be built now with the RocketCEA
already installed for RISE 1.x. 157,680 CEA points over five pairs took
4.5 minutes, with 0 failures. The generator also checked that chamber γ,
MW and Tc don't depend on ε.

**Bug caught by a unit test:** in the cubic weights at the upper edge of
each axis, the extrapolated node's weight went to the wrong neighbour. The
test `cubic_weights_reproduce_linear_data` failed (8.2685 instead of 8.3)
before any accuracy numbers were trusted.

**Linear vs cubic** (2,000 random CEA points, % error, mean / max):

| | Linear | Cubic |
|---|---|---|
| Isp | 0.025 / 0.18 | 0.004 / 0.145 |
| Tc | 0.012 / 0.63 | 0.003 / 0.35 |

Cubic is the default.

**CEA discontinuities.** The first accuracy run showed exit-Mach errors up to
13.5%, and one CLI case (LOX/LH2 at the default MR 1.0) 1.1% off in thrust.
Sweeping CEA directly showed these are steps in CEA itself, not table bugs:

| Where | What CEA does |
|---|---|
| Exit T ≈ 300 K (water starts to condense) | Mach steps up and stays up. LOX/LH2, 1.96 MPa, MR 1.0: 3.40 at ε 6.5 → 3.85 at ε 7.1. |
| Exit T = 273.15 K (ice and liquid coexist) | A narrow spike. LOX/LH2, 4.33 MPa, MR 1.6: 5.79 (ε 56) → 6.71 (ε 56.7) → 5.82 (ε 58). The 8.68 MPa / MR 1.5 grid node sits on one (6.54 vs about 5.8). |
| Very fuel-rich N2O/Ethanol | γ steps 1.161 → 1.196 between MR 1.22 and 1.25 (solid carbon boundary) |

Isp is smooth through all of them, so the Isp-driven thrust stays accurate.
The exit Mach only affects RISE's exit pressure.

**Detector calibration** (flag a lookup if any exit-Mach row it uses has a
jump > k × a neighbouring jump, or Mach falling with ε):

| Attempt | Flagged | Worst unflagged Mach error | Result |
|---|---|---|---|
| k = 1.6 × the *larger* neighbour, cells i±1 | 56 | 7.68% | Misses spikes: both cells next to a spike jump, so the larger neighbour hides it |
| Same, widened to cells i±2 | 71 | 7.68% | Window wasn't the cause |
| **k = 2.0 × the *smaller* neighbour, cells i±1, plus "Mach must not fall"** | **91 (4.6%)** | **0.87%** | Adopted |

The CLI prints the warning to stderr when the exit pressure comes from a
flagged lookup. The test checks that it fires for LOX/LH2 at MR 1.0 and not
for `pressure_fed_test` or LOX/RP1.

### 3. Parity results (Phase 1)

| Check | Result |
|---|---|
| Transients (4 cases, up to 20,001 states) | Same number of states. Worst relative difference **7.2e-16** (1–3 ULP). |
| Steady values, geometry (7 cases) | Within 1e-13 relative |
| Console text (7 cases) | **Byte for byte identical** |
| Validation errors (4 cases) | Same messages (Pydantic wording) |
| CLI vs live CEA, `pressure_fed_test` | Thrust 0.0006%, Isp 0.0005% |
| Python test suite after these changes | 62/62 pass |

`cargo fmt` reformatted the new code once. `cargo clippy -D warnings` is
clean.

### 4. Measurements (Phase 1 budgets)

**Measuring mistakes:**

- Calling `target/release/rise.exe` through Python's `subprocess` with a
  relative, forward-slash path fails on Windows (`FileNotFoundError`). I used
  the absolute path.
- A 17 ms process finishes between 10 ms samples, so `tree.py` can miss its
  peak. I added `research/spikes/measure/peak_exit.py`, which reads Windows'
  exact `PeakWorkingSetSize` and `PeakPagefileUsage` counters after exit.
- Separately, I lost a few minutes to a stray `cat > file` with no input that
  waited on stdin, and I stopped that task.

`pressure_fed_test.yaml`, reference laptop, release build:

| | RISE 1.x | RISE 2.x | Budget |
|---|---|---|---|
| Wall time with plots (incl. process start, median of 20) | 13.8 s | **15.8 ms** | B2 ≤ 100 ms ✅ |
| Peak RAM with plots | 750 MB tree RSS | **5.1 MB** working set, 1.8 MB private | B1 ≤ 15 MB ✅ |
| Processes | 13 | **1** | B11 = 0 extra ✅ |
| Binary / install | 360 MB venv | **1.78 MB** (1.37 MB is CEA tables) | B9 ≤ 15 MB ✅, B10 ≤ 30 MB ✅ |
| Plot files | 3 × 5.5 MB HTML + PNG | 3 × ~20 KB SVG | — |

### 5. Still open

- **NASA CEA C-API spike:** needs approval to download NASA's prebuilt
  library. Then measure its size, load time and RAM against the tables.
- Phase 2 (nozzle contour, quasi-1D flow) can start. `flow::supersonic_mach`
  is already shared.
- Known physics issues from §1: fix each as its own documented step, and
  regenerate the golden data when they change results.

---

## 2026-12-20 — NASA CEA C-API spike (ADR-003)

**Approval:** the project owner approved downloading NASA's prebuilt CEA
library ("okay do it").

**What I downloaded:** CEA v3.3.4 (2026-08-28) from github.com/nasa/cea
releases, via `gh release download`, into a fresh scratch folder. That is the
Windows ifx C-API DLL, the headers and `thermo.lib`/`trans.lib`, 3.2 MB in
total. The release has no checksums; I recorded SHA-256 hashes in ADR-003.

**Steps:**

1. **Checked the DLL before running it.** A small PE reader (no dependencies)
   showed it imports only `KERNEL32` and `imagehlp`, so the Intel runtime is
   linked in. All 159 exports include every function in `cea.h`.
2. **Found the calling convention** in NASA's `rp1311_example8.c` and
   `bindc.F90`:
   - pressure is in bar;
   - chamber enthalpy is passed as h/R with R = 8314.51;
   - results come back per station (chamber, throat, then each area ratio);
   - `cea_init` searches for `thermo.lib` by name; `cea_init_thermo(path)`
     takes an explicit path.
3. **Built the spike**, standalone and outside the workspace because the
   workspace forbids `unsafe`. It worked on the first run.
4. **Compared** with RocketCEA over 400 LOX/LH2 points. They agree within
   0.001%. The one outlier is a finding: CEA 3.3.4 returns **exit Mach = ∞**
   exactly at the ice/liquid point (273.1 K), where CEA2 returned 6.71. My
   first comparison printed `inf` as the mean error; I added a report for
   non-finite values to find it.
5. **Measured:** 1.5 ms to load, 8.7 ms to read the database, 0.157 ms per
   solve, +3.7 MB private RAM.

**Decision (ADR-003):** CEA C API is primary, tables are the fallback. Not
implemented yet; the provider design is in ADR-003.

---

## 2026-12-20 — CEA provider, then Phases 2–7

### CEA provider (ADR-003 implemented)

`rise-thermo::cea` loads `cea_bindc` at run time (libloading), so the binary
still starts without it. `--thermo auto` (the default) uses NASA CEA when
`RISE_CEA_DIR` or a `cea/` folder next to the program holds its files, else
the embedded tables.

- **Finding:** CEA 3.3.4's own `RP-1` species differs from RocketCEA's by up
  to 2% in Isp. RocketCEA defines RP-1 (and the other propellants) with its
  own reactant cards. RISE now passes every propellant as a custom reactant
  with RocketCEA's exact formula, enthalpy and temperature, so a name means
  the same chemistry in 1.x and 2.x.
- **Result:** 2000 random points, 8 pairs: max difference against RocketCEA
  0.00027% (Isp), 0.00009% (γ). The CLI prints exactly what Python 1.x printed
  with CEA (numbers within 1e-6, they differ in the 9th digit).
- **Cost:** `rise` with CEA: 32 ms, 9.1 MB working set (tables: 22 ms, 5.2 MB).

### Phase 2 — contour, axial flow, plume

- **Rao angles.** Searched for a digitized Rao/Roe chart. Used the table in
  ravi4ram/Bell-Nozzle (MIT, https://github.com/ravi4ram/Bell-Nozzle). Checked
  it against an independent reading of the same chart (Newlands, Aspire Space,
  https://www.aspirespace.org.uk/downloads/Thrust%20optimised%20parabolic%20nozzle.pdf:
  80% bell, ε = 70 → θn 33°, θe 7°; RISE gives 32.5° / 7.3°).
  **Correction:** the source table has θn = 35.0° for the 60% bell at ε = 50,
  which breaks the monotonic trend of its neighbours; the chart reads 37.8°.
  RISE uses 37.8° and says so in the code.
- **Constant γ is not good enough.** With the chamber γ, the exit pressure was
  30–44% off CEA: real exhaust chemistry shifts, a single γ can't follow it.
  Calibrating γ to the exit pressure fixed p but moved Isp. **Calibrating γ to
  CEA's exit Mach** (solve A/A*(M_e, γ) = ε for γ) gave the best overall
  match: over 120 points (5 pairs × 3 pc × 4 ε), max error against frozen CEA
  4.3% (exit p), 1.9% (exit T), 2.3% (Isp); against equilibrium CEA 6.9%,
  9.6%, 4.3%. These limits are what the test enforces.
- **Thrust anchored to the source.** F = F_vac − pa·Ae with F_vac from CEA's
  vacuum Isp, so the vacuum value is exact. With separation (Summerfield,
  p_wall < 0.4 pa) the profile-based estimate is scaled to that anchor.
- **Speed:** contour + flow at 204 stations in 0.099 ms (budget: 1 ms).
- **Config inconsistency found:** `pressure_fed_test.yaml` says 1.8 kg/s, but
  2 MPa through 8 cm² chokes at 0.66 kg/s with LOX/LH2 at O/F 4. The 1.x
  transient uses the config's number (so its pc rises to 5.4 MPa); the Phase 2
  model uses the choked flow. The app labels which is which.

### Phase 3–4 — the app (egui 0.38 + glow)

- **Plot widget written in-house** instead of `egui_plot`: the current
  `egui_plot` (0.39) needs Rust 1.95+ and a newer egui. Our widget is ~300
  lines with M4 decimation (min/max/first/last per pixel column, so 20 001
  samples draw as ≤ 4 × width points and a one-sample spike survives; tested).
- **Validation in the app** goes through the same YAML schema as the CLI
  (`to_yaml` → `parse_engine_config`), so the messages are identical.
  `to_yaml` round-trips every shipped config exactly (tested).
- **Worker thread** with coalescing: only the newest job runs, so dragging a
  slider never queues work.
- **3D:** the contour revolved into a closed solid (watertight, volume within
  2% of the thin-shell integral; tested), field colouring with viridis,
  cutaway, flow particles (speed follows u(x)) and plume particles (boundary
  angle from Prandtl–Meyer, shock-cell bands at Pack's spacing). STL (mm) and
  glTF 2.0 export.
- **Bug found by looking at the screenshot:** the plume ran past the camera
  and perspective turned it into a vertical streak. Fixed by framing the
  camera on the engine plus six exit diameters of plume.
- **Measured** (`tools/bench/measure_app.py`, reference laptop): see the
  budget table in [05-performance-budget.md](05-performance-budget.md).
  B12 is not met as written; details there.

### Phase 5 — feed system

Pressure-fed, blowdown or regulated; lines, valves and injector in series
(ṁ = √(2ρΔp/Σ 1/(C_d A)²)); 0D chamber filling coupled through c*; RK4 with a
step limited to τ/10.

- **Analytic check:** a cold-flow blowdown has an exact solution
  (V^(1+n/2) grows linearly in t). RK4 matches it to 1.2e-13 for n = 1, 1.2, 1.4.
- **Coupling check:** the regulated run settles to the algebraic steady state
  (bisection on ṁ_ox + ṁ_f = pc·At/c*) within 8e-16.
- Valve sequencing (fuel lag, ramps) and shutdown tested.

### Phase 6 — heat transfer

Bartz with the σ correction; μ = 1.184e-7·M^0.5·T^0.6, Pr = 4γ/(9γ−5);
adiabatic wall with r = Pr^⅓; 1D wall; counterflow regen channels with
Dittus–Boelter and Blasius friction.

- **Searched for a published case.** No single authoritative LOX/RP-1 number
  turned up. For the SSME main combustion chamber throat, a Cu–Cr–Nb alloy
  review (Minneci et al. 2021, https://www.tandfonline.com/doi/full/10.1080/09506608.2020.1821485)
  gives 114–164 MW/m² (about 100 Btu/in²·s), and a CFD-RTE model validated on
  SSME data (https://www.researchgate.net/publication/268481212) gives
  93 Btu/in²·s ≈ 152 MW/m². Searches also confirmed Bartz typically
  over-predicts (NASA RDRE calorimetry,
  https://ntrs.nasa.gov/api/citations/20240015029/downloads/NASA%20Calorimetry%20RP%20RDRE%20AIAA%20Teasley%20Final.pdf;
  EUCASS calibration paper: +16% before calibration).
- **Result:** RISE gives **149.8 MW/m²** at the SSME throat (public design
  values: LOX/LH2, O/F 6, 20.6 MPa, Dt 0.262 m, wall 800 K): 1.4% below the
  CFD-RTE value and inside the review's range. The test accepts ±30% around
  152 MW/m² (the usual Bartz uncertainty); the peak is at the throat as on
  real engines. *Corrected 2026-12-21:* the first version quoted the range as
  152–164, which left out the lower part of the review's 114–164.
- Energy balance of the coolant march: exact to 8e-16.

### Phase 7 — research layer

- `rise_core::study`: sweeps, Monte Carlo (SplitMix64 + Box–Muller, so a seed
  reproduces a run on every platform), elasticities, and an expansion-ratio
  optimizer for the time-averaged Isp of an ascent.
- **Bug found by the notebook:** for a low-pressure engine the optimizer
  returned ε = 67 at sea level. Once the flow separates, Isp is almost flat in
  ε, so the function is not unimodal and golden-section search drifted onto
  the plateau. Fix: a 17-point log scan finds the best bracket, then
  golden-section refines it. A regression test covers it.
- **Textbook check:** at one altitude the optimum must be the ideal-expansion
  design (pe = pa). RISE lands at pe/pa = 1.02–1.03, and that design's Isp
  is within 0.003% of the exact pe = pa design: the mixed anchoring (vacuum
  Isp from CEA, pe from the calibrated profile) shifts the optimum slightly
  on a very flat curve.
- `rise study {sweep,montecarlo,optimize,sensitivity}` on the CLI.
- `rise-py` (PyO3 0.27, abi3): `import rise` from Python 3.9+, one build for
  all versions, 1.9 MB. Tested with pytest (results equal the CLI's JSON).
- `docs/simulator/validation-report.md` is generated from the test suite
  (`tools/validation/make_report.py`): every check prints one machine-readable
  line.

### Real engines and a solved exhaust (2026-12-21)

- **Engine data.** Sources are in the header of each file in `configs/engines`.
  Two published sets don't agree with themselves and were not used as they
  stand:
  - Raptor 2's 230 t (sea level) and 258 t (vacuum) belong to different
    nozzles: the difference would need twice the published exit area. The file
    uses the 2019 booster engine, whose throat (221.6 mm), exit (1.3 m) and
    area ratio (34.34) agree.
  - Merlin 1D's 845/914 kN is for a chamber pressure that was not published.
    The 2013 rating (5885/6672 kN for nine engines) fits 9.7 MPa.
- **Result.** Isp is 2.3–4.5% above the published value for RS-25, RL10 and
  Raptor, and 5.9–10.6% above it for F-1, J-2 and Merlin. Thrust is within 8%.
- **Separation.** Summerfield's 0.4 predicted separation in the RS-25 at sea
  level, which runs full in reality. Schmucker's criterion on the 2D wall
  pressure gets all seven engines right.
- **First Mach-disk "pass" was luck.** The position moved with the iteration
  count, the grid and the region length. The causes and fixes are in the
  write-up. Now 1.043 and 1.038 of the correlation on two grids (p0/pa = 20),
  1.091 and 1.088 at p0/pa = 40. The final version stops iterating sooner and
  gives 1.071 and 1.091.
- **Marching start.** Starting at Mach 1.05 in the throat plane failed on fine
  grids and passed 0.2% too little mass. Starting where the area matches Mach 1.1
  works on 16 to 96 cells and moved the 15° cone's divergence factor from 0.979
  to 0.983 (theory 0.983).
- **Speed.** Rewriting the inner loops in single precision, without branches,
  made the jet four times faster with the same results.
- **Memory measurements.** The working set (about 220 MB) is mostly the shared
  graphics driver and is the same before and after this change; the budgets use
  private memory.
