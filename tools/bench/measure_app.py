"""Measure rise-app against the budgets in docs/simulator/05-performance-budget.md.

    python tools/bench/measure_app.py [--exe target/release/rise-app.exe]

Needs psutil. Prints one JSON object and writes target/bench/app_budgets.json.
  B3 idle RAM: private bytes and working set after 6 s on a static tab
  B4 peak RAM: peak working set during the 3D benchmark
  B6 CPU: process CPU time / wall time during the 3D benchmark (60 fps, particles)
  B7 cold start: launch → first frame captured (--screenshot 0), upper bound
  B8 / B12: from the app's own --bench report (slider latency, frame times)
  B9 / B10: file sizes; B11: child processes while running
"""
import argparse
import json
import os
import pathlib
import subprocess
import sys
import time

import psutil

ROOT = pathlib.Path(__file__).resolve().parents[2]


def main() -> int:
    ap = argparse.ArgumentParser()
    exe_default = ROOT / "target" / "release" / ("rise-app.exe" if sys.platform == "win32" else "rise-app")
    ap.add_argument("--exe", default=str(exe_default))
    ap.add_argument("--bench-seconds", type=float, default=20.0)
    a = ap.parse_args()
    out_dir = ROOT / "target" / "bench"
    out_dir.mkdir(parents=True, exist_ok=True)
    res = {}

    # B7: cold start (best of 3, the first run warms the disk cache)
    starts = []
    for _ in range(3):
        t0 = time.perf_counter()
        subprocess.run([a.exe, "--tab", "transient", "--screenshot", "0", str(out_dir / "cold.png")], cwd=ROOT, check=True)
        starts.append((time.perf_counter() - t0) * 1e3)
    res["B7_cold_start_to_first_frame_ms"] = {"best": round(min(starts), 1), "runs": [round(s, 1) for s in starts]}

    # B3 + B11: idle on a static tab
    p = subprocess.Popen([a.exe, "--tab", "transient"], cwd=ROOT)
    ps = psutil.Process(p.pid)
    time.sleep(3.0)
    c0 = ps.cpu_times()
    time.sleep(6.0)
    c1 = ps.cpu_times()
    mi = ps.memory_info()
    res["B3_idle"] = {
        "working_set_mb": round(mi.rss / 2**20, 1),
        "private_mb": round(getattr(mi, "private", mi.vms) / 2**20, 1),
        "cpu_percent_of_one_core": round(((c1.user - c0.user) + (c1.system - c0.system)) / 6.0 * 100, 2),
        "threads": ps.num_threads(),
    }
    res["B11_child_processes"] = len(ps.children(recursive=True))
    p.terminate()
    p.wait()

    # B4, B6, B8, B12: the 3D benchmark
    report = out_dir / "app_bench.json"
    p = subprocess.Popen([a.exe, "--bench", str(a.bench_seconds), str(report)], cwd=ROOT)
    ps = psutil.Process(p.pid)
    time.sleep(3.0)  # skip startup
    c0, t0 = ps.cpu_times(), time.perf_counter()
    peak = 0
    peak_private = 0
    while p.poll() is None:
        try:
            m = ps.memory_info()
            peak = max(peak, m.rss)
            peak_private = max(peak_private, getattr(m, "private", m.vms))
            c1, t1 = ps.cpu_times(), time.perf_counter()
            mi = ps.memory_info()
        except psutil.NoSuchProcess:
            break
        time.sleep(0.1)
    res["B4_peak_private_mb"] = round(peak_private / 2**20, 1)
    res["B4_peak_working_set_mb_incl_shared_driver"] = round(max(peak, getattr(mi, "peak_wset", 0)) / 2**20, 1)
    res["B6_cpu_percent_of_one_core_at_60fps"] = round(((c1.user - c0.user) + (c1.system - c0.system)) / (t1 - t0) * 100, 1)
    res["app_bench"] = json.loads(report.read_text())
    res["B7_first_ui_call_ms"] = res["app_bench"]["first_ui_ms"]

    rel = pathlib.Path(a.exe).parent
    size = lambda f: f.stat().st_size if f.exists() else 0
    app_b = size(pathlib.Path(a.exe))
    cli_b = size(rel / ("rise.exe" if sys.platform == "win32" else "rise"))
    cea_b = sum(size(f) for f in (rel / "cea").glob("*")) if (rel / "cea").exists() else 0
    res["B9_binary_mb"] = {"rise-app": round(app_b / 2**20, 2), "rise": round(cli_b / 2**20, 2)}
    res["B10_install_mb"] = round((app_b + cli_b + cea_b) / 2**20, 2)
    res["machine"] = {"cpu": os.environ.get("PROCESSOR_IDENTIFIER", ""), "ram_gb": round(psutil.virtual_memory().total / 2**30, 1)}
    (out_dir / "app_budgets.json").write_text(json.dumps(res, indent=2))
    print(json.dumps(res, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
