# Upscaling bench

Compares the SR backends of the Runtime offline, on made scenes whose true picture is known. No game
is needed, only a Direct3D 12 card.

The scenes are surfaces a ray meets exactly (`src/scene.hlsl`): a textured ground, walls with writing
in three sizes, two wire fences, cables down to a third of a pixel, three layers of leaves, balls and a
sign that cross the picture with their shadows, and lamps up to 140 times brighter than white. One
sample a pixel with jitter gives the frame a game would draw, with its depth and motion. Many samples a
pixel give the true picture.

| Scene | What happens |
| --- | --- |
| still | nothing |
| slow, pan | the camera turns by about a third of an output pixel a frame, and by some six (at 3840x2160) |
| walk | the camera walks and turns, everything moves |
| objects | the camera stands, things cross the picture and leaves sway |
| light | a lamp goes on at once |
| rain, rain-mask | rain without depth or motion, without and with the reactive mask |
| cut | the camera jumps and the host says so |

## Running it

```powershell
cargo build --release -p rsf-upscaling-bench --features vendors
target/release/rsf-upscaling-bench.exe --output 3840x2160 --scales 1,1.5,2,3 `
    --methods taa,stuaa,fsr3,fsr4,xess,dlss --kinds `
    --fsr vendor/fidelityfx/Kits/FidelityFX/signedbin --xess vendor/xess/bin `
    --dlss <folder with nvngx_dlss.dll> --pictures <folder> --csv <file>
```

`--help` lists the rest. A backend whose files are missing is left out, and the output says so. Every
backend goes through `rsf_sr12`, with the jitter pattern and texture bias `vendor_sampling` gives for
it, an exposure texture of 1 and the masks only where the scene is about them. `taa` is a plain
accumulated TAA as a baseline, `staa` the method STUAA grew from ([docs/stuaa.md](../../docs/stuaa.md)).
`stuaa:frames=12:wide:debug` sets STUAA's options.

## The numbers

Colours are compared as a display would show them: `(c / (1 + c)) ^ (1 / 2.2)`, in 255ths.

- **error**: root mean square distance to the true picture.
- **flicker**: root mean square of how much that distance changes from one frame to the next, looked up
  where the surface was.
- **sharp**: steepness of the picture against the true one. Below 1 is softer.
- **ms**: median card time from timestamps around the whole call, with the Runtime's own copies of the
  inputs. **MiB** is what the process's video memory grew by, which vendor heaps can hide.
- With `--kinds`, error and flicker by what a pixel shows. *shadow* and *uncovered* are places whose
  shadow changed, or that something left, within the last 12 frames.

A true picture that is a box filter over many samples favours methods that weigh real samples, and made
scenes have exact motion vectors. The bench says how a method behaves, not how a game looks.

## Tests

`cargo test -p rsf-upscaling-bench` checks on the software adapter what STUAA promises: nothing outlives
the kept frames, a still picture does not flicker, pre-exposure cancels out and values that are no
numbers do not spread. With `-- --ignored` and a Vulkan device it also compares the Vulkan path with the
Direct3D 12 one.
