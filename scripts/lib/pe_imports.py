#!/usr/bin/env python3
"""The DLLs a Windows program is linked against, and where its loader may look for them
(RD-1590-11), read from the built PE file; no Windows and no toolchain needed. Copied from rMail's
scripts/lib/pe_imports.py (RM-030-006) and adapted: rDownloader's inventory and names.

    pe_imports.py <exe>...           lists each file's DependentLoadFlags and its DLLs
    pe_imports.py --check <exe>...   fails unless every file has DependentLoadFlags 0x800 (the
                                     linker's /DEPENDENTLOADFLAG:0x800, System32 alone) and
                                     imports nothing but SYSTEM32 below

A DLL that is not in SYSTEM32 stops the packaging: with the flag a program linked against
anything outside System32 does not start, and a new name belongs into the inventory of
job RD-1590-11 first. The list cannot prove that a name is in System32 on the
person's Windows; that is why a name gets in by hand. What a program loads while it runs
(LoadLibrary) is not in any table of the file and not seen here.
"""

import struct
import sys

LOAD_LIBRARY_SEARCH_SYSTEM32 = 0x800
# The API sets: names the loader maps to a DLL of Windows itself, never to a file beside the exe.
API_SETS = ("api-ms-win-", "ext-ms-win-")
# What rdownloader.exe and rdownloader-capture.exe are linked against (the 1.58.0 test package of
# 2026-12, inventory in docs/roadmap/jobs/1590-11-schutz-gegen-untergeschobene-dlls.md). The C
# runtime is linked in (+crt-static, .cargo/config.toml), so no vcruntime140.dll.
SYSTEM32 = frozenset(
    """
    advapi32.dll bcrypt.dll bcryptprimitives.dll combase.dll comctl32.dll crypt32.dll gdi32.dll
    iphlpapi.dll kernel32.dll msimg32.dll ntdll.dll ole32.dll oleaut32.dll powrprof.dll secur32.dll
    shell32.dll user32.dll ws2_32.dll
    """.split()
)
# Bounds for a file nobody vouches for: its size, the DLLs of a table, a name's length.
MAX_FILE = 1 << 30
MAX_DLLS = 512
MAX_NAME = 256


class NotPe(Exception):
    """The file is no PE program this can read; the text says why."""


class Program:
    """The parts of a PE file that name DLLs."""

    def __init__(self, data):
        self.data = data
        if data[:2] != b"MZ":
            raise NotPe("no MZ header")
        header = self.number("<I", 0x3C)
        if data[header : header + 4] != b"PE\0\0":
            raise NotPe("no PE header")
        sections = self.number("<H", header + 6)
        optional_size = self.number("<H", header + 20)
        optional = header + 24
        magic = self.number("<H", optional)
        if magic not in (0x10B, 0x20B):
            raise NotPe(f"unknown optional header {magic:#x}")
        self.wide = magic == 0x20B
        self.headers_size = self.number("<I", optional + 60)
        count = self.number("<I", optional + (108 if self.wide else 92))
        table = optional + (112 if self.wide else 96)
        self.directories = [
            struct.unpack("<II", self.take(table + 8 * index, 8)) for index in range(min(count, 16))
        ]
        self.sections = [
            struct.unpack("<IIII", self.take(optional + optional_size + 40 * index + 8, 16))
            for index in range(sections)
        ]

    def take(self, offset, length):
        part = self.data[offset : offset + length]
        if offset < 0 or len(part) != length:
            raise NotPe(f"cut off at {offset:#x}")
        return part

    def number(self, form, offset):
        return struct.unpack(form, self.take(offset, struct.calcsize(form)))[0]

    def offset(self, address):
        """Where the relative virtual address lies in the file."""
        if address < self.headers_size:
            return address
        for _, start, raw_size, raw in self.sections:
            if start <= address < start + raw_size:
                return raw + address - start
        raise NotPe(f"address {address:#x} is in no section")

    def directory(self, index):
        address, size = self.directories[index] if index < len(self.directories) else (0, 0)
        return (self.offset(address), size) if address and size else None

    def name(self, address):
        start = self.offset(address)
        end = self.data.find(b"\0", start, start + MAX_NAME)
        if end <= start:
            raise NotPe("a DLL without a readable name")
        return self.data[start:end].decode("ascii", "backslashreplace").lower()

    def dlls(self, index, entry_size, name_at):
        """The DLL names of the import (1) or the delay import (13) directory."""
        found = self.directory(index)
        names = []
        if found is None:
            return names
        for entry in range(MAX_DLLS):
            row = self.take(found[0] + entry * entry_size, entry_size)
            if not any(row):
                return names
            names.append(self.name(struct.unpack_from("<I", row, name_at)[0]))
        raise NotPe(f"more than {MAX_DLLS} DLLs")

    def imports(self):
        return self.dlls(1, 20, 12)

    def delay_imports(self):
        return self.dlls(13, 32, 4)

    def dependent_load_flags(self):
        """The load configuration's DependentLoadFlags; 0 where it has none."""
        found = self.directory(10)
        if found is None:
            return 0
        at = 0x4E if self.wide else 0x36
        # The structure says its own length; an older one ends before the field.
        if self.number("<I", found[0]) < at + 2:
            return 0
        return self.number("<H", found[0] + at)


def read(path):
    with open(path, "rb") as file:
        data = file.read(MAX_FILE + 1)
    if len(data) > MAX_FILE:
        raise NotPe("larger than 1 GiB")
    return Program(data)


def faults(program):
    flags = program.dependent_load_flags()
    if flags != LOAD_LIBRARY_SEARCH_SYSTEM32:
        yield f"DependentLoadFlags is {flags:#x}, not 0x800 (/DEPENDENTLOADFLAG, the binaries' build.rs)"
    for name in program.imports() + program.delay_imports():
        if name not in SYSTEM32 and not name.startswith(API_SETS):
            yield f"imports {name}, which is not in the inventory of System32 DLLs (RD-1590-11)"


def main(arguments):
    check = arguments[:1] == ["--check"]
    paths = arguments[1:] if check else arguments
    if not paths or paths[0].startswith("-"):
        print("usage: pe_imports.py [--check] <exe>...", file=sys.stderr)
        return 2
    status = 0
    for path in paths:
        try:
            program = read(path)
            found = list(faults(program)) if check else []
            flags, linked, delayed = (
                program.dependent_load_flags(), program.imports(), program.delay_imports(),
            )
        except (NotPe, OSError) as error:
            print(f"!! {path}: {error}", file=sys.stderr)
            status = 1
            continue
        for fault in found:
            print(f"!! {path}: {fault}", file=sys.stderr)
            status = 1
        if check:
            if not found:
                print(f"{path}: DependentLoadFlags 0x800, {len(linked) + len(delayed)} DLLs, all known")
            continue
        print(f"{path}: DependentLoadFlags {flags:#x}")
        for name in sorted(set(linked)):
            print(f"  {name}")
        for name in sorted(set(delayed)):
            print(f"  {name} (delay-loaded)")
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
