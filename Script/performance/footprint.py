"""Sample macOS physical footprint from desktop.cjs or an isolated Rust test binary."""

import ctypes
import json
import os
import resource
import select
import subprocess
import sys
import time


class Usage(ctypes.Structure):
    # rusage_info_v0 from the macOS SDK, sys/resource.h
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [
        (name, ctypes.c_uint64)
        for name in (
            "user", "system", "wakeups", "interrupts", "pageins", "wired",
            "resident", "footprint", "started", "exited",
        )
    ]


read_usage = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True).proc_pid_rusage
read_usage.argtypes = (ctypes.c_int, ctypes.c_int, ctypes.POINTER(Usage))
read_usage.restype = ctypes.c_int


def footprint(pid):
    data = Usage()
    if read_usage(pid, 0, ctypes.byref(data)) != 0:
        raise OSError(ctypes.get_errno(), "Cannot read renderer usage")
    return data.footprint / (1024 ** 2)


def sample_browser():
    header = json.loads(sys.stdin.readline())
    pids = header["renderers"]
    print(json.dumps(header), flush=True)
    samples = []
    start = time.monotonic()
    while True:
        samples.append(sum(footprint(pid) for pid in pids))
        if not select.select([sys.stdin], [], [], 0.025)[0]:
            continue
        line = sys.stdin.readline()
        if not line:
            raise RuntimeError("Incomplete desktop measurement")
        record = json.loads(line)
        print(json.dumps(record), flush=True)
        if record["phase"] == "filter":
            break
    print(json.dumps({
        "seconds": round(time.monotonic() - start, 3),
        "samples": len(samples),
        "initialMiB": round(samples[0], 2),
        "meanMiB": round(sum(samples) / len(samples), 2),
        "peakMiB": round(max(samples), 2),
    }))


def sample_rust(command):
    """Time a single ignored test, including setup and assertions, outside Cargo."""
    active = []
    retained = []
    retained_until = 0.0
    pending = b""
    start = time.monotonic()
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0) as proc:
        while True:
            try:
                mib = footprint(proc.pid)
            except OSError as error:
                if proc.poll() is None:
                    raise error
                break
            if mib:
                active.append(mib)
                if time.monotonic() < retained_until:
                    retained.append(mib)
            if select.select([proc.stdout], [], [], 0.025)[0]:
                chunk = os.read(proc.stdout.fileno(), 8192)
                if not chunk:
                    break
                pending += chunk
                while b"\n" in pending:
                    line, pending = pending.split(b"\n", 1)
                    print(line.decode())
                    if b"retained_hot_ready" in line:
                        retained_until = time.monotonic() + 4.9
        proc.wait()
        if proc.returncode:
            raise SystemExit(proc.returncode)
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    print(json.dumps({
        "seconds": round(time.monotonic() - start, 3),
        "cpuMs": round((usage.ru_utime + usage.ru_stime) * 1000, 2),
        "samples": len(active), "meanMiB": round(sum(active) / len(active), 2),
        "peakMiB": round(max(active), 2),
        "retainedMiB": round(sum(retained) / len(retained), 2) if retained else None,
    }))


if __name__ == "__main__":
    if len(sys.argv) > 1:
        sample_rust(sys.argv[1:])
    else:
        sample_browser()
