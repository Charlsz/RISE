# Changelog

## [2.0.0-alpha.1] - Unreleased

Rust port and simulator; design in [docs/simulator](docs/simulator/README.md).
RISE 1.x (Python) is unchanged and frozen as the reference implementation.

### Added
- Cargo workspace: `rise-core` (physics), `rise-thermo` (thermochemistry),
  `rise-io` (config, console text, plots, exports), `rise-cli` (`rise` binary)
- Golden reference data exported from RISE 1.x (`tools/golden/export_golden.py`).
  The port matches it to 1e-15 relative, with identical console text and
  validation messages.
- Embedded NASA CEA tables for five propellant pairs, and NASA CEA 3.3.4 called
  directly (`--thermo auto|cea|tables`, `tools/cea/fetch_cea.py`), within
  0.0003% of RocketCEA
- Rao bell and conical contours, quasi-1D nozzle flow, plume state and flow
  separation, and altitude performance (`rise --nozzle`, `--json`)
- Pressure-fed feed system: regulated or blowdown tanks, valves and injector
  coupled to the chamber
- Wall heat transfer: Bartz heat flux and regenerative cooling, with warnings
  when a wall or coolant limit is exceeded
- Exhaust solver: 2D supersonic nozzle flow and an axisymmetric free jet with
  shocks and turbulent mixing (`rise_core::jet`)
- 3D view: moving points and glow computed from that flow
- Engine files for RS-25, F-1, J-2, RL10A-3-3A, Merlin 1D, Merlin Vacuum and
  Raptor, checked against published thrust and Isp
- `rise study`: sweeps, Monte Carlo, sensitivities and an expansion-ratio
  optimizer
- `rise-app`: desktop simulator with a 3D engine, live plots, feed-system
  diagram, timeline, and export to CSV, JSON, SVG, STL and glTF
- `rise-py`: `import rise` for Python 3.9+, and an example notebook
- Generated validation report, app budget measurements, a write-up and a docs
  site (`mkdocs.yml`)
- CI for Rust on Windows and Linux, including binary-size budgets

### Changed
- Flow separation uses Schmucker's criterion on the 2D wall pressure instead of
  a fixed 0.4·pₐ, which wrongly predicted separation in the RS-25 at sea level.
- Rao bell angles are held constant for area ratios from 100 to 200.

### Known limits
- The p99 frame-interval budget (B12) is not met as written: 19.4 ms against
  16.7 ms. See docs/simulator/05-performance-budget.md.

### Known issues carried over from 1.x (kept for parity)
- With no `propellant_mass_kg`, the console says "Burn complete at" even
  though nothing ran out.
- When propellant runs out, the console shows "Remaining propellant: 0.000 kg"
  instead of "Burn complete".
- Steady thrust uses exit velocity = Isp_vac·g0 and then adds the pressure
  term again, which counts the exit-pressure contribution twice.
- R = 8314.0 J/(kmol·K) instead of 8314.46.

## [1.0.0] - 2026-06-13

### Added
- Domain models: Engine, Nozzle, OperatingPoint
- Thrust and specific impulse calculation
- Nozzle geometry: throat, chamber, exit diameter, L*, bell nozzle
- 0D chamber pressure transient simulation
- RocketCEA integration for thermochemistry (LOX/LH2 and others)
- YAML engine config with Pydantic schema validation
- Plotly plotting: chamber pressure, thrust, mass flow (PNG + HTML)
- Validation against reference data with error metrics
- CLI entry point: `rise --config <file>`
- GitHub Actions CI: ruff, mypy, pytest on every push
- 99% test coverage
