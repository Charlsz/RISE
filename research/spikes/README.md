# Spikes

Small experiments whose numbers feed into decisions in `docs/simulator/`.

## gui-renderer/

The smallest realistic RISE window (one 20,000-point curve), built with eframe 0.36
using either renderer. It backs ADR-001's choice of OpenGL (glow) over wgpu.

```powershell
cd research/spikes/gui-renderer
cargo build --release --features glow --target-dir target-glow
cargo build --release --features wgpu --target-dir target-wgpu
..\measure\measure-gui.ps1 -Exe target-glow\release\gui-spike.exe
..\measure\measure-gui.ps1 -Exe target-wgpu\release\gui-spike.exe
```

## measure/

- `tree.py`: runs a command and reports wall time plus the peak RSS of the **whole process tree**,
  sampled every 10 ms. Needs `psutil`. Example:
  `python tree.py python -m rise.interfaces.cli.main --config configs/engines/pressure_fed_test.yaml`
- `measure-gui.ps1`: reports private RAM, working set, idle CPU, thread count and binary size of a GUI app.
- `peak_exit.py`: exact peak working set and peak private bytes of one short-lived process
  (Windows keeps these counters after exit). Use it for runs shorter than tree.py's 10 ms sampling.

## cea-ffi/

Calls NASA CEA v3.3.4 through its C API from Rust, and measures it (ADR-003). It needs NASA's
files, which are not in the repository. Download them into a folder of your choice and check
them against the hashes in `docs/simulator/02c-adr-003-cea-c-api.md`:

```powershell
gh release download v3.3.4 -R nasa/cea -D cea-v3.3.4 -p "*windows-amd64-ifx*cea_bindc.dll" -p "*windows-amd64-gfortran__thermo.lib"
```

Rename the files to `cea_bindc.dll` and `thermo.lib`, then:

```powershell
cd research/spikes/cea-ffi
cargo run --release -- <cea folder> solve
cargo run --release -- <cea folder> compare ../../../crates/rise-thermo/tests/data/cea_samples.json
```
