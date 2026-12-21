# 03 — Architecture

This keeps the layered design of RISE 1.0 (domain → application →
infrastructure → interfaces), carried over to a Cargo workspace.

## Workspace layout

```
rise/                          (Cargo workspace; the Python package stays in src/rise/)
├─ crates/
│  ├─ rise-core/               domain + application. Pure Rust, no I/O, no GUI.
│  │  ├─ units, state types    f64 SI units everywhere, plain structs (Copy where possible)
│  │  ├─ thrust, geometry      ports of thrust_service.py / geometry_service.py
│  │  ├─ transient             port of transient_service.py (0D chamber model)
│  │  ├─ nozzle_contour        Rao thrust-optimized parabola (new)
│  │  ├─ flow_1d               quasi-1D isentropic flow along the nozzle axis (new)
│  │  ├─ plume                 over/under-expansion and separation checks (new)
│  │  ├─ feed                  tanks, pressurant, lines, injector (later phase)
│  │  └─ thermal               Bartz wall heat flux, regen cooling (later phase)
│  ├─ rise-thermo/             ThermoProvider implementations. Built: TableThermo
│  │                             (embedded CEA tables, ADR-002). Planned: CEA C API.
│  ├─ rise-io/                 YAML config (saphyr) + validation, console text, SVG plots (no browser)
│  ├─ rise-cli/                `rise` binary: same flags as today (--config, --output-dir, --no-plots)
│  ├─ rise-app/                GUI: egui + glow. Panels, plots, 3D viewport, playback
│  └─ rise-py/                 optional PyO3 bindings for notebooks (late phase)
├─ configs/engines/            the same YAML files, shared by Python and Rust
├─ research/reference_cases/   golden data: CEA results + RISE 1.0 outputs
└─ docs/simulator/             this plan
```

**As built (Phase 1):**

- Core and CLI dependencies: `saphyr` (YAML) only.
- `serde_json` is used in tests only.
- Argument parsing is hand-written (three flags).
- Results are a struct of arrays, with one allocation per quantity per run.

**Dependency rule (same as today):** `rise-core` depends on nothing heavier
than a math crate. Thermochemistry is a trait that `rise-core` defines, and
`rise-thermo` implements it, just as the RocketCEA adapter sits in
infrastructure today. The GUI and CLI depend on core, never the other way
around.

## Data flow

```
YAML config ─► rise-io (parse + validate) ─► EngineSpec
                                              │
                    rise-thermo (CEA/tables) ─┤  gamma, MW, Tc, c*
                                              ▼
                                  rise-core: solve()
                      ┌───────────────┼──────────────────┐
              steady point     nozzle contour + 1D     transient
              (F, Isp, ε)      flow (M, p, T, v at x)  (states over t)
                      └───────────────┼──────────────────┘
                                      ▼
                         SimulationResult (plain data)
                   ┌──────────────────┼──────────────────┐
              rise-cli             rise-app            rise-py
           text + SVG/PNG    plots + 3D + playback    NumPy arrays
```

## How the GUI stays light

| Technique | Effect |
|---|---|
| **Repaint on demand** (egui default) | 0% CPU when idle, as measured in the spike. Only playback asks for continuous frames, capped at 60 fps (30 fps in a battery-saver option). |
| **Solve on a worker thread** | A slider change starts a solve on one background thread. The UI never blocks. A newer request cancels the stale one. |
| **Solve the exhaust on a second thread** | A solution takes about 2 s, with a coarse preview after about 0.1 s. The last 12 are kept, and a new engine cancels the running one. |
| **Debounce sliders** (~50 ms) | Dragging a slider doesn't start 60 solves a second. |
| **Downsample for drawing** | A 20,000-step transient is drawn with at most ~2 points per screen pixel (min/max bucketing), so the line never loses its peaks. Full data stays available for export. |
| **One allocation per run** | Transient states go into a `Vec` sized ahead of time (`burn_time / dt`). 20,000 steps × 6 `f64` = about 1 MB. |
| **Struct of arrays** for time series | Each quantity is stored in its own contiguous array, so plots and exports read it directly. |
| **One font, small atlas** | Keeps egui's glyph texture small. |
| **No background processes** | Plots are SVG written directly by `rise-io::plot`, about 200 lines with no plotting library, M4-reduced to ~3,000 points per curve. Never a headless browser. (This replaced the planned `plotters` crate: an SVG writer was smaller than the dependency.) |

## 3D engine view

Drawn with custom OpenGL 3.3 calls inside an egui panel (eframe's
`PaintCallback` with glow, the same pattern as eframe's `custom3d_glow`
example).

1. **Geometry:** `nozzle_contour` gives the 2D wall profile (chamber,
   converging section, throat arcs, Rao bell). It's spun around the axis into a
   triangle mesh: about 200 axial × 64 around ≈ 12,800 vertices, under 1 MB on
   the GPU. Rebuilt only when the geometry changes.
2. **Cutaway:** a clip plane removes one quarter (or half) of the engine to
   show the inner wall.
3. **Flow coloring:** the quasi-1D results (Mach, p, T) are stored per axial
   station in a 1D texture of 256 texels. The fragment shader looks up each
   vertex by its axial position, so changing the colored field means uploading
   about 1 KB, not rebuilding the mesh.
4. **Exhaust:** `rise_core::jet` solves the flow; the view only shows it. About
   2,350 points (75 KB per frame) move with the solved velocity, all slowed by
   one factor that is shown on screen. The glow is a strip along the axis with
   the light integrated along each line of sight (Wien's law at 600 nm,
   automatic exposure); it goes to the GPU once per solution.
5. **Playback:** the transient timeline drives chamber pressure, and with it
   the plume intensity and the colors. Scrubbing the timeline only changes a
   few uniforms.
6. **Export:** the mesh can be saved as STL or glTF, for CAD or 3D printing.

Rules for Iris Xe and older GPUs: no compute shaders, no indirect draws, no
64-bit atomics, at most 4× MSAA (off by default).

## Python's role

1. **Now to parity:** RISE 1.0 is frozen. A script dumps its outputs for every
   config into `research/reference_cases/`. The Rust tests read those files
   and must match within a set tolerance.
2. **After parity:** `rise-py` exposes the Rust core to Python, for Jupyter
   notebooks and parameter studies. The Python install then shrinks to one
   native module plus numpy.
