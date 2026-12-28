# AMD's Vulkan upscaler of FSR SDK 2.4.0 beside the corrected 1.1.4 build, 28 December 2026

**Question.** FSR SDK 2.4.0 (tag `v2.4.0`, commit `7539ae8b6568ad29ed78a753404351daf3b5cca7`) ships
`amd_fidelityfx_upscaler_vk.dll`. Can it take the place of the 1.1.4 runtime that
`runtime/vulkan/fsr3/build-sdk.ps1` corrects and builds?

**Answer.** Not yet. Its picture was right on the card below, but the shaders of both its versions declare
storage images in another format than the library makes them in. That is the fault of
[issue 161](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/issues/161) on more images. Vulkan
leaves what is loaded or stored through such an image undefined, so another card or driver may show anything.

**How.** A small program outside the runtime, run once for each library: a Vulkan 1.3 device with Khronos'
validation layer of SDK 1.4.363.1 and its limit of repeated messages off, twelve frames of one colour from 640x360 to
1280x720, each recorded between commands of our own in one command buffer, and every texel of the last
picture read back. NVIDIA GeForce RTX 5080, driver 621.47. The libraries were only called, not taken apart.

| Library | Version it ran | Images with a wrong format | Farthest texel from the colour |
| --- | --- | --- | --- |
| 2.4.0, AMD's file | 3.1.6 | 18 | 0.05 % |
| 2.4.0, AMD's file | 2.3.4 | 11 | 0.15 % |
| 1.1.4, AMD's file | 3.1.4 | 1 (`rw_luma_history`) | 0.05 % |
| 1.1.4, AMD's file | 2.3.3 | 2 (`rw_dilatedDepth`, `rw_prepared_input_color`) | 0.15 % |
| 1.1.4, corrected build | 3.1.4 and 2.3.3 | none | 0.05 % and 0.15 % |

In 2.4.0 the declarations are the 32 bit ones (`Rgba32f`, `Rg32f`, `R32f`) while the images have 16 or 8 bits
a channel, the output picture included. Without 16 bit types on the device the result is the same.

**What the library offers.** Asked on this card it names 3.1.6 and 2.3.4, and no version 4. AMD's manual says that
version 4 needs a Radeon. What it offers on Intel's and older AMD cards was not seen.

**What our way would need for it.** The four exports and the records of a frame are laid out as in 1.1.4. Different are:

- the file's name, and one library for each effect in place of one for all;
- the number of the Vulkan record at creation, `0x01000003` in place of `3`. With the old one creation fails;
- the device extension `VK_KHR_compute_shader_derivatives` with `computeDerivativeGroupLinear`, which the
  validation layer asks for when a context is made. 1.1.4 needs none.

Look again when AMD ships a newer file: the check is whether the first two rows have no image left.
