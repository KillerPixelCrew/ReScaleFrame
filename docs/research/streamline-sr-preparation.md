# Streamline SR preparation

The threading contract comes from NVIDIA Streamline 2.14.1, source revision
`2122257e0fce486f91b385aa63b9a09b0a34b363`. The signed SDK directory used
by `eng/common.ps1` contains the runtime binaries. Its corresponding headers,
programming guides and plugin source are in the pinned `vendor/streamline` checkout.

| API | Published contract | Consequence for SR |
| --- | --- | --- |
| slInit, slSetD3DDevice | Non-thread-safe. Initialize at startup and bind the device immediately after creation. | Reuse an existing registration or the presentation host. A settings edit cannot initialize another Streamline instance alongside it. |
| slSetFeatureLoaded | Non-thread-safe. Flush the pipeline before changing loaded plugins. | Selecting SR requires no plugin unload. Unloading DLSS-G also removes its hooks. |
| slGetFeatureFunction, slGetNewFrameToken | Thread-safe. The feature lookup requires a registered device. | Entry lookup may use a leased registration. Source-frame identity still belongs to the live host. |
| slIsFeatureSupported, slGetFeatureRequirements, slDLSSGetOptimalSettings, slDLSSSetOptions | Non-thread-safe. | Serialize support and size queries with the SDK owner. Apply options to the viewport for which the next frame will be evaluated. |
| slSetConstants, slSetTagForFrame | Thread-safe. Tags and constants carry a frame and viewport. | Use the actual frame and its resource lifetime. |
| slAllocateResources, slEvaluateFeature, slFreeResources | Non-thread-safe. Free requires completion of preceding GPU use. | Independent command lists and viewport IDs alone cannot make an allocation concurrent with evaluation or Present. |

Sources are `include/sl_core_api.h`, `include/sl_dlss.h` and the resource allocation,
evaluation and feature-loading sections of `docs/ProgrammingGuide.md`.
`docs/ProgrammingGuideDLSS.md` describes preallocation as optional.
`docs/ProgrammingGuideDLSS_G.md` sections 7 and 8 require the common constants
and Reflex Present markers to identify the same source frame.

In `source/plugins/sl.dlss/dlssEntry.cpp`, `slAllocateResources` calls
`dlssBeginEvent` with frame index zero. The latter accesses the plugin's shared
current viewport and NGX parameters. Feature creation reads the common constants,
DLSS options, colour input and output, depth and motion tags. It also reads
exposure when present. Size, mode or preset changes recreate the feature.
A worker calling allocation with an empty command list and viewport alone cannot
warm the live feature. A mutex around cold NGX creation would still delay any
frame waiting for that mutex. The SDK specifies no upper bound for that call.

The manual-hooking guide permits creating the D3D device before initialization.
Initialize before the manual hooks can fire. For a switch to a standalone
D3D11 or D3D12 registration, the worker owns the interposer, plugin load,
device registration and size query until the frame owner adopts it. A worker
cannot publish an abandoned viewport. D3D owners check for an existing module
under the same loader lock. A shared or engine-owned registration is already
live and continues to issue its own frame tokens.

D3D11 stages the decode shader and resized output. NGX requires the immediate
D3D11 context for feature creation (`external/ngx-sdk/include/nvsdk_ngx.h`,
CreateFeature's InDevCtx contract). A deferred context cannot preallocate DLSS
while the engine uses the immediate context. The shared D3D11-to-D3D12 route
also uses a live Streamline presentation host. For these paths, options, tags
and NGX creation remain serialized with real evaluation.

For a private D3D12 registration with a camera-bearing pass, the worker sets
the new viewport's options and constants, tags the new SR12 context's own
textures and calls `slAllocateResources` on an open direct list. The pinned
plugin looks up frame zero on this entry. The private queue completes before
publication. Superseded allocated viewports free their resources before the
registration enters live SDK use. A shared D3D12 host plans its
viewport at the graphics boundary and stages its graphics resources, shaders
and descriptors. A pass without a usable source identity provides no allocation
camera. Vulkan stages private images and dispatch setup for a distinct viewport
after the shared session's serialized size query. Command-buffer recycling
retires replaced Vulkan sessions, and D3D12 uses submitted fence values or
the engine's recording-slot retirement contract.

A Windows workspace run passed 1,054 tests with three ignored. The orchestrator
fakes exercised a ready candidate superseded before adoption, an aborted cold
registration, a private allocation refusal, compatible views continuing to
evaluate, and fence-delayed context destruction. The selected-device build and
the opt-in fixtures provide separate evidence from the SDK contract.

## Windows device results, 29 November 2026

The VS 2026 Release build of core revision `fd706136` ran on the RTX 4070
Laptop GPU with NVIDIA driver 617.42. The five headless fixture invocations
each exited 0. The vendor input was the main checkout's `vendor/runtimes`
directory. The runner copied it into build scratch space. The standalone
switch measurements are CPU elapsed times on this machine.

| Fixture or switch | Observed receipt |
| --- | --- |
| Hidden D3D11 presentation bridge | Shared D3D12 DLSS output readback passed. DLSS-G accepted 16 tagged frames in fixed mode, SDK status 0, 28 aggregate Presents, 112 latency markers and all CPU tokens retired. The hidden chain reported `active=0`. |
| Shared SR callback host | Sources 4, 5 and 10 reported successful DLSS evaluation across the quality change. The cold source without a token and source 6 without depth returned the expected refusals. |
| D3D11, previously initialized DLSS | Select 0.2 ms, selection to commit 28 ms, maximum serving frame 19.5 ms, first DLSS frame 0.7 ms. |
| D3D11, fresh standalone registration after FSR3 | Select 0.1 ms, selection to commit 3,517 ms, maximum serving frame 16.4 ms, first DLSS frame 93.2 ms, maximum later frame 1.1 ms. |
| D3D12, fresh standalone registration | Private queue preallocation returned 0. Registration, resource creation, allocation and worker fence completion took 2,326 ms. |

An earlier fresh-process run measured 113.8 ms for the first native D3D11
DLSS frame. Moving initialization off-thread eliminates the measured multi-second
selection stall. First use can still miss a frame budget when NGX requires
live graphics ownership. Vulkan has fake-owner coverage here. Displayed frame generation and game playback require separate observations.

The first hardware attempt exposed two fixture dependencies. The '--enable' mode required the SDK to report active generation, and the callback fixture needed the real
overlay panel to publish its report. The existing ordering mode still calls
the real DLSS-G SDK in a hidden window. With the panel loaded, the quality
test exposed a commit between choosing the raster and reinserting its output.
The evaluation now retains the output for the already-rendered extent.
