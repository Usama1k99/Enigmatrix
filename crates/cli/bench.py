"""Compare engines: python bench.py [--mb 2048 | --batch 2048,9x150] [--threads 1,2,4,8,0] [--uncached] name=path ...

Prints the median time, speed, CPU time and peak memory of decrypting one file, or with
--encrypt of encrypting it. Every engine decrypts files that it made itself.
0 threads leaves the number to the engine. With --batch, decrypts several files with
one process each (--jobs at a time, the threads shared out or not) and, where the
engine has it, with its batch command. A name may end in environment variables
for that run, as in "test:NAME=1=path". "format=1" makes its files in that format.
"""
import argparse, json, os, statistics, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def run(command, env=None, stdin=None):
    """Seconds, user and system CPU seconds, peak MB."""
    begun = time.perf_counter()
    p = subprocess.Popen([str(c) for c in command], stdin=subprocess.PIPE if stdin else None, stdout=subprocess.DEVNULL, env={**os.environ, "ENIGMATRIX_KEY": "bench key", **(env or {})})
    if stdin:
        p.stdin.write(stdin.encode())
        p.stdin.close()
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


def random_file(path, mb):
    with open(path, "wb") as f:
        for _ in range(mb):
            f.write(os.urandom(1 << 20))


def show(rows, mb, width):
    print(f"{'':<{width}}{'time':>8}{'MB/s':>8}{'user':>8}{'system':>8}{'peak MB':>9}   slowest")
    for name, times in rows.items():
        took, user, kernel, peak = map(statistics.median, zip(*times))
        print(f"{name:<{width}}{took:>7.2f}s{mb / took:>8.0f}{user:>7.2f}s{kernel:>7.2f}s{peak:>9.0f}   {max(t[0] for t in times):.2f}s")


def compare(cases, rounds, before):
    """Run every case in each round, in alternating order."""
    times = {name: [] for name in cases}
    for i in range(rounds):
        for name in list(cases)[:: 1 if i % 2 == 0 else -1]:
            before()
            times[name].append(cases[name]())
    return times


def crypt(engine, mode, files, i, env, *more):
    """The command for one file. `files` is the folder of an engine."""
    source, target = (f"{files.parent}/{i}", f"{files}/{i}.new") if mode == "encrypt" else (f"{files}/{i}", f"{files}/{i}.out")
    form = ["--format", env["format"]] if mode == "encrypt" and "format" in env else []
    return [engine, mode, "-i", source, "-o", target, *form, *more]


def processes(engine, mode, files, count, jobs, threads, env):
    """One process per file. The memory is that of the largest `jobs` added up."""
    begun = time.perf_counter()
    with ThreadPoolExecutor(jobs) as pool:
        done = list(pool.map(lambda i: run(crypt(engine, mode, files, i, env, "--cores", threads), env), range(count)))
    peaks = sorted((r[3] for r in done), reverse=True)
    return time.perf_counter() - begun, sum(r[1] for r in done), sum(r[2] for r in done), sum(peaks[:jobs])


def batch(engine, mode, files, count, env):
    add = []
    for i in range(count):
        _, _, _, source, _, target, *form = crypt(engine, mode, files, i, env)
        add.append({"command": "add", "mode": mode, "input": source, "output": target, **({"format": int(form[1])} if form else {})})
    add = [json.dumps(command) for command in add]
    return run([engine, "batch"], env, "\n".join(add) + "\n")


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--mb", type=int, default=2048)
    a.add_argument("--encrypt", action="store_true")
    a.add_argument("--batch")
    a.add_argument("--jobs", type=int, default=4)
    a.add_argument("--threads", default="1,2,4,8,0")
    a.add_argument("--rounds", type=int, default=3)
    a.add_argument("--uncached", action="store_true")
    a.add_argument("--folder")
    a.add_argument("engines", nargs="+")
    a = a.parse_args()
    engines = []
    for engine in a.engines:
        name, path = engine.rsplit("=", 1)
        name, *env = name.split(":")
        engines.append((name, path, dict(v.split("=") for v in env)))
    mode = "encrypt" if a.encrypt else "decrypt"
    sizes = []
    for part in (a.batch or str(a.mb)).split(","):
        times, _, size = part.rpartition("x")
        sizes += [int(size)] * int(times or 1)

    with tempfile.TemporaryDirectory(dir=a.folder) as d:
        d, count = Path(d), len(sizes)
        for i, size in enumerate(sizes):
            random_file(d / str(i), size)
        for name, path, env in engines:
            (d / name).mkdir()
            for i in range(count):
                run(crypt(path, "encrypt", d / name, i, env), env)
                os.rename(d / name / f"{i}.new", d / name / str(i))

        def before():
            for old in [*d.glob("*/*.out"), *d.glob("*/*.new")]:
                old.unlink()
            if a.uncached:
                for file in [*d.glob("[0-9]*"), *d.glob("*/*")]:
                    if file.is_file():
                        forget(file)

        cores, cases = os.cpu_count(), {}
        for name, path, env in engines:
            if a.batch:
                share = max(1, cores // a.jobs)
                cases[f"{name}, {a.jobs} processes x {share} threads"] = lambda p=path, e=env, f=d / name, s=share: processes(p, mode, f, count, a.jobs, s, e)
                cases[f"{name}, {a.jobs} processes x {cores} threads"] = lambda p=path, e=env, f=d / name: processes(p, mode, f, count, a.jobs, cores, e)
                if b"batch" in subprocess.run([path, "--help"], capture_output=True).stdout:
                    cases = {k: v for k, v in cases.items() if "batch" in k}
                    cases[f"{name}, batch"] = lambda p=path, e=env, f=d / name: batch(p, mode, f, count, e)
        if not a.batch:
            for t in a.threads.split(","):
                for name, path, env in engines:
                    command = crypt(path, mode, d / name, 0, env, "--cores", t)
                    cases[f"{t if t != '0' else 'auto':<5}{name}"] = lambda c=command, e=env: run(c, e)
        print(f"{mode} {a.batch or a.mb} MB, {'uncached' if a.uncached else 'cached'}, {cores} cores")
        show(compare(cases, a.rounds, before), sum(sizes), max(map(len, cases)) + 1)


if __name__ == "__main__":
    main()
