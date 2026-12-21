# 07 — RISE: a small, validated rocket-engine simulator

*Write-up draft, 2026-12-21. Numbers come from the
[validation report](validation-report.md) and the
[performance budget](05-performance-budget.md) unless a source is given.*

## Abstract

RISE simulates a liquid rocket engine from tank to plume: equilibrium
thermochemistry, nozzle contour and flow, altitude performance, a pressure-fed
feed system, wall heat transfer, and design studies. It is written in Rust and
runs as a command-line tool, an interactive 3D desktop app and a Python
module. The aim was a full simulator that an 8 GB laptop with integrated
graphics runs without strain. The app uses 73 MB of private memory at idle and
about a quarter of one CPU core while animating at 60 fps. Every model is
checked by an automated test against NASA CEA, published tables, a closed-form
solution or RISE 1.0.

## 1. Why a rewrite

RISE 1.0 (Python) took 13.8 s and 750 MB over 13 processes to run one engine
with plots, mostly because of a headless browser used to draw them. The Rust
command does the same work in about 20 ms and 5 MB. The language, UI and
graphics choices were measured first; the alternatives are in
[ADR-001](02-adr-001-language-and-ui.md).

RISE 1.0 stays as the reference: the port reproduces its steady point,
geometry and transient to within 1e-15 relative, with identical console text
and error messages.

## 2. Models

| Part | Model | Main assumptions |
|---|---|---|
| Thermochemistry | NASA CEA 3.3.4 called directly, or embedded tables made from CEA ([ADR-002](02b-adr-002-thermo-tables.md), [ADR-003](02c-adr-003-cea-c-api.md)) | Tables cover five propellant pairs |
| Contour | Rao thrust-optimized parabolic bell, or a cone | Wall angles from a digitized chart |
| Nozzle flow | Quasi-1D isentropic, constant γ | γ is calibrated to CEA's exit Mach number |
| Thrust | F = F_vac − p_a·A_e, with F_vac from CEA's vacuum Isp | No boundary-layer or divergence loss |
| Nozzle flow in 2D | Steady axisymmetric Euler equations, marched from the throat | Flat start line at Mach 1.1 |
| Exhaust | Axisymmetric Euler equations with a turbulent mixing-layer model, solved to a steady state | One γ for exhaust and air; no afterburning |
| Separation | Schmucker criterion, p_wall/p_a < (1.88 M − 1)^−0.64, on the 2D wall pressure | Post-separation thrust is an estimate |
| Atmosphere | US Standard Atmosphere 1976 | — |
| Feed system | Tanks (regulated or blowdown), lines, valves, injector; 0D chamber filling; RK4 | Constant c*, incompressible liquids, assumed discharge areas |
| Heat transfer | Bartz gas side, 1D wall, Dittus–Boelter channels in counterflow | Constant coolant properties; no film cooling, radiation or deposits |
| Studies | Sweeps, Monte Carlo, sensitivities, expansion-ratio optimizer | Independent normal inputs; constant-acceleration ascent |

### Calibrating γ

The exhaust composition shifts along a real nozzle, and one constant γ can't
follow it. Using the chamber γ put the exit pressure 30–44% away from CEA.
Choosing the γ whose area–Mach relation gives CEA's exit Mach number at the
engine's own area ratio cut the worst error to 4.3%, over 120 cases against
frozen CEA. The cost is that the temperature profile between throat and exit
is approximate: up to 9.6% at the exit against equilibrium CEA.

### Solving the exhaust

A finite-volume solver (HLLC fluxes, second order) finds the steady jet behind
the nozzle. Four problems had to be solved before it could be trusted:

- **Wrong numerics at strong shocks.** The gas behind the Mach disk stalled on
  the axis and pushed the disk upstream. This is a known weakness of HLLC at
  grid-aligned shocks; a more diffusive flux next to them fixes it.
- **No steady state without turbulence.** An inviscid shear layer rolls up for
  ever. The mixing layer now has Goertler's eddy viscosity, reduced at high
  speed so that the core length follows Lau, Morris and Fisher.
- **Air flowing back in.** The outlet let air return at the speed it left with,
  which trapped a large vortex and raised the pressure at the lip by 24%. Now
  still air enters there.
- **Near vacuum.** Pressure ratios above 100 are solved at 100, and gas that
  only exists because of that artificial atmosphere is not shown.

Afterwards the Mach disk lands within 4–9% of the measured correlation, at the
same place on two grids.

### Optimizing a function that isn't unimodal

The optimizer maximizes the time-averaged Isp of an ascent over the expansion
ratio. Golden-section search alone failed on low-pressure engines: once the
flow separates, Isp is almost flat in ε, and the search drifted along that
plateau to ε = 67 at sea level. A 17-point logarithmic scan now selects the
bracket before golden-section refines it.

## 3. Validation

| Check | Reference | Worst deviation |
|---|---|---|
| CEA interface, 2000 random points | RocketCEA | 0.0003% |
| Embedded tables, vacuum Isp | RocketCEA | 0.14% |
| Exit pressure / temperature / vacuum Isp | Frozen CEA | 4.3% / 1.9% / 2.3% |
| Exit pressure / temperature / vacuum Isp | Equilibrium CEA | 6.9% / 9.6% / 4.3% |
| Blowdown tank | Exact solution | 1.2e-13 |
| Feed/chamber steady state | Algebraic solution | 8e-16 |
| Throat heat flux, Space Shuttle Main Engine | 152 MW/m² (CFD-RTE model) | 1.4% |
| Optimum at a single altitude | Ideal expansion, p_e = p_a | p_e/p_a off by 3.4%; Isp by 0.003% |

Three of these need care when reading them:

- **The heat-flux match is partly luck.** Bartz is usually quoted within about
  ±30%, and published values for this throat range from 114 to 164 MW/m². One
  agreeing case shows the implementation is sound, not that the method is
  accurate to 1.4%.
- **The nozzle limits were set from the measured error**, so those tests catch
  regressions; the table above is the statement of accuracy.
- **The feed-system checks are about the numerics.** They show the equations
  are solved correctly, not that the assumed discharge areas match real
  hardware.

## 4. Performance

Reference laptop: Intel i5-1135G7, 8 GB RAM, Iris Xe, Windows 11.

| Quantity | Budget | Measured |
|---|---|---|
| CLI run with plots | 100 ms | 22 ms (tables), 32 ms (CEA) |
| App private memory, idle / peak | 80 / 150 MB | 73 / 100 MB |
| App CPU at 60 fps | 25% of one core | 21.4%; **26.5% while editing constantly, not met** |
| Parameter change to updated result | 50 ms | 31 ms median, 34 ms p99 |
| Both programs plus CEA files | 30 MB | 12.3 MB |
| Frame interval, p99 | 16.7 ms | **19.4 ms, not met** |

The frame-interval budget is missed as written. The mean is 59.8 fps and 2 of
656 frames missed a screen refresh.

Three choices account for most of the result: OpenGL instead of wgpu (57 MB
against 274 MB for the same test window), worker threads that drop
outdated jobs instead of queueing them, and drawing only when something moves.

## 5. Example: the bundled engine

`pressure_fed_test.yaml` is a LOX/LH2 engine at 2 MPa, O/F 4 and ε = 6, run
here with NASA CEA.

- **Performance:** 2166 N and 333.6 s at sea level; 2653 N and 408.5 s in
  vacuum.
- **Uncertainty:** with σ = 2% on chamber pressure and 3% on mixture ratio
  (2000 samples), sea-level thrust is 2166 ± 54 N and Isp 333.5 ± 1.5 s (1σ).
- **Sensitivity:** 1% more chamber pressure gives 1.22% more sea-level thrust
  and 0.23% more Isp. Mixture ratio is close to its best value: 1% changes Isp
  by under 0.01%.
- **Design:** for a constant-acceleration ascent to 30 km, the best expansion
  ratio is 38.1 instead of 6, but the average Isp rises only 0.44%. The curve
  is flat, so a much shorter nozzle costs little.

The configuration is inconsistent with itself: it asks for 1.8 kg/s, but this
throat passes 0.66 kg/s at 2 MPa. The transient model inherited from RISE 1.0
uses the 1.8 kg/s, so its chamber pressure rises to 5.4 MPa. The nozzle model
uses the choked flow.

## 6. Limits and next steps

- No test-stand data has been used. Hot-fire data for one small engine would
  be the most useful addition.
- Performance is ideal: no boundary-layer, divergence or combustion losses,
  so real engines will deliver less.
- The exhaust solution is checked against exact solutions and cold-jet
  measurements, not against a hot rocket plume.
- Coolant properties are constant, which is poor for hydrogen or for methane
  near its critical point.

## References

- J. Östlund, *Flow Processes in Rocket Engine Nozzles*, KTH 2002 (Schmucker's
  criterion). https://www.diva-portal.org/smash/get/diva2:7328/fulltext01.pdf
- J. C. Lau, P. J. Morris, M. J. Fisher, "Measurements in subsonic and supersonic
  free jets using a laser velocimeter", *J. Fluid Mech.* 93, 1979.
- H. Ashkenas, F. S. Sherman, "The structure and utilization of supersonic free
  jets in low density wind tunnels", 1966 (Mach disk position).
- G. P. Sutton, O. Biblarz, *Rocket Propulsion Elements*, ch. 3.
- D. R. Bartz, "A Simple Equation for Rapid Estimation of Rocket Nozzle
  Convective Heat Transfer Coefficients", *Jet Propulsion*, 1957.
- NASA CEA 3.3.4, <https://github.com/nasa/cea>.
- *U.S. Standard Atmosphere, 1976*, NOAA/NASA/USAF.
- NACA Report 1135, *Equations, Tables, and Charts for Compressible Flow*, 1953.
- R. P. Minneci et al., review of Cu–Cr–Nb alloys, 2021,
  <https://www.tandfonline.com/doi/full/10.1080/09506608.2020.1821485>.
- CFD-RTE model of the SSME chamber,
  <https://www.researchgate.net/publication/268481212>.
- R. Newlands, *The thrust optimised parabolic nozzle*, Aspire Space,
  <https://www.aspirespace.org.uk/downloads/Thrust%20optimised%20parabolic%20nozzle.pdf>.
