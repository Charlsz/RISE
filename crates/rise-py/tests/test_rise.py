"""Tests for the `rise` Python module. Build it first:

    python tools/py/build_rise_py.py
    python -m pytest crates/rise-py/tests
"""
import json
import math
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "target" / "python"))

import rise  # noqa: E402

CFG = str(ROOT / "configs" / "engines" / "pressure_fed_test.yaml")


def test_simulate_matches_the_cli_json():
    r = rise.simulate(CFG, thermo="tables")
    cli = ROOT / "target" / "release" / ("rise.exe" if sys.platform == "win32" else "rise")
    out = ROOT / "target" / "py_test_cli.json"
    subprocess.run([str(cli), "--config", CFG, "--thermo", "tables", "--no-plots", "--json", str(out)],
                   check=True, capture_output=True)
    c = json.loads(out.read_text(encoding="utf-8"))
    assert r["steady"] == c["steady"]
    assert r["nozzle"] == c["nozzle"]
    assert r["thermo_source"] == "built-in CEA tables"


def test_yaml_text_and_errors():
    text = pathlib.Path(CFG).read_text(encoding="utf-8")
    assert rise.simulate(text, thermo="tables")["steady"]["thrust_n"] > 0
    bad = text.replace("chamber_pressure_pa: 2000000.0", "chamber_pressure_pa: -1")
    try:
        rise.simulate(bad, thermo="tables")
    except ValueError as e:
        assert "chamber_pressure_pa" in str(e)
    else:
        raise AssertionError("invalid config accepted")


def test_sweep_reports_invalid_points_as_nan():
    s = rise.sweep(CFG, "eps", [3.0, 8.0, 16.0], thermo="tables")
    assert math.isnan(s["vacuum_specific_impulse_s"][0]) and "4–100" in s["errors"][0]
    assert s["vacuum_specific_impulse_s"][2] > s["vacuum_specific_impulse_s"][1]
    assert s["expansion_ratio"] == [3.0, 8.0, 16.0]


def test_monte_carlo_is_reproducible():
    a = rise.monte_carlo(CFG, [("pc", 0.02), ("mr", 0.02)], n=200, seed=5, thermo="tables")
    b = rise.monte_carlo(CFG, [("pc", 0.02), ("mr", 0.02)], n=200, seed=5, thermo="tables")
    assert a["thrust_n"] == b["thrust_n"] and len(a["thrust_n"]) == 200 - a["rejected"]
    assert len(a["input_chamber_pressure_pa"]) == len(a["thrust_n"])


def test_optimizer_and_atmosphere():
    o = rise.optimize_expansion(CFG, top_km=30, thermo="tables")
    assert 6.0 < o["expansion_ratio"] < 200.0 and o["evaluations"] == len(o["history_expansion_ratio"])
    p, t, rho = rise.atmosphere(11000.0)
    # geometric 11 km (geopotential 10.981 km): US Standard Atmosphere 1976 table
    assert abs(p - 22700.0) < 1.0 and abs(t - 216.77) < 0.01
    alt = rise.altitude(CFG, top_km=30, n=7, thermo="tables")
    assert alt["altitude_m"][-1] == 30000.0 and alt["thrust_n"][-1] > alt["thrust_n"][0]
