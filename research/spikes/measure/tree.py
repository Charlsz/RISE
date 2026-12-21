# Runs a command and samples the RSS of the whole process tree (sum) every 10 ms.
import psutil, subprocess, sys, time
t=time.perf_counter(); p=subprocess.Popen(sys.argv[1:], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
root=psutil.Process(p.pid); peak=0; peak_n=0
while p.poll() is None:
    try:
        procs=[root]+root.children(recursive=True); s=0
        for q in procs:
            try: s+=q.memory_info().rss
            except psutil.Error: pass
        if s>peak: peak, peak_n = s, len(procs)
    except psutil.Error: pass
    time.sleep(0.01)
print(f"wall {time.perf_counter()-t:.2f}s  peak tree RSS {peak/2**20:.0f} MB  ({peak_n} processes at peak)  exit {p.returncode}")
