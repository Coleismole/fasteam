"""Static, read-only PE inspection: architecture, exports, imports and interface-version strings.

Usage: python -I tools/peinfo.py <file.dll> [--strings REGEX]
Standard library only. It never loads or executes the target file.
"""
import re
import struct
import sys


def u16(b, o):
    return struct.unpack_from("<H", b, o)[0]


def u32(b, o):
    return struct.unpack_from("<I", b, o)[0]


class PE:
    def __init__(self, path):
        with open(path, "rb") as f:
            self.b = f.read()
        b = self.b
        pe = u32(b, 0x3C)
        if b[pe:pe + 4] != b"PE\0\0":
            raise ValueError("not a PE file")
        self.machine = {0x8664: "x64", 0x14C: "x86", 0xAA64: "arm64"}.get(u16(b, pe + 4), "?")
        nsec, optsz = u16(b, pe + 6), u16(b, pe + 20)
        opt = pe + 24
        self.plus = u16(b, opt) == 0x20B
        self.dirs = opt + (112 if self.plus else 96)
        self.sections = []
        for i in range(nsec):
            s = opt + optsz + i * 40
            name = b[s:s + 8].rstrip(b"\0").decode("latin1")
            vsz, va, rsz, raw = struct.unpack_from("<IIII", b, s + 8)
            self.sections.append((name, va, vsz, raw, rsz))

    def off(self, rva):
        for _, va, vsz, raw, rsz in self.sections:
            if va <= rva < va + max(vsz, rsz):
                return raw + rva - va
        return None

    def cstr(self, rva):
        o = self.off(rva)
        return self.b[o:self.b.index(b"\0", o)].decode("latin1")

    def exports(self):
        rva = u32(self.b, self.dirs)
        if not rva:
            return []
        o = self.off(rva)
        count, names = u32(self.b, o + 24), self.off(u32(self.b, o + 32))
        return [self.cstr(u32(self.b, names + 4 * i)) for i in range(count)]

    def _dlls(self, index, stride, name_at):
        rva = u32(self.b, self.dirs + 8 * index)
        out = []
        if rva:
            o = self.off(rva)
            while u32(self.b, o + name_at):
                out.append(self.cstr(u32(self.b, o + name_at)))
                o += stride
        return out

    def imports(self):
        return self._dlls(1, 20, 12)

    def delay_imports(self):
        return self._dlls(13, 32, 4)


def main():
    pe = PE(sys.argv[1])
    print("arch:", pe.machine)
    print("sections:", ", ".join(f"{n}={v / 1048576:.2f}MB" for n, _, v, _, _ in pe.sections))
    print("imports:", ", ".join(pe.imports()))
    print("delay imports:", ", ".join(pe.delay_imports()))
    exports = pe.exports()
    print(f"exports ({len(exports)}):")
    for e in exports:
        print("  ", e)
    if "--strings" in sys.argv:
        rx = re.compile(sys.argv[sys.argv.index("--strings") + 1].encode())
        found = {m.group().decode("latin1") for m in re.finditer(rb"[ -~]{5,}", pe.b) if rx.search(m.group())}
        print(f"matching strings ({len(found)}):")
        for s in sorted(found):
            print("  ", s[:160])


main()
