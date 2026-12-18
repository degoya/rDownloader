#!/usr/bin/env python3
"""Writes a small PE file for scripts/tests/pe-imports.sh (RD-1590-11; copied from rMail's,
RM-030-006): headers, one section, an import, a delay import and a load configuration directory,
and not one instruction.

    pe_fixture.py <out> [--flags 0x800] [--no-config] [--short-config] [--pe32]
                        [--import <dll>]... [--delay <dll>]...
"""

import argparse
import struct

ADDRESS, RAW = 0x1000, 0x400

parser = argparse.ArgumentParser()
parser.add_argument("out")
parser.add_argument("--flags", type=lambda text: int(text, 0), default=0)
parser.add_argument("--no-config", action="store_true")
parser.add_argument("--short-config", action="store_true")
parser.add_argument("--pe32", action="store_true")
parser.add_argument("--import", dest="linked", action="append", default=[])
parser.add_argument("--delay", dest="delayed", action="append", default=[])
options = parser.parse_args()

body = bytearray()


def put(data):
    """Appends `data` to the section; its address."""
    address = ADDRESS + len(body)
    body.extend(data)
    return address


def table(names, row):
    """A directory of `names`, closed by an empty row; (address, size)."""
    if not names:
        return (0, 0)
    rows = [row(put(name.encode() + b"\0")) for name in names]
    rows.append(bytes(len(rows[0])))
    data = b"".join(rows)
    return (put(data), len(data))


linked = table(options.linked, lambda name: struct.pack("<IIIII", 1, 0, 0, name, 1))
delayed = table(options.delayed, lambda name: struct.pack("<8I", 1, name, 0, 0, 0, 0, 0, 0))
config = (0, 0)
if not options.no_config:
    at = 0x36 if options.pe32 else 0x4E
    length = at if options.short_config else 0x140
    load = bytearray(0x140)
    struct.pack_into("<I", load, 0, length)
    struct.pack_into("<H", load, at, options.flags)
    config = (put(load), length)

directories = [(0, 0)] * 16
directories[1], directories[10], directories[13] = linked, config, delayed
optional = bytearray(96 if options.pe32 else 112)
struct.pack_into("<H", optional, 0, 0x10B if options.pe32 else 0x20B)
struct.pack_into("<I", optional, 60, RAW)
struct.pack_into("<I", optional, len(optional) - 4, 16)
for entry in directories:
    optional += struct.pack("<II", *entry)
head = bytearray(b"MZ".ljust(0x3C, b"\0") + struct.pack("<I", 0x40))
head += b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, len(optional), 0x22)
head += optional
head += b".rdata\0\0" + struct.pack("<IIII", len(body), ADDRESS, len(body), RAW) + bytes(16)
with open(options.out, "wb") as file:
    file.write(head.ljust(RAW, b"\0") + body)
