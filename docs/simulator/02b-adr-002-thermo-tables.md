# ADR-002 — Thermochemistry from Pre-computed CEA Tables (for now)

- **Status:** Accepted (2026-12-20). Revisit after the NASA CEA C-API spike.
- **Decides:** where the Rust CLI gets gamma, molecular weight, chamber
  temperature, vacuum Isp and exit Mach when a config names propellants.
- **Builds on:** ADR-001's fallback path.

## Context

RISE 1.x calls RocketCEA (Python + Fortran) at run time. The Rust port can't
do that without shipping Python. ADR-001 named two options:

1. Call NASA's open-source CEA through its C API (a prebuilt `.dll`).
2. Pre-compute tables offline and interpolate them.

Option 1 needs a binary downloaded from NASA's GitHub releases, and its size,
load time and RAM are still unmeasured. Option 2 can be built and checked
today with the RocketCEA already used by RISE 1.x.

## Decision

Use tables now, behind the `ThermoProvider` trait, so a CEA C-API provider
can replace or complement them without touching the core.

| Item | Choice |
|---|---|
| Generator | `tools/thermo_tables/gen_tables.py` (RocketCEA 1.2.2, equilibrium, same calls as RISE 1.x) |
| Pairs | LOX/LH2, LOX/RP1, LOX/CH4, N2O4/MMH, N2O/Ethanol |
| Grid | Pc 0.1–30 MPa (24, log), ε 1.5–300 (18, log), MR per pair at 0.05–0.1 steps. Every MR range includes 1.0, RocketCEA's default when no MR is given. |
| Stored | Chamber: γ, MW, Tc over (Pc, MR). Nozzle: Isp_vac, exit Mach over (Pc, MR, ε). f32, little-endian, embedded with `include_bytes!`. |
| Size | 1.37 MB for all five pairs (157,680 CEA points, 0 failed) |
| Interpolation | Tensor-product Catmull-Rom cubic in (ln Pc, MR, ln ε). Linear is kept for comparison. |
| Run-time cost | Zero allocations. A lookup reads about 80 floats straight from the embedded bytes. |

## Accuracy

Tested against 2,000 random off-grid CEA points (`tests/accuracy.rs`, fixed
seed). Errors are percent of the CEA value:

| Quantity | Mean | p99 | Max | Note |
|---|---|---|---|---|
| Isp (vacuum) | 0.004 | 0.09 | 0.145 | |
| Tc | 0.003 | 0.10 | 0.35 | |
| MW | 0.004 | 0.11 | 0.48 | |
| γ | 0.007 | 0.14 | 1.85 | The max is at a real step in CEA (soot boundary, very fuel-rich) |
| Exit Mach, not flagged | 0.021 | 0.30 | 0.87 | 95.4% of samples |
| Exit Mach, flagged | 1.1 | 12.8 | 13.5 | 4.6% of samples. The user is warned. |

End to end, against RISE 1.x with live RocketCEA:

| Config | Thrust difference | Isp difference |
|---|---|---|
| `pressure_fed_test.yaml` (LOX/LH2, MR 4) | 0.0006% | 0.0005% |
| LOX/RP1 with overrides | 0.0002% | 0.0003% |
| LOX/LH2 at the default MR 1.0 (warned) | 1.1% | 1.1% |

### Why some points are flagged

CEA's **equilibrium** exit Mach is discontinuous where water in the exhaust
changes phase. These were found while testing and confirmed by sweeping CEA
directly:

- **Condensation onset**, at an exit temperature near 300 K. For LOX/LH2 at
  1.96 MPa and MR 1.0, Mach is 3.40 at ε 6.5 (305 K) and 3.85 at ε 7.1
  (298 K), and stays on the higher branch.
- **Ice and liquid coexisting**, at 273.15 K. For LOX/LH2 at 4.33 MPa and
  MR 1.6: M = 5.79 at ε 56, **6.71** at ε 56.7, then 5.82 at ε 58.

No smooth interpolation can follow a step. The table detects them instead: a
Mach jump more than 2× the smaller neighbouring jump, or a Mach that falls as
ε grows, in any row the interpolation uses. Those lookups carry
`ThermoPoint::note`, and the CLI prints a warning when the exit pressure comes
from the table. The detector's calibration is in
[research-log.md](research-log.md).

## Consequences

- No Python, Fortran or DLL at run time. The CLI is a 1.78 MB single file.
- Results match live CEA to within the bounds above. Configs outside the
  grid, or naming other propellants, get a clear error that says to set the
  thermochemistry fields manually.
- Adding a propellant pair means one line in `gen_tables.py`, about a minute
  of generation, and about 270 KB.
- **Open:** measure the NASA CEA C API (size, load time, RAM). If it's light,
  it becomes the default and the tables stay as an offline/fast path.
