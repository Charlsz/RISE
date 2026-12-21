# ADR-003 — NASA CEA C API as the Primary Thermochemistry Source

- **Status:** Accepted (2026-12-20), not yet implemented. The spike is done;
  the provider is the next thermochemistry task.
- **Decides:** whether RISE calls NASA CEA directly, and how that relates to
  the embedded tables of [ADR-002](02b-adr-002-thermo-tables.md).
- **Evidence:** [`research/spikes/cea-ffi/`](../../research/spikes/cea-ffi/),
  measured on the reference laptop.

## What was tested

NASA CEA **v3.3.4** (released 2026-08-28, Apache-2.0,
github.com/nasa/cea), prebuilt Windows C-API library built with Intel ifx.
Downloaded with the project owner's approval:

| File | Bytes | SHA-256 |
|---|---|---|
| `cea_bindc.dll` | 2,537,472 | `d572cd701454d368cd4f0636025862ad45c93a9996dac943ce8332ecdb41d1ec` |
| `cea_bindc.lib` (import lib, unused) | 45,896 | `9c1e45e0ac2f13bba890f1379884c8b883f68294c71756fbd3a298abc72bac9d` |
| `cea.h` | 24,268 | `33607e316bc0a2d0ea3d781661e5bd25645eefaf782da75445d4cdb162f990e5` |
| `cea_enum.h` | 8,303 | `ee7f6a96f257ecc0868949a0cc0dd8e0fd2dd15069f346612aa022f86f3ae029` |
| `thermo.lib` | 612,751 | `93ae62dbe49108a4d88992442c55a2d66587eb8813fb39430be3f2bdb5651116` |
| `trans.lib` (transport, unused here) | 35,108 | `c203d9330746405e1b57008cd697354745ab991694b4ca11ed556b18cb834111` |

The release publishes no checksums. These hashes are of the files as
downloaded.

The DLL imports only `KERNEL32.dll` and `imagehlp.dll`. The Intel Fortran
runtime is linked into it, so no extra runtime has to be installed. All
functions in `cea.h` are exported, wrapped by NASA's abort-recovery guard
(`setjmp`), so a Fortran error comes back as `CEA_FORTRAN_ABORT` instead of
crashing the process.

The spike loads the DLL at run time (`libloading`) and runs the same IAC
rocket problem as NASA's `rp1311_example8.c`: H2(L) at 20.27 K and O2(L) at
90.17 K, which is what RocketCEA's `LH2`/`LOX` mean.

## Results

**Agreement with RocketCEA 1.2.2** (the old CEA2 that RISE 1.x uses) over the
400 LOX/LH2 sample points of `cea_samples.json`, in %:

| | Mean | Max |
|---|---|---|
| Isp (vacuum) | 0.0001 | 0.0006 |
| Tc | 0.0002 | 0.0010 |
| γ | 0.0000 | 0.0001 |
| MW | 0.0000 | 0.0000 |
| Exit Mach (399 points) | 0.0000 | 0.0004 |

At the 400th point (LOX/LH2, 4.33 MPa, MR 1.6, ε 56.7, exit T = 273.1 K),
**CEA 3.3.4 returns exit Mach = +∞**, where CEA2 returned 6.71. The
equilibrium speed of sound with ice and liquid water coexisting goes to zero.
This independently confirms the singularity the tables already flag
(ADR-002). Any provider must treat a non-finite Mach as "no exit Mach here".

**Cost on the reference laptop** (exact peak counters, `peak_exit.py`):

| Stage | Time | Peak working set | Peak private |
|---|---|---|---|
| Load DLL | 1.3–1.7 ms | 4.4 MB | 1.6 MB |
| + read `thermo.lib` | 8.7 ms | 8.3 MB | 5.3 MB |
| One rocket solve | 0.40 ms first, **0.157 ms** each after (1,000-solve mean) | 8.3 MB | 5.3 MB |
| Current `rise` CLI with tables, for comparison | 16 ms total | 5.0 MB | 1.6 MB |

## Decision

1. **CEA C API becomes the primary source** when its files are present:
   exact values, every propellant in NASA's database, no grid limits.
2. **The embedded tables stay** as the built-in fallback (no DLL, nothing to
   install, instant) and for platforms without a prebuilt library.
3. The provider lives in `rise-thermo` behind a cargo feature (`cea-ffi`).
   Its `unsafe` FFI is confined to one module. The workspace lint moves from
   `forbid` to `deny(unsafe_code)` so that module alone can `allow` it.
4. CEA's initialization is global and **not thread-safe**, so the provider
   serializes all calls behind one mutex. At 0.16 ms per solve, one
   background solver thread is plenty for the GUI (budget B8: 50 ms).
5. The CEA files are **not committed** to the repository (3.2 MB of
   third-party binaries). A script downloads them and checks the hashes above.

## Budget impact

| Budget | With CEA | Limit |
|---|---|---|
| B1 CLI peak RAM | about 8.3 MB working set (estimated: CLI + CEA stages) | 15 MB ✅ |
| B2 CLI time | about 16 + 10 ms | 100 ms ✅ |
| B10 install | 1.78 + 2.54 + 0.61 ≈ 4.9 MB | 30 MB ✅ |

## Consequences

- Same physics as RISE 1.x. The CEA2 → CEA 3.3.4 difference is ≤ 0.001%.
- Unblocks propellants outside the five tables, and later CEA features
  (transport properties for heat transfer in Phase 6, frozen-flow options).
- Adds one platform-specific binary per OS. NASA publishes Windows, Linux
  (x86-64, aarch64) and macOS (x86-64, arm64) builds.
- Risk: a future CEA release changes the C API. Pin the version and hashes,
  and keep the tables as the fallback.
