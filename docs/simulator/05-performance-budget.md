# 05 — Performance Budget

"The PC won't flinch" is defined here as numbers. They are relative to the
reference laptop in [01-baseline.md](01-baseline.md): 8 GB RAM, about
0.8 GB free, Intel Iris Xe.

## Why these numbers

With about 0.8 GB free, the simulator should use **at most about 1/5 of the
free RAM** while running at full load (3D + playback). That leaves room for a
browser tab and Windows itself without swapping. The spike showed a bare egui
window at 57 MB private, which leaves about 90 MB for physics, meshes,
textures and plots.

## Budgets

| # | Metric | Budget | RISE 1.0 today | How it's measured |
|---|---|---|---|---|
| B1 | CLI peak RAM, with plots | **≤ 15 MB** | 750 MB | Process-tree peak RSS ([tree.py](../../research/spikes/measure/tree.py)) |
| B2 | CLI wall time, `pressure_fed_test` with plots | **≤ 100 ms** | 13.8 s | Same script |
| B3 | App private RAM, idle with a transient loaded | **≤ 80 MB** | — | `PrivateMemorySize64` after 4 s ([measure-gui.ps1](../../research/spikes/measure/measure-gui.ps1)) |
| B4 | App private RAM, peak during 3D playback | **≤ 150 MB** | — | Peak private bytes over a 60 s playback |
| B5 | App idle CPU | **0%** (≤ 0.5% of one core) | — | CPU time over 5 s idle |
| B6 | App CPU during playback | **≤ 25% of one core** at 60 fps | — | CPU time over 10 s of playback |
| B7 | Cold start to first frame | **≤ 500 ms** | 1.5 s (CLI, no window) | Time from launch to first `ui()` call |
| B8 | Slider change → updated plots + 3D | **≤ 50 ms** | — | Timestamps logged by the app |
| B9 | Binary size (app) | **≤ 15 MB** | — | Size of the release `.exe` |
| B10 | Full install (app + CEA or tables + configs) | **≤ 30 MB** | 360 MB | Folder size |
| B11 | Background processes | **0** | 12 (Chromium) | Process tree count |
| B12 | Frame rate during playback on Iris Xe | **steady 60 fps** | — | Frame time histogram, p99 ≤ 16.7 ms |

### Status (2026-12-20, after Phase 7)

Measured on the reference laptop with `tools/bench/measure_app.py` (the app's
own `--bench` mode plays the 3D view with particles for 12 s, then changes the
chamber pressure every 0.5 s for 12 s) and `peak_exit.py` for the CLI.

| # | Measured | Status |
|---|---|---|
| B1 | CLI 5.2 MB working set (tables), 9.1 MB with NASA CEA loaded | ✅ |
| B2 | CLI 22 ms (tables), 32 ms (NASA CEA), with plots | ✅ |
| B3 | 72.8 MB private, idle, 0.0% CPU (the working set is 214 MB, mostly the shared Intel GL driver) | ✅ (tight) |
| B4 | 99.9 MB peak private during 3D playback with edits | ✅ |
| B5 | 0.31% of one core in four of five 5 s windows, 1.25% in the other; 0.5% on average (2026-12-21) | ✅ on average, at the limit |
| B6 | 23.5% of one core at 60 fps with particles (1.7 ms CPU per frame in RISE's own code; the rest is driver and present) | ✅ (tight) |
| B7 | 105 ms from `main` to the first `ui()` call; 400 ms launch to first captured frame | ✅ |
| B8 | 31 ms median, 34 ms p99 from a parameter change to new plots and 3D (24 edits) | ✅ |
| B9 | `rise-app.exe` 7.48 MB, `rise.exe` 1.85 MB | ✅ |
| B10 | 12.3 MB: both programs plus the NASA CEA files | ✅ |
| B11 | 0 child processes (one worker thread) | ✅ |
| B12 | 59.8 fps mean; frame interval p50 16.7 ms, **p99 19.4 ms**; 2 of 656 frames missed a vsync | ❌ as written |

**About B12.** The criterion "p99 frame interval ≤ 16.7 ms" can't be met by any
vsync-locked app measured from the CPU side: the mean interval *is* 16.7 ms,
so normal timer jitter puts the p99 above it. What matters to the eye is
dropped frames: 0.3% of frames missed a vsync during playback and none while
editing. **Proposed change** (needs your agreement, per the rule below):
"steady 60 fps: ≤ 1% of frames miss a vsync during 3D playback". Under that
definition B12 passes. Until then it stays marked as not met.

### Status (2026-12-21, with the solved exhaust)

Same laptop and tool. Values not listed did not change.

| # | Measured | Status |
|---|---|---|
| B3 | 72.5 MB private, idle | ✅ |
| B4 | 83.4 MB peak private during 3D playback with edits | ✅ |
| B5 | 0.26% of one core | ✅ |
| B6 | 21.4% of one core at 60 fps once the exhaust is solved, the same as before this change. **26.5% over the whole benchmark**, which edits the engine every 0.5 s and so keeps starting new solutions | ❌ by 1.5 points during constant editing |
| B8 | 32 ms median, 33 ms p99 (20 edits) | ✅ |
| B9 | `rise-app.exe` 7.62 MB, `rise.exe` 1.86 MB | ✅ |
| B10 | 12.5 MB | ✅ |
| B11 | 0 child processes (two worker threads) | ✅ |
| B12 | 60.0 fps mean, p99 19.6 ms, no missed vsync in 1140 frames | ❌ as written |

A new exhaust solution takes 1.7–2.4 s on one of the eight logical cores, then
stops. It never blocks the window.

### Status (2026-12-20, after Phase 1)

| # | Measured | Status |
|---|---|---|
| B1 | 5.1 MB peak working set, 1.8 MB private (`peak_exit.py`) | ✅ |
| B2 | 15.8 ms median of 20 runs, including process start | ✅ |
| B9 | 1.78 MB (`rise.exe`, CLI only; the app doesn't exist yet) | ✅, checked in CI |
| B10 | 1.78 MB: a single file, with the CEA tables embedded | ✅ |
| B11 | 0 extra processes | ✅ |
| B3–B8, B12 | — | App not built yet (Phase 3+) |

Details and method: [research-log.md](research-log.md).

## Minimum supported system

The design should also run, more slowly but without breaking, on: a 2-core
CPU, 4 GB RAM, any GPU with OpenGL 3.3 (Intel HD 4000 era or newer), and
Windows 10, Linux or macOS (macOS deprecates OpenGL but still runs it).

## How the budgets are enforced

1. **Every phase** re-runs the harness and appends the results to
   [research-log.md](research-log.md).
2. **In CI:** B1, B2, B9 and B10 are checked automatically, and a regression
   over 10% fails the build. GUI budgets (B3–B8, B12) are checked on the
   reference laptop with the PowerShell script, because CI machines have no
   real GPU.
3. **When a budget is broken:** fix it or write down why it moves. A budget
   only changes through a dated entry in the research log.

## Build profile

The size and speed numbers assume this release profile (used in the spike):

```toml
[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 4
strip = true
panic = "abort"
```
