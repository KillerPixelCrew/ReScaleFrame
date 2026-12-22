# STUAA

STUAA is ReScaleFrame's own temporal upscaler and antialiasing. It needs no vendor file and no particular
card, so nobody has to take FSR or XeSS. It grows out of STAA (Stable Temporal Antialiasing), which the
author of this repository made for another project of theirs, VulkanStory. STAA's idea is kept: the last
frames stay each on its own, nothing that was shown feeds back, and a fault is gone when its frame is.

It runs on Direct3D 12, on Direct3D 11 and OpenGL through the bridge to Direct3D 12 that FSR and XeSS
use, and on Vulkan. At full size it is antialiasing alone. No game has been run with it yet, and the bridge
paths have not been run at all. Everything below was measured with the [bench](../tests/upscaling/README.md), on made scenes.

## How it works

Two compute passes, in `runtime/orchestrator/src/stuaa/`:

1. **`link.hlsl`, in render size.** Keeps the new frame's colour as it was drawn, without filtering it.
   Beside each sample it keeps what the sample knows of its surface: how it moved, how near it is, how
   bright the same surface is around it and how much that varies, and what the host's masks say.
2. **`gather.hlsl`, in output size.** Each output pixel walks back through the kept frames. In every
   frame it takes the one sample nearest to its place, weighs it by the real distance
   (`exp(-5 d^2)` in output pixels, wider above twice the size), and follows that sample's motion to the
   frame before. Only the place moves along. No picture is ever filtered twice.

What decides whether a sample counts:

- **The same surface** is recognised by nearness (one over the depth), which changes evenly over a plane,
  so its slope says how far samples of one surface may differ.
- **Another surface in the way** is left out, and the walk goes on beside or behind it. So a ball behind
  a fence keeps its history through the wires.
- **What moves together** counts together whatever its depth, so a wire that only some jitter places hit
  covers its share of the pixel in every frame.
- **Edges that move over something else** are walked twice, once with each surface's own motion. The first
  walk gives how much of the pixel the front covers, the second what is behind it.
- **Light that changes at once** shows as a brightness the detail around does not explain. Such samples
  are brought to the brightness of now and count a fifth.
- **Uncovered places** have few samples. There the new frame's nine nearest samples smooth the result.
- **Bright points** weigh `1 / (1 + 0.2 b)`, so they do not flicker much and still stay bright.

A value that is no number is taken as black and lasts as long as its frame.

## What an integration hands in

Nothing beyond what DLSS, FSR and XeSS already get: colour, depth, motion with its scale, jitter in
render pixels, near and far plane, and the reset flag. Backend id `RSF_SR_STUAA` (8).

| Input | Use |
| --- | --- |
| Exposure texture, pre-exposure | Optional. The brightness where bright points and changes of light are judged. Without a texture the colour is taken to be about display bright after its pre-exposure. A changing pre-exposure cancels out. |
| Reactive mask | Optional, 0 to 0.9: react faster here. At 0.9 the past is ignored. |
| Transparency mask | Optional, counts half as much. |
| `bias_current_color` | Optional, 0 to 1: ignore the past here. |

`vendor_sampling` gives the jitter pattern and texture bias: 8 places at full size and 16 when upscaling,
as many as frames are kept, and `log2(render / output) - 0.5`. Another pattern works, since the real
place of every sample is used, but a still picture then flickers a little. Render sizes are those of FSR 1,
from 1.3 to 3 times, and any other size up to the output's. A render size that changes keeps its history as
long as it stays below the largest seen.

## Options

In the overlay for every host, applied at once and saved for all games
(`%LOCALAPPDATA%\ReScaleFrame\Diagnostics.ini`). In code: `rescaleframe/stuaa_settings.h`.

| Option | Default | What it does |
| --- | --- | --- |
| Kept frames | 0, automatic | 4 to 16. Fewer take less memory and time and react faster; more are smoother. |
| 16-bit colours | off | 64 instead of 32 bits a colour, a third more memory. The bench shows next to no gain. |
| Shows its sample count | off | Red pixels have one sample, green ones all. White marks edges walked twice. |

Memory is 12 bytes for each render pixel and kept frame:

| Output | 1 | 1.5 | 2 | 3 |
| --- | --- | --- | --- | --- |
| 2560x1440 | 360 MiB | 321 MiB | 180 MiB | 80 MiB |
| 3840x2160 | 765 MiB | 720 MiB | 405 MiB | 180 MiB |

## Measured

NVIDIA GeForce RTX 5080, driver 621.47, 22 December 2026. DLSS 310.9.16 with its default model, FSR 4.1.2
and 3.1.6 from FidelityFX SDK 2.4.0, XeSS 2.0.2, each through ReScaleFrame. FSR 4 runs through its INT8 path on this card, which costs it time a Radeon RX 9000
would not need. Lower is better throughout. *TAA* is a plain accumulated TAA written as a baseline.

Mean over nine scenes, error / flicker:

| Output, scale | STUAA | DLSS | FSR 4 | XeSS | FSR 3 | TAA |
| --- | --- | --- | --- | --- | --- | --- |
| 2560x1440, 1 | 3.11 / 2.61 | 3.86 / 2.26 | 4.65 / 2.39 | 5.31 / 2.56 | 4.58 / 2.73 | 7.21 / 3.14 |
| 2560x1440, 1.5 | 4.12 / 3.01 | 5.16 / 2.82 | 5.53 / 2.94 | 6.30 / 3.01 | 6.95 / 3.30 | 8.64 / 3.58 |
| 2560x1440, 2 | 4.52 / 3.50 | 4.83 / 2.96 | 6.19 / 3.30 | 6.73 / 3.33 | 8.29 / 3.56 | 9.79 / 3.89 |
| 2560x1440, 3 | 6.90 / 4.31 | 6.85 / 3.54 | 8.19 / 3.83 | 7.91 / 3.89 | 11.06 / 4.21 | 12.77 / 4.26 |
| 3840x2160, 1 | 2.84 / 2.44 | 3.44 / 2.03 | 4.14 / 2.20 | 4.74 / 2.38 | 4.09 / 2.46 | 6.45 / 2.93 |
| 3840x2160, 1.5 | 3.34 / 2.68 | 4.27 / 2.44 | 4.82 / 2.67 | 5.52 / 2.82 | 6.24 / 3.05 | 7.92 / 3.40 |
| 3840x2160, 2 | 4.04 / 3.16 | 4.37 / 2.76 | 5.57 / 3.06 | 6.10 / 3.18 | 7.82 / 3.43 | 9.20 / 3.75 |
| 3840x2160, 3 | 5.76 / 3.90 | 5.73 / 3.17 | 7.01 / 3.54 | 6.82 / 3.74 | 9.91 / 3.91 | 11.69 / 4.17 |

Card time in milliseconds, the median over all scenes, with the Runtime's own copies of the inputs:

| Output, scale | STUAA | DLSS | FSR 4 | XeSS | FSR 3 | TAA |
| --- | --- | --- | --- | --- | --- | --- |
| 2560x1440, 1 | 0.65 | 0.70 | 1.42 | 0.91 | 0.52 | 0.10 |
| 2560x1440, 1.5 | 0.72 | 0.66 | 1.39 | 0.86 | 0.33 | 0.08 |
| 2560x1440, 2 | 0.78 | 0.79 | 1.47 | 0.90 | 0.28 | 0.08 |
| 2560x1440, 3 | 0.65 | 0.66 | 1.39 | 0.85 | 0.23 | 0.08 |
| 3840x2160, 1 | 1.51 | 1.43 | 3.07 | 1.75 | 1.26 | 0.22 |
| 3840x2160, 1.5 | 1.65 | 1.28 | 2.95 | 1.61 | 0.75 | 0.20 |
| 3840x2160, 2 | 1.55 | 1.66 | 3.09 | 1.71 | 0.59 | 0.20 |
| 3840x2160, 3 | 1.55 | 1.36 | 3.10 | 1.57 | 0.48 | 0.18 |

By scene at 3840x2160 from 1920x1080, error / flicker:

| Scene | STUAA | DLSS | FSR 4 | XeSS | FSR 3 | TAA |
| --- | --- | --- | --- | --- | --- | --- |
| still | 2.2 / 0.3 | 3.2 / 0.6 | 4.4 / 0.5 | 4.4 / 0.4 | 5.5 / 0.4 | 7.8 / 1.1 |
| slow | 3.3 / 2.9 | 4.8 / 3.3 | 5.7 / 3.6 | 6.4 / 3.7 | 7.8 / 3.9 | 8.8 / 4.0 |
| pan | 3.8 / 3.1 | 4.5 / 3.1 | 5.6 / 3.5 | 6.4 / 3.5 | 7.2 / 3.9 | 8.6 / 3.9 |
| walk | 5.3 / 4.8 | 5.9 / 4.8 | 7.0 / 5.5 | 7.8 / 5.7 | 9.1 / 6.0 | 11.1 / 6.4 |
| objects | 3.3 / 2.2 | 3.9 / 2.0 | 5.0 / 2.0 | 5.4 / 2.2 | 7.0 / 2.5 | 9.0 / 2.7 |
| light | 4.0 / 2.3 | 4.2 / 1.7 | 6.2 / 1.8 | 6.1 / 2.0 | 7.9 / 1.8 | 8.9 / 2.0 |
| rain | 6.3 / 5.7 | 4.4 / 3.4 | 5.8 / 4.1 | 6.7 / 5.0 | 8.8 / 5.7 | 10.1 / 5.4 |
| rain-mask | 4.2 / 4.1 | 4.4 / 3.4 | 5.8 / 4.1 | 6.4 / 3.9 | 8.8 / 4.2 | 10.1 / 5.4 |
| cut | 3.9 / 3.0 | 4.0 / 2.6 | 4.6 / 2.4 | 5.3 / 2.2 | 8.2 / 2.5 | 8.5 / 2.9 |

The same at full size, 3840x2160:

| Scene | STUAA | DLSS | FSR 4 | XeSS | FSR 3 | TAA |
| --- | --- | --- | --- | --- | --- | --- |
| still | 1.8 / 0.1 | 2.0 / 0.2 | 3.8 / 0.5 | 4.0 / 0.6 | 2.5 / 0.3 | 5.3 / 0.5 |
| slow | 2.6 / 2.9 | 4.3 / 2.6 | 4.2 / 3.1 | 5.2 / 3.4 | 5.1 / 3.4 | 6.8 / 3.8 |
| pan | 2.9 / 3.2 | 4.0 / 2.5 | 4.1 / 3.0 | 5.2 / 3.3 | 4.4 / 3.2 | 6.5 / 3.7 |
| walk | 3.7 / 4.0 | 5.1 / 3.9 | 4.6 / 4.0 | 5.8 / 4.4 | 5.3 / 4.4 | 8.1 / 5.5 |
| objects | 2.3 / 1.7 | 3.1 / 1.5 | 4.0 / 1.5 | 4.4 / 1.6 | 3.4 / 1.7 | 6.1 / 2.0 |
| light | 2.4 / 1.2 | 2.9 / 1.0 | 5.2 / 1.3 | 4.3 / 1.1 | 4.2 / 1.3 | 6.1 / 1.4 |
| rain | 4.8 / 4.7 | 3.5 / 2.6 | 4.0 / 2.5 | 5.1 / 3.5 | 4.9 / 4.1 | 6.9 / 4.0 |
| rain-mask | 2.9 / 3.0 | 3.5 / 2.6 | 4.0 / 2.5 | 4.5 / 2.4 | 4.2 / 2.7 | 6.9 / 4.0 |
| cut | 2.1 / 1.2 | 2.5 / 1.5 | 3.3 / 1.4 | 4.1 / 1.2 | 2.8 / 1.1 | 5.3 / 1.4 |

### Where it loses

- **Three times the size**: DLSS is level in error and calmer. STUAA has 16 samples for nine output pixels
  there, and edges look jagged.
- **Flicker in motion**: DLSS is calmer on the mean at every scale, since STUAA shows what the samples say and does not
  smooth. At 2 times: 3.2 against 2.8.
- **Rain, particles and glass without a mask**: 6.3 against 4.4 for DLSS at 2 times. Each drop stays as a
  faint copy for as long as frames are kept. With the reactive mask it is 4.2.
- **Shadows that move**: where one passed within the last 12 frames the error is 20.7 against 8.7 for DLSS
  at 2 times (3840x2160). Their edges break up.
- **Bright points**: 42 against 15 for DLSS at 2 times, still picture. They come out too dark.
- **Lights that go on**: after one frame 8.1 against 6.6 for DLSS. STUAA is behind for some ten frames
  and ahead afterwards.
- **Memory at full size**: 765 MiB at 3840x2160. Eight kept frames of 2560x1440 for 3840x2160 take 360 MiB
  in place of 720, with an error of some 0.5 more.
- **Time**: about as long as DLSS and half of FSR 4 here, but two to three times FSR 3 when upscaling.

### What the bench cannot say

The true picture is a box filter over many samples, which favours a method that weighs real samples over
one that rebuilds a picture. Made scenes have exact motion vectors and shading that stays still. A game has
noise, wrong or missing vectors, and reflections. STUAA has no network that guesses detail, so nothing
suggests that it keeps its lead there.

## Why this design

Three ways to upscale were built and measured, at 1920x1080, over five scenes (still, slow, walk, objects,
light), except where noted.

| Way | Error / flicker | |
| --- | --- | --- |
| The way of STAA, written anew for the bench: seven frames filtered anew each frame, full size | 5.74 / 3.34 | 2560x1440, six scenes |
| Frames kept raw, only the place moves, full size | 2.87 / 2.27 | the same scenes |
| Raw frames alone, 16, 2 times | 4.54 / 3.05 | |
| The same with one slowly gathered picture beside them, held to what the kept frames show, 32 jitter places | 4.71 / 3.21 | best of four settings |
| Raw frames alone, 16, 3 times | 6.53 / 4.02 | |
| The same with the gathered picture, 72 jitter places | 6.61 / 4.44 | best of four settings |

- **Filtering each frame anew is what makes STAA soft.** Its full filter read 16 texels of each kept
  frame. Nine filtered reads give the same picture and five one that is no worse (5.74 / 3.34 for 16
  and for 9, 5.72 / 3.34 for 5). Reading one raw sample is better than all of them, in about the same
  time. (Texture bias was -1 there and -0.5 for STUAA; with -1 STUAA lost some 0.1.)
- **The gathered picture was dropped.** It won nothing the kept frames did not have, and it brings back
  feedback and with it the risk of trails.
- **Sixteen frames when upscaling**: 8 gave 5.52 / 3.43 at 2 times where 16 gave 4.54 / 3.05.
- **As many jitter places as kept frames**: 16 frames with 32 places were worse than with 16
  (5.42 against 5.26, an earlier state), against AMD's rule of 8 times the scale squared, which is made
  for a history without end. A Sobol pattern was worse than Halton (4.40 against 4.29).
- **Bringing old samples to the light of now** beat dropping them: 4.78 against 4.95.

## Sources

- The author's STAA, for the kept frames and the count of what each pixel has. A comment in its shaders
  calls their camera and depth guide "Optimum-derived", so it may not be the author's own. It
  was not taken: `link.hlsl` and the walk were written from what they have to do.
- L. Yang, S. Liu, M. Salvi, [A Survey of Temporal Antialiasing
  Techniques](https://research.nvidia.com/labs/rtr/publication/yang2020survey), Computer Graphics Forum
  39(2), 2020: what accumulated history suffers from.
- AMD, [FidelityFX Super Resolution manual](https://gpuopen.com/manuals/fsr_sdk/techniques/super-resolution-temporal/),
  2.3.4, 20 August 2025: jitter places, texture bias, meaning of the reactive mask.

## The Vulkan path

`vulkan_stuaa.rs` runs the same HLSL, compiled to SPIR-V by `tools/compile-stuaa-spirv.py`; a unit test
fails when the two no longer belong together. It asks for core Vulkan 1.0 and no optional feature. On an RTX
5080 its pictures were within 0.3 percent of the display's range of the Direct3D 12 ones over 24 frames
at each scale. No validation layer was at hand, its card time was not measured, and frame captures leave out
its output.
