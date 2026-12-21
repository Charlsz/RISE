"""Export golden reference data from RISE 1.x (Python) for the Rust port.

Run with a Python where RISE 1.x and its dependencies are installed:

    python tools/golden/export_golden.py

For every case config it records exactly what the Python implementation does:
the thermochemistry values it resolved (CEA and/or manual overrides), the
steady point, the geometry, a strided sample of the transient, and the exact
console text. Invalid configs record the error message instead.

The Rust tests (crates/*/tests/golden.rs) read these files. Python RISE 1.x
is frozen as the reference: if it changes, re-run this script and commit the
diff together with the change.
"""

from __future__ import annotations

import json
import sys
from importlib.metadata import version
from pathlib import Path
from typing import Any

import rise.application.use_cases.run_simulation as rs
from rise.application.use_cases.run_simulation import RunSimulation
from rise.infrastructure.config.engine_config_loader import load_engine_config
from rise.interfaces.presenters.console_presenter import ConsolePresenter

ROOT = Path(__file__).resolve().parents[2]
OUT_DIR = ROOT / "research" / "reference_cases" / "golden"
CASES = [ROOT / "configs" / "engines" / "pressure_fed_test.yaml"] + sorted(
    (OUT_DIR / "cases").glob("*.yaml")
)
STRIDE = 50  # keep every 50th transient state (plus the last one)

_captured: dict[str, Any] = {}
_real_operating_point = rs.OperatingPoint
_real_compute_transient = rs.compute_transient


def _spy_operating_point(**kwargs: Any) -> Any:
    _captured["operating_point"] = dict(kwargs)
    return _real_operating_point(**kwargs)


def _spy_compute_transient(**kwargs: Any) -> Any:
    _captured["transient_inputs"] = dict(kwargs)
    return _real_compute_transient(**kwargs)


rs.OperatingPoint = _spy_operating_point  # type: ignore[misc,assignment]
rs.compute_transient = _spy_compute_transient  # type: ignore[assignment]


def export(path: Path) -> dict[str, Any]:
    _captured.clear()
    rel = path.relative_to(ROOT).as_posix()
    try:
        request = load_engine_config(path)
        result = RunSimulation().execute(request)
    except Exception as exc:  # noqa: BLE001 - errors are part of the reference
        # relative path, so the data doesn't depend on where the repository lives
        message = str(exc).replace(str(path), rel)
        return {"config": rel, "error": {"type": type(exc).__name__, "message": message}}

    op = _captured["operating_point"]
    ti = _captured.get("transient_inputs")
    g = result.geometry
    out: dict[str, Any] = {
        "config": rel,
        "resolved": {
            "exit_velocity_m_s": op["exit_velocity_m_s"],
            "exit_pressure_pa": op["exit_pressure_pa"],
            "gamma": ti["gamma"] if ti else None,
            "molecular_weight_kg_per_kmol": ti["molecular_weight_kg_per_kmol"] if ti else None,
            "chamber_temperature_k": ti["chamber_temperature_k"] if ti else None,
        },
        "steady": {
            "expansion_ratio": result.expansion_ratio,
            "thrust_n": result.thrust_n,
            "specific_impulse_s": result.specific_impulse_s,
        },
        "geometry": {k: getattr(g, k) for k in g.__slots__},
        "console": ConsolePresenter().present(result),
        "transient": None,
    }
    t = result.transient
    if t is not None:
        n = len(t.time_s)
        idx = list(range(0, n, STRIDE))
        if idx[-1] != n - 1:
            idx.append(n - 1)
        series = [
            "time_s", "chamber_pressure_pa", "mass_flow_kg_s",
            "thrust_n", "specific_impulse_s", "remaining_propellant_kg",
        ]
        out["transient"] = {
            "inputs": {k: v for k, v in ti.items()},
            "n_states": n,
            "indices": idx,
            **{s: [getattr(t, s)[i] for i in idx] for s in series},
        }
    return out


def main() -> None:
    meta = {
        "generator": "tools/golden/export_golden.py",
        "rise_version": version("rise"),
        "rocketcea_version": version("rocketcea"),
        "python": sys.version.split()[0],
        "stride": STRIDE,
    }
    for path in CASES:
        data = {"meta": meta, **export(path)}
        name = path.stem + ".json"
        (OUT_DIR / name).write_text(json.dumps(data, indent=1) + "\n")
        status = "error: " + data["error"]["type"] if "error" in data else "ok"
        print(f"{name}: {status}")


if __name__ == "__main__":
    main()
