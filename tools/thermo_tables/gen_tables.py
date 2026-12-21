"""Generate pre-computed CEA thermochemistry tables for the Rust core.

Run with a Python that has RocketCEA installed (RISE 1.x's own dependency):

    python tools/thermo_tables/gen_tables.py

Writes one binary file per propellant pair to crates/rise-thermo/data/ and a
manifest.json with the grids and the RocketCEA version, so the tables can be
regenerated and audited. See docs/simulator/research-log.md for why tables
were chosen and how accurate they are.

Binary layout (little-endian), version 1:
    b"RTHM"                       magic
    u32  version (=1)
    u16  len, utf-8 oxidizer name
    u16  len, utf-8 fuel name
    u32  n_pc, u32 n_mr, u32 n_eps
    f64  pc_pa[n_pc]              chamber pressure axis (Pa), ascending
    f64  mr[n_mr]                 O/F mixture ratio axis, ascending
    f64  eps[n_eps]               expansion ratio axis, ascending
    f32  gamma[n_pc*n_mr]         chamber values, index = i_pc*n_mr + i_mr
    f32  mw[n_pc*n_mr]            kg/kmol
    f32  tc_k[n_pc*n_mr]          K
    f32  isp_vac_s[n_pc*n_mr*n_eps]   index = (i_pc*n_mr + i_mr)*n_eps + i_eps
    f32  exit_mach[n_pc*n_mr*n_eps]
Failed CEA points are stored as NaN.
"""

from __future__ import annotations

import json
import math
import struct
import sys
import time
from importlib.metadata import version
from pathlib import Path

from rocketcea.cea_obj import CEA_Obj

PSIA_PER_PA = 1.0 / 6894.757293168
RANKINE_TO_KELVIN = 5.0 / 9.0

ROOT = Path(__file__).resolve().parents[2]
OUT_DIR = ROOT / "crates" / "rise-thermo" / "data"


def logspace(lo: float, hi: float, n: int) -> list[float]:
    a, b = math.log(lo), math.log(hi)
    return [math.exp(a + (b - a) * i / (n - 1)) for i in range(n)]


def linspace(lo: float, hi: float, step: float) -> list[float]:
    n = round((hi - lo) / step) + 1
    return [round(lo + i * step, 10) for i in range(n)]


PC_PA = logspace(0.1e6, 30e6, 24)
EPS = logspace(1.5, 300.0, 18)

# Every MR range includes 1.0, because RocketCEA uses MR=1.0 when a config
# gives no mixture_ratio, and the Rust port must reproduce that.
PAIRS: list[tuple[str, str, list[float]]] = [
    ("LOX", "LH2", linspace(1.0, 8.0, 0.1)),
    ("LOX", "RP1", linspace(1.0, 4.0, 0.05)),
    ("LOX", "CH4", linspace(1.0, 5.0, 0.05)),
    ("N2O4", "MMH", linspace(0.5, 4.0, 0.05)),
    ("N2O", "Ethanol", linspace(1.0, 9.0, 0.1)),
]


def build(ox: str, fuel: str, mr_axis: list[float]) -> dict:
    cea = CEA_Obj(oxName=ox, fuelName=fuel)
    n_pc, n_mr, n_eps = len(PC_PA), len(mr_axis), len(EPS)
    gamma, mw, tc = [], [], []
    isp, mach = [], []
    failures = 0
    for pc in PC_PA:
        pc_psia = pc * PSIA_PER_PA
        for mr in mr_axis:
            chamber = None
            for eps in EPS:
                try:
                    i_vac, _cstar, t_c, m_w, gam = cea.get_IvacCstrTc_ChmMwGam(
                        Pc=pc_psia, MR=mr, eps=eps
                    )
                    m_e = cea.get_MachNumber(Pc=pc_psia, MR=mr, eps=eps)
                    vals = (float(gam), float(m_w), float(t_c) * RANKINE_TO_KELVIN)
                    if chamber is None:
                        chamber = vals
                    elif any(abs(a - b) > 1e-9 * abs(a) for a, b in zip(chamber, vals)):
                        raise RuntimeError(
                            f"chamber values depend on eps at {ox}/{fuel} pc={pc} mr={mr}"
                        )
                    isp.append(float(i_vac))
                    mach.append(float(m_e))
                except RuntimeError:
                    raise
                except Exception:  # noqa: BLE001 - CEA can fail at extreme points
                    failures += 1
                    isp.append(math.nan)
                    mach.append(math.nan)
            g, w, t = chamber if chamber is not None else (math.nan,) * 3
            gamma.append(g)
            mw.append(w)
            tc.append(t)
    return {
        "ox": ox, "fuel": fuel, "mr": mr_axis,
        "gamma": gamma, "mw": mw, "tc": tc, "isp": isp, "mach": mach,
        "failures": failures, "points": n_pc * n_mr * n_eps,
    }


def write_bin(t: dict, path: Path) -> None:
    def name(s: str) -> bytes:
        b = s.encode("utf-8")
        return struct.pack("<H", len(b)) + b

    n_pc, n_mr, n_eps = len(PC_PA), len(t["mr"]), len(EPS)
    parts = [
        b"RTHM", struct.pack("<I", 1), name(t["ox"]), name(t["fuel"]),
        struct.pack("<III", n_pc, n_mr, n_eps),
        struct.pack(f"<{n_pc}d", *PC_PA),
        struct.pack(f"<{n_mr}d", *t["mr"]),
        struct.pack(f"<{n_eps}d", *EPS),
    ]
    for key in ("gamma", "mw", "tc", "isp", "mach"):
        parts.append(struct.pack(f"<{len(t[key])}f", *t[key]))
    path.write_bytes(b"".join(parts))


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    manifest = {
        "generator": "tools/thermo_tables/gen_tables.py",
        "rocketcea_version": version("rocketcea"),
        "python": sys.version.split()[0],
        "pc_pa": {"min": PC_PA[0], "max": PC_PA[-1], "n": len(PC_PA), "spacing": "log"},
        "eps": {"min": EPS[0], "max": EPS[-1], "n": len(EPS), "spacing": "log"},
        "pairs": [],
    }
    for ox, fuel, mr_axis in PAIRS:
        t0 = time.perf_counter()
        table = build(ox, fuel, mr_axis)
        fname = f"{ox}_{fuel}.bin".lower()
        write_bin(table, OUT_DIR / fname)
        dt = time.perf_counter() - t0
        print(f"{ox}/{fuel}: {table['points']} points, {table['failures']} failed, {dt:.0f} s", flush=True)
        manifest["pairs"].append({
            "oxidizer": ox, "fuel": fuel, "file": fname,
            "mr": {"min": mr_axis[0], "max": mr_axis[-1], "n": len(mr_axis)},
            "failed_points": table["failures"],
            "bytes": (OUT_DIR / fname).stat().st_size,
        })
    (OUT_DIR / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    main()
