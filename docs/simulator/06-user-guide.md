# 06 — User guide

## Build

[Rust](https://rustup.rs) 1.85 or newer. From the repository root:

```powershell
cargo build --release
```

This builds `target/release/rise.exe` (CLI), `rise-app.exe` (desktop app) and
`rise.dll` (the Python module, see below).

**NASA CEA (optional, recommended).** Without it RISE uses its embedded CEA
tables (five propellant pairs, within 0.15% on Isp). With it, any pair of the
eight propellants works and results match CEA exactly:

```powershell
python tools/cea/fetch_cea.py
```

It downloads NASA CEA 3.3.4 from github.com/nasa/cea, checks the SHA-256
hashes, and puts the files in `vendor/cea/`. Then either set
`RISE_CEA_DIR=vendor/cea` or copy the folder next to the programs as `cea/`.

## Desktop app

```powershell
.\target\release\rise-app.exe [--config configs/engines/pressure_fed_test.yaml]
```

- **Left panel:** every input, in engineering units, with the same validation
  as the CLI (errors appear in red under the panel). Also the feed-system and
  cooling-jacket settings.
- **Top bar:** load/save a config (or pick an example), *Export all* (CSV,
  JSON, SVG plots, STL, glTF into `output/app/`), and the thermochemistry
  source.
- **Tabs:**
  - *3D engine:* drag to orbit, wheel to zoom, double-click to reset. Colour by
    Mach, pressure, temperature, wall temperature or heat flux; cutaway; flow
    and plume particles; altitude slider. The overlay shows pc(t), thrust, Isp
    and the exit state.
  - *Transient:* the 1.x model (chamber pressure, thrust, Isp, mass flow).
  - *Nozzle flow:* contour (to scale) and M, p, T, u along the axis.
  - *Altitude:* thrust, Isp and pe/pa from sea level to 86 km; click the
    lower plot to move the 3D view's altitude.
  - *Feed system:* animated P&ID, tank and chamber pressures, flows, O/F.
  - *Heat transfer:* wall and coolant temperatures, heat flux, coolant
    pressure, and warnings where a limit is exceeded.
- **Bottom:** play/pause/restart and a time slider shared by every tab.

Hover any plot for a readout. The app uses no CPU when nothing moves.

Options for scripts: `--tab`, `--time`, `--altitude`, `--screenshot SECONDS
OUT.png` and `--bench SECONDS OUT.json` (see `rise-app --help`).

## CLI

```powershell
.\target\release\rise.exe --config configs/engines/pressure_fed_test.yaml --nozzle --json out/result.json
```

`--nozzle` adds the contour, axial flow and altitude table, and writes the
extra plots and CSVs. `--thermo auto|cea|tables` picks the thermochemistry.

### Studies

```powershell
.\target\release\rise.exe study sweep --config C.yaml --param eps --from 4 --to 60 --steps 15 --csv out/sweep.csv
.\target\release\rise.exe study montecarlo --config C.yaml --sigma pc=0.02,mr=0.03 --n 2000 --seed 1
.\target\release\rise.exe study optimize --config C.yaml --top-km 30
.\target\release\rise.exe study sensitivity --config C.yaml
```

Parameters: `pc` chamber pressure, `mr` mixture ratio, `eps` expansion ratio,
`at` throat area, `pa` ambient pressure.

## Python

```powershell
python tools/py/build_rise_py.py
```

Then, with `target/python` on `sys.path`:

```python
import rise
r = rise.simulate("configs/engines/pressure_fed_test.yaml")
s = rise.sweep(cfg, "eps", [4, 8, 16, 32])
mc = rise.monte_carlo(cfg, [("pc", 0.02), ("mr", 0.03)], n=2000, seed=1)
opt = rise.optimize_expansion(cfg, top_km=30)
alt = rise.altitude(cfg, top_km=60)
p, T, rho = rise.atmosphere(11000.0)
```

Results are dicts of floats and lists. Worked example:
[examples/notebooks/rise_research.ipynb](../../examples/notebooks/rise_research.ipynb).

## Validation

```powershell
cargo test --workspace --release
python tools/validation/make_report.py --python path\to\python.exe
```

The second command regenerates [validation-report.md](validation-report.md).
