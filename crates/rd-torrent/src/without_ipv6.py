"""Runs a program that cannot create an IPv6 socket, as on a kernel with ipv6.disable=1.

Usage: python3 without_ipv6.py <program> [argument...]

A seccomp filter of this process answers socket(AF_INET6, ...) with EAFNOSUPPORT and lets every
other call through; the program started in its place keeps it. No privilege is needed, and nothing
outside this process changes.
"""

import ctypes
import os
import platform
import struct
import sys

PR_SET_NO_NEW_PRIVS = 38
PR_SET_SECCOMP = 22
SECCOMP_MODE_FILTER = 2
AF_INET6 = 10
EAFNOSUPPORT = 97
# The number of socket(2); the program runs on the machine's own architecture.
SOCKET = {"x86_64": 41, "aarch64": 198}[platform.machine()]

LOAD = 0x20  # BPF_LD | BPF_W | BPF_ABS
JUMP_EQUAL = 0x15  # BPF_JMP | BPF_JEQ | BPF_K
RETURN = 0x06  # BPF_RET | BPF_K
FILTER = [
    (LOAD, 0, 0, 0),  # the call's number
    (JUMP_EQUAL, 0, 3, SOCKET),
    (LOAD, 0, 0, 16),  # its first argument, the address family
    (JUMP_EQUAL, 0, 1, AF_INET6),
    (RETURN, 0, 0, 0x00050000 | EAFNOSUPPORT),  # SECCOMP_RET_ERRNO
    (RETURN, 0, 0, 0x7FFF0000),  # SECCOMP_RET_ALLOW
]


class Program(ctypes.Structure):
    _fields_ = [("length", ctypes.c_ushort), ("filter", ctypes.c_char_p)]


code = b"".join(struct.pack("=HBBI", *step) for step in FILTER)
program = Program(len(FILTER), code)
libc = ctypes.CDLL(None, use_errno=True)
word = ctypes.c_ulong
for call in (
    (PR_SET_NO_NEW_PRIVS, word(1), word(0), word(0), word(0)),
    (PR_SET_SECCOMP, word(SECCOMP_MODE_FILTER), ctypes.byref(program), word(0), word(0)),
):
    if libc.prctl(*call) != 0:
        sys.exit(f"prctl({call[0]}): {os.strerror(ctypes.get_errno())}")
os.execvp(sys.argv[1], sys.argv[1:])
