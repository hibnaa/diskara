"""Fail when a Windows program needs the Visual C++ runtime, which a clean system lacks.

Usage: python tools/check_imports.py [PROGRAM]. Reads normal and delayed imports."""
import re
import struct
import sys
from pathlib import Path

RUNTIME = re.compile(r"(vcruntime|msvcp|concrt|vcomp|msvcr)\d+", re.I)


def imports(data):
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[:2] != b"MZ" or data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("not a Windows program")
    count, optional_size = struct.unpack_from("<H12xH", data, pe + 6)
    optional = pe + 24
    wide = struct.unpack_from("<H", data, optional)[0] == 0x20B
    directories = optional + (112 if wide else 96)
    sections = [struct.unpack_from("<IIII", data, optional + optional_size + 40 * i + 8)
                for i in range(count)]

    def offset(address):
        for size, start, raw_size, raw in sections:
            if start <= address < start + max(size, raw_size):
                return address - start + raw
        raise ValueError(f"address {address:#x} is outside of all sections")

    # Directory entry, size of a descriptor and position of the name in it.
    for entry, step, name_at in ((1, 20, 12), (13, 32, 4)):
        table = struct.unpack_from("<I", data, directories + 8 * entry)[0]
        if not table:
            continue
        at = offset(table)
        while name := struct.unpack_from("<I", data, at + name_at)[0]:
            start = offset(name)
            yield data[start:data.index(b"\0", start)].decode("ascii")
            at += step


path = Path(sys.argv[1] if len(sys.argv) > 1 else "target/release/diskara.exe")
found = sorted(set(imports(path.read_bytes())), key=str.lower)
print(f"{path} imports {len(found)} libraries: {', '.join(found)}")
if not found:
    sys.exit("no imports found, the check cannot be trusted")
if runtime := [name for name in found if RUNTIME.match(name)]:
    sys.exit(f"needs the Visual C++ runtime: {', '.join(runtime)}")
