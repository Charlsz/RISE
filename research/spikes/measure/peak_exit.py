"""Run a command and report its exact peak working set and peak private bytes.

Windows keeps these counters after a process exits, as long as a handle is
open, so this is exact even for runs far shorter than any sampling interval.
It covers only the process itself (not children); tree.py covers trees.

    python peak_exit.py <command> [args...]
"""
import ctypes
import ctypes.wintypes as w
import subprocess
import sys
import time


class PMC(ctypes.Structure):
    _fields_ = [("cb", w.DWORD), ("PageFaultCount", w.DWORD)] + [
        (n, ctypes.c_size_t)
        for n in ("PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
                  "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage",
                  "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage")
    ]


get_info = ctypes.windll.psapi.GetProcessMemoryInfo
get_info.argtypes = [w.HANDLE, ctypes.POINTER(PMC), w.DWORD]
get_info.restype = w.BOOL

t = time.perf_counter()
p = subprocess.Popen(sys.argv[1:], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
p.wait()
wall = time.perf_counter() - t
c = PMC()
c.cb = ctypes.sizeof(c)
if not get_info(int(p._handle), ctypes.byref(c), c.cb):  # noqa: SLF001
    raise OSError(ctypes.get_last_error())
print(f"wall {wall*1e3:.1f} ms  peak working set {c.PeakWorkingSetSize/2**20:.1f} MB  "
      f"peak private {c.PeakPagefileUsage/2**20:.1f} MB  exit {p.returncode}")
