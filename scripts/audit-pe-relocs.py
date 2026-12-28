#!/usr/bin/env python3
import struct
import sys

IMAGE_REL_BASED_HIGHLOW = 3
IMAGE_SCN_CNT_CODE = 0x00000020


def audit(path):
    data = open(path, "rb").read()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        raise SystemExit(f"FAIL: {path} is not a PE image")
    machine, nsec = struct.unpack_from("<HH", data, pe + 4)
    opt_size = struct.unpack_from("<H", data, pe + 20)[0]
    opt = pe + 24
    if machine != 0x8664 or struct.unpack_from("<H", data, opt)[0] != 0x20B:
        raise SystemExit(f"FAIL: {path} is not an x86-64 PE32+ image")
    reloc_rva, reloc_size = struct.unpack_from("<II", data, opt + 112 + 5 * 8)

    sections = []
    for i in range(nsec):
        off = opt + opt_size + i * 40
        name = data[off:off + 8].rstrip(b"\0").decode("ascii", "replace")
        vsize, va, raw_size, raw_ptr = struct.unpack_from("<IIII", data, off + 8)
        flags = struct.unpack_from("<I", data, off + 36)[0]
        sections.append((name, va, max(vsize, raw_size), raw_ptr, flags))

    def rva_to_offset(rva):
        for _, va, size, raw_ptr, _ in sections:
            if va <= rva < va + size:
                return rva - va + raw_ptr
        raise SystemExit(f"FAIL: {path} relocation directory RVA 0x{rva:x} is outside every section")

    code = [(name, va, size) for name, va, size, _, flags in sections if flags & IMAGE_SCN_CNT_CODE]
    bad = []
    if reloc_size:
        off = rva_to_offset(reloc_rva)
        end = off + reloc_size
        while off < end:
            page, block = struct.unpack_from("<II", data, off)
            if block < 8:
                break
            for k in range((block - 8) // 2):
                entry = struct.unpack_from("<H", data, off + 8 + 2 * k)[0]
                rva = page + (entry & 0xFFF)
                if entry >> 12 == IMAGE_REL_BASED_HIGHLOW and any(va <= rva < va + size for _, va, size in code):
                    bad.append(rva)
            off += block

    name = path.rsplit("/", 1)[-1]
    if bad:
        sample = ", ".join(f"0x{rva:x}" for rva in bad[:8])
        print(
            f"FAIL: {name} carries {len(bad)} 32-bit HIGHLOW base relocations inside x86-64 code ({sample}); "
            "ASLR rebasing corrupts these fields and the image crashes with 0xC0000005",
            file=sys.stderr,
        )
        return False
    print(f"  {name}: 0 HIGHLOW base relocations inside code sections")
    return True


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("usage: audit-pe-relocs.py <image.exe|image.dll>...")
    results = [audit(p) for p in sys.argv[1:]]
    sys.exit(0 if all(results) else 1)
