"""Print the Steam-related environment a launched x64 game received. Read-only.

Usage: python -I tools/steamenv.py <pid>
Only use it on single-player games without anti-cheat that we launched ourselves.
Values that can identify an account are masked.
"""
import ctypes as c
import re
import sys
from ctypes import wintypes as w

k, nt = c.WinDLL("kernel32", use_last_error=True), c.WinDLL("ntdll")
k.OpenProcess.restype = w.HANDLE
k.OpenProcess.argtypes = [w.DWORD, w.BOOL, w.DWORD]
k.ReadProcessMemory.argtypes = [w.HANDLE, c.c_void_p, c.c_void_p, c.c_size_t, c.POINTER(c.c_size_t)]
nt.NtQueryInformationProcess.argtypes = [w.HANDLE, c.c_int, c.c_void_p, w.ULONG, c.c_void_p]

h = k.OpenProcess(0x1010, False, int(sys.argv[1]))  # QUERY_LIMITED_INFORMATION | VM_READ
if not h:
    sys.exit(f"cannot open process: {c.get_last_error()}")


def read(addr, n):
    b, got = c.create_string_buffer(n), c.c_size_t()
    if not k.ReadProcessMemory(h, addr, b, n, c.byref(got)):
        sys.exit(f"read failed: {c.get_last_error()}")
    return b.raw


info = (c.c_uint64 * 6)()
nt.NtQueryInformationProcess(h, 0, info, c.sizeof(info), None)
params = int.from_bytes(read(info[1] + 0x20, 8), "little")
env = int.from_bytes(read(params + 0x80, 8), "little")
size = int.from_bytes(read(params + 0x3F0, 8), "little")
for line in read(env, min(size, 1 << 20)).decode("utf-16le", "replace").split("\0"):
    name, _, value = line.partition("=")
    if re.search(r"steam|valve|overlay|^SDL_|VK_", name, re.I):
        safe = not re.search(r"user|account|id\b|folder|token", name, re.I) or name in ("SteamAppId", "SteamGameId", "SteamOverlayGameId")
        print(f"{name} = {value[:120] if safe else '<masked>'}")
