"""Measure the real window on the real fixed disks.

python tests/perf_app.py [BINARY] [--gpu|--cpu] [--data DIR]

The first run with an empty DIR builds the index; later runs load it."""
import argparse
import ctypes
import re
import tempfile
from ctypes import wintypes
from pathlib import Path
from time import monotonic, sleep

import win32api
import win32process

from drive import Window


class Memory(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
        (n, ctypes.c_size_t) for n in ("peak", "resident", "a", "b", "c", "d", "e", "f", "private")]


def usage(handle):
    m = Memory(cb=ctypes.sizeof(Memory))
    ctypes.windll.psapi.GetProcessMemoryInfo(wintypes.HANDLE(int(handle)), ctypes.byref(m), m.cb)
    t, io = win32process.GetProcessTimes(handle), win32process.GetProcessIoCounters(handle)
    return ((t["KernelTime"] + t["UserTime"]) / 1e7, m.resident / 2**20, m.private / 2**20,
            m.peak / 2**20, io["ReadTransferCount"] / 2**20, io["WriteTransferCount"] / 2**20)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("binary", nargs="?", default="target/release/diskara.exe")
    p.add_argument("--gpu", action="store_true")
    p.add_argument("--cpu", action="store_true")
    p.add_argument("--data", default=str(Path(tempfile.gettempdir()) / "diskara-perf"))
    p.add_argument("--shot")
    p.add_argument("--idle", type=float, default=20)
    a = p.parse_args()
    args = ["--gpu"] * a.gpu + ["--cpu"] * a.cpu
    with Window(a.binary, a.data, *args) as w:
        print(f"window after {monotonic() - w.started:.2f} s (includes up to 0.1 s of polling)")
        h = win32api.OpenProcess(0x410, False, w.process.pid)
        ready = w.wait(lambda s: re.search(r"[\d.,]{7,}", s) and "taran" not in s and "scan" not in s,
                       "finished index", timeout=300)
        print(f"index ready after {monotonic() - w.started:.2f} s: {ready}")
        sleep(5)
        before, start = usage(h), monotonic()
        sleep(a.idle)
        after, seconds = usage(h), monotonic() - start
        print(f"idle {seconds:.0f} s: {100 * (after[0] - before[0]) / seconds:.2f} % of one core, "
              f"resident {after[1]:.0f} MiB, private {after[2]:.0f} MiB, peak {after[3]:.0f} MiB, "
              f"read {after[4] - before[4]:.2f} MiB, written {after[5] - before[5]:.2f} MiB")
        if a.shot:
            w.image(a.shot)
        w.close()


main()
