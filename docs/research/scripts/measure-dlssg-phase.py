# SPDX-License-Identifier: MIT
"""Compare the saved RGBA8 outputs of dlssg-phase-probe.cpp."""

import argparse
import math
from pathlib import Path

WIDTH, HEIGHT = 1280, 720


def read(directory, mode, scene, ui, frame, index):
    image = (directory / f"{mode}-{scene}-{ui}-{frame}-{index}.rgba").read_bytes()
    if len(image) != WIDTH * HEIGHT * 4:
        raise ValueError("Incomplete RGBA8 readback")
    return image


def different_pixels(a, b):
    if a == b:
        return 0
    return sum(x != y for x, y in zip(memoryview(a).cast("I"), memoryview(b).cast("I")))


def background_score(image, pattern, ui, frame, phase):
    arch = pattern == "arch"
    left = (480 if arch else 300) + (frame - 1 + phase) * (-9 if arch else 12)
    thickness = 3 if arch else 5
    false_red = background_error = background_pixels = 0
    for y in range(60, 660):
        edge = left + (int(60 * math.sin(y * 0.012)) if arch else 0)
        for x in range(math.floor(edge) - 12, math.ceil(edge) + thickness + 12):
            if edge <= x + 0.5 < edge + thickness or (ui == "hud" and 110 <= y < 118 and 345 <= x < 420):
                continue
            offset = (y * WIDTH + x) * 4
            r, g, b = image[offset:offset + 3]
            if arch and y < 360 + int(35 * math.sin(x * 0.065)):
                truth = (43, 83, 175)
            elif arch:
                truth = ((x*17 + y*3) % 99, 58 + (x*3 + y*19) % 131, (x*7 + y*13) % 61)
            else:
                truth = ((x*17 + y*3) % 97, (x*3 + y*19) % 101, (x*7 + y*13) % 113)
            background_pixels += 1
            false_red += r >= 170 and r > 1.4*g and r > 1.4*b
            background_error += max(abs(v - t) for v, t in zip((r, g, b), truth)) > 24
    return false_red, background_error, background_pixels


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    directory = parser.parse_args().directory
    for scene in ("pole", "arch"):
        for ui in ("scene", "hud"):
            stock_delta = reference_delta = midpoint_delta = 0
            for frame in (6, 7, 8):
                stock = read(directory, "stock2", scene, ui, frame, 1)
                stock_delta += different_pixels(stock, read(directory, "rsf2", scene, ui, frame, 1))
                if frame == 8:
                    print(scene, ui, "2x", background_score(stock, scene, ui, frame, 0.5))
                for index in (1, 2):
                    measured = read(directory, "rsf3", scene, ui, frame, index)
                    reference_delta += different_pixels(measured, read(directory, "reference3", scene, ui, frame, index))
                    midpoint_delta += different_pixels(measured, read(directory, "midpoint3", scene, ui, frame, index))
                    if frame == 8:
                        print(scene, ui, f"3x {index}/3", background_score(measured, scene, ui, frame, index/3))
            print(scene, ui, "changed pixels over frames 6-8",
                  f"stock2_vs_rsf2={stock_delta} reference3_vs_rsf3={reference_delta} midpoint3_vs_rsf3={midpoint_delta}")


if __name__ == "__main__":
    main()
