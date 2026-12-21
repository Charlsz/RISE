"""Download NASA CEA v3.3.4 (C API) for this platform and check its hashes.

Usage:  python tools/cea/fetch_cea.py [dest]      (default: vendor/cea)

Then either set RISE_CEA_DIR to that folder, or copy it as `cea/` next to the
rise executable. Without these files RISE uses its embedded tables (ADR-002/003).

Only the Windows hashes were recorded (ADR-003); on other platforms the files
are downloaded and their hashes printed, to be recorded on first use.
"""
import hashlib
import platform
import shutil
import sys
import urllib.request
from pathlib import Path

VERSION = "v3.3.4"
BASE = f"https://github.com/nasa/cea/releases/download/{VERSION}/"
DATA = {  # same on every platform
    "thermo.lib": ("cea-cli-windows-amd64-gfortran__thermo.lib",
                   "93ae62dbe49108a4d88992442c55a2d66587eb8813fb39430be3f2bdb5651116"),
    "trans.lib": ("cea-cli-windows-amd64-gfortran__trans.lib",
                  "c203d9330746405e1b57008cd697354745ab991694b4ca11ed556b18cb834111"),
}
LIBS = {
    ("Windows", "AMD64"): ("cea_bindc.dll", "cea-bindc-windows-amd64-ifx__build__source__bind__c__cea_bindc.dll",
                           "d572cd701454d368cd4f0636025862ad45c93a9996dac943ce8332ecdb41d1ec"),
    ("Linux", "x86_64"): ("libcea_bindc.so", "cea-bindc-linux-x86_64-gfortran__build__source__bind__c__libcea_bindc.so", None),
    ("Linux", "aarch64"): ("libcea_bindc.so", "cea-bindc-linux-aarch64-gfortran__build__source__bind__c__libcea_bindc.so", None),
    ("Darwin", "arm64"): ("libcea_bindc.dylib", "cea-bindc-macos-arm64-gfortran__build__source__bind__c__libcea_bindc.dylib", None),
    ("Darwin", "x86_64"): ("libcea_bindc.dylib", "cea-bindc-macos-x86_64-gfortran__build__source__bind__c__libcea_bindc.dylib", None),
}


def sha256(p: Path) -> str:
    return hashlib.sha256(p.read_bytes()).hexdigest()


def main() -> int:
    dest = Path(sys.argv[1] if len(sys.argv) > 1 else "vendor/cea")
    dest.mkdir(parents=True, exist_ok=True)
    key = (platform.system(), platform.machine())
    if key not in LIBS:
        print(f"No prebuilt NASA CEA library for {key}; RISE will use its tables.")
        return 1
    files = dict(DATA)
    name, asset, digest = LIBS[key]
    files[name] = (asset, digest)
    for local, (asset, digest) in files.items():
        out = dest / local
        if out.exists() and digest and sha256(out) == digest:
            print(f"ok      {out}")
            continue
        print(f"get     {BASE + asset}")
        with urllib.request.urlopen(BASE + asset) as r, open(out, "wb") as f:
            shutil.copyfileobj(r, f)
        got = sha256(out)
        if digest and got != digest:
            out.unlink()
            print(f"HASH MISMATCH for {local}: {got}")
            return 2
        print(f"{'ok' if digest else 'sha256'}  {out}  {got}")
    print(f"\nNASA CEA {VERSION} is in {dest.resolve()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
