"""Build the `rise` Python module (crates/rise-py) and put it in target/python/.

    python tools/py/build_rise_py.py
    set PYTHONPATH=target/python   (or add it to sys.path) and `import rise`

The module is built for the CPython stable ABI (abi3, Python >= 3.9), so one
build works for every Python version on this platform. No maturin needed.
"""
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]


def main() -> int:
    subprocess.run(["cargo", "build", "--release", "-p", "rise-py"], cwd=ROOT, check=True)
    rel = ROOT / "target" / "release"
    if sys.platform == "win32":
        src, dst = rel / "rise.dll", "rise.pyd"
    elif sys.platform == "darwin":
        src, dst = rel / "librise.dylib", "rise.abi3.so"
    else:
        src, dst = rel / "librise.so", "rise.abi3.so"
    out = ROOT / "target" / "python"
    out.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, out / dst)
    print(f"built {out / dst}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
