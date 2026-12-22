# Ray reconstruction (Direct3D 12)

The noise of traced rays is taken out by the graphics card vendor's network in place of the game's own
denoiser. It is a choice of its own beside the upscaler: off, automatic, or a provider by name. The
contract is `runtime/orchestrator/include/rescaleframe/ray_reconstruction_d3d12.h`, the owner
`runtime/orchestrator/src/ray_reconstruction.rs` and the files in the folder of that name.

| Provider | Kind | Cards | State on 2026-12-22 |
| --- | --- | --- | --- |
| DLSS Ray Reconstruction (NGX or Streamline 2.14.1) | joint: denoises and upscales, takes the upscaler's place | NVIDIA RTX | Runs; measured below |
| FSR Ray Regeneration 1.2.1 (FidelityFX SDK 2.4.0) | separate: denoises at render size, any upscaler follows | AMD Radeon RX 9000 and later, Windows 11 | Built from AMD's manual, header and sample. **It has never run: no picture of it exists.** See [what is proven](#fsr-ray-regeneration-what-is-proven) |
| Intel | none | | See [Intel and every other card](#intel-and-every-other-card) |

## What an engine does

1. **Before it traces:** `rsf_rr12_begin_frame` with everything it can hand in. The decision names the
   signals that must stay as they were traced (`raw_signals`). For those the engine leaves out its
   denoiser and every filter in front of it, for the whole frame. With none named, its own denoiser
   runs as always. `history_reset` marks the first frame of a change, for the engine's denoiser too.
2. **Where its denoiser would have run:** `rsf_rr12_denoise`, if the decision's `denoise` is set. The
   signals come back clean at render size, in the form they were given.
3. **At the upscaler:** `rsf_sr12_evaluate_inputs` with `ray_reconstruction` and `rr_frame` set. The
   Runtime carries the decision out. With a joint provider the context has to be a DLSS one, which
   the decision says in `sr_backend`.

An engine calls the same three for every provider and never asks which one it is. A frame that was
not begun is refused, so raw rays never reach an upscaler unannounced.

| Input | DLSS | FSR |
| --- | --- | --- |
| Lit scene with its noise | needed | |
| Diffuse radiance, its ray length and albedo | albedo only | for that signal |
| Specular radiance, its ray length and albedo | albedo; the length is optional | for that signal |
| Normals, roughness, depth, motion, camera with jitter | needed | needed |
| Motion of what a mirror shows | optional | |
| Mask of glass and water | | optional: another material |
| Change of depth in the motion | | optional: else derived |

FSR takes reflections alone, diffuse light alone, or both. Radiance may come with or without the
surface's colour. An input that is missing is a refusal that names it, never a guess.
`rsf_rr12_get_provider` gives the same table at run time.

DLSS keeps the older way too: `rr_guides` of `rsf_sr12_inputs` works unchanged, for an integration
that decides by itself.

## Who decides

`decide` in `ray_reconstruction.rs`, for every host:

- **Automatic** takes the provider of the card's maker if its library says yes, the engine hands in what it
  needs, and it has not failed. A joint provider would replace the upscaler, so automatic takes it only
  where that is DLSS or automatic as well. Chosen by name it does replace it.
- **Cards without one** (Intel, AMD before RX 9000, NVIDIA without RTX, the software adapter): no ray
  reconstruction. The decision asks for no raw signal, the game's own denoiser stays on, the
  upscaler stays the chosen one, and the overlay says that this card has none of its maker's.
- **A failure** while running ends the provider: that frame is lost or noisy, the log says so, and from
  the next frame on the game's own denoiser runs. Choosing again tries it again.
- A change of settings counts from the next frame. What lists on their way still use is kept until each
  of their command slots was used again.

The overlay draws the section once an engine has made a context: the choice, each provider that is
greyed with its reason, what happens to the frame now, the model of DLSS, and AMD's six values while
its provider runs. Every host gets it from one place (`ray_reconstruction/panel.rs`). Settings are saved
where the context was told to.

## Measured on an RTX 5080

`tools/rr-check`, 2026-12-22, driver 621.47, Windows 11: a room with a mirror wall, a pane, thin posts, a rough
metal ball, a ball and a box that move, a camera that moves, four ceiling lights that go out and come
back, a cut, and a stretch where all stands still. One ray for each signal and pixel, 128 frames. The clean
picture has 768 samples a pixel at output size. Errors are of what is seen (display curve), as PSNR in
dB: more is better. Times are GPU timestamps around the evaluation, the quickest tenth of the frames,
while other programs used the card now and then.

960x544 to 1920x1088:

| | Noise, then DLSS | Noise, then XeSS | Noise, then FSR 3 | **DLSS RR**, default (F) | RR model D | RR model E | No noise, then DLSS |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Moving | 33.9 | 29.3 | 29.2 | **40.2** | 38.8 | 38.1 | 40.4 |
| Light just out | 31.8 | 34.5 | 28.1 | **43.7** | 40.4 | 18.8 | 44.1 |
| 5 frames on | 42.0 | 40.9 | 36.4 | **47.9** | 46.5 | 29.4 | 47.7 |
| Light just back | 27.9 | 24.7 | 19.4 | **35.6** | 30.1 | 24.1 | 37.2 |
| 5 frames on | 30.9 | 28.7 | 24.0 | **38.5** | 35.1 | 31.3 | 39.1 |
| First frame after a cut | 27.3 | 26.3 | 24.9 | **36.4** | 35.2 | 34.7 | 36.7 |
| Standing still | 35.8 | 31.5 | 30.0 | **42.1** | 42.0 | 41.9 | 42.8 |
| Flicker, standing still, of 255 | 0.78 | 1.29 | 2.14 | **0.19** | 0.34 | 0.32 | 0.34 |
| Milliseconds | 0.49 | 0.61 | 0.19 | **0.94** | 0.85 | 0.86 | 0.48 |

1920x1088 to 3840x2176:

| | Noise, then DLSS | **DLSS RR**, default (F) | RR model D | RR model E | No noise, then DLSS |
| --- | --- | --- | --- | --- | --- |
| Moving | 33.6 | **42.4** | 41.3 | 40.8 | 42.4 |
| Light just out | 32.0 | **46.3** | 41.7 | 18.5 | 47.1 |
| Light just back | 28.5 | **37.5** | 29.7 | 23.9 | 39.6 |
| First frame after a cut | 28.0 | **38.7** | 37.6 | 37.3 | 38.6 |
| Standing still | 35.7 | **43.5** | 43.6 | 43.7 | 43.6 |
| Milliseconds | 1.79 | **3.2** | 3.3 | 2.9 | 1.75 |

- **The interface changes nothing about DLSS:** by `rr_guides` and by the interface, every checked picture
  has the same bits, at both sizes. The same run twice has the same bits too, so this says something.
- **The length of the rays matters in the mirror:** while the camera moves, 39.2 dB with it and 36.5 without.
  The motion of what the mirror shows, given in addition, is within 0.1 dB of that here.
- **Weak places:** things that move (37.3 dB, against 43.4 without noise), thin posts (37.7 against 40.9),
  and the first frames after the light is back.
- **Model E holds on to light that went out** for more than five frames. The default does not.
- **While running:** switched off, on and to another model every 11 frames, with rays without noise in
  place of a game's own denoiser; the output size changed twice; normals that are missing; both ways to
  DLSS, NGX alone and Streamline. No error of Direct3D's debug layer in any of it.
- **A device without the feature:** on Windows' software adapter automatic answers with no provider, asks for
  no raw ray, and XeSS goes on as chosen.

These are numbers of one small room. How it looks in a game is not known yet.

## FSR Ray Regeneration: what is proven

AMD's manual asks for a Radeon RX 9000 or later. The development card is an RTX 5080: AMD's library
loads there and names 0 versions for the device, and the provider is refused with that reason. No
context was made and **no picture or time of ours exists**. AMD's own times on an RX 9070 XT, from its
manual: 3.08 ms at 1920x1080 and 6.01 ms at 2560x1440 for diffuse and specular, 2.57 and 5.27 ms for
specular alone.

What was run, on Windows' software adapter with the debug layer and a stand-in for AMD's library that
keeps what it is given and hands the signals back (`ray_reconstruction/tests.rs`):

- The textures AMD would read, read back and held against the scene they were made from: depth, motion
  with its change of depth, normals in all directions, roughness, material, both albedos, both signals.
- The descriptions: chain, signal flags, formats, resource states, matrices, the camera's way, bounds,
  frame index, resets after a gap, a cut, another size and an exposure far off.
- Units of a metre and of a centimetre, radiance with and without the surface's colour, an exposure
  that changes between two frames.
- Refusals: a missing input, a camera without perspective, AMD's library that makes no context or
  refuses a frame. The list stays valid and the next frame is the game's denoiser's.

Gone through against AMD's documents line by line on 2026-12-22 (`docs/techniques/denoising.md`,
`denoisers/include/ffx_denoiser.h`, `Samples/Denoisers/FidelityFX_Denoiser`):

| Subject | AMD | Here |
| --- | --- | --- |
| Depth | Linear, view space, with its sign; the sample's camera looks down -Z, so negative | Derived from device depth and the projection, sign kept |
| Motion | Previous minus current UV; Z previous minus current linear depth | The same, scale 1. For a surface with a motion of its own the last frame's depth is read where it was |
| Normals | Octahedral, 10 bits; roughness is the perceptual one, as in the sample; alpha is material / 3 | The same. AMD's example code encodes (0, 0, -1) as its opposite, because `sign(0)` is 0; here a zero counts as positive |
| Albedos | Square roots unless a flag says otherwise | Square roots |
| Radiance | Without the first surface's albedo | Divided out where the engine has it in, and multiplied back alike |
| Ray length | In alpha of the indirect signals; the sample writes 65504 for a ray that hit nothing | The same |
| Unit of length | Not said. The sample's scenes are in metres | Lengths are turned into metres, in the matrices too |
| Exposure | No input for it | The history keeps the exposure of its first frame |
| Sky | Beyond `linearDepthBounds` a pixel is passed through | The bound is the far plane, or 10,000 km; the sky lies at twice that |
| Resource states | Inputs readable by compute, outputs unordered access | The same, checked by the debug layer |
| Afterwards | The sample sets its descriptor heaps again | The finishing pass does; the engine's list has other heaps afterwards |

**One contradiction in AMD's own material is open.** The header wants `jitterOffsets` in screen pixels.
The sample hands over what its camera adds to clip space, `(-2x/width, 2y/height)`. The header is
followed; the overlay has a switch for the sample's way, and the check below compares both.

### A check for somebody with an RX 9000

`eng/package-rr-check.ps1` packs a zip with the program, AMD's signed files and `run-check.cmd`. It shows
no window, needs a few minutes and leaves a folder to send back: a run with AMD's own validation, then
quality and times with FSR 4, FSR 3 and, where its file is added, XeSS behind it, both readings of the
jitter, reflections alone, and switching while running.

## Intel and every other card

**Intel offers no ray reconstruction** (looked up 2026-12-22). XeSS 3.0.2 of 2026-07-24, the newest
release and the one pinned here, has super resolution, frame generation and low latency, and nothing in
its headers takes noisy rays. Its guide for super resolution says not to rely on it for any kind of
denoising. No entry is made up for it.

Two things would serve every card. Neither is adopted:

- **[RAVEN RR](https://github.com/ittoo2219/raven-rr)** 0.1.0, a preview of 2026-12-20: an open network,
  code and weights under Apache-2.0. Its guide was read, none of it was built or run. It would be a
  separate provider: 1 sample a pixel of diffuse and specular radiance without albedo in, the same out.
  To add it: pin the repository, build its Slang shaders to DXIL (Slang 2026.23.1 and DXC 1.10), a pass
  that packs its 18 planes (view space normals, positive depth, motion in pixels), 11 passes and 21
  network dispatches with root descriptors on shader model 6.2, 63 MB for 640x360, its notices in every
  package. To measure first: it is verified at 640x360 only, does not use the length of the rays, fills
  thin dark gaps with light, and by its own numbers takes 1.4 ms at that size on an RTX 5070.
- **[Open Image Denoise 3](https://github.com/RenderKit/oidn)** by Intel: announced in January 2026 for the
  second half of the year, with denoising over time in real time. The newest release on 2026-12-22 is
  2.5.1. Watch for it.

The interface has room for both: a separate provider with the next number.

## Vulkan

Not built. What it would take:

- **DLSS:** NGX's Vulkan entry points for the same feature and parameters, as `runtime/vulkan/ngx` uses them
  for super resolution, or Streamline's `kFeatureDLSS_RR`. The decision, the options and the overlay
  are free of any graphics interface; the context (`owner.rs`) and `rsf_sr12_inputs` are not.
- **FSR:** the SDK 2.4.0 has no denoiser for Vulkan: `signedbin` holds `_vk` files for the loader, the
  upscaler and frame generation only. It would go by a shared Direct3D 12 device, as FSR 4 does here.

## Sources

NVIDIA, "DLSS-RR Integration Guide" and `ProgrammingGuideDLSS_RR.md` in Streamline 2.14.1. AMD, the files
named above in FidelityFX SDK 2.4.0 of 2026-10-28. Intel, `xess_sr_developer_guide_english.md` and the
headers of XeSS 3.0.2. For the room of `rr-check`: Heitz, "Sampling the GGX Distribution of Visible
Normals" (JCGT 2018); "Ray Tracing Gems" (2019), chapter 32, for the averaged specular albedo, as both
vendors' manuals give it. No other integration's code was read.
