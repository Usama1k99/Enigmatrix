"""Compare engines: python bench.py [--mb 2048] [--threads 1,2,4,8,0] [--uncached] name=path ...

Prints the median time, speed, CPU time and peak memory of decrypting one file.
0 threads leaves the number to the engine. A name may end in environment variables
for that run, as in "test:NAME=1=path".
"""
import argparse, os, statistics, subprocess, sys, tempfile, time
from pathlib import Path


def run(command, env=None):
    """Seconds, user and system CPU seconds, peak MB."""
    begun = time.perf_counter()
    p = subprocess.Popen([str(c) for c in command], stdout=subprocess.DEVNULL, env={**os.environ, "ENIGMATRIX_KEY": "bench key", **(env or {})})
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes as w
        p.wait()
        took = time.perf_counter() - begun
        t = [w.FILETIME() for _ in range(4)]
        ctypes.windll.kernel32.GetProcessTimes(w.HANDLE(int(p._handle)), *map(ctypes.byref, t))
        kernel, user = ((x.dwHighDateTime << 32 | x.dwLowDateTime) / 1e7 for x in t[2:])
        class Memory(ctypes.Structure):
            _fields_ = [("cb", w.DWORD), ("faults", w.DWORD)] + [(n, ctypes.c_size_t) for n in ("peak", *"abcdefg")]
        m = Memory(cb=ctypes.sizeof(Memory))
        ctypes.windll.psapi.GetProcessMemoryInfo(w.HANDLE(int(p._handle)), ctypes.byref(m), m.cb)
        peak = m.peak / 2**20
    else:
        _, status, r = os.wait4(p.pid, 0)
        took = time.perf_counter() - begun
        p.returncode, user, kernel, peak = os.waitstatus_to_exitcode(status), r.ru_utime, r.ru_stime, r.ru_maxrss / 1024
    if p.returncode:
        sys.exit(f"{command} failed")
    return took, user, kernel, peak


def forget(path):
    """Drop a file from the system's cache."""
    if os.name == "nt":
        import ctypes
        open_file = ctypes.windll.kernel32.CreateFileW
        open_file.restype = ctypes.c_void_p
        handle = open_file(str(path), 0x80000000, 3, None, 3, 0x20000000, None)  # FILE_FLAG_NO_BUFFERING
        ctypes.windll.kernel32.CloseHandle(ctypes.c_void_p(handle))
    else:
        with open(path, "rb") as f:
            os.fsync(f.fileno())
            os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)


if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("--mb", type=int, default=2048)
    a.add_argument("--threads", default="1,2,4,8,0")
    a.add_argument("--rounds", type=int, default=3)
    a.add_argument("--uncached", action="store_true")
    a.add_argument("--folder")
    a.add_argument("engines", nargs="+")
    a = a.parse_args()
    with tempfile.TemporaryDirectory(dir=a.folder) as d:
        d = Path(d)
        with open(d / "plain", "wb") as f:
            for _ in range(a.mb):
                f.write(os.urandom(1 << 20))
        engines = [(name.split(":")[0], path, dict([v.split("=") for v in name.split(":")[1:]])) for name, path in (e.rsplit("=", 1) for e in a.engines)]
        run([engines[0][1], "encrypt", "-i", d / "plain", "-o", d / "enx"])
        os.remove(d / "plain")
        cases = [(e, int(t)) for t in a.threads.split(",") for e in range(len(engines))]
        times = {c: [] for c in cases}
        for i in range(a.rounds):
            for case in cases if i % 2 == 0 else cases[::-1]:
                if a.uncached:
                    forget(d / "enx")
                _, path, env = engines[case[0]]
                times[case].append(run([path, "decrypt", "-i", d / "enx", "-o", d / "out", "--cores", case[1]], env))
                os.remove(d / "out")
        print(f"{a.mb} MB, {'uncached' if a.uncached else 'cached'}, {os.cpu_count()} cores")
        print(f"{'threads':<8}{'engine':<14}{'time':>8}{'MB/s':>8}{'user':>8}{'system':>8}{'peak MB':>9}   slowest")
        for e, t in cases:
            took, user, kernel, peak = map(statistics.median, zip(*times[e, t]))
            print(f"{t or 'auto':<8}{engines[e][0]:<14}{took:>7.2f}s{a.mb / took:>8.0f}{user:>7.2f}s{kernel:>7.2f}s{peak:>9.0f}   {max(x[0] for x in times[e, t]):.2f}s")
