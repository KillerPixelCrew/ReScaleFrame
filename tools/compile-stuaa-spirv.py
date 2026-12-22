# SPDX-License-Identifier: MIT
"""Compiles STUAA's shaders to the SPIR-V the Vulkan path carries.

The Direct3D 12 path compiles the same sources at run time. Run this after every change of them, with
a DirectX Shader Compiler that has SPIR-V code generation:

    python tools/compile-stuaa-spirv.py path/to/dxc
"""
import pathlib
import subprocess
import sys
import tempfile

SOURCE = pathlib.Path(__file__).resolve().parent.parent / 'runtime/orchestrator/src/stuaa'
TARGET = SOURCE / 'spirv'
# Bindings in the order of the D3D12 descriptor table, then the constants (vulkan_stuaa.rs).
FLAGS = ['-spirv', '-T', 'cs_6_0', '-E', 'main', '-O3', '-D', 'VULKAN', '-fspv-target-env=vulkan1.0',
    '-fvk-t-shift', '0', '0', '-fvk-u-shift', '10', '0', '-fvk-b-shift', '14', '0']


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    text = {name: (SOURCE / f'{name}.hlsl').read_text(encoding='utf8') for name in ('common', 'link', 'gather')}
    TARGET.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as scratch:
        for name in ('link', 'gather'):
            source = pathlib.Path(scratch) / f'{name}.hlsl'
            source.write_text(text['common'] + text[name], encoding='utf8')
            for suffix, defines in (('', ['-D', 'PACKED']), ('-wide', [])):
                target = TARGET / f'{name}{suffix}.spv'
                subprocess.run([sys.argv[1], *FLAGS, *defines, str(source), '-Fo', str(target)], check=True)
                print(f'{target.name}: {target.stat().st_size} bytes')
    # FNV-1a over the sources; a unit test compares it.
    value = 0xCBF29CE484222325
    for byte in ''.join(text.values()).encode('utf8'):
        value = (value ^ byte) * 0x100000001B3 % 2**64
    (TARGET / 'sources.txt').write_text(f'{value:016x}\n', encoding='utf8', newline='\n')


if __name__ == '__main__':
    main()
