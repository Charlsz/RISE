# ADR-001 — Language, UI Toolkit, Graphics API and Thermochemistry

- **Status:** Proposed (2026-12-20)
- **Decides:** what the full simulator is written in and how it draws
- **Inputs:** [01-baseline.md](01-baseline.md), the GUI renderer spike
  ([`research/spikes/gui-renderer/`](../../research/spikes/gui-renderer/)),
  and the sources at the end

## Context

The simulator must render a 3D engine model, live plots and transient
playback, and still fit inside the budgets in
[05-performance-budget.md](05-performance-budget.md) on a laptop with 8 GB
total and about 0.8 GB free RAM, using integrated Intel Iris Xe graphics that
take their memory out of that same RAM.

So the deciding factor is **memory**, then startup time and idle CPU. Raw
compute speed matters less: 0D/1D rocket physics is light work for any
compiled language.

## Decision

1. **Language: Rust.**
2. **UI: egui/eframe**, an immediate-mode UI that only redraws when something
   changes.
3. **Graphics: OpenGL 3.3 core through `glow`** (eframe's `Renderer::Glow`).
   The 3D engine view is drawn with custom OpenGL calls inside an egui panel.
   **Not wgpu** for now.
4. **Thermochemistry: NASA CEA through its official C API**, loaded as a
   shared library. Pre-computed lookup tables are the fallback if the library
   turns out too large or slow to load.
5. **Python stays**: RISE 1.0 is frozen as the reference implementation that
   the Rust port must match, and later becomes a thin notebook layer over the
   Rust core (PyO3).

## Evidence 1: the renderer spike (measured on the reference laptop)

The same minimal app (one window drawing a 20,000-point curve, the size of one
RISE transient) was built twice in release mode with Rust 1.100 and eframe
0.36.2, once per renderer. Each ran for 9 s; RAM was read after 4 s, and CPU
over the next 5 s.

| Renderer | Private RAM | Working set | Peak working set | Idle CPU | Threads | Binary |
|---|---|---|---|---|---|---|
| **glow (OpenGL)** | **57 MB** | 109 MB | 112 MB | **0.0%** | 11 | **5.8 MB** |
| wgpu (Vulkan/DX12) | 274 MB | 336 MB | 345 MB | 0.6% | 23 | 11.0 MB |

"Private RAM" is what the app owns. The working set also counts shared driver
DLLs that are already loaded on the system anyway.

**wgpu costs about 4.8× the private memory on this GPU.** That's mostly the
graphics driver setting up Vulkan or DX12. Our 3D needs (a few tens of
thousands of triangles, some shaded lines and a particle plume) are well within
what OpenGL 3.3 can do, so the extra cost buys us nothing.

Other public reports point the same way: egui's own docs say the glow renderer
gives smaller binaries than wgpu, and developers report wgpu-based UIs starting
at 100+ MB. Intel has also documented WebGPU/DX12 problems on Iris Xe (hangs
with indirect draw calls, no 64-bit atomics), which we avoid by staying on
OpenGL.

## Evidence 2: why not a browser (web app, Electron or Tauri)

- On the reference laptop, RISE's own plot export starts a hidden Chromium
  and peaks at **750 MB across 13 processes** ([01-baseline.md](01-baseline.md)).
- Tauri is often described as lighter, but on Windows it uses WebView2, which
  is Chromium. A Windows 11 comparison measured Tauri at 142 MB private memory
  against Electron's 149 MB, about the same. The big savings only show up on
  macOS and Linux.
- That's 2.5× our entire native app, before any 3D or plots are added.

So the earlier Three.js idea is dropped. A browser engine is the single
biggest memory cost we can avoid.

## Evidence 3: language alternatives

| Option | Speed | Memory / startup | GUI + 3D ecosystem | Safety | Verdict |
|---|---|---|---|---|---|
| **Rust** | Native, about the same as C++ (benchmarks trade wins within ~10%) | No garbage collector or runtime. One static binary. | egui, glow, winit are mature | Memory safety checked by the compiler | **Chosen** |
| C++ | Native | Same as Rust | Dear ImGui + OpenGL is excellent | Depends on the programmer's discipline | Good, but CMake/vcpkg on Windows is more friction, and it brings no benefit over Rust |
| Zig | Native | Same | No mature GUI toolkit | Optional checks, off in release builds | Not 1.0 yet, and no GUI ecosystem |
| Fortran | Excellent for numerics | Small | No GUI | — | Good for the solver, no good for the app. CEA is already Fortran, and we call it. |
| C# / .NET | JIT, good | Runtime + garbage collector, ~30–60 MB base | WinForms/WPF/Avalonia | Safe | Workable, but a heavier base, and mostly Windows-only for 3D |
| Go | Good | Garbage collector, small base | Weak GUI/3D options | Safe | GUI story too weak |
| Python + Numba/Qt | Fast loops with Numba | 55 MB and 1.4 s just to import the current stack, and Qt adds more. Bundled with PyInstaller it runs to hundreds of MB. | PySide/VTK are heavy | Safe | Fails the startup and install budgets |

Why Rust over C++ specifically:

- **Same performance.**
- **Cargo does builds and dependencies with one command.** That matters a lot
  for a research project other people have to reproduce.
- **Already installed** on the reference machine.
- Its safety guarantees remove a whole class of bugs, like memory corruption
  in a long transient.

A peer-reviewed comparison that ported a physics simulation from C++ to Rust
concluded that Rust is a viable choice for scientific computing.

## Evidence 4: thermochemistry without Python

RISE 1.0 depends on RocketCEA, a Python wrapper around the original Fortran
CEA. NASA has since published a **modernized, open-source CEA** on GitHub with:

- an official **C API** (`cea.h`, using Fortran `bind(c)`), which Rust can call
  directly through FFI;
- **prebuilt shared libraries** (`.dll` / `.so`) and executables on its
  releases page;
- a Python package (`pip install cea`) that we can use to cross-check the Rust
  results.

So we keep NASA-grade thermochemistry without a Python runtime.

**Fallback:** if loading CEA costs too much RAM or startup time, run CEA
offline to build compact tables (gamma, molecular weight, T_c, c\* over
pressure × mixture ratio, for each propellant pair). Interpolate them at run
time: a few hundred KB, read in microseconds. Phase 0 measures which approach
to use.

## Consequences

**Good:**

- One small `.exe` (target under 15 MB). Nothing to install, no Python, no
  browser.
- Idle CPU at 0%: egui only redraws on input or during playback.
- The same core library can drive the CLI, the GUI, the tests and (via PyO3)
  Python notebooks.

**Costs and risks:**

| Risk | Mitigation |
|---|---|
| Rust is new to the project, which is Python today | Port the small, well-tested domain layer first (`geometry_service`, `thrust_service` and `transient_service`, about 210 lines). Python tests act as golden data, so mistakes show up right away. |
| Two implementations during the transition | Python 1.x is frozen. Only bug fixes go into it until the Rust version matches it. |
| OpenGL is "legacy" on some platforms (deprecated on macOS) | Keep the 3D code behind a small trait. Moving to wgpu later is a contained change, and a new measurement can justify it. |
| Iris Xe driver quirks | Target OpenGL 3.3 core. No compute shaders or indirect draws. Test on the reference laptop in CI-like scripts. |
| CEA library size or startup is unknown | Measured in Phase 0. The table fallback is already designed. |
| egui's font atlas costs memory | Ship one font, at a modest atlas size. |

**When to revisit:** if a later phase truly needs compute shaders (for
example a GPU flow solver), re-run the spike with the then-current wgpu and
update this ADR.

## Sources

- NASA CEA repository: <https://github.com/nasa/cea>
- CEA installation docs: <https://nasa.github.io/cea/installation.html>
- CEA C API docs: <https://nasa.github.io/cea/interfaces/c_api.html>
- CEA releases (prebuilt libraries): <https://github.com/nasa/cea/releases>
- CEA2022 modernization (NASA TFAWS 2024): <https://ntrs.nasa.gov/api/citations/20240009728/downloads/TFAWS_2024_CEA.pdf>
- eframe docs (glow vs wgpu binary size): <https://docs.rs/eframe>
- eframe feature flags: <https://www.lib.rs/crates/eframe/features>
- Report of wgpu-based UI memory: <https://redlib.hbubli.cc/r/rust/comments/17np5sl/rust_guis_why_are_modern_graphics_apis_so_heavy>
- Intel note on WebGPU hangs on Iris Xe: <https://www.intel.com/content/www/us/en/support/articles/000102979.html>
- Intel Xe-LP developer guide: <https://www.intel.com/content/www/us/en/developer/articles/guide/lp-api-developer-optimization-guide.html>
- Tauri vs Electron on Windows: <https://betterstack.com/community/guides/scaling-nodejs/tauri-vs-electron-vs-deno-vs-electrobun/>
- Tauri vs Electron trade-offs: <https://dev.to/gethopp/tauri-vs-electron-performance-bundle-size-and-the-real-trade-offs-1el4>
- Rust vs C++ (JetBrains, 2025): <https://blog.jetbrains.com/rust/2025/12/16/rust-vs-cpp-comparison-for-2026/>
- C++ to Rust physics port (arXiv 2410.19146): <https://www.arxiv.org/abs/2410.19146>
- Rust vs Zig: <https://blog.logrocket.com/comparing-rust-vs-zig-performance-safety-more>
- PyO3: <https://github.com/PyO3/pyo3>; maturin: <https://github.com/pyo3/maturin>
