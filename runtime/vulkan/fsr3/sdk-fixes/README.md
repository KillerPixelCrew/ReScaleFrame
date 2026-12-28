# FSR3 Vulkan SDK corrections

`luma-history-format.json` records the exact correction for pinned SDK commit
`c6efa6bf7f2027b3ec94f28578bb5965eabb9e55` and [upstream issue 161](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/issues/161).
Both luma history images are RGBA16F, while their GLSL storage declaration says
`rgba8`. Vulkan requires matching storage image and view formats. The correction
changes only that declaration to `rgba16f`; resource precision and the algorithm
remain unchanged. Original SDK copyright and license notices are preserved.

`swapchain-lifetime.json` preserves NV low-latency swapchain creation metadata,
removes duplicate semaphore allocation, indexes composition-present semaphores by
the acquired image instead of reusing semaphore zero, and releases cached UI
composition GPU objects after presentation drains. Failed image acquisition does
not signal a binary semaphore that no present will consume. The exact replacements apply only to the
pinned staged sources; the vendor submodule stays unchanged. Runtime receipts
and packaging verify both correction manifests.

`line-width.json` reproduces the two approved `lineWidth = 0.0f` to `1.0f`
corrections from vendor commit `d5902250e8c52e797475ffe629f9c2bbec80efbf`.
The original SDK stays pinned to `c6efa6bf7f2027b3ec94f28578bb5965eabb9e55`.
`line-width.ps1` checks both complete source files against their normalized-LF
SHA-256 values before changing either exported file. It refuses changed source,
wrong revisions and duplicate application. All other corrections still apply.

Build receipt schema 2 binds the correction/source revisions, manifest/helper
hashes, reviewed before/after file hashes, final staged file hashes and runtime
hash. Cache reuse verifies the staged files too; staging rejects stale or altered
correction identities. Both correction files enter the Godot runtime build key.
Consumers that require schema 1 must adopt the schema 2 identity checks before
accepting the new runtime. [Build and device evidence](../../../../docs/research/fidelityfx-vulkan-line-width.md).

`fsr2-storage-formats.json` does for two images of FSR 2 what the luma history correction does for FSR 3:
`rw_dilatedDepth` is R32F and was declared `r16f`, `rw_prepared_input_color` is RGBA16F and was declared
`rgba16`. `descriptor-pool-size.json` hands Vulkan every entry of the SDK's list of descriptor pool sizes;
the count said five and left storage buffers out. `presenter-cpu-drain.json` has frame generation wait for
its presenting thread's last queue call, not only for the card, before the device may be told to go idle.

What each means for a host: upscaling needs the formats and the pool. Line width, swapchain lifetime
and presenter drain are in frame generation's swapchain alone, which a host that only upscales never makes.

AMD's own Vulkan files, ready made 1.1.4 and 2.4.0, were held against this build in
[this note](../../../../docs/research/fidelityfx-2.4-vulkan.md).

Build from the ReScaleFrame repository root, passing the VulkanStory host checkout:

```powershell
& ./runtime/vulkan/fsr3/build-sdk.ps1 -HostRoot <host> -VulkanSdkRoot <VulkanSDK>
```

The script requires Windows x64, CMake, Visual Studio 2022/2026 x64 C++ tools,
Vulkan SDK headers/import library, and the pinned SDK's own shader compiler tools.
It copies tracked vendor sources into a fresh directory under `artifacts/`,
guards the original shader declaration and RGBA16F resource descriptions, and
rebuilds the SDK API target and its shader permutations. MSBuild concurrency is
limited to four jobs and each shader compiler to one worker by default. Only
staged build scheduling is adjusted; shader flags/permutations remain unchanged.
The compiler and linker run with `/Brepro`, so the same sources and tools give the same bytes in any folder
(two clean builds in two folders, compared). It does not edit the
vendor submodule or launch the game. A failed build produces no runtime receipt.
The VulkanStory host repository's ordinary Windows `scripts/build-runtime.ps1` invokes this build. A cached
runtime is reused only when its pinned source, correction, build recipe and binary
hashes match the receipt.

The default output is `artifacts/rescaleframe/fsr3-sdk/Release/win-x64/runtime`.
The host's `scripts/prepare-native-bundle.ps1` requires that corrected runtime by default.
For another fresh build directory, pass its `runtime/` subdirectory explicitly
with `-Fsr3RuntimeDirectory`. Every selected runtime requires the build
receipt, pinned source identity, correction identity and matching runtime hash;
it cannot silently use the original prebuilt runtime. A missing corrected build
or stale receipt fails packaging rather than restoring known undefined behavior.
