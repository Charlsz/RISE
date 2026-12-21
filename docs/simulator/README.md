# RISE Simulator — Plan

This folder holds the plan for turning RISE from a command-line calculator into
a full simulator: a 3D engine model, live plots, flow visualization and
transient playback, built as a research project.

**The goal is reached when the full simulator runs on the reference laptop
(see [01-baseline.md](01-baseline.md)) and the machine doesn't notice it.**
"Doesn't notice it" is defined by hard numbers in
[05-performance-budget.md](05-performance-budget.md), and checked by tests
rather than by eye.

## Short version

| Decision | Choice | Why (details in the linked file) |
|---|---|---|
| Language | **Rust** | Native speed, no runtime or garbage collector, memory safety, one small binary. Already installed on the reference laptop. [ADR-001](02-adr-001-language-and-ui.md) |
| UI toolkit | **egui** (immediate mode) | Pure Rust, 0% CPU when nothing changes, measured at 57 MB private RAM. [ADR-001](02-adr-001-language-and-ui.md) |
| Graphics API | **OpenGL 3.3 via glow**, not wgpu | Measured on Iris Xe: 57 MB vs 274 MB private RAM, 5.8 MB vs 11 MB binary. [ADR-001](02-adr-001-language-and-ui.md) |
| Not used | Browser, Electron, Tauri, Three.js | A browser engine alone costs more RAM than the whole budget. [ADR-001](02-adr-001-language-and-ui.md) |
| Thermochemistry | **NASA CEA C API** (open source), with pre-computed tables as fallback | Same physics as RocketCEA, called directly from Rust. [ADR-001](02-adr-001-language-and-ui.md) |
| Python | Kept as the **reference implementation** and later as a notebook layer (PyO3) | The current tests become the gold standard the Rust port must match. [04-roadmap.md](04-roadmap.md) |

> This replaces the idea from an earlier conversation of using a web app with
> Three.js. That idea didn't survive measuring the reference laptop: with
> 0.8 GB of RAM free, a browser engine is not an option.

## Files

| File | Contents |
|---|---|
| [01-baseline.md](01-baseline.md) | Reference hardware, and what RISE 1.0 (Python) uses today |
| [02-adr-001-language-and-ui.md](02-adr-001-language-and-ui.md) | Decision record: language, UI, graphics, thermochemistry, with all alternatives and sources |
| [02b-adr-002-thermo-tables.md](02b-adr-002-thermo-tables.md) | Decision record: pre-computed CEA tables, their accuracy and known limits |
| [02c-adr-003-cea-c-api.md](02c-adr-003-cea-c-api.md) | Decision record: NASA CEA 3.3.4 called directly (measured), with tables as the fallback |
| [03-architecture.md](03-architecture.md) | Workspace layout, data flow, 3D rendering design, memory strategy |
| [04-roadmap.md](04-roadmap.md) | Phases, with what each delivers and the test that proves it's done |
| [05-performance-budget.md](05-performance-budget.md) | The numbers that define "the PC won't flinch", and how they're measured |
| [06-user-guide.md](06-user-guide.md) | How to run the app, the CLI, the studies and the Python module |
| [07-writeup.md](07-writeup.md) | Write-up draft: models, validation, performance, limits |
| [validation-report.md](validation-report.md) | Generated from the test suite: every model, its reference and its error |
| [research-log.md](research-log.md) | Dated log of what was measured, searched and decided, and why |

Evidence (scripts and the GUI spike) is in [`research/spikes/`](../../research/spikes/).
Tools that make the reference data are in [`tools/`](../../tools/): `golden/` (RISE 1.x
outputs) and `thermo_tables/` (CEA tables and accuracy samples).

**Progress:** all phases (0–7) are done; one budget (B12) is not met as
written, see [05-performance-budget.md](05-performance-budget.md). Status per
phase: [04-roadmap.md](04-roadmap.md#status).

![The 3D view: cutaway coloured by Mach number, RS-25 at sea level with its computed exhaust](img/app-3d.png)
