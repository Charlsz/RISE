# 01 — Reference Hardware and Baseline

Measured 2026-12-20 on the project owner's laptop. This is the **reference
machine**: every performance budget is set relative to it.

## Reference hardware

| Part | Value | What it means for us |
|---|---|---|
| CPU | Intel Core i5-1135G7, 4 cores / 8 threads, 2.4 GHz base | Plenty for 0D/1D physics. Use at most 1–2 threads, so the rest of the system stays responsive. |
| RAM | 8 GB LPDDR4x (soldered, 8 × 1 GB), **0.8 GB free** at the time of measuring | **The binding constraint.** Anything over a few hundred MB pushes Windows into swap. |
| GPU | Intel Iris Xe (integrated), reports 2 GB | It has no memory of its own: textures and buffers come out of the same 8 GB. GPU memory is RAM. |
| Disk | 512 GB NVMe SSD, 166 GB free | Not a constraint. Still aim for a small install. |
| OS | Windows 11 Home, build 26300 | |
| Toolchains present | Python 3.11.9, Rust 1.100 (MSVC) | Rust can be used without installing anything new. |

## What RISE 1.0 (Python) uses today

RISE 1.0 was installed in a throwaway venv and run with
`configs/engines/pressure_fed_test.yaml` (20,000 transient steps). RAM is the
peak of the **whole process tree**, sampled every 10 ms by
[`research/spikes/measure/tree.py`](../../research/spikes/measure/tree.py).

| Run | Wall time | Peak RAM (process tree) | Processes |
|---|---|---|---|
| `python -c pass` (empty interpreter) | 0.11 s | 14 MB | 1 + launcher |
| `rise --no-plots` | 1.5–1.7 s | **55 MB** | 1 + launcher |
| `rise` (with plots) | **13.8 s** | **750 MB** | **13** |

| Install | Size |
|---|---|
| Whole venv | **360 MB** |
| Largest packages | scipy 113 MB, plotly 53 MB, numpy 33 MB, matplotlib 31 MB, PIL 16 MB, rocketcea 8.5 MB |
| Plot output for one run | 3 × 5.5 MB HTML + 3 × ~20 KB PNG |

### What this tells us

1. **The physics isn't the problem.** Of the 1.5 s, about 1.4 s is importing
   libraries (`python -X importtime`: rocketcea + scipy alone take about
   0.35 s). The 20,000-step transient itself is fast.
2. **Plotting is the problem.** Plotly's PNG export (`kaleido`) starts a hidden
   Chromium browser: 13 processes, 750 MB, about 12 s. On the reference laptop
   that alone is about the size of all its free RAM.
3. **The install is mostly libraries we barely use.** scipy and matplotlib come
   in only as dependencies of rocketcea.
4. **Every HTML plot embeds plotly.js (about 5.5 MB each).**

These numbers are the "before" picture. Every phase of the
[roadmap](04-roadmap.md) is measured the same way, so we can show progress
from here.
