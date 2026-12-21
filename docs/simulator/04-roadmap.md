# 04 — Roadmap

Each phase ends with a test you can run. A phase is done only when that test
passes **and** the budgets in [05-performance-budget.md](05-performance-budget.md)
still hold. The numbers are re-measured at every phase and recorded in
[research-log.md](research-log.md).

## Status

| Phase | Status |
|---|---|
| 0 — Foundations | ✅ Done 2026-12-20, including the CEA C-API spike and the provider ([ADR-003](02c-adr-003-cea-c-api.md)): 0.00027% from RocketCEA. |
| 1 — Core + CLI | ✅ Done 2026-12-20. Parity within 7e-16, identical console text, 15.8 ms / 5 MB. |
| 2 — Contour, axial flow, plume | ✅ Done 2026-12-20. Exit conditions within 4.3% (p) / 2.3% (Isp) of frozen CEA; 0.099 ms for 204 stations. |
| 3 — App: panels and plots | ✅ Done 2026-12-20. Budgets B3–B11 met; B12 not met as written (see [05](05-performance-budget.md#status-2026-12-20-after-phase-7)). |
| 4 — 3D and playback | ✅ Done 2026-12-20. 60 fps mean on Iris Xe, 23.5% of one core; STL and glTF export. |
| 5 — Feed system and P&ID | ✅ Done 2026-12-20. Blowdown matches the exact solution to 1.2e-13. |
| 6 — Heat transfer | ✅ Done 2026-12-20. SSME throat heat flux 149.8 MW/m² vs 152 (CFD-RTE model; published range 114–164). |
| 7 — Research layer | ✅ Done 2026-12-20. Studies, `rise study`, `import rise`, notebook, generated [validation report](validation-report.md). [Write-up draft](07-writeup.md) and a docs site (`mkdocs.yml`). |

Every number above comes from a test or a measurement script; the
[validation report](validation-report.md) lists them all.

## Phase 0 — Foundations

**Goal:** set up the measuring tools and the reference data before writing any
physics.

- Create the Cargo workspace (`crates/rise-core`, `rise-io`, `rise-cli`) next
  to the existing Python package.
- Write a **golden data exporter** (Python): for each engine config, save the
  steady point, geometry and full transient from RISE 1.0 to JSON in
  `research/reference_cases/`.
- **CEA spike:** download NASA CEA's prebuilt Windows library and call one
  rocket problem (LOX/LH2, 2 MPa, MR 4) from Rust. Measure DLL + data size,
  load time and RAM. Compare with `pip install cea` and RocketCEA. Choose FFI
  or tables, and record the choice in an ADR.
- Write a **budget harness**: a script that runs the CLI and the app, then
  records peak private RAM, startup time, idle CPU and binary size (based on
  `research/spikes/measure/`).
- Add a CI job: `cargo test`, `cargo clippy`, and a binary-size check.

**Done when:** `cargo test` passes on an empty core, the golden JSON files
exist, and the CEA decision is written down.

## Phase 1 — Port the core and the CLI

**Goal:** a Rust `rise` CLI that gives the same answers as Python, much faster.

- Port `thrust_service`, `geometry_service` and `transient_service`. The
  bisection area-Mach solver in `transient_service.py` becomes a shared
  `flow::area_mach` function, which Phase 2 reuses.
- Port the config schema (serde + validation that gives the same error
  messages as the Pydantic schema).
- Produce SVG plots with `plotters`. No browser.

**Done when:**

- All golden cases match: steady values within a relative error of 1e-9, and
  transient curves within 1e-6.
- Python's tests are ported 1:1 as Rust tests.
- `rise --config pressure_fed_test.yaml` (with plots) takes **under 100 ms**
  and **under 15 MB peak RAM**, compared with 13.8 s and 750 MB today.

## Phase 2 — New physics: nozzle contour, axial flow, plume

**Goal:** the physics the 3D view needs.

- **Rao thrust-optimized parabolic (TOP) bell contour:** throat arcs, a
  parabola with entry/exit angles θn/θe, and 60–100% bell lengths. Also a
  conical nozzle for comparison.
- **Quasi-1D isentropic flow:** M(x), p(x), T(x), v(x) along the contour, from
  the area-Mach relation (subsonic branch before the throat, supersonic after).
- **Plume and separation:** classify as over-expanded, ideal or
  under-expanded. Check for flow separation (Summerfield criterion,
  p_wall < ~0.4 p_amb). Estimate the plume's spread angle.
- **Altitude sweep:** thrust and Isp from sea level to vacuum.

**Validation:**

- Contour points against published TOP tables or the Rao/EUCASS references.
- Exit conditions against CEA's frozen and equilibrium values.
- Thrust coefficient against textbook values (Sutton, *Rocket Propulsion
  Elements*).

**Done when:** the validation cases pass, and contour + flow at 200 stations
takes under 1 ms.

## Phase 3 — Desktop app: panels and plots

**Goal:** a usable simulator window.

- egui + glow app (`rise-app`): load/save configs, an editable parameter panel
  with units and the same validation as the CLI, and run on a worker thread.
- Plots: chamber pressure, thrust, Isp and mass flow over time, plus an axial
  profile plot (M/p/T along x), with downsampled drawing.
- Export CSV, JSON and SVG.

**Done when:** the app meets every budget in
[05-performance-budget.md](05-performance-budget.md) with a transient loaded
and a slider being dragged.

## Phase 4 — 3D engine model and playback

**Goal:** the "how it works" view.

- A 3D mesh spun from the contour, an orbit camera, a cutaway, and field
  coloring (Mach/p/T) with a legend.
- Plume particles driven by the expansion state, with an altitude slider.
- A transient timeline: play, pause and scrub, synced with the plots and the
  3D view.
- STL/glTF export.

**Done when:** playback runs at a steady 60 fps on Iris Xe, staying within the
budgets for RAM and CPU during playback.

## Phase 5 — Feed system and P&ID

**Goal:** show where the propellant comes from.

- Pressure-fed model: tanks, a pressurant gas (blowdown or regulated), line
  and valve losses, and injector Δp linked to chamber pressure (this replaces
  the constant mass flow).
- An animated 2D P&ID: flow through each line, valve states, tank levels.
- Startup/shutdown transients and valve sequencing.

**Done when:** a blowdown case is checked against an analytical solution, and
the P&ID stays in sync with the timeline.

## Phase 6 — Heat transfer

**Goal:** wall temperatures.

- Bartz correlation for the gas-side heat flux along the contour.
- A regenerative cooling channel model with a 1D coolant energy balance.
- The 3D view colored by wall temperature, with warnings where a material
  limit is exceeded.

**Done when:** results agree with a published regen-cooled engine case within
the stated uncertainty.

## Phase 7 — Research layer

**Goal:** make it a research project, not only an app.

- `rise-py` (PyO3) notebooks: parametric sweeps, sensitivity and uncertainty
  studies (Monte Carlo over the inputs).
- A design optimizer (for example, the expansion ratio that maximizes average
  Isp over a trajectory).
- A validation report: every model, its references and its errors, generated
  from the test suite.
- A docs site and a write-up or paper.

## Order and dependencies

```
P0 ─► P1 ─► P2 ─► P3 ─► P4 ─► P5 ─► P6 ─► P7
                    └──────────────────────► P7 (notebooks can start after P3)
```

Phases 0–2 only touch the CLI and core, so they can be checked with plain
tests. Phase 3 is the first one with a window.
