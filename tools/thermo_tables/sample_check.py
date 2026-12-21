"""Draw random off-grid CEA points to measure table interpolation error.

    python tools/thermo_tables/sample_check.py

Writes crates/rise-thermo/tests/data/cea_samples.json. The Rust test
`tests/accuracy.rs` interpolates the tables at the same points and checks
the error stays within the documented bounds. Fixed seed, so it's
reproducible.
"""

from __future__ import annotations

import json
import math
import random
import sys
from pathlib import Path

from rocketcea.cea_obj import CEA_Obj

sys.path.insert(0, str(Path(__file__).parent))
from gen_tables import EPS, PAIRS, PC_PA, PSIA_PER_PA, RANKINE_TO_KELVIN  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates" / "rise-thermo" / "tests" / "data" / "cea_samples.json"
PER_PAIR = 400


def main() -> None:
    rng = random.Random(20261220)
    samples = []
    for ox, fuel, mr_axis in PAIRS:
        cea = CEA_Obj(oxName=ox, fuelName=fuel)
        for _ in range(PER_PAIR):
            pc = math.exp(rng.uniform(math.log(PC_PA[0]), math.log(PC_PA[-1])))
            mr = rng.uniform(mr_axis[0], mr_axis[-1])
            eps = math.exp(rng.uniform(math.log(EPS[0]), math.log(EPS[-1])))
            pc_psia = pc * PSIA_PER_PA
            isp, _c, tc, mw, gam = cea.get_IvacCstrTc_ChmMwGam(Pc=pc_psia, MR=mr, eps=eps)
            mach = cea.get_MachNumber(Pc=pc_psia, MR=mr, eps=eps)
            samples.append({
                "oxidizer": ox, "fuel": fuel, "pc_pa": pc, "mr": mr, "eps": eps,
                "gamma": float(gam), "mw": float(mw), "tc_k": float(tc) * RANKINE_TO_KELVIN,
                "isp_vac_s": float(isp), "exit_mach": float(mach),
            })
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({"seed": 20261220, "per_pair": PER_PAIR, "samples": samples}) + "\n")
    print(f"wrote {len(samples)} samples to {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
