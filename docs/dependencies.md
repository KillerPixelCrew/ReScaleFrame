# Dependencies

The orchestrator uses the Cargo build dependency `cc` to compile the native
plugin exception guards. Cargo.lock pins it and its build tools. The guards
link into the orchestrator static library for both embedded and DLL consumers.
The Windows build uses Microsoft's `windows-sys` bindings for profile storage and Win32 calls,
and the `windows` crate for typed COM (D3D11, DXGI). Cargo.lock pins the bindings.

Fallout 4's camera port derives its matrix operations from the MIT-licensed
DirectXMath 3.20 headers in Windows SDK 10.0.26100. The Microsoft copyright
notice and MIT terms accompany the source in [LICENSE](../LICENSE).
[Camera source comparison](research/rust-fallout4-camera.md)

## REA development tooling

`tools/rea` pins `rea-agents` 6.4.0 from npm, whose published Git revision is
`a56f7bb668ab23fec8d33f7af353ac7ed2fe1895` in [morluto/rea](https://github.com/morluto/rea).
The package and its bundled `reverse-engineer-anything` workflow are MIT licensed.
The shared skill is copied unchanged from that release, with its upstream license;
the npm lockfile records dependency versions and integrity hashes. Installed
`node_modules` and provider paths remain ignored. REA is used only for development
and research and is not linked into or shipped with the runtime.
[Installation and client scope](tooling.md#rea-for-codex-and-claude-code).

The headless IDA bridge pins MIT-licensed `mrexodia/ida-pro-mcp` revision
`c133c3853faa111a9b00ee615c013b720d0c4acd`, matching REA's verified IDA 9.3
integration, plus `idapro` 0.0.11 and `tomli-w` 1.2.0 in `ida-requirements.txt`.
Its Python packages stay under ignored `.local/rea/ida-venv`. IDA Pro and Hex-Rays
retain their commercial licenses and are not copied into Git or runtime packages.
[Setup and real-provider verification](tooling.md#ida-pro-through-rea-and-direct-mcp).

## Godot developer integration

The [dependency lock](../eng/dependencies.json) pins Godot
4.7.2, godot-cpp, official standard/.NET archives, the vendor SDKs (see
[Vendor SDKs](#vendor-sdks)) and the Godot Mesa NIR binary used by the Windows D3D12
engine build. Engine/reference checkouts and build tools remain ignored. The GDExtension is written against Godot's C
interface and does not link godot-cpp. The godot-cpp pin is kept as the source of the
4.7 API description (`extension_api-4-7.json`, `gdextension_interface.json`) that the
method hashes and record layouts follow. The custom engine builds the first-party
module from this monorepo. The add-on preserves the Godot/godot-cpp license texts
and the vendor payload's bundled notices.

Python tooling uses the local environment and pinned SCons, NumPy and Pillow
requirements. .NET validation uses the matching official GodotSharp assemblies
and bundled NuGet packages, without changing their generated public API.
Read the [build and validation record](research/godot-engine-integration.md) for
exact revisions, binary hashes, exported-player coverage and image failures.

Native Vulkan FSR2/FSR3 uses the separately pinned FidelityFX SDK 1.1.4 at
`c6efa6bf7f2027b3ec94f28578bb5965eabb9e55` (the `vendor/fidelityfx-vulkan` submodule). `eng/build-godot-vulkan.ps1` builds
it in an ignored staging directory, with guarded storage-format and swapchain
lifetime corrections. Reference sources remain unchanged. The payload includes
the SDK license texts and a source/patch/compiler/binary hash receipt. Development
headers come from pinned Godot Vulkan-Headers; the loader import library is
generated from the installed Windows driver loader. No reference source is copied
into first-party code or committed. A portable Khronos validation-layer binary
was used only for development; its exact archive/DLL fingerprints are in the
research record and it is not part of the runtime payload.
The Vulkan FG SDK build additionally includes the reviewed descriptor-pool count
and presenter CPU completion corrections, each recorded in its hash receipt.
The pinned Streamline source (`2122257e0fce486f91b385aa63b9a09b0a34b363`, the `vendor/streamline` submodule)
is built separately from its retail SDK archive. Its corrected Production
common/interposer build stays ignored and is staged in a separate
`streamline-vulkan` directory for Godot PCL/Reflex. The build receipt also covers
the low-latency extension dependency and private-data feature corrections. CMake
checks the source recipe and binary hashes and pins the interposer bytes in the
bridge. Runtime staging preserves the retail D3D12 payload and includes the SDK
and Reflex notices alongside the separate Vulkan payload.
The corrected FidelityFX Vulkan DLL also includes a first-party C ABI broker
for native WSI callbacks. It lets Streamline observe the real primary swapchain
and serializes acquire/image-query/Present calls with LL2 driver calls. The SDK
receipts cover that header and the checked source changes. Primary/secondary
window ownership remains engine-owned.

## Unity Mono DX12 adapter

The local character-shader patch builder pins UnityPy 1.25.0 through its inline uv
metadata. It also requires a caller-supplied 3DMigoto-compatible shader decompiler and
the installed Windows D3DCompiler 47. These are development tools, not runtime payloads.
Original and derived game shader data stays in ignored local output; no game shader
source or binary is committed. [Patch evidence and limits](research/drag-n-wash-character-motion-20261020.md).

The managed helper uses Harmony 2.4.2 (MIT), pinned by its NuGet lockfile, with the executable
net472 Harmony assembly for the shipped Mono runtime. The RSF helper targets netstandard2.1.
Unity assemblies are compile references from the public Unity SDK or a prepared reference
cache; a game installation is not required and these assemblies are never included in the ZIP.
`eng/prepare-unity-references.ps1` gathers engine modules from Unity 6000.3.14f1 and URP
assemblies from an SDK template cache or a separately supplied URP reference directory.
Its ignored `references.json` records the engine revision, URP reference version and hashes.
Use a provisioned SDK/reference cache in CI; running the Unity Editor to compile a public
URP project requires a valid Unity license. The native adapter uses
the public Unity rendering interfaces from NativeRenderingPlugin revision
`522254181faf188efa8b50c3e3bf6fce720b26e4` under `vendor/unity-native/include`; those headers
carry Unity's Companion License and stay untracked. Preserve that notice with distributed
Unity-dependent artifacts. Build scripts require these headers and compile references;
they do not install tools or rewrite game assemblies. See the
[0.1.1 build record](releases/v0.1.1-drag-n-wash.md) for this release's actual reference versions
and the distinction between compilation and target-player contract validation.

The package includes Streamline/DLSS, FidelityFX and XeSS runtime notices, Harmony's
license, the first-party MIT license, the sharpening GPL-3.0 text, Rust notices and MinHook's license.
Its payload comes from Release artifacts and vendor SDKs, with an explicit allowlist that
excludes game binaries, game assemblies, decompiles, logs, backups and machine-specific
original-file baselines. The older verified-deployment input remains an optional mode.

The native build needs the Windows/C++ toolchain. Rust dependencies are pinned in `Cargo.toml` and `Cargo.lock`. MinGW-w64 and Wine support the optional Linux cross-build.

The Windows Rust runtime uses [ash](https://crates.io/crates/ash) 0.38.0+1.3.281
(MIT OR Apache-2.0) for typed Vulkan descriptors and function signatures. Its
loader and link features are disabled. The graphics host continues to lend
the Vulkan procedure resolvers.

Reference checkouts, Epic source, game binaries and vendor runtime binaries are kept outside version control; the vendor SDK sources are pinned submodules. [The source map](research/source-map.md) records inspected revisions; Epic links require authorized access.

## Optional local SDKs

The RTX 40 MFG path incorporates selected MIT-licensed MFG-Unlocker sources at
`2b52823e3769c31cf52d3b368c6963cff8fc5344`, adapted in Rust in the orchestrator's
`mfg_*.rs` modules, with its notice in
`runtime/backends/dlss/third_party/mfg_unlocker/LICENSE`. It derives the guarded temporal
program from the installed NVIDIA runtime in memory. No external GPU cache, Intel-derived
shader data or MFGUnlocker DLL is included. Distributions using this path must retain the
MIT notice alongside the existing vendor runtime terms. [Integration](research/rtx40-mfg-unlock.md).

## Vendor SDKs

[eng/dependencies.json](../eng/dependencies.json) is the one source of the vendor pins: each SDK's
repository and revision, the Streamline release zip and its SHA-512, and the SHA-256 of every signed
DLL a package carries. The CMake receipt check, the eng scripts, `eng/fetch-vendor.ps1` and the
`tools/package-*.py` packagers (through `tools/package_common.py`) all read it.

The SDK sources are shallow git submodules under `vendor/`, pinned to exactly those revisions. A
submodule records only a URL and a commit; nothing of the vendor's is copied into this repository,
so their licences do not restrict referencing them. A fresh clone gets everything with:

```powershell
git submodule update --init --depth 1
./eng/fetch-vendor.ps1
```

| Submodule | Revision | Checkout | Licence | Used for |
| --- | --- | --- | --- | --- |
| `vendor/streamline` ([NVIDIA-RTX/Streamline](https://github.com/NVIDIA-RTX/Streamline)) | `2122257e0fce486f91b385aa63b9a09b0a34b363` (2.14.1) | 100 MB | MIT for the source and headers; the closed NVIDIA runtimes are not in it | `include/` compiles the DLSS/DLSS-G/Reflex/PCL adapters; `source/` feeds the corrected Vulkan Streamline build and the selected-device patch tests |
| `vendor/fidelityfx` ([FidelityFX-SDK](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK)) | `7539ae8b6568ad29ed78a753404351daf3b5cca7` (SDK 2.4.0; FSR 2.3.4, 3.1.6, hardware-dependent 4.1.2 and FG 4.0.2) | 322 MB | MIT for the source; `Kits/FidelityFX/docs/license.md` (binary-only redistribution, no reverse engineering) for the signed DLLs | `Kits/FidelityFX/api/include`, `upscalers/include` and `framegeneration/include` compile the DX12 FSR SR/FG adapters; `signedbin/` holds the shipped `amd_fidelityfx_{loader,upscaler,framegeneration}_dx12.dll` |
| `vendor/fidelityfx-vulkan` (same repository) | `c6efa6bf7f2027b3ec94f28578bb5965eabb9e55` (SDK 1.1.4) | 427 MB | MIT | The native Vulkan FSR2/FSR3 runtime is built from this source with the corrections in `runtime/vulkan/fsr3/sdk-fixes` (their `sdkCommit` is this revision); `ffx-api/include` is `RSF_FFX_VK_INCLUDE` |
| `vendor/xess` ([intel/xess](https://github.com/intel/xess)) | `8fe81bdbbaf00b3c1b733fd0d830c333dc84e6f0` (3.0.2) | 104 MB | Intel Simplified Software License: redistribution of the binaries unmodified, with the notice | `inc/` (`xess/`, `xess_fg/`, `xell/`) compiles the XeSS SR/FG/XeLL adapters; `bin/` holds `libxess.dll`, `libxess_dx11.dll`, `libxess_fg.dll`, `libxell.dll` |
| `vendor/minhook` ([TsudaKageyu/minhook](https://github.com/TsudaKageyu/minhook)) | `c3fcafdc10146beb5919319d0683e44e3c30d537` (v1.3.4) | under 1 MB | BSD-2-Clause | The detour library. `rsf-minhook-sys` compiles it for Cargo builds and CMake builds its `minhook` target from it (`FETCHCONTENT_SOURCE_DIR_MINHOOK`), so neither needs CMake's fetch or the network. `third_party/minhook/minhook.lock.json` pins the same revision and the file hashes the fallback fetch checks when the submodule is absent |

FidelityFX needs two revisions because the two paths use different products of it: the DX12 path ships
AMD's signed 2.4.0 DLLs, which the FSR4 compatibility hook recognises by their bytes, while the Vulkan
path builds the 1.1.4 source with tracked corrections that apply to that source only. SDK 2.3.0
`60f4ea81` is still accepted by the FSR4 compatibility hook at runtime but is no longer a build input;
the earlier lock entry naming it was stale against the 2.4.0 DLLs the packagers pin.

The signed Streamline runtime (`sl.*.dll`, `nvngx_dlss*.dll`) and its licences are only in the
[2.14.1 release zip](https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.1), not in the
repository. `eng/fetch-vendor.ps1` checks each submodule's revision and the pinned FidelityFX and
XeSS DLL hashes, downloads the zip, requires its SHA-512, unpacks only the eight pinned retail DLLs of
`bin/x64` and the licence files into `vendor/streamline-sdk` (67 MB; the 263 MB zip is deleted afterwards),
and checks each DLL against its pinned SHA-256. A run that finds them in place downloads nothing. That directory is the default `--streamline-root` of the
packagers and the default Streamline root of the deploy and staging scripts. The script then links the
package layout (`streamline/`, `fidelityfx/`, `xess/`) into `vendor/runtimes`, the default
`RSF_ANOMALY_SR_VENDOR_ROOT` for the Anomaly SR and backend-switch device fixtures.
Both directories are ignored.

| Dependency | Inspected version | Local path | Purpose |
| --- | --- | --- | --- |
| RenderDoc header and x64 DLL | 1.45 | `vendor/renderdoc/` (hand-placed) | In-application capture |
| Unity native-plugin headers | NativeRenderingPlugin `522254181faf...` | `vendor/unity-native/include/` (hand-placed) | Unity adapter |
| Streamline/NGX x64 runtime | 2.14.1 release package | `vendor/streamline-sdk/bin/x64/` (fetched) | Load and evaluate DLSS; `sl.dlss_g.dll`, `nvngx_dlssg.dll`, `sl.pcl.dll` and `sl.reflex.dll` are in the same package and are loaded by current-source FG/Reflex |

Without the headers, the checkout still builds; the relevant API reports that the feature is unavailable. `RSF_RENDERDOC_DLL`, `RSF_STREAMLINE_BIN`, `RSF_FFX_BIN`, per-family `RSF_FSR2_BIN` / `RSF_FSR3_BIN` / `RSF_FSR4_BIN`, and `RSF_XESS_BIN` select runtime locations. See [loader setup](../loader/README.md). The new SR adapters use the SDK checkout layouts above. A single current AMD package can provide all three FSR algorithms; separate runtime directories and explicit version overrides also permit side-by-side SDK releases. See [the switching evidence](research/orchestrator-sr-switching.md).

RenderDoc and Streamline source/header licenses are separate from the licenses covering NVIDIA runtime binaries such as `nvngx_dlss.dll` and `nvngx_dlssg.dll`. The FidelityFX signed DX12 DLLs carry the SDK release's bundled binary redistribution terms; ship `Kits/FidelityFX/docs/license.md` and `3rdpartynotice.md` beside them. The earlier statement grouping these signed binaries under MIT was incorrect for the inspected SDK 2.3 package. The XeSS headers and samples carry Intel's SDK licence and the `libxess*.dll` / `libxell.dll` binaries have separate Intel redistribution terms; confirm both against the shipped text before any redistribution. Check the exact release's included terms and notices in every case. The AC7 release includes the retail Streamline interposer/common/DLSS/PCL DLLs and NVIDIA DLSS 310.9.1.0, unmodified, with the SDK licenses and notices. The corrected AC7 package also includes FidelityFX SDK 2.3.0 upscaling (FSR 2/3/4) and XeSS SR 2.0.2 with their terms and notices. Frame generation and Reflex are not included in that published SR package. Current-source
deployments use separate FG DLLs and shared latency services. Vendor binaries stay untracked in Git.

The Skyrim and Fallout 4 Community Shaders presentation bridges, fo4test and SpecialK were studied for the plan and not copied. OptiScaler was studied too, but the RCAS, depth-aware RCAS and DAS sharpening shaders in `runtime/graphics/src/sharpening/` are ports of it and stay GPL-3.0-only (see that directory's THIRD_PARTY.md). These projects they are GPL or carry their own exceptions, and `AGENTS.md` forbids copying reference code because it was useful to study.

First-party code and documentation are MIT. The only exception is the OptiScaler-derived sharpening shaders in `runtime/graphics/src/sharpening/` (GPL-3.0-only), which keep their upstream terms. Any binary that links the sharpening sources is GPL-3.0-only as a whole until they are replaced. Reference projects retain their own licenses. Record provenance and check compatibility before incorporating their code.


## Packaging the AC7 release

For an existing local AC7 installation, deploy the SR dependencies explicitly with
`eng/deploy-ac7-sr-runtimes.ps1 -GameDirectory <directory-containing-Ace7Game.exe>`. The helper
uses the vendor paths above, copies the SR DLLs with their notices and verifies destination
hashes. Missing FidelityFX/XeSS runtime directories cause LOAD_FAILED refusals even when the
proxy was built with their headers. [Diagnosis and deployment evidence](research/sr-runtime-deployment.md).

Build and verify the Release configuration, build the Rust overlay with `cargo build --release
--locked -p rescaleframe-overlay`, and commit the release source. Run `eng/fetch-vendor.ps1` for the
official [Streamline 2.14.1 SDK](https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.1)
runtime: the unmodified retail DLLs from `bin/x64` and its accompanying license files.

```
py -3 tools/package-ac7.py
```

The Streamline, FidelityFX and XeSS roots default to `vendor/streamline-sdk`, `vendor/fidelityfx` and
`vendor/xess`; `--streamline-root`, `--fidelityfx-root` and `--xess-root` override them.

The packager writes the Windows archive, corresponding-source archive and SHA256SUMS.txt under
`build/releases`. It refuses a dirty source tree, includes a source-commit/file-hash manifest,
collects dependency notices from pinned Cargo packages (using their exact recorded upstream
revision when a crate omits a root license), and verifies every archived file against its manifest.
The current-source package includes the dedicated AC7 proxy, game plugin, Rust overlay,
retail Streamline/DLSS/DLSS-G/Reflex files, FidelityFX SR/FG and XeSS SR/FG/XeLL
runtimes with their licenses and notices. The published v0.1.0 download remains SR-only.
The optional `--expected-proxy-sha256`, `--expected-plugin-sha256` and `--expected-overlay-sha256`
require the exact validated binaries. FSR/XeSS runtime hashes are pinned to the tested SDK files.
The packager never reads or writes the game installation. As corrected on 10 October,
its proxy input matches the deployer: `build/windows-x64/ac7/bin/Release/dinput8.dll`.
The allowlist includes generation dependencies; its development README and manifest
distinguish this package from the historical SR release and fresh AC7 gameplay acceptance.

## Current-source frame-generation runtime files

DLSS-G requires matched Streamline interposer/common/DLSS-G/Reflex/PCL and NGX FG files; shared
DLSS SR also needs the SR plugin and NGX SR DLL. FSR3/4 FG uses
`amd_fidelityfx_framegeneration_dx12.dll` with the loader/upscaler set from the pinned SDK. XeSS
FG uses `libxess_fg.dll` and `libxell.dll`. Keep each SDK's notices with its runtime family.
FSR4 SR INT8 compatibility does not establish FSR4 FG support.

`eng/deploy-unity-sr.ps1` copies all three SR/FG families even when its `-FrameGeneration` default
is Off. `eng/package-unity-sr.ps1` packages local Release artifacts and the allowlisted vendor
SDK payload without reading a game directory. It defaults SR and FG independently to Auto,
sets SR Quality, excludes preference files and verifies every archived file hash. Optional
`-GameDirectory` input verifies an existing deployment before replacing its first-party files
with the Release artifacts. See [Unity guide](../games/unity-mono/README.md)
and [current status](current-status.md).

## Runtime shader patching

Shader-pack JSON is read with serde_json (MIT or Apache-2.0), pinned in Cargo.lock. The Anomaly
packager includes runtime/shader_patch/THIRD_PARTY.md. No game shader bodies are included.

3Dmigoto 8f329bd94fecc9bbcb9211ffd42a95dd7fe6b43e (GPLv3) and Zstandard
f8745da6ff1ad1e7bab384bd1f9d742439278e99 (BSD option) were downloaded for evaluation
under vendor/shader-patch with their original licences, but neither is linked or
copied into this milestone. DXBC's synthetic-only same-instruction rewrite and
checksum implementation are first-party. DXC/dxil, Khronos and Mesa backends are
not added. See docs/research/runtime-shader-patching.md for approved later scope.

## Ray reconstruction runtime files

[Ray reconstruction](ray-reconstruction.md) needs vendor files beyond the upscalers'. They come from the
sources already pinned and stand under `sha256_ray_reconstruction` in `eng/dependencies.json`;
`eng/fetch-vendor.ps1` fetches and checks them with the rest.

| File | From | Terms |
| --- | --- | --- |
| `nvngx_dlssd.dll` (48 MB), and `sl.dlss_d.dll` for the way through Streamline | the pinned Streamline 2.14.1 release zip | NVIDIA RTX SDKs License, the same text that covers `nvngx_dlss.dll` (`nvngx_dlss.license.txt`); Streamline's own files are MIT |
| `amd_fidelityfx_denoiser_dx12.dll`, loaded through `amd_fidelityfx_loader_dx12.dll` | `vendor/fidelityfx`, `Kits/FidelityFX/signedbin` | `Kits/FidelityFX/docs/license.md`, as for AMD's other signed DLLs; ship it and `3rdpartynotice.md` beside them |

No package carries them yet, because no integration hands in traced rays yet: the packagers' list is
`sha256`. An integration that does adds them to its package. The Rust records of AMD's
`ffx_denoiser.h` (MIT) are generated by `tools/generate-d3d12-vendor-bindings.py`.

`eng/package-rr-check.ps1` packs AMD's loader, denoiser and upscaler with `tools/rr-check` and AMD's licence
and notices, for a check on a card that is not at hand.

## Streamline on Vulkan

The Vulkan providers that go through Streamline (DLSS, DLSS-G, Reflex) admit one `sl.interposer.dll`, by its SHA-256:

- the corrected build, where `RSF_STREAMLINE_VK_RUNTIME` names one whose receipt holds
  (`runtime/vulkan/streamline/verify-receipt.cmake`). It is unsigned.
- or NVIDIA's own signed one, with `-DRSF_STREAMLINE_VK_SIGNED_SHA256=<sum>`, or `PINNED` for the one in
  `eng/dependencies.json`. It goes before the corrected build, has to carry its Authenticode signature, and lacks the
  corrections `runtime/vulkan/streamline/sdk-fixes` lists. A sum that is not one stops the configuration.

| | Corrected | Signed |
|---|---|---|
| DLSS upscaling | yes | yes |
| `rsf_slvk_without_dlssg`, `rsf_latencyvk_wsi_call`, `rsf_latencyvk_queue_present` in a session without DLSS-G | the SDK's lease and lock | the callback runs, the host's calls in order among themselves; the SDK's own Reflex calls are not in that order |
| the same in a session with DLSS-G | the SDK's lease and lock | refused, `VK_ERROR_EXTENSION_NOT_PRESENT` |

A release for engines that draw with Vulkan needs the corrected build for DLSS-G:
`eng/package-vulkan-runtime.ps1 -StreamlineDirectory`. `rsf_slvk_generation_support` says why a card has none.

DLSS Ray Reconstruction on Vulkan needs neither: it calls NGX in NVIDIA's driver and `nvngx_dlssd.dll`.

## AMD Anti-Lag 2

The Direct3D Anti-Lag 2 calls follow the MIT-licensed inline DX11 and DX12 headers of
[GPUOpen AntiLag2-SDK](https://github.com/GPUOpen-LibrariesAndSDKs/AntiLag2-SDK) revision
`390aa4a8c8655d0ae6e90079db2c85e103a96da3`. The Runtime no longer compiles against those headers. They are inline C++
over driver COM interfaces with no C ABI, so `runtime/orchestrator/src/latency_antilag_sdk.rs` makes the same driver
calls through the interface tables: the same `amdxc64.dll` and `amdxx64.dll` entry points, interface identifier,
structure layouts and call sequence. The `vendor/antilag2` checkout is a comparison reference only and nothing builds
from it; no sample code or runtime DLL is shipped. The Runtime owns initialization, the pre-input Update, device/vendor
gating, status and FSR DX12 frame typing. AMD hardware and supported Adrenalin drivers are required; the NVIDIA/Intel
development machine cannot establish AMD acceptance. The original licence is preserved in vendor and
`runtime/orchestrator/ANTILAG2-LICENSE.txt`, included by the game packagers, and covers the derived Rust module.

Reference header SHA-256 (compared when the Rust module was written):

- `ffx_antilag2_dx11.h`: `72659da3673d0d04ebcc7c3c4d5442bf4189c3cc99b5d2eb06ba832e5c288d31`
- `ffx_antilag2_dx12.h`: `bf4e292c040103c7d2dd25d8c86c4ecd3a35338d539428a8db6535da4f82d52f`
