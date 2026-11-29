# SPDX-License-Identifier: MIT
"""Extract locally owned CUDA programs for the offscreen 310.9.1 phase comparison.

Usage: python extract-dlssg-phase-controls.py nvngx_dlssg.dll scratch_directory
Requires pefile and lz4. Outputs contain provider code and stay outside Git.
"""

import argparse
import re
import struct
from pathlib import Path

import lz4.block
import pefile


def kernel_descriptors(pe, image):
    base = pe.OPTIONAL_HEADER.ImageBase

    def name(address):
        offset = pe.get_offset_from_rva(address - base)
        value = image[offset:offset + 96].split(b"\0", 1)[0]
        return value if re.fullmatch(rb"[A-Za-z0-9_]+", value) else b""

    for marker in re.finditer(b"P\xedU\xba", image):
        start = marker.start()
        address = base + pe.get_rva_from_offset(start)
        for pointer in re.finditer(re.escape(struct.pack("<Q", address)), image):
            field = pointer.start()
            try:
                label = name(struct.unpack_from("<Q", image, field - 8)[0])
                entry = name(struct.unpack_from("<Q", image, field + 16)[0])
            except (pefile.PEFormatError, struct.error):
                continue
            if not label or entry != b"Kernel_" + label:
                continue
            header, size = struct.unpack_from("<HQ", image, start + 6)
            if header != 16 or start + header + size > len(image):
                raise ValueError(f"Invalid fatbinary for {label!r}")
            yield label.decode("ascii"), image[start:start + header + size]
            break


def unpack_ptx(entry):
    header, _, compressed = struct.unpack_from("<IQI", entry, 4)
    raw_size = struct.unpack_from("<Q", entry, 56)[0]
    return lz4.block.decompress(entry[header:header + compressed], uncompressed_size=raw_size)


def verify_mask(entry):
    # Each byte comes from the kernel's 0/1 depth-coverage comparison. Only
    # the branch predicate is observable after this straight-line subgraph.
    import z3

    text = unpack_ptx(entry).decode("ascii").split("ld.shared.u8 ", 1)[1]
    body, branch = ("ld.shared.u8 " + text).split("bra ", 1)
    if not branch:
        raise ValueError("Missing OutputPull branch")
    mask = [z3.Bool(f"mask_{i}") for i in range(25)]
    expected = z3.And(*(
        z3.Or(*(mask[(y + dy)*5 + x + dx] for dy in range(3) for dx in range(3)))
        for y in range(3) for x in range(3)
    ))
    registers = {}
    shared_base = None
    for line in body.splitlines():
        line = line.strip().rstrip(";")
        if not line or line.startswith("//"):
            continue
        if line.startswith("@"):
            solver = z3.Solver()
            solver.add(registers[line[1:]] != expected)
            if solver.check() != z3.unsat:
                raise ValueError("OutputPull differs from the nine-window coverage rule")
            return
        op, operands = line.split(None, 1)
        dst, *args = operands.split(", ")
        if op == "ld.shared.u8":
            mem = re.fullmatch(r"\[(%r\d+)(?:\+(\d+))?\]", args[0])
            if not mem:
                raise ValueError(f"Unexpected shared address {args[0]}")
            if shared_base is not None and mem[1] != shared_base:
                raise ValueError("Shared tile base changed inside OutputPull predicate")
            shared_base = mem[1]
            y, x = divmod(int(mem[2] or "0"), 20)
            if x >= 5 or y >= 5:
                raise ValueError("Read outside the 5x5 neighborhood")
            registers[dst] = mask[y*5 + x]
        elif op == "or.b16":
            registers[dst] = z3.Or(*(registers[r] for r in args))
        elif op == "and.pred":
            registers[dst] = z3.And(*(registers[r] for r in args))
        elif (op, args[1:]) in (("and.b16", ["255"]), ("setp.ne.s16", ["0"])):
            registers[dst] = registers[args[0]]
        elif op == "selp.u16" and args[:2] == ["1", "0"]:
            registers[dst] = registers[args[2]]
        elif op not in ("mul.ftz.f32", "fma.rn.ftz.f32", "mov.f32"):
            raise ValueError(f"Unexamined instruction {line}")
    raise ValueError("OutputPull predicate missing")


def controls(binary, check_mask):
    programs = {}
    cursor = 16
    while cursor < len(binary):
        kind, _, header, size = struct.unpack_from("<HHIQ", binary, cursor)
        target = struct.unpack_from("<I", binary, cursor + 28)[0]
        end = cursor + header + size
        if header < 64 or end > len(binary):
            raise ValueError("Invalid CUDA entry bounds")
        if kind == 1 and target in (89, 120):
            if target in programs:
                raise ValueError(f"Ambiguous SM{target} PTX")
            programs[target] = binary[cursor:end]
        cursor = end

    ada, blackwell = programs[89], programs[120]
    if check_mask:
        verify_mask(ada)
        verify_mask(blackwell)
        print("Both OutputPull branches agree with the coverage rule for all 2^25 masks")
    ptx = unpack_ptx(blackwell)
    if ptx.count(b".target sm_120") != 1:
        raise ValueError("Unexpected PTX architecture directive")
    ptx = ptx.replace(b".target sm_120", b".target sm_89")
    padded = ptx + bytes(-len(ptx) % 8)
    ada_header = bytearray(ada[:struct.unpack_from("<I", ada, 4)[0]])
    struct.pack_into("<QI", ada_header, 8, len(padded), 0)
    struct.pack_into("<Q", ada_header, 40, 0x41)  # Uncompressed PTX, same Windows target.
    struct.pack_into("<Q", ada_header, 56, 0)

    def wrap(entry):
        return binary[:8] + struct.pack("<Q", len(entry)) + entry

    return wrap(ada), wrap(ada_header + padded)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("provider", type=Path)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("--check-mask", action="store_true", help="prove both inpainting predicates using z3-solver")
    args = parser.parse_args()
    image = args.provider.read_bytes()
    pe = pefile.PE(data=image, fast_load=True)
    programs = {}
    for name, fatbin in kernel_descriptors(pe, image):
        if name in programs:
            raise ValueError(f"Duplicate descriptor {name}")
        programs[name] = controls(fatbin, args.check_mask and name == "OutputPull")
    if len(programs) != 25 or "EstimateIntermMvecsScatter" not in programs:
        raise ValueError("Expected the 25 named programs of the 310.9.1 experiment")
    args.scratch.mkdir(parents=True, exist_ok=True)
    for name, (stock, reference) in programs.items():
        (args.scratch / (name + ".reference")).write_bytes(reference)
        if name == "EstimateIntermMvecsScatter":
            (args.scratch / (name + ".midpoint")).write_bytes(stock)
    print(f"Extracted {len(programs)} Blackwell reference programs and the original Ada scatter")


if __name__ == "__main__":
    main()
