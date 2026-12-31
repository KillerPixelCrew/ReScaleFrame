# Implementation tracker

## FSR 3 frame generation on one Vulkan queue, 31 December 2026

`rsf_fgvk_create` for FFX3 takes four queues of one family, as AMD's swapchain does, and many cards have one.
VulkanStory never needed them: it lets FidelityFX record the interpolation into its own command buffer
(`rsf_vk_fsr3_fg_evaluate_direct`) and presents both pictures itself. The Runtime offers the same to an engine's
Vulkan device now: `rsf_fgvk_create_direct`, `rsf_fgvk_interpolate` and `rsf_fgvk_copy_generated` beside the
`prepare`, `hudless` and `submitted` there were. The owner has no swapchain, sets
`FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`, copies the finished picture into an RGBA8 image of its own
(a window is often BGRA8, which need not be a storage format) and finds the UI by the HUD-less copy. A source that
cannot be interpolated is `RSF_ERROR_NOT_READY` before the first command. Contracts:
`native_ffx_vulkan_direct_contract` and the dispatch test. Written and read, not compiled or run when this entry was
made.

## Every source gives its latency token back, 25 December 2026

A D3D12 host whose ticks run ahead of its render thread had `missing=cpu-unpaced` on every Present, with
DLSS and with FSR. The Streamline host has six tokens, and a source keeps one until its Present or its
abort. Two kinds of ends never reached the owner that aborts: the `RENDER_SKIPPED` end of a source that the
next `FRAME_BEGIN` had closed by itself, and the end of a source whose facts were refused. Six dropped
sources, as a loading screen has them in its first moments, and no later source got a token, a sleep or a
marker. `native_cpu.rs` delivers both ends now (unit tests, `native_fg_cpu_contract`).

With it: a refused token is logged once (`Native failure stage=frame-token`), such a source is
`missing=cpu-failed` and not `cpu-unpaced`, `rsf_fg12_missing` hands the missing fact to the host, and
DLSS-G is switched on or off without touching Reflex options that already stand, which are refused while
the next source sleeps. Written and read, not compiled or run when this entry was made.

## Frame generation on Direct3D 12 by its maker, 25 December 2026

A native D3D12 host that owns its swapchain creation needed the presentation bridge's own functions,
provider numbers, vendor file names and card rules beside `rsf_fg12_*`. `native_fg_d3d12.h` now has all
of it for the three makers alike: `rsf_fg12_offer` (runs here, files missing, another adapter, refused),
`rsf_fg12_create_swapchain`, `rsf_fg12_select` with `rsf_fg12_selected`, and `rsf_fg12_render_end`.
FSR 4 stands in for FSR 3 where the bridge says that the adapter runs it. The rules are pure and lie in
`fg12/offer.rs` with unit tests; `tests/fg12_abi.c` covers the refusals without a swapchain. Written and
read, not compiled or run when this entry was made.

## STUAA, the Runtime's own upscaler and antialiasing, 22 December 2026

SR backend 8 needs no vendor file and is offered on Direct3D 12, through the bridge on Direct3D 11 and
OpenGL, and on Vulkan. It keeps the last 8 (full size) or 16 frames raw, each on its own, and walks back
through them for each output pixel, so nothing shown feeds back. Auto takes it where no vendor package
can serve. [The method, the measurements and where it loses](stuaa.md).

Built and tested: the workspace tests, four promises checked on the software adapter, the Vulkan path
against the Direct3D 12 one on an RTX 5080, and an [offline bench](../tests/upscaling/README.md) that
compares every SR backend with a known true picture. The CMake Release target of the Runtime DLL was
built in a checkout without the vendor SDKs; the whole CMake tree and its ctest suite were not run. Not
run in any game, not on AMD or Intel cards, and not through the Direct3D 11 and OpenGL bridge. `rsf_sr_frame` grew by `ignore_history`
(backend ABI 6).

## Vulkan host exports and packed depth

The Windows Runtime exports all 27 functions in `native_vulkan_host.h`. The loader fixture checks them in a separate process. The VS18 Debug build with Vulkan headers and the pinned FidelityFX Vulkan headers reported `rsf_vkhost_supported() == 1`.

Call `rsf_vkhost_render_config` with the capacity in `struct_size` to read the current temporal session's render extent, resolved backend, jitter phase count and texture LOD bias. It returns zero without modifying the record before a session opens, while its settings are stale, or during shutdown. Check the returned output extent against the next frame before using the plan. This query cannot predict the first frame's extent.

Frame generation accepts both GAMEPLAY and FLIGHT when enabled in settings. The host forwards the screen class to the frame policy.

Direct Vulkan SR accepts a copyable, single-sample D32S8 input. Both aspects must be shader-readable outside a render pass. The runtime copies the depth plane through a device-local buffer into R32F, restores both source aspects and retains the private resources until the command buffer retires. Each evaluation currently allocates its own image and buffer. Split FSR4 still needs R32F.

The manual `cargo test --locked -p rsf-orchestrator --lib depth_device_roundtrip -- --ignored --nocapture` check on an RTX 5080 matched all 703 float samples of a 37×19 depth clear with nonzero stencil. This checks GPU transfer and layout handling. A live engine SR evaluation and provider output check remain open.

Steam recorded native access violations in the 29 November Skyrim and Fallout 4 sessions. The shared D3D11 shader snapshot now owns only counted class instances. SR can acquire its own graphics token after a pacing refusal. Both adapters trace native cleanup, and the shared runtime records native fault PCs and stacks. COM, token, rollback and exception-dispatch fixtures passed. Gameplay acceptance is pending. [Fault and refusal investigation](research/bethesda-first-world-av-20261129.md)

The [November 29 Drag'n Wash investigation](research/drag-n-wash-20261129-run.md) reproduced non-finite skin motion, an asynchronous SR plan handoff and the player’s fatal Present HRESULT. Device tests covered skin motion and 15 temporal SR configurations. Fakes covered overlapping D3D12 mode changes with four FG providers. The [Streamline checklist results](research/drag-n-wash-streamline-checklists-20261129.md) distinguish those checks from player acceptance, which remains open.

The [29 November DLSS-G experiment](research/dlssg-31091-phase-20261129.md) found thin-edge residue with correct guides on RTX 40. All 24 generated 3× images matched the provider's multi-frame kernel control. The offscreen fixture reproduced the result without launching a game.
Fallout 4 now releases its World borrow across the SR host calls. A Windows callback fixture covers synchronous re-entry and successful publication. The historical inner detour has no recorded stack. [Native investigation](research/rust-fallout4-render-hooks.md#29-november-2026-releasing-the-world-across-sr-callbacks)

Skyrim SE and Fallout 4 preserve engine AA for FSR1 and publish resolved colour at the final scale draw. Installed executable checks, Windows synthetic tests and shader compilation passed. Moving-image acceptance is pending. [Native AA and spatial scaling](research/bethesda-native-aa-spatial-20261129.md)
Vendor SR switches on D3D11, D3D12 and Vulkan now stage DLSS graphics resources through the same worker as FSR and XeSS. Private D3D registrations initialize on the worker. The shared Streamline host retains its source-frame tokens and serializes feature calls. The workspace tests passed on Windows (1,054 passed, three ignored). The [Streamline threading audit](research/streamline-sr-preparation.md) records the SDK requirements and remaining first-evaluation cost.

The [headless device check](tooling.md#headless-streamline-device-verification) passed all five runs on the RTX 4070 Laptop. The cold D3D11 select returned in 0.1 ms and the first live DLSS frame took 93.2 ms. The private D3D12 feature preallocation completed on the worker. Hidden-window DLSS-G accepted 16 tagged frames and reported inactive.

Use `eng/deploy-game.ps1 -Game Anomaly -GameDirectory 'D:\Anomaly 1.5.3\bin' -WhatIf` to inspect a deployment.
SkyrimSE, Fallout4 and RDR2 take their game root. The dry runs resolved and hashed 28 files for Anomaly and 27 for each other game, including the canonical vendor payload. Anomaly used the thin carrier and its authored motion pack. Removing `-WhatIf` backs up replaced files under `.local/deploy-backups` and verifies each installed hash. Only the dry runs were tested.

The [28 November Drag'n Wash investigation](research/drag-n-wash-temporal-20261128.md) records the installed motion producer, corrected SR/FG row orientation, and the output-sized depth binding for URP DoF. Headless GPU checks passed with the installed shaders. Player visual acceptance is pending.

This page tracks what is built, synthetic-tested, game-tested and device-tested. Dated entries below
record each result with its failures and later corrections; a pending statement in an earlier entry
applies to that entry. [Current status](current-status.md) is the maintained summary of claims, and
the Rust port of the former C++ is recorded by the Git history and [the migration note](rust-migration.md),
not here.

| Integration | Built | Synthetic-tested | Game-tested | Device-tested | Dated entries |
| --- | --- | --- | --- | --- | --- |
| AC7 (D3D11) | Native renderer hooks, pre-tonemap SR, DLSS, FSR2/3/4, XeSS, D3D12 FG facade | Velocity, render scope and native graph fixtures | User accepted corrected SR, UI and cloud rendering and DLSS-G; FSR3 and XeSS FG have no live acceptance | DLSS, FSR and XeSS on RTX 4070 Laptop and Intel UHD | [First working target](#first-working-target), [AC7 shared frame generation](#ac7-shared-frame-generation-5-october-2026), [AC7 motion and velocity](#ac7-motion-and-velocity-improvements) |
| Drag'n Wash and Unity Mono (D3D12) | Shared shim, Mono hooks, pre-DoF SR, overlay, FG switching | Package and layout fixtures | Live SR and improved post-processing order recorded; user accepted XeSS and DLSS-G and the final FSR correction | Not recorded for MSI Claw | [Unity UI regression](#unity-ui-regression-touch-and-fg-startup-10-october-2026), [Drag'n Wash character motion](#dragn-wash-character-motion-20-october-2026) |
| Project Wingman | XInput carrier and guarded native temporal graph observer | Camera and observer contracts | User-run mission verifies readable inputs, history and rectangles | None; SR, FG and latency unimplemented | [Wingman native observation](#wingman-native-observation-11-october-2026) |
| Red Dead Redemption 2 | Common-SR adapter, scene and pacing markers, shared FG presentation, forced-DX12 ASI | Camera and capture fixtures | Four SR providers and DLSS and XeSS FG intervals accepted; shared overlay and runtime presets confirmed | Non-NVIDIA hardware unproven | [RDR2 scaffold](#red-dead-redemption-2-scaffold-25-october-2026), [FSR2 input route](#rdr2-on-intel-fsr2-input-route-orchestrator-auto-sr-and-fidelityfx-240-30-october-2026) |
| Fallout 4 AE | Native render callbacks without F4SE or ENB | Camera and host ABI fixtures | DLSS SR and FG accepted in the tested moving scene; XeSS FG interval correction accepted | NVIDIA only | [Fallout 4 AE native render callbacks](#fallout-4-ae-native-render-callbacks-16-november-2026) |
| Skyrim SE | Experimental no-SKSE pre-HDR path | Camera and host ABI fixtures | Bounded vanilla runs evaluated DLSS at native resolution; reduced-resolution SR and FG incomplete | Vendor telemetry only, no physical scanout or latency | [Skyrim SE reduced-resolution SR](#skyrim-se-experimental-reduced-resolution-sr-15-november-2026) |
| Anomaly | SR stages 1 to 5, foliage motion, shader patching | DLSS, FSR3, FSR4 and XeSS 24/24 frames on RTX 4070 | Stage 2 motion run recorded; later stages not game-tested; signature discovery not yet game-run | RTX 4070 | [Anomaly SR Stages 3-5](#anomaly-sr-stages-3-5-and-foliage-motion-12-november-2026), [Anomaly signature discovery](#anomaly-signature-discovery-24-november-2026) |
| Godot | Standard and .NET engines, Vulkan SR and FG provider fixtures | Controller and export fixtures | Not a shipped game path | Generated-image comparisons against independent midpoints; some FSR2/FSR3 object-motion cases fail | [Godot developer integration](#godot-developer-integration-in-progress-25-october-2026) |
| Minecraft (OpenGL) | Java mod with SR and FG and motion producers | Java and offscreen OpenGL checks | World geometry confirmed in the 1.1.8-dev correction; shader-pack acceptance open | None recorded | [Minecraft OpenGL SR and FG](#minecraft-opengl-sr-and-fg-17-october-2026) |

## Ray reconstruction as a choice of its own, D3D12, overlay ABI 22, 22 December 2026

Built, unit-tested and device-tested on an RTX 5080. In no game: no integration hands in traced rays yet.
[The note](ray-reconstruction.md) has the interface, the numbers, the sources and what is left.

- **Interface** (`ray_reconstruction_d3d12.h`): the engine asks before it traces, and is told which signals
  must stay raw, for the whole frame. `rsf_sr12_inputs` grew by two fields at its end; a caller that
  declares the older size runs as before.
- **DLSS Ray Reconstruction** runs behind it with the same bits as by `rr_guides`. A change of its model
  no longer needs a new context: the old feature goes once its command slots were used again.
- **FSR Ray Regeneration** is written from AMD's manual and has never run. Its inputs were read back and
  checked on the software adapter; AMD's library says no on the development card, as it should.
- **Cards without a maker's own** keep the game's denoiser, and the overlay says why.
- `tools/rr-check` compares every provider of a card with a clean picture; `eng/package-rr-check.ps1` packs
  it for a card that is not here.

Seen on the way: the crate's unit tests crash now and then when they run in parallel, on the commit
before this as well (one run in 3, 12 and 25). With `--test-threads=1` they do not. The cause is open.
`tests/sr12_abi.c` had not followed the two fields appended to `rsf_sr12_setup`; it does now.

## Ray reconstruction and engine inputs on Vulkan, 28 December 2026

Built and unit-tested (558 tests of the orchestrator pass). On an RTX 5080 under the validation layer
`rsf_rr_vulkan_test` passes, and so does `rsf_native_vulkan_test --device` for FSR 2 and 3. No engine's picture was seen.
[The note](ray-reconstruction.md#vulkan) has the interface, the formats with the guide's sections and what is open.

- **`rsf_rrvk_*`** (`ray_reconstruction_vulkan.h`): DLSS Ray Reconstruction through NGX in the steps of the D3D12 one, with
  the same `decide`, settings and overlay. What both share moved to `ray_reconstruction.h`,
  `ray_reconstruction/common.rs` and `dlss_ngx.rs`; the `rsf_rr12_*` names and layouts are as before. FSR Ray
  Regeneration is refused with `RSF_RR_REASON_API`.
- **`rsf_srvk_create_inputs`, `rsf_srvk_fsr4_create_inputs`** take `rsf_srvk_engine_inputs`: the engine's own input extent, held
  against the maker's range and refused with both numbers, and `external_exposure`. `rsf_srvk_setup` keeps its size and
  the old entries what they did.
- **The engine's exposure** then reaches DLSS (tag 13), XeSS (exposure scale texture), FSR 2 and 3, and FSR 4 through a fifth
  shared image (`RsfFsr4BridgeExposure`). DLSS Ray Reconstruction reads none and says so.
- **STUAA's kept frames** needed no field: `rsf_stuaa_set_options` is one setting for both interfaces. A test holds it.
- **`RSF_STREAMLINE_VK_SIGNED_SHA256`** admits NVIDIA's signed interposer ([dependencies](dependencies.md#streamline-on-vulkan)).

Open: the Runtime's Vulkan host uses the old entries, so its engines have neither the extent nor the exposure yet.
FSR 4 with an engine's exposure has run in no test on a card.

**AMD's file for FSR on Vulkan** stays the corrected build of SDK 1.1.4: the shaders of 2.4.0's own file declare
18 images in another format than they have ([measured](research/fidelityfx-2.4-vulkan.md)). The recipe gives the same bytes each
time now. `eng/package-vulkan-runtime.ps1` collects a release of both files with their notices.

Seen on the way: `sr12_abi` crashed since STUAA took the number behind Auto, which the test held for one that nobody has.
Clippy names two older places it did not come to before: `rsf_d3d11_present_create_for_hwnd` is declared in two ways
(`fg12/native.rs`, `gl_pipeline/dxgi.rs`), and `native_cpu.rs` has items behind its test module.

## SR backends prepared off the render thread, D3D11 pipeline ABI 6, 28 November 2026

Built and unit-tested (orchestrator and Anomaly), not game-run. The D3D12 and Vulkan hosts are not
changed yet (see the end of this entry).

- The defect, from the user's AC7 run (`rsf-dump.log`, 28 November 2026 21:35): selecting FSR4 from
  the panel ran `select_alternate` on the render thread; "SR backend 4 context created in 173 ms",
  "SR warm-up dispatch done in 33286 ms", "backend 4 prepared in 33471 ms", "selected backend 4",
  one evaluated frame, then the process exited. UE 4.18 exits when the game thread waits on the
  render fence for more than 30 s (`g.TimeoutForBlockOnRenderFence`, 30000 ms). The switch itself
  succeeded; the 33 s first-use pipeline build is what no render thread may pay.
- `sr_prepare.rs` is the core mechanism: a preparation runs on a worker thread, queues its log lines
  (vendor lines included) for the frame thread, and hands a finished result to whoever takes it; a
  preparation dropped before it finishes is abandoned and its worker releases what it built.
- `dlss_pipeline.rs`: FSR2/3/4 and XeSS selections return `RSF_DLSS_PIPELINE_PENDING` (1) at once.
  The worker builds a new legacy adapter (bridge, D3D12 session, vendor context), selects the backend
  and runs the warm-up dispatch that builds the pipelines. That adapter becomes the active one at
  commit, so the pipelines are built once. The worker never reaches the D3D11 immediate context: a
  fresh bridge has issued no D3D11 signal for its select to flush, and the warm-up records on the
  bridge's own D3D12 queue. A device created `D3D11_CREATE_DEVICE_SINGLETHREADED` prepares on the
  render thread as before. The commit runs after `on_frame` (or inside a later select): the replaced
  adapter is destroyed there, history restarts and the status reports the new backend and render
  range, which the callers plan from. A refusal keeps the active backend and is remembered for that
  backend, output and quality so a caller asking every frame does not start a worker every frame.
  The latest selection wins; a quality change or resize restarts the preparation; stop abandons it.
  DLSS and FSR1 still switch in the call. A start on a prepared backend starts on FSR1 and prepares
  it the same way.
- Callers: the D3D11 host (AC7 and every D3D11 game) records a pending backend as accepted and plans
  the status's active backend and size; Anomaly asks again at each boundary while pending and no
  longer announces a pause before a blocking select.
- `rescaleframe/dlss_pipeline.h` ABI 6: the pending result and its status contract.
- Tests: `sr_prepare` (3), `dlss_pipeline` `a_switch_is_prepared_on_a_worker_while_the_active_backend_serves_every_frame`,
  `the_latest_selection_wins_and_every_superseded_adapter_is_released_once`,
  `a_resize_or_quality_change_restarts_the_preparation_and_stop_abandons_it`,
  `a_prepared_backend_starts_on_fsr1_until_it_commits`, `a_single_threaded_device_prepares_in_the_call`,
  `d3d11_host` `a_pending_backend_plans_the_active_one_until_the_pipeline_commits`, the Anomaly
  runtime fixture's `pending` case; `tests/sr_backend_switch_device.rs` now drives frames through
  each preparation and fails on a select or frame slower than 250 ms (not run here).
- Resize and quality change of an active FSR/XeSS backend (pipeline ABI 7, same day): both used to
  recreate the vendor context in the call, and the first evaluate rebuilt the pipelines on the
  render thread. They now go through the same preparation: `set_quality` and `resize_output` return
  PENDING, the active context keeps serving (for a quality change) or the status keeps the old
  output so callers keep SR out of their frames (for a resize, whose old context cannot serve the
  new size), and the commit brings the new output texture with the new adapter. One path, `pursue`,
  serves select, quality, resize and start; going back to what serves abandons the preparation.
  The D3D11 host and Anomaly accept a pending quality change. Tests:
  `a_resize_of_a_prepared_backend_is_prepared_and_brings_its_output_at_commit`, the quality steps
  in `a_switch_is_prepared_on_a_worker_while_the_active_backend_serves_every_frame` and
  `alternate_quality_change_restarts_after_failure_limit`, the Anomaly `pending` case.
- Not changed: the D3D12 render host and the Vulkan host build the same way on the recording thread
  (`render_host/callback.rs` `create_view` -> `sr12_create`, first `sr12_evaluate`;
  `render_host.rs` `sr12_create`; `vulkan_host.rs` `Sr::open` -> `linked::open`, first evaluate). They
  need the same preparation (the vendor session created and warmed on a worker, adopted at a drained
  pass), which also needs a warm-up path for sessions on the game's own D3D12 device.
## FSR1 without camera jitter, 28 November 2026

Built and unit-tested, not game-run or device-tested.

User report: "FSR1 is not working in any of the games. Just displays a jittered scene." FSR1
(`RSF_SR_SPATIAL`) has no history, so a jittered camera only shakes its image.

- One fact: `rsf_game_sys::sampling::backend_jitters` names the backends that resolve jitter, and
  `rsf_game_render_config::jitters()` is the integration's view of it (an enabled plan with more
  than one phase). FSR1 plans one phase, as before; the header now states that the camera then stays
  unjittered and the engine keeps its own anti-aliasing.
- Core passes: both FSR1 EASU passes (sr12 on D3D12, `spatial_d3d11` on D3D11) took the camera
  jitter as a sampling offset; they now sample at the plain output-to-input mapping. The D3D11
  pipeline refused any frame whose camera reported no jitter (`frame_assembly.rs`, `has_jitter`), so
  an integration that stopped jittering for FSR1 lost every frame; FSR1 frames are now admitted
  unjittered. Both paths log once, "FSR1 input is jittered (x,y px): the integration still jitters
  its camera while FSR1 is selected", when an integration keeps jittering.
- AC7: the native views run FXAA (AntiAliasingMethod 1, [renderer roots](research/ac7-renderer-roots-20260930.md));
  the adapter switched them to TemporalAA (mode 2) for the stock temporal preparation, which applies
  the engine's Halton jitter ([sample hook](research/ac7-stability-20261001.md)). Under FSR1 it no
  longer selects mode 2, logging "native temporal sampling off". The native graph needs a jittered
  view and refuses, so the engine's own scaling presents FXAA output; AC7 does not yet run the
  Runtime's FSR1 kernel on a non-temporal seam.
- Anomaly stage 5: the adapter's own Halton jitter (`sr_stage.rs` `choose_jitter`) now follows
  the backend the Runtime pipeline serves, restarting the sequence on a change either way.
- Unchanged and checked: Unity Mono and the Unity package select URP's own FSR1 with the camera's
  original anti-aliasing (`EngineSpatial`); Godot selects its own FSR1 scaling mode; Skyrim SE
  already writes zero jitter for one phase.
- Open: Fallout 4 keeps the engine's TAA jitter global (`resolution.rs`, `state + 4`, zeroed only
  for the output scope) and excludes native TAA while RSF owns the output (`render_hooks.rs`
  `rsf_fallout4_render_gate_taa`); RDR2's jitter comes from the game's own DLSS/FSR2 mode (pixel
  jitter setter in `games/rdr2/RESEARCH-HANDOFF.md`). Both need engine-side work verified in a run.

A run must show, per game: no "FSR1 input is jittered" line with FSR1 selected; AC7 "native
temporal sampling off"; Anomaly "the selected backend takes no jitter (FSR1)" and "Halton jitter
resumes" after switching back.

### Follow-up from the game binaries, 29 November 2026

Built and unit-tested, not game-run. Each finding was read in the installed (or, for RDR2, the
decrypted dumped) executable with targeted capstone disassembly around sites the adapters already
discover; the REA, Ghidra and IDA servers were unavailable, so no database was opened.

- `rsf_game_render_config::unjittered()`: an enabled plan with one phase, the fact an engine that
  jitters by itself acts on (RDR2, Fallout 4). No plan keeps the engine's own sampling.
- AC7: the native graph now admits the unjittered view for a backend that takes no jitter
  (`graph.rs` `jitter_admitted`), so the Runtime's FSR1 pass runs at the pre-tonemap seam with the
  core sharpening, and FXAA (reviewed AA role between the root and the tonemapper) stays on after
  it. Velocity still renders without TAA through the temporal velocity patch at
  `ShouldRenderVelocities` 0x118a4e3 (`patches.rs`, [velocity gates](research/ue418-hook-map.md#velocity-gates-mapped-4-october)).
  Translucency mesh scopes keep their jitter gate: FSR1 reads no translucency mask.
- RDR2 (1.0.1491.50, `dumps/rdr2-20261025/RDR2.exe.dump`; the on-disk code is encrypted): the
  pixel-jitter setter +26f7b1c returns unless byte +0x670 is set, otherwise stores x*-2/round(w)
  at +0x664 and 2y/round(h) at +0x668 and rebuilds the projection (+26f63fc). Of its 17 callers only
  +31828f and +5fe1ce pass a non-zero pair; +31828f takes it from the generator +5a6a38, which zeroes
  its result and then copies the current sample of the active DLSS state (0x45913a0, reader
  +7bf05c), else FSR2 (0x4591a60, +7bf0b4), else TAA (0x3f28fe0, +7bf104). The same generator feeds
  the upscaler evaluate (+5c7c57, scaled, then +7ac044 with the DLSS state). The carrier must stay
  DLSS/FSR2 (it is RSF's only input route), and in that mode the jitter is the carrier's, so a mode
  switch cannot remove it. The adapter now hooks the generator (new `camera jitter` site, unique in
  both dumps) and writes zero for an unjittered plan, which unjitters projection and carrier
  parameters together and keeps the adapter's projection/NGX jitter agreement. Logs "RDR2 camera
  jitter off: the selected backend takes no jitter (FSR1)." The game's own TAA is not running in the
  carrier mode, so RDR2 has no engine AA to keep under FSR1 (inferred from the generator's source
  order, not traced to the TAA pass).
- Fallout 4 (1.11.240.0): the temporal update +182d580 writes the TAA jitter to State+4/+8
  (0x3d871a4) only with State+ac (0x3d8724c, the TAA flag the TAA query +2214fc0 also reads) set and
  State+b0 clear, from an 8-phase Halton index; otherwise it stores zero. It is the last call of
  WorldBegin +21f0ac0 (at +21f0e4c); the camera cache updates (+21f32a5...) then run builder
  +182d750, which adds the jitter to P only with State+ac and the entry's useJitter byte set, and the
  TAA effect reads the pair (+2214b73, +2218c4b). The WorldBegin detour now clears State+4/+8 after
  the original returns for an unjittered plan; the offset is the verified `temporal size` site's two
  stores. Logs "Fallout4 camera jitter off: the selected backend takes no jitter (FSR1)." The site
  formerly named "jitter store" (+165ba9f) is the frame-delta bookkeeping, not jitter.
- Skyrim SE: the process function +14edbf0 runs the effect loop (+14ee060), then effect 0x1e/0x22
  (+14edd68), then native TAA +1544da0 (call +14eddbf); TAA returns its input when byte +0x18 is clear.
  The adapter reinserts the reconstructed output before that function and sets the ratios to 1 for
  its output scope (`resolution.rs` `enter`), so native TAA there would run at output scale over
  render-scale motion and history; this is why `postprocess.rs` bypasses it on reconstructed frames,
  FSR1 included. Jitter is already zero for one phase.
- Open: Skyrim SE and Fallout 4 keep no engine AA under FSR1 (native TAA runs after the
  reconstruction seam and is excluded/bypassed there). Keeping it needs an FSR1 seam after the
  engine's image-space processing, with native TAA at render scale; not built.
- D3D12 hosts (same day): both create their FSR/XeSS sr12 contexts on the engine's recording thread
  and the first `sr12_evaluate` built the pipelines on the engine's list. `render_host/prepare.rs`
  now creates the context on a worker with its own copy of the vendor directories and warms it with
  `Sr12::warm_up` (one dispatch through the session on a queue of its own, the same
  `sr_bridge::dispatch_warm_up` the D3D11 bridge uses, waiting until the GPU retires it). The RDR2
  host (`render_host.rs`, engine-owned extents) keeps evaluating with its current context while the
  new one is built, commits at the first pass whose slots are drained, keeps the current context
  after a refusal and does not retry it, and publishes a RECONFIGURE plan at commit. The Unity host
  (`render_host/callback.rs`) already turns SR off and drains while a change applies; it now builds
  the first view's context on a worker (and later views one at a time), publishes the plan when it
  commits, which Unity reads every frame (`ReScaleFrameUpscaler.GetResolutionInfo`), and drops a
  context finished for a configuration a change has replaced. Both hosts' log callbacks queue lines
  from a worker. DLSS, FSR1 and backend zero are still created in the call. Tests:
  `an_fsr_context_is_prepared_on_a_worker_while_the_current_one_serves`, the updated callback tests
  (`provider_changes_respect_policy_and_wait_for_the_flagged_pass` covers drop-on-change and
  resize), `a_session_warms_up_at_its_own_extents_and_other_vendors_build_nothing`.
- Vulkan host (same day): it retired the old session and opened the new one on the recording
  thread (`Sr::pass`, `linked::open`); FidelityFX Vulkan builds its pipelines when its effect is
  created (`vulkan_sr.rs` `create_effect`), and the FSR4 split built them at its DX12 bridge's
  first dispatch. FSR and XeSS sessions are now opened on a worker (`Sr::stage`, sr_prepare) while
  the current session keeps serving its device and output; the new one takes over at the first
  pass after it is open, once the current one retires. The FSR4 split warms its bridge as it is
  created (`rsf_fsr4_compat::vulkan_bridge::warm_up`: one dispatch on blank images on the bridge's
  own queue, waiting on its local fence only). A Vulkan device holds no reference a worker could
  keep, so nothing is abandoned: a superseded preparation is closed when its worker finishes, and
  stop or a device change waits for every worker. Godot reads the status extent every frame
  (`integrations/godot/modules/rescaleframe/host.rs` `current_extent`), so it renders at the
  serving session's size until the commit. DLSS stays on this thread. Not unit-tested: the host
  opens sessions through `linked::open` with no seam; the FSR4 state fixture
  (`rsf_fixture_fsr4sr_state`) needs its CMake harness and fails the same lines under a cargo
  harness with or without this change.

## Frame dump projection without camera matrices, input dump ABI 2, 27 November 2026

Built and unit-tested (orchestrator `input_dump::abi` tests), not game-run.

- A source that knows near, far and the vertical field of view but not its camera matrices (an
  upscaler dispatch's parameters, say) could not record them: `frame.json` writes camera fields only
  for a complete `rsf_camera_frame`, and filling one with zero matrices would make
  `camera_available` lie to the analyzers.
- `rsf_input_dump_projection(record, projection)` (input dump ABI 2) takes `rsf_dump_projection`
  (`struct_size`, `abi_version` 1, `near_plane`, `far_plane`, `vertical_fov_radians`, `aspect_ratio`,
  `depth_inverted`, `far_infinite`). Each value is optional (zero or non-finite is not known; the two
  conventions are known only as 0 or 1). A short structure, another version or a missing record is
  refused. It writes `projection.json` into the bundle of the armed record and never makes
  `camera_available` true; a complete camera in the record supersedes it.
- The frame record and `rsf_sr_frame` are unchanged: their versions are checked for equality across
  every integration, so the projection is an appended entry point of the dumper instead.
- Tests: `the_projection_layout_is_the_headers`,
  `a_projection_without_matrices_is_written_and_a_bad_call_is_refused`.

## Final scene on the engine's own list, 27 November 2026

Built and unit-tested (synthetic host fixtures), not game-run or device-tested. No integration uses it yet.

- The fence-retired D3D12 render host took a FINAL_SCENE pass only on the command list that carries the
  frame's SR evaluation: it looked for a pending command slot with that list and frame number, and the
  scene counted as submitted when that recording was. An engine that evaluates SR in its render lists and
  composes its final picture in a separate present list (the scene without the UI, then the UI over it)
  could not hand over its HUD-less image: the pass matched no slot and was dropped, so generation never
  got `fg_hudless` and the WINDOW pass never matched.
- A FINAL_SCENE pass on another list is now taken when a command slot holds an SR evaluation of the same
  `native_frame`, pending or already submitted. The scene remembers that list, the host calls `fg_hudless`
  on it, and the scene is submitted (`fg_submitted`) when a `submit` end carries that list. It retires no SR
  slot and signals no fence. The SR capture stays with the evaluation's slot and is not taken for such a
  scene. A list reused for a newer scene before the earlier one was submitted carries only the newer one.
- Nothing changes for a scene on the SR recording's list, and a final scene of a frame with no SR
  evaluation is still dropped.
- Test: `a_final_scene_on_the_engines_own_list_pairs_by_frame_and_submits_with_that_list`.

## Explicit render-host presentation, 27 November 2026

Built and unit-tested, not game-run or device-tested. No integration uses it yet.

- The fence-retired render host (`render_host.h`) had two presentation modes and both hook: OWNS installs
  frame generation with DXGI factory detours, ENGINE creates a MinHook observer of the engine's factory, device,
  queue and chain. An engine that creates its own D3D12 window and swap chain and wants no hooks could only use the
  separate Godot route (`rsf_fg12_install_explicit` plus `rsf_d3d11_present_create_for_hwnd`), without the host's
  services (SR through `process_upscale`, fence retirement, scene and Present matching, latency, feedback).
- `RSF_RENDER_HOST_EXPLICIT_PRESENTATION` (2) is the third mode: the host installs generation with
  `rsf_fg12_install_explicit` (the bridge is prepared, no detours) and creates no observer. The engine calls the new
  `rsf_render_host_create_swapchain(host, factory, queue, window, desc, out)` at its own creation site; the host
  checks the mode, the DIRECT queue and the adapter's window filter, calls the bridge's explicit creation, keeps the
  queue for the overlay and reports graphics ready. The engine presents on the chain it got and reports every
  boundary through the host services, as an OWNS engine does.
- An engine may instead create its own native chain (or the host refuses creation because generation was not
  installed, `RSF_ERROR_NOT_READY`): SR, submission, latency and feedback still work and frame generation has no
  chain to present on. `rsf_render_host_graphics` accepts the presentation queue in this mode;
  `rsf_render_host_device` and `rsf_render_host_factory` accept with nothing to attach. The setup struct and
  `RSF_RENDER_HOST_ABI_VERSION` are unchanged; a runtime without the mode refuses value 2 as an invalid argument.
- Unit tests: the explicit host installs explicitly, never the observer or the detour install; creation refuses
  other modes, a non-DIRECT queue, a missing window or one the filter refuses, and a host whose generation install
  failed, each before the bridge is called; a failed creation returns its HRESULT and hands out no chain; device,
  factory and graphics reports behave as described. The bridge's own explicit creation is exercised by the existing
  presentation fixture (`tests/presentation/src/fg_fixture.rs`), which was not run for this change.

## D3D12 render host publishes render_config, 27 November 2026

Built and unit-tested (synthetic host fixtures), not game-run or device-tested.

- The fence-retired D3D12 render host (`rsf_render_host_create`) now fills `render_config`, as the
  callback and D3D11 hosts already did. An integration that sizes its engine from RSF's plan sends a
  `process_upscale` pass flagged RECONFIGURE with the output extent. The host resolves the saved backend, creates
  the provider's context for the saved SR quality without engine extents, reads the provider's render
  extent (`rsf_sr12_plan`), and publishes it with that vendor's jitter phases and LOD bias
  (`rsf_game_render_config::plan`). The pass keeps native evaluation. Later passes at the planned extents
  reuse that context at the planned quality.
- The plan is native extents with `enabled` 0 when SR is off, the provider is not served or its plan does
  not fit the output, or the saved backend, quality or enable state changed after planning.
- Without a RECONFIGURE pass nothing changes: the engine keeps its own extents and the quality is still
  inferred from the received ratio (RDR2).
- Tests: `reconfigure_plans_the_saved_quality_and_publishes_the_render_config`,
  `reconfigure_publishes_native_when_sr_is_off_or_refused`; the full orchestrator library suite passes.

## D3D12 reactive and transparency masks, game ABI 26, 27 November 2026

Built and unit-tested (synthetic sr12 fixtures), not game-run or device-tested.

- `rsf_game_render_pass` gains `reactive_mask` and `transparency_mask` (game ABI 26): optional D3D12
  resources leased with the SR inputs, in NON_PIXEL_SHADER_RESOURCE during `process_upscale`, covering
  the render extent from the origin with one readable channel (R8_UNORM, R16_UNORM, R16_FLOAT or
  R32_FLOAT). The ranges are those of `rsf_sr_frame`: reactive [0, 0.9], transparency [0, 1].
- Before, the D3D12 path could take neither: `temporal_mask` is a D3D11 texture and `rsf_sr12_evaluate`
  left `rsf_sr_frame.reactive` and `.transparency` null, although the FSR and XeSS D3D12 providers
  already consume them. sr12 now validates each mask (device, single 2D texture, extent, format),
  refuses the pass for an unusable one, hands both to the provider at the render extent, holds them per
  command slot until that slot is reused, and records them in captures (`sr-reactive-mask`,
  `sr-transparency-mask`).
- D3D11 hosts ignore the new fields; `temporal_mask` stays the D3D11 hint. DLSS ignores both masks.
- Test: `reactive_and_transparency_masks_reach_the_provider`.

## One D3D12 host, Runtime FSR1 and Unity settings, 25 November 2026

Built and unit-tested, not game-run or device-tested. Rule 5 audit F4 and overlay-parity follow-up 1, on
`NightHammer1000/wave-d3d12`.

- Drag'n Wash FSR1 switch: a change of SR provider waited for a scene packet flagged RECONFIGURE, which the managed
  side records only as an inputs-only probe with depth and motion present, and the pre-UI frame-generation copy kept
  admission busy every frame; with FG on, the switch to the engine's FSR1 never completed. The Mono bridge now
  delivers the pending change at the window event once its command ring is idle, and the host applies it there.
- One D3D12 host module: `callback_host.rs` is gone; the Unity entry is `render_host/callback.rs`. Vendor packages,
  engine identity, SR context setup and the overlay's SR card are one implementation for RDR2 and Unity. Two C
  entries remain because the integrations report different retirement facts (host-fenced recordings for RDR2,
  adapter-retired command ring for Unity).
- Runtime FSR1: sr12 serves Spatial itself with an FSR1 EASU kernel (`sr12/easu.hlsl`, after AMD's MIT
  `ffx_fsr1.h`) where the engine has no spatial scaler, sampled at the jitter-free position. RDR2 now offers FSR1;
  Unity keeps URP's own FSR1, which its adapter reports. D3D11 hosts do not have it yet.
- Unity settings: SR backend, quality and enable state, generation mode, generated frames, latency, frame limit,
  status overlay, DLSS model and sharpening are `rsf_render_settings` in the preferences `[Rendering]` section,
  written on every accepted change. A key never saved keeps the adapter's `[UnitySR]` start value; the provider
  keeps fg_choice's key.
- Unity package on the same host: the D3D12 callback host gained per-view SR contexts and an attach mode, and the
  package now attaches it per session instead of keeping its own SR views, plan, settings checks, provider
  requests and view setup. `rsfu_configure`, `rsfu_settings` and `rsfu_status` translate onto the host's settings
  (stored in `preferences.ini` in the package's SDK root) and status, with the C# contract unchanged; package
  games get the shared overlay on the D3D12 route. sr12 plans FSR1 from the shared `fsr1.rs` table.

Game runs must confirm: Drag'n Wash FSR1 on and off at run time with FG on and off, and settings restored after a
restart; RDR2 upscaling unchanged and its new FSR1 image stable (jitter sign) with sharpening; a Unity package test
project on D3D12, D3D11 and Vulkan (SR per camera, the C# options and the overlay changing one setting,
status, Editor preview); FG providers and
the overlay in both. Rule 5 F9 (RDR2 screen class) and F10 (RDR2 masks) wait for a game run; the Unity package
host's generation install still happens in the integration (see the audit's F4).

## RDR2 overlay without SR or FG, 28 November 2026

Built and unit-tested, not game-tested. [Research](research/rdr2-renderer.md#overlay-present-neither-sr-nor-fg-active-28-november-2026).
DLSS SR on a shared D3D12 Streamline host falls back to the host's newest live frame token when the SR frame has
none, and names that and the no-token refusal once (core, every D3D12 game). The RDR2 adapter publishes its window
pass at RAGE's PRESENT_START marker again, before Present, and names withheld windows. FG rows name the first
missing admission fact (`missing=`).
Checks: `cargo test -p rsf-orchestrator --lib` (447 passed), `cargo test -p rsf-rdr2`, Clippy and rustfmt on both.

Follow-up the same day, built and unit-tested, not game-tested: SR quality and the selected backend's own plan
change the render size while the game runs, with only the ASI loader. The plugin's frame hook drives the ASI's
settings owner, which takes the settings manager's own lock (new discovered site "settings tick"); the core's
plan replaces the engine's DLSS and FSR2 dimension tables. ScriptHook keeps only the input guard.
[Research](research/rdr2-renderer.md#live-sr-quality-and-backend-plans-without-scripthook-28-november-2026).
`cargo test -p rsf-rdr2` with `RSF_RDR2_DUMP` (43 passed, every site resolved in the dump), orchestrator lib
(447 passed), Clippy and rustfmt. CMake was not built.

## Overlay parity across games, 25 November 2026

Built and unit-tested, not game-run. Every game's overlay now offers the same controls and values, and a value
the machine cannot serve is drawn greyed with its reason instead of being absent. One Runtime source decides the
offer: `sr_choices.rs` (SR backends from the GPU vendor and the package files, quality per backend) and
`fg_choice::resolve` (FG Auto per GPU). SR Auto, FSR2 and FG Auto are wired where they were missing (AC7, Skyrim
SE, Fallout 4, RDR2, Unity Mono, Anomaly), the per-adapter lists are gone, and the panel always draws the Sharpen
tab, Ultra Quality, the DLSS model and the empty-SR controls, greyed. Audit table, per-game results and the
follow-ups that could not be finished (Runtime FSR1, Fallout 4 reduced frame, Wingman host, Anomaly bridge default)
are in [overlay-parity-20261125.md](research/overlay-parity-20261125.md). `loader/proxy/src/dlss_bridge.c` changed
and was not compiled.

## Anomaly signature discovery, 24 November 2026

Built and synthetic-tested, not game-tested. The adapter no longer admits an executable by its SHA-256 or name or
reads per-build address tables: `games/anomaly/src/discovery.rs` resolves all 122 sites from the running executable
(104 patterns that each resolve uniquely in both 1.5.3 DX11 builds, vtable slots, the position binder object and
decoded first-person calls), matches each site's expected code at the found address and builds the profile records
from the found sites. A missing site refuses only its feature and is named in the logs; the hash is logged. The
per-build records are fixture data behind `recorded-profiles`. Checks: `cargo test -p rsf-anomaly` (171, including
the installed-executable proof for both builds), clippy with the shipping and all fixture features, the four
evidence scripts on both builds and `tools/anomaly_profile_evidence.py` (74 checks). Native CTest fixtures, a full
`eng/verify.ps1` and a game run on each build are pending. Research:
[anomaly-native-hooks.md](research/anomaly-native-hooks.md#signature-discovery-24-november-2026).

## Fallout 4 AE native render callbacks, 16 November 2026

User priority is now fully native Fallout4.exe without F4SE/ENB first, with
explicit direct-executable/module-absence proof recorded for PID64940. Compatibility
is deferred until native validation passes, not dropped. No further ENB trials
are scheduled in the native phase.

The latest [native SR dropout trial](research/fallout4-sr-dropout-20261116.md)
deployed commit4b2fa36 in PID47776 without F4SE/ENB. The user rejects repeated
SR dropout and jitter. Final counters are3824 evaluated/778 refused;668 logged
failure transitions return to success,575 on the next native frame. Bounded
rows confirm temporal/spatial recovery switching. The first detailed failure
is a predecessor-Present timeout followed by a missing shared token. Separate
mode0/copied-joining0 refusals expose a possible same-cycle snapshot race;
neither finding explains every failure yet. Exit0 occurred before handoff
completion with no root close action, so method is unverified. All21 original
destination states were independently restored, including ENB; custom INI is
unchanged. No native SR/FG/latency or moving/shader acceptance follows.

The complete Community Shaders ownership inventory and independent Claude
inventory now cover pinned revision e0e7115 and all four consumed dependencies.
The [reconciled inventory](research/fallout4-community-shaders-inventory-root-20261116.md)
records supporting passes, shader changes and recovery beyond the SR call.
The user-supplied [Fallout4 address-library check](research/fallout4-address-library-20261116.md)
adds the actual1.11.240 database, both Ryan-rsm-McKenzie upstream references and
12 matching AE call targets. Version-specific IDs confirm the previous1.11.221
offset correction; no production offset or F4SE dependency changed.
The [shader/buffer audit](research/fallout4-full-shader-buffer-audit-20261116.md)
accounts for3939 native records, including138 unnamed HS/DS, with explicit
motion/history gaps and required producer/binding work. This is offline source
and bytecode evidence, not moving-game or reduced-quality acceptance. Fresh
REA/IDA checks verify triangle production, native order and composite branches.
The shared skill and repository instructions now require this complete reference
and shader coverage before integration completion. The new capture/status
correction and bounded diagnostics passed the full
Release VS2026 gate:224 passed,14 skipped,238 total in118.80seconds, Rust checks
clean. The hidden shared-SR device fixture also passed request retention, actual
result/raster capture, status preservation and the existing reset sequence.
Runtime22830370... and EntryBE2E0BBF... are built, not yet game-tested.

The pre-native-Poll intention correction passed the full Windows Release
VS2026 gate: 224 passed, 14 skipped, 238 total in 102.79 seconds, with Rust
checks clean and the extended production-helper handoff fixture passing in
0.01 seconds. Entry F7B95E79... was deployed in native-only PID56312. The adapter
reports a genuine selected poll intention while the core owns its wait;
strict protection expires before actual native polling. Adoption and native
FG/latency acceptance remains incomplete.

That run admits actual bound/paced/completed source snapshots and FG tags,
but the user rejects flicker and visual defects. The final retained log has
1243 active/inactive transitions,852 out-of-order and270 mutex skipped-present
warnings. All three captures remain partial with present_result-3 and no final
colour, despite successful SR evaluation. This is failed visual validation,
not FG acceptance. Normal World-to-MainMenu-to-QuitDesktop exit0 and all21
original file states were verified; controller restoration completed without
cleanup error. The [final-log audit](research/fallout4-bound-cpu-marker-audit-20261116.md)
separates these observations from the still-unproved failing source predicate
and split-image writer. Native reduced-frame recovery is now built and generic-device-tested, but
undeployed at this freeze. Compatibility remains deferred until native validation.

The subsequent [provider ownership audit](research/provider-status-worker-lifetime-audit-20261116.md)
found a generic cross-thread cached-state read and unleased session lifetime,
plus a separate worker-abort mutation race. The copied-status/lifetime and DLSS
invalidation fixes passed the next225/14 Release gate,239 total in112.89seconds,
Rust checks clean, plus explicit concurrent snapshot, hidden SDK marker and
shared-SR recovery fixtures. RuntimeE2C4958A... is built, undeployed at this
checkpoint. A missing real panel caused the first shared-SR status check to
fail; a fresh release panel and explicit path resolved that prerequisite, with
the failure retained. Equivalent FSR/XeSS mutation paths remain separate work.
The audit establishes source defects, not their causation of the reported flicker.

The combined reduced-recovery Windows Release VS2026 gate passed224/14,
238 total in113.57seconds with Rust fmt/Clippy clean. Depth-scale, auxiliary and
host device/contract checks passed0.04/0.10/0.07seconds; handoff and camera
contracts each passed0.01seconds. The explicit hidden recovery r4 fixture passed
actual temporal evaluation, real pre-submit failure followed by spatial recovery,
no-camera/frozen-settings recovery and suspended retirement. The hidden marker
fixture passed separately. Runtime95CBC864... and Entry9B5C79DF... are built and
generic-device-tested, not deployed/native recovery accepted. The authority is
`.local/fallout4-research/reduced-recovery-built-20261116.json`; exact hashes and
logs are retained in the [recovery note](research/fallout4-native-reduced-recovery-20261116.md).
Three fixture-only corrections are retained with their failures: shadowed local
rename, cold reservation expectation, and missing reactivation planning. Shipping
artifact hashes did not change across those corrections. PID56312 flicker and
missing full final captures remain rejected; moving/shader/buffer/TAA-history,
stable FG and end-to-end latency acceptance remain open.

The downstream diagnostics were then deployed in native-only PID64776.
Quality1 and return-native captures completed with matched SR0/Present0;
FG stayed inactive and no prospective source reached the new receipts.
The bounded512-row ordering trace spans0.2875seconds and cannot equate
native Present entry with the adapter's later phase arming. Reason4 remains
unlocalized. Normal World-to-MainMenu-to-Desktop exit0 and all21 original
file states were verified without a cleanup timeout on this run.

Native-only PID47344/e83bb70 completed matched SR0/Present0 captures at all
five standard scale settings:1707x1067,1485x928,1280x800,853x533 and return
2560x1600. Reduced captures retain26of40 products including final colour;
native retains16of30. Root stationary observations and four numeric crop/depth/
auxiliary replays pass for these sources, with no near-domain pixels. The
earlier duplicated image remains unresolved; the attempted absolute mouse drag
did not rotate the camera and supplies no moving validation. Foreground1 FG
remains active0/tags0; provider snapshot owner1/paced3/markers9/derived6/order0
is not rendered-source latency acceptance. World to MainMenu to QuitDesktop
exit0 was creation-matched from a retained process object. The controller close
deadline expired, then exact recovery verified21of21 entries/custom unchanged.
See [native scale validation](research/fallout4-native-scale-capture-validation-20261116.md).
The next bounded downstream-phase diagnostics passed the full224/14 Release
gate in122.40seconds with Rust checks clean; EntryD0784E75... is built but
undeployed, with no input/event policy change.

The qualified unbound-renderer poll correction passed the next full Release
VS2026 gate:224 passed,14 skipped,238 total in110.40seconds, Rust checks clean
and extended handoff contract0.01seconds. Input-unbound render ownership can
survive only a generation-only unmatched poll with unchanged native ownership;
future tickets still refuse and bound predecessors retain strict invalidation.
EntryC5D02F9C... is built, not yet deployed. Final capture, native visual and
actual bound-source/FG/latency results remain unproved.

Native-only PID71716/report180644-293 deployed4657522/Runtime22830370... and
EntryBE2E0BBF... . Quality1 actually evaluated1707x1067 to2560x1600 with SR0;
stationary/menu/focus observations were clean, without reproducing or overturning
the earlier user's visual rejection. Both captures contain25of40 products at
actual evaluation sources6226/native6668 and23292/native23733, but remain partial:
matched_present=true/present_result=-3 and no final colour. Scope receipts show
unit/full-output state through Effects/UI for sampled successes. The first CPU
refusal lacks sealed/Present; later five emitted bound-poll fact sequences abort,
without proving runtime acceptance. Native World to MainMenu to QuitDesktop
exited0. All21 staged entries and custom INI were verified restored. This route
does not repair the earlier direct-world close AV. A narrow fallback-source
invalidation correction is under review; SR visual, FG and latency remain open.

Native-only PID66836/report172137-067 deployed c32d8f7/Entry72B274B9...:
module absence and corrected worker vtable/destructor/Run predicates passed.
No RESERVE/BIND/pacing/markers were observed. The user rejected the Quality1
duplicated rectangle without ENB, so ENB is not required to trigger the visual
failure. Reduced SR acceptance is refused. The partial matched capture has
only3 native inputs at full rect after reload and does not represent that
failed reduced frame. Native Quit then Desktop reproduced4CB273/C0000005;
21/21 staged files restored, including ENB, and custom INI stayed unchanged.
Native producer and input-gate investigations continue before compatibility.

The native-only PID64940/report170725-854 predicate trace identified an exact
ServingThread guard defect: vtable255E3B8 has destructorBD72E0 at slot0 and
RunBD7430 at slot1. The adapter had mistaken slot1's address for the vtable.
The correction passed full Release VS2026 verification:224 passed,14 skipped,
238 total in117.36seconds, with clean Rust fmt/Clippy. Entry72B274B9... was then
deployed to PID66836 above; Runtime8570CCC2... is unchanged. Live binding, FG and
latency remain pending. Native module receipts prove F4SE/ENB absent. Closing
reproduced native4CB273/C0000005; all21 staged entries restored and custom INI
unchanged. Deferred foreground0 quality requests do not establish SR acceptance.

Committed0992155 ran PID10792/report164621-778 with Runtime8570CCC2... and
Entry87362E64...: native-scale SR was steady about55fps, but no RESERVE/SAMPLED/
BIND receipts appeared. FGOn/latency1 settings were accepted; FGactive0/tags0,
paced0/markers0 and absent CPU owner do not accept FG or latency. The user
explicitly rejected the duplicated ENB Quality1 scene. The ED9D inner observer
refused before hooks/file on unexpected vtable ownership, separately from that
image defect. The two-row cycle probe was inconclusive while later paused.
`post-close-disposition.json` is authoritative: observation_completed=false,
owned-window-absent refusal, actual exit0 by UNVERIFIED method,20/20 restored and
custom INI unchanged. Root close actions refused; no close AV/native-Quit claim
is made for this run. No failed native predicate has yet been identified.

The worker successor association is now built and contract-tested. The full
Windows Release VS2026 gate (`verify-worker-successor-20261116.log`) exited0:
238 total,223 passed,15 skipped in130.66seconds, Rust fmt/Clippy clean and no
failures. `fallout4_worker_handoff_contract` passed0.01seconds; the additional
skip was `anomaly_fg_dlss_sroff_device`15.34seconds, not activity acceptance.
Six frozen code/fixture/CMake hashes were unchanged. Runtime8570CCC2...,
Entry87362E64... and carrierE4A809E7... identify committed0992155, built over
07afb10; full hashes are in the engine metadata. Live native binding,
FG and latency admission remain pending. ENB-associated reduced native Main
corruption below is a separate unresolved image issue, not resolved by this gate.
See [input ownership](research/fallout4-input-ownership-20261116.md).

The complete reader-padding r2 gate passed223 tests,14 skipped in119.87seconds,
Rust fmt/Clippy clean (`verify-reader-padding-r2-20261116.log`). Retain the first
run's221passed15skipped1failed XeSS inactive/generated_windows check; an
unchanged focused recheck passed6.90seconds before the complete r2 pass.
Earlier scene/input/marker and composed-depth full gates and generic hidden/
scoped device results remain historical evidence.

Root trial `native-raster-20261116-151505-988`, PID70400, used Runtime90E86B69...
and Entry463B1EED... (full hashes in [engine metadata](../games/fallout4/engine.json)).
The semantic-field padding repair was deployed and the native framebuffer
reader accepted. `manifest.json` is complete, matched_present=true,
source4121/native4598, with16 captured images among30 entries. Native world
observation was approximately55fps. The FG-Off capture's HUDless image is
explicitly unavailable; reader acceptance and later live HUDless1 receipts do
not supply that missing image or prove full visual/motion/depth quality.

FG was explicitly requested with foreground1, base54/output54fps, active0 and
zero tags. Same-source prepare logs had inputs1/HUDless1/identity1/matched1/
scene_supported1/continuous1/render_complete1, but cpu_mask1/flags0/paced0/
prospective0, provider_generation2/owner_generation0 and reservation_read0.
This is an absent bound/paced input owner, not a resource failure. The
reserved_bound1 predicate alone is not a BIND acknowledgement on a
nonprospective source. Accepted removed-MSG and marker-order0 remain narrower
facts than prospective input, generated FG or latency acceptance.

The controller completed its capture observation, then timed out120second quit
cleanup. Ordinary AltF4 followed Escape not opening the native menu. The
`trace-native-quit.jsonl` filename does not establish native Quit: the trace
captured baseline4CB273 read0x50 with the exact baseline stack and
NtTerminateProcessC0000005. No normal/native-Quit or new SR crash-cause claim is
made. The original result restored=false is superseded by authoritative
`resumed-restoration-20261116T1420476452502Z-3103b81a21864e34ac33e15f1721a1b1.json`:
exit0,20/20 verified, custom INI unchanged, original user settings SHA13D80689...
restored after sealing the root test mutation. Native prefs/custom were preserved.

The prior PID61128 sustained native/all-quality SR execution telemetry remains
valid within its scope; this newer native-scale capture does not establish broad
quality/performance, HUDless image coverage, FG, latency or full integration
acceptance. Rendering_ready remains0. See [render evidence](research/fallout4-render-integration-20261116.md),
[native inputs](research/fallout4-native-inputs-20261116.md) and
[depth conventions](research/fallout4-depth-domains-20261116.md).
A later shared-host correction preserves temporal history across unchanged
planning calls and records copied depth domains in captures. Its complete
Release gate passed223/14 in128.36seconds; the separate hidden device fixture
verified stable backend reset0 and genuine-change/failure reset1. Runtime8570CCC2...
was then deployed in the two limited Quality1 controls below. See
[planning history](research/native-sr-planning-history-20261116.md).

The committed07afb10 planning-history batch passed the complete Release gate
223/14 in128.36seconds, Rust clean; hidden actual backend reset constants were
1,0,1,0,1,0,1,0. Runtime8570CCC2.../Entry463B1EED... were unchanged between
ENB-on PID64716 source5737/native6211 and wrapper-absent PID71412
source19050/native19505. Both complete captures matched Present/SR0 with
actual reset0 and Quality1 1707x1067 to2560x1600. The ENB-on image has nested
rectangles already in native Main; the no-wrapper active source crop and
final stationary shower image are clean. Crop/depth/auxiliary/reinsertion
numeric audits agree in both. This associates wrapper presence with the
observed defect, not ENB sole-cause proof: save labels/time, camera orientation,
jitter and history differ. Reduced coexistence, moving quality, FG and latency
remain unaccepted. CPU futurehandoff is now built/full-gate-tested as recorded above;
live admission remains pending.

Both root controls used ordinary AltF4 during the close handoff, hit the known
4CB273/null50 C0000005 baseline fault and restored20/20 controller rows.
No normal/native-Quit exit is claimed. The no-wrapper report's authoritative
post-close disposition and separate ENB control receipt confirm restored=true
and exact wrapper SHA AC194BD5... after the trial. See the
[paired reduced-quality audit](research/fallout4-reduced-quality-audit-20261116.md)
for full hashes, comparison limits and artifact identities.

## Skyrim SE experimental reduced-resolution SR, 15 November 2026

The Display creation repair passed the Windows Release VS2026 gate:220 passed,
14 skipped, fmt/Clippy clean (`verify-display-coexistence-20261116.log`).
Baseline909e17e plus the working trial ran through SKSE2.3.1 with Display
Tweaks0.5.25, matching Address Library, ENB, Steam and RTSS in bounded PID60008
(`input-acceptance-20261116-080226`): prepare/start0, exact guarded Display
route and canonical outer/inner admission verified. Final vendor telemetry
reports DLSS SR1280x720 to1920x1080, FG active/generated1,693 tags and
base116/output232FPS, with renderer/SR/FG/vendor results0 and latency effective1.
This accepts bounded vendor generation telemetry, not physical scanout, measured
latency, pickup visual quality or full coexistence. Runtime foreground1 was only
a point sample; no cause for prior inactivity is established. Observation and
CloseMainWindow completed, no Skyrim remained and four restorations were
verified, but exit_code was null. The tested Entry was then permanently deployed
with backup; Runtime and INI were unchanged. Earlier PID29080 prepare0/start-5
remains historical, with its first refusing stage unproven. See
[Display creation ownership](research/skyrim-display-tweaks-creation-20261116.md).

The ABI8 wrapper-routing batch passed the coordinator's Windows Release gate:
219 passed,15 skipped, Cargo fmt/Clippy clean, plus scoped creation and plain
bridge final-Release checks. PID20280
(`input-acceptance-20261116-020919`) completed bounded SR/provider-switch
observation and normal close: exit0, ExitProcess0 with no observed AV, clean
observer detach and four hash-verified restorations. This exercises the ENB
outer-chain path with Steam typed continuation routing; it does not establish
generated FG, visual correctness or complete mod coexistence. Same-source
FG_INPUTS/WINDOW samples1152/1280/1408/1536 have adapter flags0x6, eligible1,
bound1 and refusal0, but the core retains flags22 including NO_FG despite the
matching admission facts. The subsequent explicit-provenance repair passed
`verify-explicit-fg-provenance-20261116.log`: exit0,219 passed,15 skipped and
fmt/Clippy clean. Its focused device regression passed53 sources,39 captures,
37 SR evaluations and33 tags/callbacks, including genuine sticky refusal.
PID52400 (`input-acceptance-20261116-021712`) now retains matching flags6,
continuous1 and valid1, with317 tags; PID47748 (`20261116-022508`) records316
tags. Both exited0 and restored four files. Generated output remained inactive,
so tags do not establish full FG acceptance. The latter foreground experiment
left WindowsTerminal PID35804 foreground and supports no focus conclusion.
See [close-chain routing](research/skyrim-close-chain-routing-20261116.md)
and [Steam continuation](research/skyrim-steam-present-continuation-20261116.md).

The INPUT_TIMELINE connection has bounded game evidence in
`.local/skyrim-research/input-acceptance-20261115-231558`: DLSS FG active1,
Reflex effective1, 333 tags/676 provider presentations, normal exit0 and verified
restoration. This does not establish measured latency, every input path, XeSS FG
or pause/load/menu admission. The latest parity run PID5484
(`parity-acceptance-20261115-234222`) completed F10, exited normally and restored
all four files. Native target85 R8G8_UNORM1920x1080, cropped to1280x720, matches
both R32 reactive/bias masks exactly under clamp(0.1R+G), maximum error0 and
83,422 nonzero pixels. Colour transport is off and source/backend colour match
exactly. Physical client1920x1080 matches output at144DPI. The Survival Mode
modal remained, and FG SceneNotEligible with no tags is expected refusal,
not gameplay FG or pickup acceptance. The earlier PID44520 partial capture had
unsupported native mask dumping; a still earlier trial failed before prepare
with a stale carrier ABI. Both corrections remain in the parity note.

The combined review-fix batch passed Windows MSVC Release verification with
VS2026:220 passed,14 skipped, exit0, Cargo fmt/Clippy clean
(`.local/skyrim-research/verify-skyrim-opus-fixes-20261115.log`).
Optional-mask fallback, CS initializer capture, CPU disable/release retry
handling, resolution restoration, SR-only NO_FG, guarded reads, service snapshot
and hook rechecks, the narrow sampler early-out and shared raw-mask dump repair
are built and covered by that gate plus the bounded resource run above. That
run does not exercise every rollback/refusal or compatibility branch. Optional
architecture proposals remain intentionally out; major-mod coexistence
validation is next and remains unverified.
See [parity inputs](research/skyrim-cs-parity-input-wiring-20261115.md)
and [review fixes](research/skyrim-review-fixes-20261115.md).

Skyrim now reports native pre-HDR SR/FG inputs, a HUD-less scene before UI,
and the window/context lease through actual Present. Host ABI4 wraps the final
swapchain at the guarded outer creation call; frame ABI2 and camera ABI1 stay
separate. The bounded PID50256 game run passed DLSS Quality1280x720 to1920x1080
and FSR activation through repeated prepare/Present/retirement, with normal exit.
Its runtime sample reported106tags,212provider presentations and58/116FPS.
PresentMon could not acquire ETW access, so physical display cadence and latency
are unverified. After validation, the exact tested Runtime/Entry and matched FSR
DLL set was installed with hash-verified backups; settings were preserved.
Automatic game shutdown is now disabled while the user captures.

The completed-frame overlay fix now reports active FG in bounded game runs;
FG Off and SR Off/On checks also passed. Claude's native source reservation,
adoption and binding report observed worker movement without mismatched sources.
These observations do not establish complete input consumption or pacing.
Genuine pre-input pacing, DLSS/XeSS FG,
CS/ENB handover and moving/all-material acceptance remain incomplete. Native
recognition and particular test runs do not change general readiness flags.

The device regression passed51sources, including reduced in-place DLSS followed
by live FSR enablement, with32tags/32callbacks and zero input/pacing/PCL claims.
The earlier232-test gate's two FSR failures were isolated to an old staged DLL;
both cases passed with the matched local4.0.2 DLL. The final Windows Release
gate passed: 220 tests passed, 14 skipped, zero failed; Cargo fmt and Clippy passed.

The third-person draw capture verified actual motion bindings and byte-exact
previous/current bones for three skins, including valid indexed weight ranges.
Claude's offline census now accounts for all16,044 shader containers, including
the233-container tail, against CS latest038a0a04 and the pinned release.
Riverwood captures include Effect motion and correct draw-time rigid history
for carried firewood. Pickup-only ghosting remains unresolved; steady carrying
does not verify the transition. No shader replacement was justified by these
draws. Remaining family/pass coverage is listed in the live draw research.

Independent offline review of the user's F10 frame confirms the native motion
crop, decode and pixel scale. It also establishes real differences from CS in
colour/exposure, motion conditioning, masks and model selection. None is yet a
verified pickup fix; this single frame cannot establish an animation trail.
See [SR reference parity](research/skyrim-sr-reference-parity-20261115.md).

The later poll-entry, consumer-refusal, CS and prospective-pacing batch passed
the Windows MSVC Release gate: 220 passed, 14 skipped, zero failed, with Cargo
fmt and Clippy passing. The latency_host device check was skipped, so this is
not runtime pacing acceptance. The batch implements token acquisition and pacing at RESERVE,
actual poll-entry promotion at BIND, and CS pre-initializer Upscaling exclusion.
That earlier batch left INPUT_TIMELINE disabled; the later bounded connection
and its acceptance limits are recorded above.
CS HDR wrapper forwarding is implemented, but float16 input readers, applied
colour-space facts and its post-composite HUD-less lease remain unfinished.
The final static pre-submit gap was resolved as IOManager's pure field getter.
No game interaction or deployment accompanied this verification batch; evidence
is retained in `.local/skyrim-research/verify-skyrim-prospective-cs-batch-20261115.log`.

See [FG handoff](research/skyrim-fg-handoff-20261115.md),
[core capabilities](research/d3d11-host-fg-capabilities-20261115.md),
[input ownership](research/skyrim-input-ownership-20261115.md),
[live draw coverage](research/skyrim-native-draw-coverage-20261115.md),
[prospective sources](research/skyrim-prospective-source-20261115.md) and
[camera ABI compatibility](research/unity-camera-frame-abi-20261115.md).

The shared SR regression now has actual device evidence: the explicit hidden
D3D11-host check passes eight shared DLSS evaluations and output readback on
the RTX4070, with zero D3D11 debug errors and FG Off. The identical executable
with the saved failing Runtime reproduces backend-9/pipeline-10. This check
is excluded from routine builds/CTest. No game deployment was made. See
[device regression evidence](research/skyrim-se-integration.md#shared-sr-transfer-device-regression-15-november-2026).

Native input sinks and the actual third-person camera vector consumer are now
mapped against the matching executable. A bounded live job-order probe captured
zero generations and establishes no consuming-frame association. Final-scene
metadata now retains the SR camera, convention and screen without borrowed
resources. Focused Release adapter build passed; no deployment or new FG
readiness is claimed. See
[input consumer research](research/skyrim-se-integration.md#input-consumers-and-final-scene-metadata-15-november-2026).

The shared DLSS route now normalizes camera-inclusive motion/depth into
R16G16 pixel displacement and R32 device depth before cross-API transfer.
Actual sentinel presence preserves valid zero vectors. Focused MSVC Release
builds and WARP numeric/format plus frame-assembly checks pass. This correction
is not deployed: the restored working game remains untouched and cold FG
presentation stays disabled. See the shared input correction in
[research](research/skyrim-se-integration.md#shared-dlss-input-normalization-correction-15-november-2026).

Cold FG presentation preparation is built behind the generic D3D11 host ABI2,
with native FRAME/SUBMISSION facts and an adapter window filter. The experiment
exposed duplicate Present interception, then failed combined DLSS SR transfer.
The user-visible SR regression was rolled back: the working pre-bridge DLL pair
is installed, PID10028 has successful DLSS Quality capture/result0, and the
Skyrim source leaves the bridge disabled until verified. No FG readiness is
claimed. See the
[bridge experiment and recovery](research/skyrim-se-integration.md#cold-presentation-bridge-experiment-and-sr-rollback-15-november-2026).

Native update identity now follows the synchronous render invocation into SR,
final scene and a window lease spanning actual Present. The shared D3D11 host
records these existing C ABI facts without enabling generation or pacing.
Live source541/submission541/native711 capture matches the scene/window/Present
path; after-interface bytes equal final Present. Focused Release builds, host
and Skyrim contracts and the updated capture check passed. NO_FG and unknown
screen remain. Worker input, primary submission markers, retained FG inputs and
UI extraction still need implementation. See
[source/Present research](research/skyrim-se-integration.md#native-update-final-scene-and-present-association-15-november-2026).

Native input dispatch now reports delivered keyboard/mouse/controller kinds
through the existing unframed CPU event API. It copies bounded native headers
before dispatch and emits only the kind mask after the original returns.
Worker input is not assigned a guessed source frame. Native task submission,
manager joins and concurrent callback claims are now traced; consuming-simulation
ownership remains open. Focused Release build, input contract and Skyrim plugin
contract passed. Adapter-only deployment accepted startup; positive delivered
input reporting remains unverified. Same-frame QASmoke capture now proves the
interface boundary: HUD absent before, HUD present afterwards, after-interface
bytes exactly matching actual final Present. Menus, UI-layer extraction and
FG source ownership remain open. FG and pacing remain disabled.
See [input ownership research](research/skyrim-se-integration.md#native-delivered-input-kinds-and-task-ownership-15-november-2026).

The adapter now has a guarded native interface boundary hook for F10 research.
It captures the backbuffer before/after native interface drawing using the
existing same-frame capture lease. Focused Release build and plugin contract
passed. Subsequent adapter-only deployment verified the QASmoke HUD boundary
as recorded above, without enabling FG. See the native interface boundary section in
[research](research/skyrim-se-integration.md#native-interface-boundary-capture-for-fg-research-15-november-2026).

The user reports a visible improvement after the direct DLSS motion correction.
Continued audit verified1997 native CPU bone-history samples and four actual
VS b9/b10 GPU buffer pairs against their CPU arrays. Two active Lighting VS
bytecodes consume both histories. All74 small-family archive shaders were
reviewed, including separate grass wind timers and Particle target1 normals.
Final skinned draw ranges/writes and broader material coverage remain open;
the final-draw observation window captured no draws. This research-only
checkpoint required no rebuild or fixtures. See the live skeletal audit in
[research](research/skyrim-se-integration.md#live-skeletal-history-and-small-family-audit-15-november-2026).

The third-person idle/orbit smear and grain on props exposed another defect:
canonical motion was passed directly to DLSS with reversed direction. Comparison
against Community Shaders and NVIDIA's current guide confirms native vectors
need positive Streamline scale. The generic direct DLSS path now converts once;
already resolved and legacy paths retain their existing scales. Focused Release
build/contract passed, and a settled deployed capture verifies motion_scale(1,1).
The user subsequently reported improvement; native wall motion agreement still
does not prove skin or complete temporal quality. See the latest research.

The native sampler path now supplies resolution-derived material mip bias through
a generic runtime-owned sampler cache. A guarded state-flush hook limits changes
to reduced main colour/depth draws and restores native bindings outside that scope.
Comparison/no-mip filters and foreign bindings are preserved. Focused Release
builds and one WARP sampler check passed; the game logs bias−0.584962 at DLSS
Quality1280x720, with a settled complete capture. Moving/all-material coverage,
active shadow/water/refraction and CS/ENB validation remain open. See the native
material sampler correction in [research](research/skyrim-se-integration.md).

The following preserves the preceding jitter correction and its then-open gaps.

User reports of XeSS smearing and blurry DLSS exposed an inverted temporal
jitter sign. The adapter now matches native projected geometry displacement;
auxiliary sampling keeps its previous source mapping. The focused camera
projection check and Release build passed; the fix is deployed. Settled FSR4
Ultra Performance captures have reset0; corrected XeSS/DLSS moving quality
remains unaccepted. Material mip-bias adjustment is still missing and requires
a verified native consumer. Native bone history production and separate b9/b10
uploads are now traced, without claiming live skinned coverage or shader repair.
See the research's temporal-jitter and skeletal-history corrections below.

Reduced DLSS now runs through a transactional auxiliary handoff. Depth/stencil,
normals and motion are reconstructed for native postprocessing and restored at
RendererEnd; underwater-mask retirement preserves the native DOF clear. The
reported quality-change zoom came from stale native per-frame resolution constants.
The adapter now explicitly refreshes those constants and the viewport at the
output/producer handoffs. Same-frame SR/final captures at Quality and Performance
preserve full-view landmark placement at 1920x1080. Off restores ratios, lock and
native TAA. Focused Release builds and the auxiliary WARP fixture passed; no full
suite was rerun. Active water, shader motion coverage, other SR backends, FG,
latency and CS/ENB remain unfinished. See the latest
[research correction](research/skyrim-se-integration.md#reduced-sr-auxiliary-handoff-and-zoom-correction-15-november-2026).

The following records the preceding native-only checkpoint and its failures.

Native captures now establish the auxiliary allocations and show that the DOF
average-depth input aliases a 1x1 mip of the eleven-mip SAO texture. Camera-Z
matches projection-linearized depth, not hardware Z. Dry-room underwater and
refraction buffers are zero; active coverage remains unverified. Generic capture
readback has session/view/frame guards. The reversible depth/stencil primitive
is built and WARP-tested but not connected. Reduced SR remains gated until the
other buffers and their consumer lifetimes are ready. The shared overlay also
has a foreground Insert polling fallback with a shared held-key edge, replacing
the missing route in this host. Startup window/UI binding is independent of SR
scene admission and follows the loading-to-main presentation owner. The adapter
sets DPI awareness before window creation; pointer polling supplies missing mouse
messages. The user confirmed DPI and mouse controls working at 1920x1080.
See [research](research/skyrim-se-integration.md), including the motion/input
coverage audit. The last full gate had 213 passes, 14 skips and the same two FG
failures out of 229, before the final UI fixes. Final fixes were Release-built
and directly game/user-tested; per-edit full fixtures were stopped at the user's
request. The integration, SR at reduced size, FG and latency remain unfinished.

Native resolution production is now controlled at the guarded State updater and
jitter boundary. The runtime prepares a backend size plan on the verified scene
graphics owner before geometry; the adapter applies its ratios and jitter.
A bounded Quality-mode probe rasterized 1141x699 into 1711x1048 allocations.
Viewport observations and raw depth prove geometry fills that active rectangle
and leaves clear depth outside. Reduced modes currently collect inputs through
native fallback; vendor SR is still admitted only at native resolution until
depth/stencil and post-processing auxiliaries are repaired. These modes are
experimental, not completed reduced-resolution SR support.

An early loading-thread startup attempt stalled and was terminated after a
noninvasive stack snapshot. Cold preparation now refuses before binding graphics
ownership, and planning waits for the main scene's identified execution thread.
The first scale attempt also exposed that the native resolution lock is a
nesting counter, not a boolean; lock=1 kept the primary scene full size. The
corrected unlocked scope produced the verified reduced raster. Off restored
current/previous ratios and native lock; native quality/on resumed DLSS with
a complete actual-Present capture. The regression fixture covers cold planning
refusal without touching a graphics context. See the research's resolution section.

Latest resolution-owner gate: 209 passed, 15 skipped and the same two Anomaly
FSR3 FG device failures, out of 226. The extra skip was a foreground-denied
DLSS-G activity fixture; fourteen are default opt-ins. Formatting and Clippy
passed separately. The full gate remains failed.

The exact-build no-SKSE adapter now leases native scene colour, depth, motion,
main camera and actual swapchain synchronously at the guarded pre-HDR call.
The shared D3D11 host evaluates DLSS at native resolution and returns its output
to the R11G11B10 target. The native HDR chain continues, with TAA bypassed only
after successful replacement. Native history is marked for clearing before a
later fallback. This remains experimental and rendering_ready stays zero.

Two bounded QASmoke runs evaluated DLSS successfully. A complete raw capture
joins native/backend inputs, reconstructed output and actual native Present:
1711x1048, standard Z, unjittered camera-inclusive motion, settled reset=0,
source_frame_id=null and NO_FG. Stationary motion is zero throughout; the
reinserted output is finite and differs from its source. This proves evaluation
and reinsertion, not moving-game quality, a speedup or reduced-resolution SR.
The first attempt failed NGX initialization because the project identifier was
not a GUID; correcting the identifier enabled initialization. The first capture
had offset render-ID bookkeeping and a misleading motion preview; the corrected
capture has matching native identity and completes at actual Present.

Host configuration, vendor selection, bindings, format conversion, SDK ownership,
settings and shared overlay remain generic. SR backend/preset, sharpening,
colour transport/correction and capture controls use the existing panel.
The adapter supplies native conventions and accepts only full native extents.
Camera conversion and graphics-free host ABI tests pass; the capture fixture
rejects mismatched render IDs and invented source IDs.

Reduced resolution, portable host startup without DLSS, device recreation/full
retirement, moving/skinned/transparent motion, shader repairs, job-owned input,
HUD-less FG/UI, measured latency and CS/ENB coexistence remain incomplete.
CS activation is still refused until ownership handover exists.
See [research](research/skyrim-se-integration.md) for captures and validation.

Earlier SR checkpoint gate: 210 passes, 14 opt-in skips and the same two Anomaly
FSR3 FG device failures, out of 226 discovered checks. The full gate remains
failed. Skyrim, camera, host, capture, overlay and reinsertion checks passed;
formatting and Clippy passed separately. No Rust behavior was changed.

### Earlier observer checkpoints

The no-SKSE exact-build adapter and generic XInput carrier build on Windows.
A bounded vanilla run prepared/started the runtime session and produced sixteen
readable samples from the native jitter producer, including the expected state
RVA and eight-frame sequence. No SR, FG, shader repairs, latency policy or CS/ENB
compatibility has been implemented or accepted. CS currently refuses activation.
The code-level readiness flag remains zero.
IDA also matched the native VS/PS/CS readers and package initialization; 15,811
original shader containers now have native family/stage/permutation identities.
The saved research database retains named producer functions. Runtime vector
coverage, source replacements and missing-motion corrections remain unimplemented.

The native pre-HDR caller and manager processor are now matched in IDA at
`0x153AC00` / `0x14EDBF0`, with the guarded call at `0x153ADE7`. A bounded
starting-cell run without desktop input produced sixteen pass-through calls:
native main colour is R11G11B10_FLOAT and motion candidate is R16G16_FLOAT,
both 1711x1048. No pixels, vector units or GPU leases have been validated.
The temporary starting-cell custom INI was removed and the game closed gracefully.
HDR, bloom, exposure, native TAA and dynamic-resolution processing are preserved.

Native camera construction/history/binding and main-depth ownership are now
matched in IDA. A further bounded run matched the main camera to its jitter-keyed
cache, read unjittered projection/history/origins and R24G8_TYPELESS main depth,
and exposed zero initial history components. Initial history is not yet validated.
Reference State frame-count/flag names do not
match this executable's jitter floats and cannot establish frame identity.
Original DXBC arithmetic establishes selected written-motion conventions and
literal target-1 repair candidates; live draw/binding coverage remains open.
GPU leases, shader repairs and vendor evaluation are still unimplemented.

The adapter now reports native update begin/end and render-entry CPU facts through
the existing game API. Both bounded runs carried update sources into pre-HDR,
and the runtime accepted the first 32 emitted facts. Gameplay input polling was
observed on seven threads outside that thread-local scope, so worker input-to-
simulation ownership remains unresolved and the runtime uses labeled substitutes.
No vendor sleep or latency policy was added to the adapter or carrier.
Shared SR reinsertion now converts floating HDR formats into offset native targets
and mirrors, preserving linear values, alpha and inherited GPU state. Its WARP
fixture passed; this is not an SR evaluation in Skyrim.

[Research](research/skyrim-se-integration.md) records the exact executable,
current references, original shader inventory, matching CS release/PDB, hook
bytes, deployment and run. [Engine metadata](../games/skyrim-se/engine.json)
distinguishes observation from processing. The next implementation work is GPU
pass ownership, complete temporal inputs, CS ownership handover and shader repair.

Validation: Skyrim ABI and generic/existing Wingman XInput contracts passed.
The latest Release VS2026 gate reached 224 tests but two Anomaly FSR3 FG device fixtures
failed, and reproduced in isolation. Three carrier/Skyrim checks passed in the
focused rerun. Formatting and Clippy passed separately. The full gate remains
failed pending those device failures; no Rust behavior was changed.

## Runtime shader patching for Anomaly, 12 November 2026

Core source patching, .rsfpatch loader/build-inspect CLI, original DXBC proof,
cache/reflection and D3D11 interception are implemented. Anomaly supplies its
engine includer and RSF-authored rules. Native parity: all 454 shader outputs
match the Python merged output byte for byte. Synthetic/WARP: source proof,
refusals, cache and a same-length DXBC instruction edit/readback pass.
The new provider/reload/pack path is not game-tested and nothing was deployed.
Full gate results and remaining acceptance are recorded in
[the gate report](research/runtime-shader-patching-gate.md). Release VS2026:
201 native tests passed, 12 skipped; fmt/Clippy and 73 Rust tests passed.
No readiness flag changed.

## Touch-first overlay panel, overlay ABI 16, 12 November 2026

The shared panel is rebuilt for handheld touch screens from the agreed mockup. It is a
full-height sheet with a tab rail (Upscale, Frames, Sharpen, Game, Display) and a status strip
of what is in effect. Choices are segment buttons, switches are full-width rows, and values use
−/+ steppers that repeat while held and apply once on release. Every target is at least 48
points. Pending and refused states sit next to their control, and backends or providers that
are not offered are named. Overlay ABI 16 adds `stats.ui_preferences`, an opaque layout word
(panel size, side and FPS overlay detail), and `intent.close_requested` and
`ui_preferences_changed`. The overlay hosts close the panel on `close_requested` (the close
button, or a tap that starts and ends outside the sheet). The shared overlay service, the D3D12
render host and Unity save the layout word as `OverlayLayout` in their existing INI section. The
AC7 carrier keeps it for the session only, as it already does for the FPS overlay switch. The
input layer opens and closes the panel on a three-finger tap
(WM_POINTER, or WM_TOUCH when no pointer messages arrive). It tracks the tap while hidden
without consuming touches, and cancels the panel's own contact when a second finger lands.
The render and output resolution in the status strip come from the runtime's stats, not from
a per-level estimate. Rust: 54 overlay tests, including a 44-point touch-target check over every tab, plus
fmt and Clippy. Debug VS2026: 215/215 native tests passed with the rebuilt panel DLL. Not
game-tested or touch-device-tested. Whether Proton/Wine on the Steam Deck delivers three-finger
WM_POINTER or WM_TOUCH contacts is unverified; Insert still opens the panel there. Steam Input
can bind Insert to a back button.

## Anomaly SR Stages 3-5 and foliage motion, 12 November 2026

SR Stage 3 adds Halton jitter to the world and the six first-person projections once each, and
a world-window mip bias, all restored on every exit; a static scene under jitter gives 0.003 px
worst motion in the device fixture. Tree and grass motion history uses a CDetailManager window
hook and the engine's staged VS constants. SR Stage 5 evaluates the shared RSF pipeline at the
seam through a new generic `rsf_get_d3d11_sr_api` export. The generic pipeline gained validity
sentinel handling and a `standard_depth` option for FSR/XeSS (pipeline ABI 5; AC7 unchanged).
Fixtures: DLSS, FSR3, FSR4 and XeSS evaluated 24/24 frames each on the RTX 4070; the D3D11 to
D3D12 shared-host and RDR2 host fixtures passed. Release VS2026: 192 discovered, 181 passed, 11
optional skips, fmt/Clippy. Stages 3-5 and foliage motion are not yet game-tested.

## Anomaly Stage 2 and motion game run, 12 November 2026

At 3ac6cb0, SR Stage 2 and Motion were accepted in game with their counters consistent and 0
faults: scale 1.0 matches stock, 0.67 and 0.5 are registered and only softer, motion vectors are
plausible and the motion target follows render size. PDA, scope, item-attached UI, fluid and a
moving NPC were not exercised; the laptop is CPU-bound, so no GPU gain was measurable. The stock
engine crashes with `r2_ssao_mode` default plus `r2_ssao_blur` even with RSF disabled.
Evidence: `.local/anomaly/wave5-game/result.json`.

## Anomaly SR Stage 2 and motion MRT, 12 November 2026

The ae714a2 game run accepted the overlay panel (seen through adapter captures, click applied
and persisted, relayout on resize) and SR Stage 1 (counters consistent, 0 faults, images
matching stock within run-to-run noise; the glass-pane difference is stock brightness drift).
SR Stage 2 (`SRStage=2`, `SRScale`) renders nine world targets, depth and the viewport at render
size and upscales once at the seam; occlusion queries get a render-size stand-in RT and the SSAO
static viewport is swapped. `Motion=1` recompiles allowlisted shaders byte-exactly, swaps in
motion variants per draw with b13 history, keeps RTV2 bound and replays unpaired occluders as
zero motion. Release VS2026: 183 discovered, 172 passed, 11 optional skips, fmt/Clippy. Stage 2
and Motion are fixture-tested only. [SR seam](research/anomaly-sr-seam.md).

## Anomaly overlay capture and SR Stage 1, 12 November 2026

The d75a881 game run configured and activated the overlay with working DirectInput gating, but
the panel could not be seen: desktop captures are black and F12 is blocked while it is open.
An opt-in presented-frame capture, pointer/apply logging and a deploy that ships the current
overlay DLL were added; the panel now hides SR controls when no SR choice exists. SR Stage 1
(`[Anomaly] SRStage=1`) swaps generic0/generic_temp to FP16 twins from phase_scene_prepare to the
seam and writes the stock tonemap back through an RSF round-trip shader, with guarded hooks and
an opt-in seam capture. Release VS2026: 178 discovered, 167 passed, 11 optional skips,
fmt/Clippy; Rust workspace tests passed. Stage 1 and the panel are not yet game-tested.

## Anomaly Observe run, overlay wiring and SR seam, 12 November 2026

Observe mode ran in Anomaly: exactly-once startup before device creation, all guarded and
geometry hooks installed, 8040 frames with no fault or reset (`.local/anomaly/wave2-observe/`).
Only ~5.5% of draws were identified; the gap is explained and per-category counters, a guarded
draw-time hook and view/first-person context producers were added. The adapter now wires the
shared overlay with DirectInput gating, with SR/FG reported unavailable. The SR seam design
chooses the phase_sunshafts/phase_blur prologue with FP16 render-size targets and an exact
inverse/forward tonemap; all Stage 0 sites are byte-guarded and verified against the exe.
The shared motion decode gained an optional validity channel. Release VS2026: 173 discovered,
162 passed, 11 optional skips, fmt/Clippy. Overlay and coverage are not yet game-tested.
[Acceptance matrix and SR seam](research/anomaly-sr-seam.md#integration-goal-and-acceptance-matrix-from-the-former-progressmd).

## Anomaly wave 1, 12 November 2026

Resumed on request. The geometry producer is audited and built into the adapter with
two registered contracts. The Runtime exports a generic `rsf_get_overlay_api` with DLL-import
and hardware D3D11 fixture tests. The Debug Godot CRT mismatch is fixed at its CMake cache
source. Release VS2026: 168 discovered, 157 passed, 11 optional skips, fmt/Clippy. Built and
synthetic-tested only; nothing was deployed or game-tested. [Acceptance matrix](research/anomaly-sr-seam.md#integration-goal-and-acceptance-matrix-from-the-former-progressmd).

## Anomaly checkpoint, 12 November 2026

Implementation was paused for the day. The detailed acceptance matrix, build/device evidence,
installation cleanup, overlay requirement and ordered resumption checklist are in
[the acceptance matrix in the SR seam note](research/anomaly-sr-seam.md#integration-goal-and-acceptance-matrix-from-the-former-progressmd). Full in-game SR/FG and overlay
integration remain incomplete. No RSF DLLs or shader replacements were deployed to Anomaly.

## Anomaly DLL-only integration research, 11 November 2026

Source and primary-vendor documentation review identified the PDA backbuffer-copy producer,
once-per-frame UI guards, separate 3D item UI, and non-presenting scope frames. World/output
resolution separation and a linear-color SR seam still require renderer changes through guarded
DLL hooks; generic scene intermediates are currently 8-bit LDR. Installed DX11/AVX fingerprints
and the DirectInput import identify entry candidates, not working hooks.

RSF has reusable D3D11 SR/FG mechanisms, but the inspected native FG path does not populate a
separate UI resource, and the combined carrier still includes AC7/orchestrator components.
At the research-only checkpoint, no native code, game binary, shader cache or engine source had
been changed, and no Anomaly build, injection, SR/FG or visual acceptance had been performed.
[Evidence, vendor references and proposed first gate](research/anomaly-world-space-ui.md).

### Subsequent native work (in progress)

The Runtime DLL now exports a size/version-checked `rsf_get_d3d11_present_api` table for
22 existing presentation-bridge operations. The adapter can reach the existing owner without
embedding another runtime. C++ and C11 real-import tests are registered in the main CMake test
suite; both passed after a fresh main-preset Windows/MSVC Debug build. The isolated worker's
Debug and Release logs also record two passing contracts per configuration. This proves ABI
access and refusal behavior, not graphics initialization or in-game presentation.

The thin carrier's intentionally malformed runtime/adapter fixture exposed a Windows loader
popup. Library-controlled loads now apply temporary thread-local error suppression and restore
it before adapter entry. An independent native host with process/thread modes initially zero
verified both malformed-image refusals: no dialogs, original modes restored, error 193 logged,
and genuine system forwarding preserved. Evidence: `.local/anomaly/modal-regression/result.json`.

The full Windows/MSVC Release verification subsequently passed: 163 discovered native tests,
152 passed and 11 optional/device-dependent skips, followed by Cargo formatting and Clippy.
The full Debug build failed on a Godot/runtime CRT/iterator-debug-level mismatch; focused
Anomaly/loader Debug contracts passed. Later shader/geometry worker additions still need main
registration and a renewed full gate. Evidence: `.local/anomaly/verify-{debug,release}.log`.
Anomaly SR/FG/PDA/scope/overlay gameplay acceptance remains pending.

CPU temporal-history/planning contracts and shader inventory/staging tests are now registered in
the main suite. Fresh main-preset MSVC Debug execution passed all 17 internal temporal cases,
the expected-failure unknown-selection check, and all eight Python shader-tool cases, including
the local FXC byte-identity regression. CPU history and declaration-only shader staging do not
produce GPU motion or establish a usable SR seam. The reviewed r3 tree contains 449 files;
55 geometry-stage roots are identified, 44 stage roots remain unclassified, and one tree wrapper
has a blocked recursive include. See `docs/research/anomaly-shader-inventory.md` for source evidence.

## FidelityFX Vulkan static line width, 8 November 2026

The SDK export recipe now reproduces the two approved zero-to-one line-width
edits from `d590225`, keeping the original source pin and all previous corrections.
Both full-file hashes are checked before either export is patched. Schema 2
receipts bind exact correction/source identities and reject stale or mutated
exports; Godot staging/build identities include the correction.

The complete Release SDK/API runtime built with VS2026. RSF verification passed
(92 executed, 11 optional skips), three actual SDK graphics pipelines passed with
`wideLines` disabled, and 24 FSR2/FSR3 SR frames passed pixel/reset/ownership tests
with zero core/synchronization errors. The initial long-path build failure is
preserved. Built and synthetic/device-tested; guarded WSI/FG, game and VR
acceptance remain separate. [Research, artifact path and limits](research/fidelityfx-vulkan-line-width.md).

## Public FSR4 Vulkan recording API, 8 November 2026

The generic `native_sr_split_vulkan.h` C ABI exposes the existing FSR4
Vulkan/DX12 split-record owner through create/plan/evaluate/checked destroy,
with size/version checks, explicit not-compiled refusal and leased continuation
preservation. Native SR ABI 1 and existing SR/FG/PCL/provider selection remain
unchanged. The Runtime DLL exports the four public calls and keeps the embedded
bridge's legacy entry points private. No integration policy was added.

Built with Windows VS2026 Debug: `eng/verify.ps1 -VS2026` passed (102 discovered,
91 executed, 11 optional skips, fmt/Clippy). C11 and DLL-import contract tests
passed. The public route completed six 426x240 to 640x360 evaluations on RTX 4070
Laptop GPU with INT8 compatibility, six duplicate-frame refusals and zero
core/synchronization validation errors. An initial default-adapter create refusal
is preserved separately. Built, synthetic-tested and GPU-fixture-tested;
no game, visual-quality, stereo, FG, RTSS or headset acceptance. DLSS retains
single-owner/viewport-one SR. [Contract, evidence and limits](research/public-fsr4-vulkan-api.md).

## Latency owner in the overlay, 30 October 2026

On Intel the overlay greyed out Reflex and the frame limit because both sat under the provider's
`low_latency_available`, which the XeSS provider never set, although it already runs XeLL sleep and
markers and the orchestrator passes the frame limit to XeLL's `minimumIntervalUs`. The XeSS
provider now reports availability once its XeLL context is bound. Both XeSS and DLSS providers
count frames their pacing owner accepted (`rsf_fg_status.latency_paced_frames`). Overlay ABI 14
adds `latency_pacing_owner` and `latency_paced_frames`. The panel shows the Reflex radio only for
Reflex and shows a live XeLL status line for XeLL, with the frame limit enabled for either. The count
is evidence that the SDK accepted sleep calls, not a latency measurement. Rust 41+19 tests,
Clippy and fmt with the pinned 1.94.1 toolchain (rustup installed on this device); C++ 84/84.
The save-and-reboot round trip for the refresh fix passed: after an in-game apply and normal exit
`system.xml` holds `12000/100` at index 5.

## RDR2 on Intel: settings-change crashes and the 30 Hz boot, 30 October 2026

Three faults surfaced once SR ran on the Arc B370; each has a log or dump behind it.

- **VSync toggle crash (ERR_GFX_STATE).** New per-step Present logging showed
  `physical GetBuffer failed 80070057` right after the game resized its chain to 2 buffers. With
  runtime switching the application renders into `render_buffers`, so the physical chain now
  keeps its created count (`ResizeBuffers(0, ...)`). XeSS FG's proxy had kept an index past the new
  count. Change in `runtime/presentation/src/d3d11_present_bridge.cpp`.
- **Upscaling-preset crash.** Crashpad dump `0e3dc899...`: AV in `ffx_fsr2_api_dx12_x64.dll+3163`
  calling `GetDesc` through `RDR2.exe+5730b08`, reached from the RSF native-FSR fallback. The
  game's FSR library is 2.2 (`r_input_opaque_only`, `rw_output_autoreactive`,
  `ffxFsr2ResourceIsNull`), whose description extends past the 1,352-byte 2.1.2 prefix with
  `enableAutoReactive` and `colorOpaqueOnly`. The fallback passed a truncated stack copy; it now
  passes the game's description and only sets the prefix `reset` byte after skipped frames.
- **30 Hz at every boot.** The panel's 120 Hz DXGI mode is `31550000/262912` (index 5). RAGE saves
  the rational clamped to 262144, so `system.xml` held `262144/262144`; the game then fell back to
  mode 0 (30 Hz). This also happens with `Enable=0`, so it is a base-game fault. Boot requests
  were read from the new bridge log: saved `12000/100`, `120/1` or the exact rational all produce
  `31550000/262912`. The RDR2 settings hook now stores a centihertz rational when the value exceeds
  the limit and replaces an already clamped value with the desktop refresh. Offsets: video group
  +124, numerator +148, denominator +14c, from `system.xml` member order with `ReflexSettings` +38
  as the existing calibration. Game-tested at boot from the broken file: the chain was created at
  `31550000/262912`; the save-and-reboot round trip then stored `12000/100`.
- The bridge also kept the application's fullscreen refresh, scanline order and scaling in
  `CreateSwapChainForHwnd` translation and reports them from `GetFullscreenDesc`. It used to report
  0/0. This did not cause the 30 Hz boot, which also happens without RSF.

Release VS2026 build and 84/84 ctest (11 opt-in skips, `rdr2_capture*` excluded as above); the RDR2
settings test covers the refresh policy; XeSS FG cold fixture 39 tags/result 0. In game after the fixes: a
settings apply that previously failed and three preset changes (1280x800 inputs) completed without
a presentation failure or crash. Repeated VSync toggling has not been separately confirmed.

## RDR2 on Intel: FSR2 input route, orchestrator Auto SR and FidelityFX 2.4.0, 30 October 2026

The 0.1.1 package on an Intel Arc B370 (vendor 0x8086, device 0xb083, driver 32.0.101.9150) ran
three sessions without one SR evaluation. The game used its FSR2 carrier (`FSR2=0->2/3`, input
1130x706 into 1920x1200), but `rdr2.log` has no FSR dispatch, fallback, refusal or SR context
line. Every such path logs on first entry, so the patched import slot `+6032a98` never routed a
dispatch. The vendor census that recorded 4,412 dispatches hooks the DLL export instead
(`loader/census/src/census_internal.h`), as does OptiScaler (`inputs/FSR2_Dx12.cpp`,
revision `e7e3872d410f704479d94d318d68d163b6b58947`). The decrypted 25 October dump confirms the
static route (`+26f0505 call 2ea0af5`, `jmp [+6032a98]`, slot bound to the export `+3c70` at ASI
load), so the slot was displaced or bypassed later at runtime; which one is not established.

The adapter now detours `ffxFsr2ContextDispatch` in the game's Rockstar-signed
`ffx_fsr2_api_x64.dll` (timestamp `64907ede`, image `0x10000`, export `+3c70`, entry bytes
`48 85 c9 74 36 48 85 d2 74 31 8b 41 04 39 82 20`). Calls from the RDR2 image are routed; the
first caller RVA and whether the import slot resolves to the export are logged. A guarded
`ffxFsr2ContextCreate` detour (`+3ab0`) logs result, flags and sizes. FSR routing no longer
gates the DLSS route. The `2ea0af5` thunk check is dropped because nothing patches there.

SR Auto is now an orchestrator policy: `rsf_gpu_select_sr_backend` resolves the adapter
preference against the host's choices (FSR3, then XeSS fallback). The shared native host
defaults `SRBackend` to Auto (7) and resolves it from the device that records the first pass,
and the callback host uses the same function. The RDR2 package no longer writes `SRBackend=1`.

GTA V Enhanced is removed: it ships native DLSS FG, and OptiScaler covers the remaining needs.
Its adapter, ASI, tests and research note last exist at `150ff92`. The generic engine-owned
presentation mode of the shared host remains.

FidelityFX SDK 2.4.0 (`7539ae8b`) replaces 2.3.0 in `vendor/` and both packagers: FSR 2.3.4,
3.1.6, upscaler 4.1.2.4555 (SHA-256 `aad4fccc...4ccace`) and FG 4.0.2. The FSR4 INT8 compatibility
hook now keeps a table of pinned upscaler builds. In 4.1.2 the INT8 capability predicate moved
from `+8d70` to `+9960`; both are the same slot of the provider vtable (third entry after the
RTTI pointer, `.rdata+1af36b8` and `+3635270`). It adds a Shader Model 6.6 query, which the lease
already requires, and accepts ASIC family `0x96`. AMD's license text forbids disassembly of the
SDK binaries; the existing hook and this re-location depend on inspecting them.

Checks on the Intel Arc B370 with VS 2026 Build Tools 18.11: Release `eng/verify.ps1` built and
ran 86 tests, 84 passed or skipped (11 opt-in). `rdr2_capture` and `rdr2_capture_rgb10` fail
with `capture_timeout:true`: the diagnostic capture's 5 s budget is exceeded on this iGPU; that
code is unchanged. fmt and Clippy pass. With the RDR2 shared host (`rsf_unity_sr_d3d12_test`,
`RSF_RDR2_HOST_INI/ROOT`), no `SRBackend` logs `Auto SR selected backend 5` and XeSS 2.0.2 output is
accepted. FSR3 and FSR4 INT8 pass on 2.3.0 and 2.4.0 (`4.1.2.4555, RVA 0x9960`), FSR2 2.3.4
passes, and cold FG with FSR FG and XeSS FG tags 39 frames with result 0; FSR FG reports generated
frames. These are synthetic GPU fixtures.

Game run on the same device, deployment receipt `.local/deploy-backups/rdr2-intel-20261030/`
(Game DLL `0af430d5...52c57a7`, FidelityFX 2.4.0 runtimes): the game created its FSR2 context
through the export (`flags=0x29`, 960x600 into 1920x1200), and on entering gameplay the export
detour saw `RDR2.exe+26f050a`. RSF Auto selected XeSS, `SR context backend=5`, evaluation 0 and
output accepted. XeSS FG then reported `mode=1 active=1` with source frames advancing 120 and
presents 240 per 4 s. Pause produced the expected frozen-jitter native fallback. The preceding
run only reached the menus, so it shows no dispatch; that build's in-image caller filter was not
shown to be wrong. Generated-image quality, latency and HUD modes on Intel remain unchecked.

## RDR2 0.1.1 package, 29 October 2026

`tools/package-rdr2.py` builds the first RDR2 download from the post-migration Release outputs
and the AC7 0.1.1 vendor runtimes. Release VS2026 passed 104 discovered/93 executed/11 optional
skips with fmt/Clippy. The RDR2 shared-host GPU fixture passed against the staged package for
four SR providers and three cold-FG providers with the overlay open. Built and synthetic-tested;
this exact ASI/Runtime has not run in RDR2. [Build record](releases/v0.1.1-rdr2.md).

## Shared host domain repair, 28 October 2026

Game/engine policy has moved out of shared hosts: adapter setup supplies identity/configuration/
window policy; Unity owns its startup/exports/configuration and AC7 produces material mip bias.
Generic runtime mechanisms retain SDK/GPU/presentation ownership. Affected binaries build and
contract tests pass; RDR2/Unity redeployment and live preservation checks remain outstanding.

## RDR2 shared overlay and quality controls, 26 October 2026

All five performance presets now change real engine input resolution during play, including
Native/DLAA at1:1 and Native->Quality transitions. The permanent PID140840 run measured
2560x1600,1707x1067,1485x928,1280x800 and853x533 inputs into2560x1600 output; the human confirmed
it works. The fix updates RAGE's pending graphics owner before native synchronized reconfiguration.
Earlier active-only/notification attempts and their corruption are retained as failed evidence.

The shared Rust overlay replaces cancelled native UI insertion. Busy observation/full GPU-ring
UI omissions are corrected. The final FG-Off selector correction retains the last provider for
re-enable while displaying Off consistently; frontend regression/build pass, deployed, separate
post-patch visual acceptance pending. Release VS2026:97 discovered/11 optional skips, fmt/Clippy;
Rust41+19 tests/release for the panel. Frontend ABI2, overlay ABI13, game ABI19. Diagnostics default
off and caches unchanged; RTSS/Social Club corrections preserved. HDR/non-NVIDIA hardware and
complete HUD-mode acceptance remain open; broad rendering_ready stays0.

Evidence: [RDR2 research](research/rdr2-renderer.md),
[continuation](../games/rdr2/RESEARCH-HANDOFF.md), and
`.local/rdr2-tools/quality-overlay-20261026/{permanent-result.json,deployment.json}`.

## Core frame dump and AC7 HUD correction, 26 October 2026

F10 and the C API now use an orchestrator-owned named frame service across D3D11,
D3D12, Vulkan and Minecraft's GL/D3D12 bridge. GPU readers keep snapshots through
real completion and produce opaque PNGs, exact raw rows, camera/SR/FG metadata and
explicit unavailable stages. New integrations can submit named resources through
C interfaces. [Contract, boundary correction and evidence](research/core-frame-dump.md).

The user's AC7 retake confirms a genuine pre-UI scene, separate menu raster and final
image at source frame 7167/native frame 4651. Nimbus composite input one was missing
from the first exporter; it is now leased alongside input zero. The later actual FG
input is correctly named `fg_scene_color` and can contain UI. Existing FG routing
and broad readiness flags are unchanged. The stored HUD alpha is preserved as-is.

The primary 83-case native batch and the independent feature-only 78-case batch
pass, each with 11 opt-in skips; formatting and Clippy pass. D3D11/WARP, public
D3D12/WARP, Intel Vulkan with validation/RTSS, and the real hidden OpenGL pipeline
validate PNG/raw production, identities and completion. Minecraft's 43 checks pass;
Godot's native add-on and both editor editions build, as does its C# facade.
AC7, the owned Unity pair and Minecraft's JAR payload are backed up, deployed and
hash-verified. Godot's package/editors are staged. New Unity/Minecraft/Godot gameplay
capture acceptance remains open; no user's game was launched or stopped.

## End-of-day checkpoint, 25 October 2026

Stopped at the user's request, with all repository changes committed for the
next session. No completion or broad readiness claim is made.

- Latest native Release verification: 75 discovered, 64 executed, 11 opt-in skips;
  Rust formatting and Clippy pass. Log: `.local/godot/verify-godot-wrapup-20261025.log`.
- Standard/.NET editors build with the FSR1 format correction. The first new
  aggregate-matrix case correctly failed because FSR1's shader declared RGBA16F
  while RCAS wrote an RGBA8 UNORM destination. The guarded engine patch selects
  the storage format separately for EASU and RCAS. GPU retakes and updated
  Debug/Release templates remain pending. [Format evidence and build hashes](research/godot-fsr1-storage-format-20261025.md).
- `eng/test-godot-vulkan-matrix.ps1` now aggregates functional/export fixtures and
  actual generated-image reports, preserves failed cases and indexes player PNGs.
  Initial failed-control evidence is
  `.local/godot/matrix-20261025-211312-790/index.html`; the full matrix and passing
  aggregate path remain unverified. SR fixtures now accept Off, FSR1 and Auto.
- The latest XeSS FG guide-extent check passes both editions' functional cases
  and four camera-motion generated-image comparisons after the real SR plan
  settles. [Evidence](research/godot-fsr4-fg-interop-20261025.md).
- DLSS options publication removes API/synchronization errors, but a native
  secondary window still causes a shutdown access violation in driver queue
  destruction. Startup, resize, count and provider-return controls shut down
  cleanly. The primary-only latency-chain candidate failed because the SDK
  re-enabled the omitted secondary marker; that candidate was reverted.
  [Investigation and next proposal](research/godot-vulkan-dlss-fg.md).
- FSR2's six bounded diagnostic captures produced 24 intermediate outputs.
  Boundary bias is already present in reprojected history and can increase during
  rectification. This is diagnostic evidence, not a production correction.
  [Stage evidence and limits](research/godot-fsr2-stage-edges-20261025.md).
- XeSS count2/3 cannot be accepted on this NVIDIA device, whose SDK maximum is
  one. Cross-provider count preflight and general ordinal analysis were audited
  but not implemented. [Audit](research/godot-xess-mfg-capability-audit-20261025.md).

Resume with the FSR1 GPU retake, then the distinct secondary-WSI lifetime fix,
FSR2 reconstruction investigation and pending capability/scene/export coverage.
Retain the existing image gates and failed controls. Captures remain bounded;
duplicate cleanup does not disable new captures.

## Godot developer integration in progress, 25 October 2026

Latest harness milestone: XeSS FG editor image checks pass all twelve standard/.NET
object/camera/combined cases with SR0/SR5, covering 48 actual generated images and
fresh independent references. Maximum centroid error is 0.265658 output pixels;
the existing 0.35-pixel gate is unchanged. Optional foreground maintenance records
owned-window activation, bounded failures and successful retries. Rebuilt standard/.NET
Release FSR4 SR exports pass switching, resize and raw capture checks. Debug exports
pass XeSS FG/PCL switching, Off/resume and resize on both editions. Negative FG4
admission preserves the working FSR3 pipeline and continued generation on both
editions. The strict DLSS lifecycle fixture now passes all eleven phases and API
checks after the options correction, but still fails shutdown. See the [XeSS capture evidence](research/godot-xess-fg-capture-20261025.md)
and [DLSS lifecycle investigation](research/godot-vulkan-dlss-fg.md).

The Vulkan FSR4 FG adapter, shared DX12/Vulkan importer, exact-provider admission
and generic routing now build on MSVC. The Release gate passes 74 discovered tests
with 63 executed and 11 opt-in skips, plus Rust formatting and Clippy. NVIDIA
device queries correctly refuse an FSR3-only provider list. AMD execution and
generated-image acceptance remain untested. [Evidence and limits](research/godot-fsr4-fg-interop-20261025.md).

The next coordinated MSVC Release gate passes 75 discovered tests, 64 executed
and 11 opt-in skips, plus formatting and Clippy. Streamline now filters device
requirements by the selected adapter's exact LUID and gates NVIDIA latency
constructors by the selected vendor. The fresh NVIDIA pair passes standard/.NET
camera-free native-WSI PCL and standard DLSS SR switching/resize with four raw
frames. A fixed-guide extent guard also passes standard/.NET XeSS FG SR switches,
Off/resume and resize. AMD and mixed-adapter execution remain untested.
[SDK evidence](research/godot-streamline-device-requirements-20261025.md).

`integrations/godot` now contains a pinned 4.7.2 GDExtension, a native engine
module, guarded source patching and an automatic harness. Standard and .NET
editions passed the DX12/Vulkan renderer probe. The standard custom-engine DX12
run passed shared DLSS/FSR3/XeSS SR, FSR3/XeSS/DLSS FG switching, SR-independent
generation, DLSS MFG and PCL with SR/FG Off. A typeless-resource fixture passed
after correcting the shared normalizer. The C# facade now runs on the .NET engine.
Actual generated-frame dumps exposed zero motion at the native consumer despite
valid engine vectors. Declaring native callback pipeline stages and correcting
camera matrix layout/Y conventions fixed the captured inputs. The new visual
harness compares actual FSR-generated output with separately rendered midpoints
and rejects the preserved broken capture. It covers standard/.NET object and
camera motion separately. Explicit engine-owned swapchain creation also replaces
DXGI detours in this developer path. All six standard/.NET visual cases passed,
covering 24 actual generated images, and the corrected standard/.NET functional
tests passed all six provider/PCL phases with real foreground ownership. The Release
native gate passed (44 executed tests, eight opt-in skips); explicit FSR3
presentation and FSR/XeSS switching device fixtures passed separately. Vulkan
runtime remains unfinished. Standard/.NET Debug and Release exported players now
pass runtime switching and controller lifecycle fixtures, including C#; the
GDScript-only .NET Release export also passed. PCL diagnostic pings are checked
in each runtime phase, and lifecycle checks cover camera changes/cuts, pause,
Off/resume, controller replacement and PCL after the last camera is removed.
SR-enabled captures exposed a second motion convention: Godot's temporal
sentinel `(-1,-1)` requires camera reprojection. The engine module now resolves
it without replacing valid object vectors. The expanded matrix completed 30
cases and 120 actual generated frames: all vector/camera gates passed, while
26 image cases passed and four FSR2/FSR3 object-motion cases failed. The suite
fails overall and preserves the images. Most FSR2 displacement is already in the
SR source; a same-motion warmup experiment did not remove it. PCL from startup
without any camera/compositor also passed on both editions and Release exports.
Native Vulkan FSR2/FSR3 SR is now implemented as a reusable runtime service and
a Godot adapter, with same-device image leases and engine command-buffer recording.
Both editions exercise provider switching, resize/reset and actual player images.
The opt-in raw readback harness checks depth, motion and raster jitter against
scene geometry and preserves actual SR output. Validation found and corrected
FSR2 storage-format mismatches in the pinned SDK and Godot fallback, a missing
copy-destination usage flag and a null Windows surface instance. Native Vulkan
FSR3 FG now has a complete runtime swapchain owner, four reserved queues,
submission-bound input leases and actual generated-frame readbacks. Standard/.NET
functional tests cover SR-independent generation, Off/resume, resize and a
secondary native window. Validation found a truncated SDK descriptor pool and
a presenter CPU retirement race; guarded staged corrections address both.
The corrected SR Off/FSR3 image suite passes all 12 standard/.NET cases and 48
actual generated frames against new MSAA midpoint references.
Synchronization-validation present hazards also reproduce in official Godot and
remain unresolved. Vulkan PCL/Reflex now has a reusable native service, early
Streamline dispatch, CPU/source token tracking and root-window Present markers.
Standard/.NET camera-free fixtures cover On/Boost/Off, resize, synthetic input
and diagnostic pings, including a control with no FG presentation owner. A
SR Off/FSR3 image suite retains 12 passing cases and 48 actual generated
frames. The final PCL ownership/synchronization path additionally passes four
combined-motion cases and 16 actual generated images. Real WSI callbacks now
use a versioned C ABI broker, and primary/secondary SDK ownership is asserted. Other Vulkan providers remain unfinished. The SR-only readback checks do not
establish Vulkan image-quality acceptance. For DX12, resetting only selected
FSR2 history frames removes most measured source displacement; this diagnostic
does not fix the normal temporal path. The 30-case image suite still fails.
These engine/device runs
do not establish broad visual acceptance or measured latency.
An additional geometry control keeps the ordinary FSR2 cube failure visible,
while a thin camera-facing box passes its four generated-image checks. It narrows
the reconstruction investigation without changing production rendering or gates.
Vulkan SR refusal now records a spatial fallback while preserving the SDK error.
Full-image GPU gradient checks and standard/.NET missing-DLL fixtures pass;
normal SR regression also passes with C# and raw inputs. The FSR2 displacement
and other-provider work remain open.
Native Vulkan DLSS SR now shares the early Streamline/PCL session, leases the
matching CPU token, stages owned input images and uses a separate SR viewport.
Standard/.NET switching, resize, raw-input/C# checks and six DLSS SR + FSR3 FG +
PCL image cases pass. Model-switch teardown testing also exposed a deferred SDK
release that can outlive a camera-free shutdown; drained feature retirement
addresses it. Rebuilt Vulkan Debug/Release templates now pass 12 standard/.NET
exported SR, FG and camera-free PCL fixtures, with C# on .NET SR/FG and actual
PNG/raw input checks in SR. Template/player and both native-library copies are
fingerprinted. XeSS Vulkan SR now passes six standard/.NET image cases and 24
actual generated images with FSR3 FG and PCL. DLSS FG passes strict standard/.NET
checks and midpoint image comparisons, including shared DLSS SR + FG. MFG3's
private buffer-write hazard is corrected; all three actual output ordinals pass
strict GPU validation and independently rendered quarter-step comparisons.
XeSS FG's Vulkan/DX12 presenter passes standard/.NET lifecycle/C#/PCL checks; the
first standard object-motion cases with SR Off and XeSS SR pass actual generated
image and guide checks. FSR4's deferred graph split passes standalone GPU work,
both Godot editors' switching/resize checks, C# on .NET and one combined-motion
image comparison per edition. The corrected private-output capture also passes
four complete raw SR frames per edition.
The present hazard is isolated to RTSS hook injection in bounded process-only
controls. Warm steady-state FFX captures no longer show the reset/disable feedback
loop; cold startup latency remains separate. FSR2 displacement, new-provider
exports, Vulkan FSR4 FG routing and broad scene acceptance remain unfinished.
[Evidence and corrections](research/godot-engine-integration.md),
[developer integration](../integrations/godot/README.md).

## REA MCP update, 25 October 2026

Pinned and installed REA 6.8.0, with an optional private Node path in the repo
launcher and matching existing user-wide registrations. Six production stdio
checks passed the 229-tool/six-prompt catalog and target-free request; Ghidra/IDA
readiness passed. This is tooling validation, without game or target analysis.
Existing sessions need a reconnect. [Setup and evidence](tooling.md#rea-for-codex-and-claude-code).

## Red Dead Redemption 2 scaffold, 25 October 2026

26 October frontend correction: the human confirmed the ABI19 ScriptHook status overlay and
quick menu in gameplay; inline RSF rows in the stock graphics page remain unfinished. XeSS
FG flicker was measured as result3 (too few frames), resetHistory1, source-gap1 despite valid
inputs. Normal RAGE PresentEnd cleanup called provider abort for retired CPU inputs, which
clears XeSS history. Removed provider abort from this completion path while retaining shared
Streamline token retirement. Release VS2026 passes82 discovered/11 optional skips, fmt/Clippy;
backed-up Runtime68b7229e...5bd37a0 is deployed. Follow-up gameplay shows83.344 seconds/4320 source
frames/8640 SDK presented frames with37 active/error-free samples after warm-up; the human
reports improved look/feel and no orange flashes. Residual white text is observer contention;
the separate correction retains cached labels and reports stale after1s. It was backed-up/hash-
deployed as ASIa1a7c98e...e07544c at20:19 after normal exit, preserving the verified FG runtime;
the label change's visual acceptance remains pending. Evidence is
`.local/rdr2-tools/xess-flicker-20261026/retirement-deployment.json`, its preceding log/state
samples, and `rdr2-xess-retirement-verify.log`. The earlier timing-input experiment did not fix it.

Live continuation: AB executed DLSS/FSR3/FSR4 INT8/XeSS and returned DLSS in one RDR2 process,
with twenty original pixel outputs. Pause exposed a stale native NGX handle after RSF context
shutdown. A persistent registration now outlives per-feature contexts; AC passed
DLSS->FSR3->DLSS, twelve further outputs and actual Pause/Settings with native NGX success.
Release VS2026 passed 67 executed tests/11 skips, fmt/Clippy; the corrected build is deployed
with backed-up hashes in AC/deployment.json. New source brackets the engine's final output
helper, identifies its real native backbuffer through the render-target cache, and observes
native marker IDs through Present. Its GPU fixture passes fenced scene-copy pixels and state
validation. ABI18 now connects native sleep/mode/markers to shared FG presentation and
associates input, SR, scene submission and Present. Forty-frame DLSS/FSR3/XeSS GPU paths pass
39 FG tags, Fixed mode1 and debug validation, including live provider transitions. FSR3 reports
generation callbacks. Original final/HUD-less pixel copies match in the UI-free fixture.
The bridge retains the engine queue and
fence-joins Streamline's required proxy queue. A rejected raw-queue substitution crashed
ExecuteCommandLists; its debugger evidence is retained. Release VS2026 passes67 executed
tests/11 skips, fmt/Clippy. AD then exposed skipped loading inputs exhausting the six-token
pool. Ordered native PresentEnd now retires skipped CPU inputs and the SDK's authoritative
pool. A regression covers140 inputs without an image, CPU-ring wrap, then40 valid SR/FG
frames. It passes39 tags and debug validation; the final full gate is
`.local/rdr2-tools/rdr2-skipped-input-final-verify.log`.

A byte-guarded diagnostic applied equivalent skipped-token retirement to the running AD
session. DLSS FG2x/4x, Off/resume and DLSS->FSR3->DLSS SR with FG2x were accepted by real
SDK activity and driver multiplier reports. Eight SR outputs are finite; projection/inverse
residual is at most3.93483e-8. The actual scene/final2560x1600 pair differs in116394 HUD pixels
and zero outside minimap/prompts. After normal exit, the permanent Runtime9a9d0fcc...b7d055ac
was backed up and hash-deployed at18:13 with diagnostics off. Evidence is AD's
`permanent-deployment.json`, logs and `hud-pixel-comparison.json`. The installed permanent
build has not yet been cold game-tested; the game-control connection is unavailable.
All-mode HUD separation, native FSR selection, engine resolution ownership and native options
remain open. No generated-image quality or physical latency claim follows from activity.
One requested menu agent
completed and was released; [its report](../games/rdr2/NATIVE-OPTIONS-RESEARCH.md) now includes
live stock-row identities. Incidental greyed AA controls are not implemented RSF controls.

26 October implementation: native DLSS and FSR selections now normalize into one SR adapter
and execute the shared D3D12 runtime. Game ABI 17 adds synchronous acceptance, actual submission
and Present callbacks. The game plugin owns guarded hooks, current worker camera conversion,
input states and native history reset; the runtime owns settings, vendor contexts and fenced
retirement. Engine-sized inputs and supplied exposure are preserved. Standalone DLSS now forwards
its application ID and receives required manual Present bookkeeping. DLSS, FSR3, FSR4 INT8 and
XeSS passed actual GPU host fixtures with pixels, debug validation, unsubmitted-slot refusal,
submission retirement/reuse and Present. Full Release VS2026 gate passed 67 executed tests and
11 opt-in skips, fmt/Clippy (`.local/rdr2-tools/native-adapter-verify.log`). Backed-up deployment
completed with diagnostics off; `.local/rdr2-tools/native-adapter-deployment.json` records hashes.
Live game acceptance is pending. FG, PCL, native menu replacement and ownership of the render
resolution producer remain unfinished. This supersedes the older source/deployment status below.

Run AA completed 27 bundles, including 88 exact-call camera/colour/depth/motion/exposure/output
sets. All camera conversions pass, maximum projection/inverse residual `4.68364e-8`. A visually
selected static rock ROI in AA6/7 has median reprojection residuals 0.0427-0.1700 pixels, versus
1.646-11.996 with the opposite sign. Full shader identities and original pixels resolve the
previous stream-PSO gap. Pause has several scene-wide effect draws before final `BB74CEA4`
and UI; a universal first-draw boundary remains invalid. Photo/cinematic/letterboxed cutscenes,
visible Social Club overlay, full UI-only extraction and HDR remain unverified; the display has
no HDR support. [Current evidence and producer sites](research/rdr2-renderer.md#run-aa-and-native-sr-adapter-26-october).

Camera/HUD follow-up, 26 October: the guarded probe recorded 128 run-W, 320 run-X and 640 run-Z
DLSS camera samples. Matrix/jitter relationships and 192 same-frame ScriptHook comparisons are
measured; pause freezes projection while DLSS jitter advances, and one Z history reset makes
previous view equal current view. RenderDoc captures establish shader topology but replay the 3D
scene black. Native Z supplies 586 original pixel readbacks across 12 captures: normal gameplay
has a HUD-less scene copy, while wheel/pause/log/Dead Eye add scene-wide changes afterward.
Those modes cannot share an assumed first-draw HUD boundary. HDR, photo/cinematic/cutscene,
nonzero motion reprojection and complete GPU frame association remain open.

The Mor3a 0.82 source was belatedly inspected at revision `bc853d0b`; its DLSS input, frame
association, HUD-history and diagnostic capture contracts are retained in
[the integration handoff](../games/rdr2/RESEARCH-HANDOFF.md). Its nominal camera and heuristic
Vulkan HUD capture do not replace measured DX12 proof. The latest stream-PSO/F10/final-draw
probe passed the Release VS2026 gate (57 passed, eight opt-in skips, fmt/Clippy) and was deployed
with matching hash `d480f183...`, diagnostics off. Those latest changes have no live acceptance.
The complete single-request input/camera/UI capture bundle is still source work; finish it
before requesting another run. All RSF providers must use DLSS-shaped inputs regardless of the
native DLSS/FSR selection. Routing, RSF SR/FG execution and native menu replacement remain
unimplemented. [Detailed research](research/rdr2-renderer.md).

Crash investigation follow-up: removed the rejected ASI cache quarantine and its INI switch.
The ASI leaves the pipeline library, warm-up cache and marker untouched. An exact-build HRESULT
trace and unfiltered 32-frame D3D12 diagnostic stacks identified Social Club recording into a
different backbuffer than RAGE's command list. Close first returns `E_INVALIDARG`; Reset repeats
it later. A guarded in-process selector correction preserves RAGE's supplied buffer index for
external command lists and retains Social Club's original selection for its own lists. The first
corrected game run caught supplied index 1 versus current index 0, passed the prior crash point,
wrote new caches and recorded no D3D12 errors with RTSS active. The final revision was then deployed
and passed a cached Story-mode session with DLSS and FSR2, followed by another cache-reuse launch
with census and tracing disabled. The Release VS2026 gate passed 57 tests with eight opt-in skips,
formatting and Clippy. [Cause, exact bytes and run evidence](research/rdr2-renderer.md#social-club-frame-ownership-correction).
The completed census records 4,900 DLSS evaluations, 4,412 FSR2 dispatches, 13,267 Presents and
83,549 Reflex markers in its final periodic summary, with zero record drops. The user confirmed
both Story-mode paths and a normal exit. Input descriptions and call sites now feed the six-step
SR/FG sequence in the research note. Full RSF SR/FG execution, matrices, HUD separation and motion
coverage remain future integration work. Census and tracing are disabled in the final game INI;
forced DX12 and the guarded correction remain active. No changes were committed.

Added `games/rdr2`: exact-build detection of Steam `RDR2.exe` 1.0.1491.50 (build 13773296) and
a lifecycle that refuses preparation. `ReScaleFrame.RDR2.asi` is a new deployment mode: the game's
ASI loader loads it, and it runs the plugin session off the loader lock without impersonating a
system DLL. The target is forced DX12 with DLSS, FSR and XeSS SR/FG, inputs from the game's own
NGX/FSR2 calls and translation of its native Reflex markers. The fingerprint shows encrypted code,
so static analysis needed a runtime dump. At this initial scaffold checkpoint the entry had not
been loaded by the game; later game evidence and the current result are recorded above.
`eng/verify.ps1 -Configuration Release -VS2026` passed 46 native checks with eight opt-in skips,
including the new `game_rdr2_plugin_contract`, followed by formatting and Clippy.

Follow-up the same day: two user-run sessions produced decrypted-image dumps; the ASI loader runs
modules during CRT startup, after decryption. A guarded pointer write of `"d3d12"` to the engine's
API parameter (`ForceD3D12`, default on) made the game save `kSettingAPI_DX12` and build a D3D12
pipeline cache after one self-restart. New tooling: `loader/census` (`rsf_vendor_census`), a
pass-through probe recording D3D12/DXGI, Vulkan, NGX, FSR2/FFX API, XeSS, Streamline, NVAPI Reflex
and related calls with caller RVAs, stacks and decoded arguments; and module dump sidecar schema 2
(threads, MSVC RTTI, `.pdata` functions, section hashes, name lists) with IDA/Ghidra apply scripts in
`tools/dump`. At that checkpoint both were synthetically tested only. The
Release gate passed 57 native checks with eight opt-in skips, formatting and Clippy. The census is
deployed behind `[RDR2] Census=1`; the completed gameplay census is recorded above.
[Fingerprint, reference review, FG requirements and open research](research/rdr2-renderer.md).

## Drag'n Wash character motion, 20 October 2026

Added a fingerprint-guarded character shader patch and its game-specific URP motion
producer. It retains actual deformed vertex positions per renderer/submesh and writes
the existing temporal motion target for SR and FG. The original colour/depth/shadow
passes remain intact. All 64 generated variants compile; Release managed builds,
CoreCLR/shipped Mono contracts and a D3D12 moving-geometry fixture pass. The patch is
deployed locally with backups. Unity player binding and Claw visual acceptance remain
pending; the Editor fixture is blocked by a missing license. The shader audit also
identifies separate procedural mesh, skinned particle-material, VFX and fluid coverage
gaps. [Evidence, implementation and limits](research/drag-n-wash-character-motion-20261020.md).

## Drag'n Wash 0.1.1 SDK build and packaging, 18 October 2026

Removed the installed-game requirement from the Unity build/package path. Public Unity
SDK references compile the unchanged helper; Release artifacts and allowlisted vendor
runtimes produce the package without deployment. Compile references are excluded from
the download, and dependency notices and every archived file hash are checked.
Windows Release verification passed 44 native checks with eight skips and clean Rust
formatting/Clippy. The available newer URP reference cache fails the target-specific
metadata preflight; this is recorded separately from compilation, not reported as a
target-player pass. No fresh game session is claimed.
[Inputs, failed approaches and checks](releases/v0.1.1-drag-n-wash.md).

## Release target correction, 18 October 2026

Withdrew the Project Wingman observer preview to draft and removed its public
download links. Wingman remains renderer research, without SR/FG/latency/VR
processing. The requested next package is Drag'n Wash with the latest shared
runtime, Unity helper and overlay. The initial assumption that its managed build
needed game assemblies was corrected by the SDK build above.

## Windows 0.1.1 preview packaging, 18 October 2026

Prepared separate AC7 and Project Wingman observer prereleases, retaining the
stable AC7 SR-only assets. Component versions and Cargo lock entries are 0.1.1.
Fixed VS2022 C4127 template conditions with `if constexpr`; added Wingman's
allowlisted observer packager and restored the AMD loader/MFG notice to AC7's
payload. Local SDK-enabled Windows Release verification passes 44 native
checks with eight skips, formatting/Clippy and all 59 Rust tests. No fresh game
or VR acceptance is claimed. [Rationale and checks](releases/v0.1.1-windows.md).
## Reusable Unity URP package, 18 October 2026

RTSS compatibility is a hard requirement for every supported API, including active FG
and provider changes. Disabling or excluding RTSS does not satisfy this integration.

The new `integrations/unity/com.kpc.rescaleframe` package supplies URP scene colour,
depth, object/camera motion, jitter and completed-frame inputs to shared SR, FG and
PCL. It includes DX11/DX12/Vulkan bridges, Editor Game-view presentation, runtime
quality/model/provider controls, SDK-limited MFG and actual Base/output FPS counters.
The full target remains Editor Play and Windows players across all three APIs.
[Source contracts, failures and current evidence](research/unity-urp-package.md).

The current-main Release gate passed 44 native checks with eight optional skips and
clean formatting/Clippy. Unity 6000.6.6f1 / URP 17.6 built the validation player.
RTSS-enabled Unity runs executed DLSS SR with active FSR3 FG and PCL markers on all
three APIs. Follow-up runs also executed XeSS SR with active XeSS FG and FSR2 SR with
active FSR3 FG. Repeated Editor Play and runtime provider changes resumed rendering.

Corrections cover the shared Streamline owner, Play-session cleanup, RTSS's nested
creation queue association, a stable engine latency handle, DX11's cached buffer-zero
view and presentation queue, Vulkan window-thread coordination, and XeSS's 32-bit SDK
frame counters. Explicit GPU checks passed 40 DX11 physical-copy pixels through
provider changes and retained one latency handle across a wide-ID/session-epoch test.

The UPM archive is built. The latest native DLL still awaits deployment to the open
editor; it must close before its loaded file is replaced. Foreground DLSS-G/MFG,
visible RTSS OSD and broad image-quality acceptance remain open. Stock URP reproduces
the DX12 reduced-scale depth-backbuffer validation errors tracked as UUM-136054.
This integration is in progress until the remaining live acceptance is completed.

## RTX 40 MFG unlock, 18 October 2026

Integrated MFG-Unlocker's guarded RTX 40 temporal transform, provider gate and early
Streamline wrapper publication into the existing DLSS-G host. The Insert overlay uses
its existing multiplier control up to the admitted runtime capacity and reports unlock
admission separately from active generation. FG ABI 2 and overlay ABI 12 require matched
components. Other GPU architectures keep their native SDK path. [Source, lifecycle,
failed approaches and evidence](research/rtx40-mfg-unlock.md).

The explicit focused RTX 4070 Laptop fixture passed 2x, 3x, 4x and 6x with SDK-confirmed
presentation deltas, count changes, generation Off/On and repeated provider transitions.
FSR and XeSS remained active during their stages; engine buffer identities survived.
Production MSVC Release verification passed 44 native tests with eight opt-in skips,
formatting and Clippy; 59 Rust tests passed. The real overlay ABI/input/render/resize
preflight passed. The focused device run used logging instrumentation; the production
rebuild removes only that instrumentation and passed the full native gate.

The isolated build at main baseline `3cc6af2` is deployed to AC7 and Drag'n Wash, and the
rebuilt `rescaleframecraft-1.1.11-dev.jar` is deployed to N1GHT. Installed hashes match;
the upstream MIT notice is included. Backup:
`.local/deploy-backups/rtx40-mfg-20261018-094106-547`. Game settings were preserved, and
all 277 original Drag'n Wash files verified unchanged. No game was launched. Actual game
image quality, pacing, latency and other-device acceptance remain separate from the
synthetic device result.

## Shared DLSS model selection, 18 October 2026

AC7 and Unity's Insert overlay and Minecraft's Sodium/Reese's options and F8 screen now select
Default, E, F, J, K, L or M independently of quality/render scale. AC7 saves `Rendering/DlssPreset`
in its existing per-user AC7.ini. Unity saves it in ReScaleFrame/preferences.ini, with
`UnitySR/DlssPreset` as the installation default. Minecraft saves `dlssPreset` in its JSON config.
Invalid saved values fall back to Default. Driver overrides can replace this request, so the
controls do not claim to report the effective driver model.

Source rationale: the bundled Streamline 2.14.1 `sl_dlss.h` defines the supported model IDs;
its [DLSS plugin](https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.1/source/plugins/sl.dlss/dlssEntry.cpp)
compares the per-quality preset fields before evaluation and recreates the NGX feature on change,
resetting history and delaying the old feature's release. The shared SR implementations set all
quality fields together. AC7 includes the preset in its cached option comparison and both scene
and auxiliary frames. Unity and Minecraft use their existing GPU-drained reconfiguration paths.
DLSS ABI 5 and overlay ABI 11 require matched rebuilt components.

Validation: `eng/verify.ps1 -Configuration Release -VS2026` passed from isolated main baseline
`6e70ab7` plus this change: 44 native passes, eight opt-in skips, formatting and Clippy clean.
`cargo test --workspace --locked` passed 58 checks, including preset clicks, Default restoration,
quality independence, backend gating and ABI offsets. Minecraft `test jar` passed 22 checks,
including the preset-bearing JNI signature and actual Sodium option registration.

The headless native D3D12 fixture evaluated all seven preset requests on an RTX 4070 Laptop,
using a shared SR/FG host, Quality mode, 427x240 input and 640x360 output. All evaluations returned
success and finite nonzero pixel readback. Each request used a fresh fixture process; this does
not prove live switching or effective model identity under driver overrides. Use
`RSF_DLSS_TEST_PRESET=<numeric ID>` with `rsf_unity_sr_d3d12_test` to select the fixture request.

The isolated AC7 proxy, Unity runtime and matched overlay are deployed with backups and matching
installed hashes. Minecraft's rebuilt `rescaleframecraft-1.1.6-dev.jar` is deployed to N1GHT;
its embedded JNI DLL matches the isolated build. No games were launched. Live game preset
switching and visual quality remain user-run acceptance.

## VulkanStory host integration

The Vulkan provider bridges and guarded FidelityFX/Streamline SDK corrections now live in
`runtime/vulkan`, consumed through VulkanStory-Rewrite's pinned ReScaleFrame dependency.
FSR4 compatibility is shared with the existing DX12 backend instead of maintaining a port.
The native Vulkan bridges, corrected SDK binaries and shared FSR4 target built successfully
from the pinned host checkout. The clean no-SDK gate exposed an unused `shared` parameter
in the DLSS fallback; the corrected gate now passes 44 native checks with eight optional
GPU checks skipped, followed by Rust formatting and Clippy.

`runtime/managed` contains the SR/FG controllers, Vulkan SDK wrappers, latency scheduling
and generated-present pacing. VulkanStory keeps game input production and renderer resource
operations behind host interfaces. Public contract names are forwarded; bootstrap resolution
and staging include both ReScaleFrame assemblies. Production build, native bundle, staging
and deployment pass, with installed module hashes matching the tested package.

On the RTX 4070 Laptop, the game switched DLSS, FSR3, FSR4 and XeSS SR, then returned to TAA
in one process, with 480 successful SR frames. The initial run stopped at its focus assertion.
An explicitly authorized follow-up used the opt-in one-request focus gate and passed all 57
remaining actions: DLSS/FSR/XeSS FG switching with advancing presentation counters, multiplier
request/clamping, latency Off/On/Boost, world reload and clean exit. DLSS reported one generated
frame maximum on this device. The trace has 2,967 successful Reflex sleeps, once per frame,
including all three latency modes, with no duplicate calls. Checked logs show no Vulkan,
frame-token or teardown failures. Captures show the scene and HUD through the transitions;
these checks do not measure input-to-display latency or establish every GPU's MFG limits.

## Minecraft OpenGL SR and FG, 17 October 2026

The next motion increment adds final GPU vertex history for Flywheel 1.0.6 and Colorwheel 1.3.0,
including indirect, instanced and crumbling draws. Iris integration preserves shader-pack hands,
excludes shadow history and coordinates effective TAA ownership. Java compilation and 26 checks
pass, including a real offscreen OpenGL deformation/cutout test. Live shader-pack acceptance and
other missing motion producers remain open. [Source contracts and proof limits](../games/minecraft/MOTION.md).

The 1.1.7-dev live shader run exposed missing world geometry, incomplete Iris framebuffers and
depth-format mismatches. The 1.1.8-dev correction reattaches depth by image identity and format,
retires stale stencil attachments and converts world/display depth through a shader pass.
All 29 Java/GPU checks pass, including D32F-to-D24S8 depth copying with color/stencil preservation.
The corrected JAR is deployed with a matching hash; live world acceptance remains pending.

The human confirms world geometry is restored in 1.1.8-dev; incomplete-framebuffer errors stop.
The 1.1.9-dev follow-up gives the owned scene an explicit D32F allocation for Iris depth copies
and preserves Complementary's frame-varying atmospheric sampling while its TAA/jitter remain off.
All 30 checks pass and the JAR is deployed. Static-cloud convergence and the remaining depth
error are awaiting the new live run. The general motion goal remains paused.

The human accepts the 1.1.9-dev world/cloud correction and requests its release as Minecraft
1.1.9. The accepted log shows explicit DEPTH32F world storage and no incomplete-framebuffer or
depth-format mismatch messages. Release packaging changes version metadata/documentation only;
runtime classes and bundled native files are compared against the accepted development JAR.

The next Minecraft increment installs DH 3.3.3 and adds Iris initialization/resize fixes, shared
jitter ownership and a separate projection for unified distant depth/motion guides. All 32 Java/
GPU checks pass. Real modpack startup binds DH/Iris callbacks; world/transition acceptance remains
open. [Source contracts and evidence](../games/minecraft/DISTANT-HORIZONS.md).

The human accepts the DH appearance, then identifies TAA-only particle/item trails. The
1.1.11-dev correction captures Iris-batched entities, respects sprite coverage, and adds previous
surface depth/slope visibility for raw TAA. All 34 checks pass, including occluder rejection and
valid sloped history. The JAR is installed; Prism's memory dialog blocks the live test. RTSS OSD
routing is a separate pending per-app profile proposal. The full motion goal remains active.

Minecraft 1.1.12-dev adds final GPU vertex history for Iris's solid/translucent hand draws,
shares the existing GPU replay core independently of Flywheel, and decodes compressed hand
depth through the previous scene projection. All 37 Java/GPU checks and packaging pass, including
production draw-state restoration and missed-frame invalidation. The JAR awaits deployment:
Prism's pending 1.1.11-dev launch is still blocked by its low-memory dialog. Live hand/particle
acceptance, terrain/water deformation and shader-deformed actors remain open.

Minecraft 1.1.13-dev adds final GPU motion for Sodium/Iris terrain and water. Section mesh
generations distinguish rebuilds from arena moves; section-local indexing survives translucent
sorting. The real-GL regression exercises the production adapter, retained deformation, changed
base offsets, reversed draw order, cutout holes and selective rebuild invalidation. Iris pipeline
retirement releases the shared motion resources. Live binding/appearance and deployment still
await Prism's pending launch dialog; shader-deformed actors remain unimplemented. All 38
Java/GPU checks and packaging pass; the installed native payload is preserved byte for byte.

Minecraft 1.1.14-dev replaces the fixed 1-15 generated-frame slider with runtime FG capability
limits and total-output multiplier labels. Sodium ranges, pending selections and saved values
clamp per backend; Auto follows its resolved provider. JNI carries the native maximum/support
flag, and shared status excludes retired-provider capabilities during a switch. All 41 Java/GPU
checks, the native gate (44 passed, eight opt-in skips), Rust checks and an explicitly enabled
hidden GPU provider-switch fixture pass. The JAR is built and atomically installed while the
game is closed, preserving Prism's cached 1.1.11-dev filename and backing up the old bytes;
the internal version is 1.1.14-dev. Live/UI acceptance remains held by the launcher dialog.
[Details](../games/minecraft/NATIVE.md).

Minecraft 1.1.15-dev adds final GPU vertex history for buffered entities, block entities and
particles. Per-vertex object identities survive batch/index ordering; GPU growth preserves early
submissions, and final topology checks invalidate an object's earlier draws when necessary.
Complete GPU coverage suppresses the corresponding CPU replay. All 43 Java/GPU checks and JAR
packaging pass; the native payload is unchanged. Live mixin/visual acceptance remains open.
The candidate is atomically installed in the closed instance with its hash verified, preserving
Prism's cached filename and backing up 1.1.14-dev. Its low-memory dialog still awaits acknowledgement.
[Producer contracts and limitations](../games/minecraft/MOTION.md).

Imported the accepted local mod into `games/minecraft`; native texture sharing, vendor execution
and DXGI presentation use the shared runtime. The game adapter produces dense camera/geometry
motion, scales the world render target, resolves before hand/HUD and carries input frame identity
through native FG. Reese's Sodium Options uses Sodium's public Config API for runtime settings.
The packaged retail dependencies are extracted by verified content hash, without overwriting
loaded modules. Work is isolated from unrelated Wingman edits in the primary checkout.

Live DLSS reconstruction/world image acceptance and genuine PCL/mouse reports are recorded for
1.1.5. The native regression covers four SR backends, independent three-provider FG switching,
menu/abort token lifetime, threaded window ownership, resizing and pixel checks. Historical
startup/resize corrections and input research remain in [NATIVE.md](../games/minecraft/NATIVE.md).

The 1.1.6-dev cleanup reuses camera matrices/JNI status storage, compares typed settings,
formats diagnostics on demand, removes unused CPU notifications and repeated attachment arrays,
and releases native-renderer GL objects on shutdown. Twenty-two Java checks pass, including
moving-camera metadata and a real staged-JNI contract check. Windows Release verification passes
44 native checks with eight opt-in skips plus Rust format/Clippy; the separate RTX4070 GL/SDK
regression also passes. Physical controller, displayed FG cadence, frame pacing, shader packs,
FSR4 hardware and dedicated motion for GPU-only animation remain separate acceptance gaps.

## Wingman native observation, 11 October 2026

Built and deployed a dedicated XInput carrier and guarded native temporal-upscaler observer,
using the orchestrator's plugin lifecycle. Native TAA remains unchanged; borrowed graph facts
are copied without treating RDG pointers as GPU leases. Release verification passes 43 native
checks with seven hardware skips, plus Rust formatting/Clippy. The user-run desktop mission
confirms startup and 197 readable samples with a stable history owner, settled 1690x1057
render rectangle and 1707x1067 temporal output. VR is unavailable. GPU leases, reconstruction,
FG, latency, controls, HUD separation and VR routing remain required; readiness stays zero.
[Evidence, lifecycle and deployment](research/project-wingman-renderer.md#native-observer-and-desktop-run-11-october-2026).

## Wingman IDA validation and timeout correction, 11 October 2026

The shared REA/IDA configuration now permits 30-minute requests (`38ebf17`). A
fresh REA connection decompiled Wingman's native default temporal-upscaler entry
after 20 minutes 9 seconds of cold analysis. Completed analysis, Hex-Rays readiness,
normal worker/workspace cleanup and the unchanged original executable hash are
verified. The helper's raw-byte request was unsupported by the IDA adapter and
returned an explicit refusal. The old timed-out worker was stopped; policy blocked
deletion of its retained workspace. No game code, build or deployment changed.
Desktop and VR processing remain required and unimplemented; the subsequent observer is above.
[Static corroboration](research/project-wingman-renderer.md#ida-cross-check-11-october-2026)
and [tooling evidence](tooling.md#ida-pro-through-rea-and-direct-mcp).

## IDA Pro tooling and REA update, 11 October 2026

Updated repo-local REA to 6.4.0 and refreshed its shared workflow. Configured the
installed IDA Pro 9.3 through a local headless supervisor for REA, Codex and Claude
Code. Corrected Windows interpreter ownership so worker closure releases the actual
IDA process. MCP catalog/registration checks, real decompilation, unchanged input
hash and database cleanup pass. Client reconnection and Claude's project-server
approval remain required. No game build or deployment was performed.
[Setup, initial failures and evidence](tooling.md#ida-pro-through-rea-and-direct-mcp).

## AC7 FSR4 FG availability delivery, 10 October 2026

AC7's proxy calls the same shared overlay-stat helper as Unity, including the
actual-device SDK availability mask. FSR4 FG is therefore disabled when no
major-4 provider is exposed. The AC7 carrier/plugin/overlay were rebuilt and
deployed with backups; the real overlay and D3D11 provider/mask fixtures pass.
The AC7 packager now uses the dedicated carrier and includes FG SDK dependencies
and a current development README, rather than the old shared shim/SR-only payload.
Native Release verification passes 42 executed checks with seven skips. No new
AC7 gameplay run was performed for this delivery. [Packaging](dependencies.md).

## Unity UI regression, touch and FG startup, 10 October 2026

FSR4 FG is now greyed out when the loaded SDK exposes no major-4 provider for
the game's actual D3D12 device. The presentation owner caches that availability
at creation; the shared overlay intersects it with its existing choice mask.
Unsupported native requests are refused before queuing a transition. Supported
devices retain the choice. Release verification, Rust tests including the disabled
FSR4 click regression, and the RTX provider/mask fixture pass.

Live reproduction found that the managed snapshot still copied a null imported
texture and used HDR metadata format 26 for the real SDR format-28 backbuffer.
Replaced it with a native copy recorded on Unity's current pre-UI command list,
removed the separate HUD-copy ring and bumped helper ABI to 4. The local run now
survives menu/gameplay and FSR3/XeSS/DLSS-G replacements; the user confirms it
works. This supersedes the earlier snapshot proposal below. Release/managed
checks pass. Claw/touch hardware proof is separate. FSR4 ML-FG still refuses on
non-AMD devices: the pinned SDK exposes only FG3.1.6 there; the non-AMD INT8
path applies to SR. Exact live evidence and researched sources are linked below.

The subsequent first-frame freeze exposed two defects in `12bce3d`: querying an
invalid imported-backbuffer descriptor aborted graph recording, and Auto's
resolved provider was discarded during physical-chain creation. Corrected the
lookup to GetRenderTargetInfo and passed the resolved provider to creation.
The shipped-registry test reproduces the rejected descriptor call; the GPU test
now asserts the actual cold-start provider before testing switches. New game
progression remains unverified. The earlier automated pass did not cover these
two paths; see the linked correction record below.

Applied an engine-owned pre-UI snapshot instead of a later native swapchain
lookup, serialized the shared overlay draw/interop paths, and added touch/pen
plus short-tap handling. Portable packages now select FG by the owning GPU
instead of inheriting local FSR3: NVIDIA DLSS-G, Intel XeSS FG, AMD FSR3 FG.
Saved manual selections retain precedence. Release verification, shipped Mono
and CoreCLR contracts, promoted-touch input checks, and the RTX overlay/provider
fixture pass. The reported game flicker/crash and physical Claw touch result
still require a fresh game run. [Evidence and limits](research/shared-fg-20261004.md#unity-ui-regression-correction-10-october-2026).

See [current status](current-status.md) for the source/release/acceptance summary checked on
7 October 2026. This tracker preserves dated increments, test counts and superseded failures;
earlier unchecked or pending entries are not automatically current blockers. No new game/device
experiment was performed for the documentation audit.

## REA development tooling, 8 October 2026

Installed REA 6.0.0 with a locked repository-local npm dependency, a shared MIT
workflow, and project registrations for Codex and Claude Code. Both registered
stdio launch commands pass initialization, the 139-tool/six-prompt catalog check,
and a target-free session request. Existing Ghidra 12.1.4/JDK provider readiness
passes. Claude Code still needs its normal project-server approval, and both
clients need a restart/reconnection. No runtime build, game analysis or deployment
was performed. [Setup and evidence](tooling.md#rea-for-codex-and-claude-code).

## AC7 shared frame generation, 5 October 2026

Built and deployed the AC7 adapter correction for DLSS-G, FSR3/FSR4 and XeSS switching.
Completed SDR scene colour is now required and supplied as HUD-less colour, so FidelityFX
uses its UI extraction/composition path. Captured resources stay in their declared read
states until provider interpolation completes. A separate completion fence on the physical
presentation queue authorizes D3D11 reuse. Native command-list aliases are used for non-
Streamline queues. Off diagnostics no longer dereference an absent provider, and provider
transitions reset pacing-counter baselines. Non-NVIDIA adapters can create FSR/XeSS/Off
presentation without initializing a NVIDIA host.

The extended AC7 CPU/RHI/window fixture passes 120 sampled/direct frames with DLSS SR,
repeated DLSS/FSR3/XeSS/Off provider changes and 2x/4x requests clamped to queried limits.
It records 24 active FSR samples and 20 XeSS samples. DLSS activity was not established:
Windows denied the fixture foreground ownership. The RTX 4070 Laptop SDKs report one
generated frame; higher MFG counts and FSR4 execution require suitable hardware.
Release verification passes 42 executed native tests, seven opt-in skips and Rust
formatting/Clippy. Deployment includes matched binaries, signed dependencies and backups.
New AC7 gameplay switching, HUD/image quality and DLSS reactivation are pending a user run.
[Research and exact validation](research/shared-fg-20261004.md#ac7-adapter-completion-5-october-2026).

## Shared frame generation, 4 October 2026

Current acceptance: the user confirms the final Drag'n Wash corrections resolved the FSR
image defect, after previously accepting XeSS and DLSS-G. Runtime provider changes and
SDK-reported multiplier controls are deployed. Full Release verification passes 42 executed
native checks with seven opt-in skips; 58 Rust tests and shipped-Mono checks pass. AC7's
existing DLSS behavior is user-accepted; its new FSR/XeSS live acceptance and higher MFG
counts on suitable hardware remain separate verification gaps. The entries below preserve
the failures and corrections that led to the accepted Unity result.

The user accepts AC7's earlier DLSS-FG behavior. Both game adapters now route independent
SR and FG selection through a stable presentation facade, with provider replacement after
a drained Present. Unity includes shared DLSS SR/FG registration, source CPU tokens and
completed HUD-less colour plus normalized depth/motion. Multiplier controls use queried
DLSS/XeSS limits; the pinned AMD API provides 2x. Unsupported creation retains the current
provider. Controls no longer request a restart.
[Implementation and evidence](research/shared-fg-20261004.md).

The first Unity run crashed; the imported RTHandle null dereference was repaired. The next
run still had inactive FG and an incorrectly disabled DLSS choice. Corrected the render-to-
Present thread handoff by binding identity to engine buffers, shared Streamline registration,
missing FG dependencies, token retirement on refused inputs, and a log sharing conflict.
Release verification passes 42 executed native tests with seven opt-in skips and 58 Rust
tests. CoreCLR/shipped Mono checks pass. Cross-thread hardware fixtures pass runtime provider
handoffs with FSR3/XeSS activity and retained engine buffers. Shared DLSS SR evaluates and
passes GPU readback. The hidden native DLSS FG fixture verifies tags and handoffs, without
activity proof; the D3D11 fixture reports DLSS activity. Both installs contain the corrected
Release files with backups; all 277 original Unity files are unchanged. Live game activation,
runtime switching, moving-scene/HUD quality and MFG on capable hardware remain unaccepted.

Latest user run confirms successful live switches and XeSS generation by RTSS, but reports
inactive alternatives. The log exposes conflicting shared DLSS SR/FG viewport-zero constants;
separated their viewports and verified both on one SDK token with GPU readback. Fixed captured
input read states through asynchronous Present, and added bounded FSR preparation/dispatch
activity logs. The mixed-resolution device fixture and full Release gate pass; corrections
are deployed to both games. FSR activation in the user's run remains unexplained until fresh
activity evidence is available. DLSS recovery and image quality still need the next game run.

20:05 live correction: startup succeeds after native queue ownership repair; a subsequent
switch crashes in the bridge's unguarded GetFullscreenState. Protected concurrent queries
and physical publication, preserved application counts, and verified roughly three million
queries across switches. Live FSR logs confirm generation; added its measured DXGI counter
and Unity FPS clock samples. DLSS's ReflexNotDetected failure requires effective Reflex On
while active. Built, gated and deployed these corrections. Live switch stability, DLSS
activity and FSR pacing acceptance are still open.

## Unity Mono research and shared plugin direction, 3 October 2026

4 October increment: shared drop-in shim, Mono/Harmony URP hooks, native DX12 SR and the
shared overlay are built and deployed. All 277 original Drag'n Wash files remain unchanged.
Live logs confirm overlay opening and vendor/quality requests reaching all temporal providers.
Five-provider GPU readback and 55 Rust tests pass; moving-scene SR and image acceptance remain
pending. AA-copy ordering and build-directory version-alias collisions were corrected.
The next live run confirms DLSS result 0 with accepted frames increasing and no refusals,
after fixing truncated render extents and Unity's D32_FLOAT_S8X24 depth view. Full VS2026
Release verification passes: 37 native tests, six opt-in skips, Rust format and Clippy.
[Implementation and evidence](research/unity-dx12-runtime-20261004.md).

User-reported distant-object shimmer in FSR2/FSR3/XeSS: corrected the Unity DX12 adapter's
Y-jitter mapping against AMD's Unity integration and Intel's API convention. Added bounded
history-reset/jitter logs. Visual improvement awaits the next matched game comparison.

The supplied static-skyline recording rejects that first sign correction. Replaced the
pre-GPU sign assumption with measured post-conversion raster jitter and removed the extra
FSR/XeSS flip. Bounded GPU motion readback reports zero motion in four sampled regions;
settled XeSS logs show continuous history and successful evaluations. Built, verified and
deployed; the shimmer is still an open visual defect pending the new comparison.

Corrected the SR boundary after inspecting the shipped post stack: DoF preceded the original
STP slot. Temporal SR now replaces the incoming HDR scene at post-processing entry and feeds
output-size DoF/blur/bloom/tonemap; the later STP hook avoids duplicate evaluation. Managed
build and shipped-Mono contract checks pass; deployed. Visual shimmer/edge acceptance pending.

The user confirms the post-processing order is much better. Packaged the hash-verified deployed
snapshot for MSI Claw testing, defaulting to XeSS Quality and including all vendor runtimes,
licenses, relative configuration, per-file checksums and install/uninstall instructions.
Claw/device acceptance and quantitative image comparisons remain pending.

Added shared startup GPU policy: Auto resolves the adapter owning the native D3D12 device,
then selects NVIDIA DLSS, Intel XeSS or AMD FSR3. Package/deployment defaults use Auto;
manual overlay choices override it for the session. Preserved DirectInput ordinal 1 in the
common shim and added a real Windows forwarding fixture. Clean staged-source verification
is separate from the concurrent full workspace gate. AMD RDNA4 auto-classification is deferred;
FSR4 remains a manual experimental choice. Claw hardware acceptance remains pending.

- [x] Fingerprint Drag'n Wash Steam build `25286774`, Unity `6000.3.14f1`, Mono and packaged
      URP Forward+/RenderGraph path. Verify player/executable PDB GUID/age pairing. Completely
      decompile 12 selected game/renderer assemblies into ignored references. Parse selected
      pipeline/camera/canvas settings with strict reads and retain parser failures.
      [Research](research/drag-n-wash-renderer.md) and [game evidence](../games/drag-n-wash/engine.json).
- [x] Record the shared Unity Mono plugin direction using reflection and Harmony, with pipeline
      adapters and the existing native orchestrator. Map camera policy, temporal production,
      pre-tonemap reconstruction and SDR overlay boundaries from the shipped managed code.
      [Design and validation sequence](research/unity-mono-plugin.md).
- [x] Add `rsf_game_unity_mono`, producing `ReScaleFrame.Game.UnityMono.dll` through the existing
      game-plugin ABI. The researched Drag'n Wash name/hash/architecture is the initial allowlist.
      The initial scaffold refused preparation/start without retaining services; it has since been
      replaced by the Mono/Harmony lifecycle described above. Rendering readiness stays false.
- [x] Build and synthetic-test the scaffold on Windows/MSVC with
      `eng/verify.ps1 -Configuration Release -VS2026`: the repository gate passed with six
      expected environment/vendor skips; Rust formatting and Clippy passed. The Unity fixture verifies
      detection, ABI/size guards, inactive lifecycle and repeated cleanup. This is not a Mono,
      Harmony, graphics-device or game test.
- [x] Implement the managed bootstrap in the player's existing Mono domain and guarded Harmony
      URP contracts for the fingerprinted player. Broad discovery across other players remains open.
- [x] Implement native copy-through, fences, frame identity, temporal inputs and output-resolution
      SR reinsertion with managed/device fixtures and recorded live evaluation. General transitions
      and resize/teardown acceptance remain separate coverage.
- [ ] Game-test custom fluid/deformation coverage, scene/settings/resize transitions, HUD-less/UI
      boundaries, teardown, FG and latency. No game launch, injection or installation change
      occurred during the initial static investigation. Later live SR and user-accepted FG corrections
      are recorded above; complete scene/resize/Claw coverage and broad readiness remain open.

2 October documentation: repository skills now separate general renderer analysis, shared
Unreal 4 concepts, UE4.18/AC7 evidence and TrueSky production. The parent transcript, accepted
implementation and failed experiments were reviewed; metadata/local-reference/whitespace
checks pass. This is documentation validation, not a new game/device test.
[Scope and checks](research/skills-session-update-20261002.md).

ReScaleFrame is a monorepo. All first-party components share this history and release version. Separate runtime/plugin DLLs do not imply separate repositories.

## Project Wingman scaffold and static research, 3 October 2026

- [x] Fingerprint the examined x64 executable and match its UE4.27.2 renderer against pinned
      source and symbol-backed references. Twenty native functions named/annotated in Ghidra.
      Temporal input/history/jitter fields, widget target owners and stereo texture setter are
      statically identified. [Research and hook map](research/project-wingman-renderer.md).
- [x] Add `rsf_game_project_wingman`, producing `ReScaleFrame.Game.ProjectWingman.dll` through
      the existing game-plugin ABI. Exact name/hash/architecture detection is separate from
      readiness. Preparation and activation refuse with `RSF_ERROR_NOT_READY`; status stays
      inactive and unprepared. No hooks, retained host services or game-installation changes.
      [Plugin guide](../games/project-wingman/README.md) and
      [engine evidence](../games/project-wingman/engine.json).
- [x] Build and synthetic-test on Windows/MSVC with
      `eng/verify.ps1 -Configuration Release -VS2026`: 34 tests executed, five skipped; Rust
      formatting and Clippy passed. Both game-plugin DLL contract tests pass. The new fixture
      checks identity, wrong-build/architecture refusal, ABI/size guards, inactive lifecycle and
      repeated cleanup. This is test-process DLL validation, not a game or graphics-device test.
- [ ] Identify effective render-scale policy and verify live temporal input formats, camera/history
      conventions, per-view/eye identity and RDG/RHI resource lifetimes.
- [ ] Validate expected hook bytes and implement native SR/fallback output reinsertion.
- [ ] Trace all live desktop/VR HUD routes and establish a completed HUD-less image and native
      reinsertion. Separate widget textures alone do not complete this requirement.
- [ ] Implement and game-test loading, renderer lifecycle, scale/scene/resize transitions and VR.
      Project Wingman rendering, FG and latency support remain unimplemented.

## Active AC7 scope correction, 1 October 2026

2 October release acceptance: the user confirms the latest 22:17 deployment works and requests
replacement of the broken v0.1.0 GitHub package. The previously accepted wing/cloud plugin is
unchanged; the optimized GPU-fence bridge and FSR4 INT8 compatibility are now accepted in game.
This is user-reported visual acceptance, separate from the explicit RTX4070 device fixtures.
The package now includes the proxy, AC7 plugin, overlay, DLSS, FSR 2/3/4 and XeSS SR runtimes,
all accompanying notices, exact source and checksums. Frame generation and Reflex remain deferred.
[Research and validation](research/sr-interop-performance-20261002.md).

Release follow-up: startup hotkey hint added through overlay ABI5. It draws above the completed
frame for eight seconds, fades over the final second and is dismissed on opening the panel.
No mouse input, settings changes or reconstruction participation. Native Release gate passes
33 executed tests/five skips; Rust workspace tests pass53. Actual Rust overlay host verifies hint
pixels with panel closed, Insert toggling, settings panel rendering and resize. The game plugin
hash remains unchanged; proxy/overlay hashes change for the hint. No agent AC7 launch.

2 October FSR4 compatibility: implemented a fingerprint-guarded, device-leased INT8 capability
hook in the installed SDK4.1.1.2740. This targets the native decision behind OptiScaler's scoped
adapter/driver substitutions, leaving actual GPU identity and FP8 checks intact. RTX4070 output
watermark confirms FSR4-I8 at3x;80 frozen-input Ultra frames and84 lifecycle fixture frames pass.
The D3D12 bridge uses GPU ordering and three command slots. User acceptance is recorded above;
no new measured in-game FPS comparison was supplied.
[Mechanism and proof](research/sr-interop-performance-20261002.md#fsr4-int8-compatibility-implementation).

2 October21:30 user acceptance: wing artifacts and cloud blockiness are clean. The latest log
confirms native Texture2D/RG32F validation, divisor1 activation and one-to-one depth dispatch.
Follow-up XeSS/FSR performance work replaces current-frame CPU transfer waits with GPU fence
ordering and three guarded command slots.240 standalone Ultra evaluations produce byte-identical
outputs before/after; lifecycle and full-pipeline hardware checks pass. The initial official FSR4
refusal on RTX4070 was subsequently resolved by the fingerprint-guarded INT8 hook recorded above.
[Evidence and limits](research/sr-interop-performance-20261002.md).

2 October wing/cloud follow-up: reviewed the earlier transcript and20:13 captures before changing
the implementation. The20:05 kernel never activated because its guard required an array UAV;
TrueSky's texture owner creates a Texture2D UAV. Corrected the one-to-one kernel and guard to
that native layout. A new expected-byte patch at TrueSky RVA0xbfc09 promotes only normalized
scene-depth bounds from R16G16_UNORM to R32G32_FLOAT through the native allocation owner.
Captured aircraft depth has up to8.57% relative error in UNORM GPU output; RG32F reduces it below
0.000034% in the standalone replay. Full scene-grid clouds at Ultra exceed the user's observed
stock Balanced cloud-resolution floor. Installed21:24, backup `ac7-pair-20261002-212445-314`.
Release gate33 passed/five skips, Rust format/lint and real overlay Insert/render/resize passed.
No AC7 launch; live wing/cloud acceptance remains pending. [Evidence](research/ac7-plane-artifacts-20261002.md).

2 October flight regression: user confirms clean aircraft and corrected hangar exposure after19:10,
but sky/lighting/volumetric clouds are broken. New captures locate the damage before DLSS.
TrueSky divisor1 skipped its x2/x3/x4 depth-pass selection while still dispatching and cleaning up.
Added a guarded native pass/call correction and first-party one-to-one normalized depth kernel;
full resolution waits for actual shader/binding readiness. Original shader and native cleanup are
preserved. Explicit NVIDIA GPU comparison passes for x1 and shipped x2. Flight visual acceptance
is pending; accepted aircraft/colour/FP16 fixes retained. Installed20:05, backup
`ac7-pair-20261002-200538-588`; Release gate33 passed with five skips, Rust format/lint and real
overlay Insert/render/resize preflight passed. No AC7 launch. [Evidence](research/ac7-plane-artifacts-20261002.md).

2 October rendering correction: all three current defects are priority-one blockers. Implemented
native TrueSky scene-grid production with a guarded DLL instruction patch and native FP16 scene
colour allocation. Added a depth-guarded GPU colour correction after DLSS and before native bloom/
tonemap, without changing presets. Frozen Performance GPU replay removes broad bands; Ultra
flight replay preserves silhouettes after guarding. Native cloud/precision changes are built,
not yet game-accepted. Installed19:10 with backup `ac7-pair-20261002-191007-200`. MSVC Release
gate passes33 executed tests, five vendor/environment skips; Rust format/clippy and actual overlay
Insert/pixel/resize preflight pass. Installed hashes match the build. No autonomous game launch or new test target. Full evidence and failed
variants are in [the artifact research](research/ac7-plane-artifacts-20261002.md).

2 October retest: aircraft, distant cloud blocks and DLSS Performance/Ultra exposure defects
persist. The00:09 ordinary-translucency correction is not the artifact fix. Complete mid-frame
D3D11 state preservation is built and device-tested in a standalone binding/counter experiment.
F9 now pairs the TrueSky composite's colour/loss outputs and records its cloud/depth inputs;
CB readbacks select shader-declared slots. Release gate passes33 tests with five environment
skips, format/lint pass. No new test target or game launch. Artifact and exposure fixes remain
game-unverified. [Evidence](research/ac7-plane-artifacts-20261002.md).

Installed10:22, backup `ac7-pair-20261002-102210-392`; real-overlay Insert/render/resize preflight
passes. Game was not launched. Await paired F9 cloud/aircraft comparisons with SR off and Ultra.

2 October 00:09: updated goal is gameplay aircraft artifacts, then motion-vector improvements.
Latest flight sample has affected surfaces in depth/written motion and a pre-reconstruction colour
defect. Removed obsolete global separate-translucency enlargement; native ordinary sizing restored,
scoped UI preparation retained. F9 skips inactive stages and budgets readbacks per sample. Release
and overlay preflight pass; plane/UI retest pending. [Evidence](research/ac7-plane-artifacts-20261002.md).
User confirms background/cloud stability and blur improved. DLSS banding remains separate.

23:19 build installed after user confirms stable background/clouds. Bloom common-source
rewiring now generates native bloom/exposure from reconstructed scene; source identity
must match or late path remains. Native view-state jitter cycles scale with output/render
area (32/72 at Performance/Ultra), replacing ineffective console tuning under native ownership.
F9 saves exposure guide. Release/overlay preflight pass. Bloom/edge/exposure retest pending;
aircraft colour banding and cloud-overlap smear still open. See stability research note.

22:52 stability corrections installed. User confirms hangar crash no longer reproduced.
FSR/XeSS packed scene-colour rejection corrected with explicit linear RGBA16 conversion.
TrueSky native projection adapter now preserves vertical jitter handedness for matched primary
views. DLSS receives explicit-sentinel dense motion to preserve valid zero aircraft vectors.
F9 includes submitted motion. MSVC and shader compilation plus overlay preflight pass;
visual/backend retest pending. [Evidence and limits](research/ac7-stability-20261001.md).

22:34 correction deployed: CPU trace maps null PS View slot to worker BasePass material
recording. Saving shared View uniforms by move cleared their slots during replacement.
Save now takes an owned reference, publishes from a local replacement, and joins native
outstanding recording tasks before shared view changes/restoration. MSVC Release build and
overlay Insert/render/resize preflight passed. Hangar crash and shimmer retest pending;
no autonomous game launch. See the native renderer research note for evidence and limits.

Hangar retest: fixed camera-pan position produces explicit PS slot1=null before indexed draw,
not merely a missing binding at commit. Shader SHA1 and expected layout recorded in research.
Mapped four exact CPU command creators; bounded null-slot CPU stack probes installed. Release
build/overlay preflight pass. Crash still unresolved; user-driven reproduction required. No game launch.

21:17 crash persists at the same PS uniform read. No null View-helper argument recorded;
missing buffer type remains unproven. Direct RHI pixel setter/commit observers now record
expected layout hash and preceding bindings. Diagnostic build only; crash remains a blocker.
User explicitly prohibits autonomous AC7 launches. Preserve SR/UI corrections; cloud work deferred.

Crash blocker only: successful533x300 SR confirmed, same null PS uniform crash recurred.
Corrected scaled-uniform availability before all participating translucent views and explicit
ownership of generated view uniforms through queued RHI completion. Raw queued uniform
pointers were previously released at CPU view restoration. Bounded null-binder diagnostics
added. Release builds and overlay deployment preflight pass; gameplay crash fix unvalidated.
Cloud investigation deferred until the crash is resolved.

User confirms all UI fixed by the native UnmodifiedTranslucency producer build. Ultra Performance
was refused: active view536x300 exceeded exact DLSS533x300. Corrected active rect sizing versus
allocation padding and completed UI normal/scaled uniform selector ownership. Release built;
Ultra Performance and crash retest pending. Dump confirms null PS uniform slot1; its exact bind
producer is unproven, so the source omission correction is not yet a game-confirmed crash fix.

UnmodifiedTranslucency correction now implemented: native begin/resolve/render wrapper owns
output-size allocation/viewport, engine-resampled matching depth and unjittered native uniform,
with saved scene state restored after resolve. MSVC Release built; UI game retest pending.
Eight-frame opt-in native route snapshots added for cloud jitter attribution. Cloud fix remains open.

Retest correction: briefing is user-confirmed sharp, other UI remains low resolution/jittery.
The ordinary separate-translucency allocation hook does not own AC7 UnmodifiedTranslucency.
Mapped its actual allocation/begin/resolve and render-pass callers in Ghidra; full-resolution
depth/view/resolve ownership remains to implement. Cloud video confirms vertical instability;
cause unresolved. Do not report all UI fixed or broaden back into FG/latency.

Eleven new captures isolate a scene-sized UI/translucency branch despite full-output SR.
Native SetSeparateTranslucencyBufferSize ownership implemented at guarded RVA 0x10be2b0;
actual scene/output dimensions drive allocation before rasterization. MSVC Release built;
corrected UI capture validation pending. Renamed misleading pre-HUD capture label to UI branch input.

After the launch-crash correction, AC7 logged successful native SR evaluations but the user
reports blurry/pixelated output. Corrected stale compatibility-derived overlay status and added
bounded F9 SR/backend/graph/downstream images. MSVC Release built; visual defect remains open.

First ABI10 game run crashed in native SR resource retention. VelocityRT was incorrectly treated
as an RHI texture instead of a pooled target. Corrected the pool-to-texture lookup, built Release
and redeployed matching DLLs with overlay preflight passing. AC7 relaunch remains pending.
The crash mechanism and evidence are recorded in the native renderer refactor notes.

The immediate goal is correct super resolution and improved motion-vector coverage. The native
refactor expanded into latency and frame-generation infrastructure before its SR path had been
validated in AC7. That expansion is deferred: Reflex/PCL wiring, FG/MFG handoff and broader
presentation tracing are not prerequisites for this goal. Preserve existing work without extending
it unless a measured SR defect requires it.

The earlier compatibility path has user-accepted upscaling and a user-confirmed lighting/reflection
correction. The newer engine-owned SR/UI implementation builds with MSVC Release but has not been
deployed or game-validated. Neither result proves that current UI blur, temporal instability or
hangar banding is resolved. Motion research establishes native encoding, camera-transform leads
and velocity eligibility sites; missing-object coverage is still unvalidated.

Next, audit only the native SR enablement and input/output path against the existing captures and
matching UE4 source. Establish one bounded candidate for game validation: intact scene colour and
postprocessing, matching depth/motion/view identity, correct jitter and history, and output-size UI.
Do not add another generic architecture layer. Prepare a matching DLL set and exact capture
instructions once that path is reviewable. Compare native and reduced-resolution briefing,
hangar, flight and pause/resume before declaring an improvement.

Then resolve measured motion conventions and coverage, starting with carrier-launch/refuelling
weapons and attached missiles, followed by moving vehicles. Match colour draws to velocity writes
or a verified rejection reason before changing the producer. Audit TrueSky separately using its
depth/history and stationary-camera evidence. No universal cloud or object-motion fix is claimed.

This scope correction is documentation-only; it adds no runtime experiment or build result.

Deployment on 1 October: explicitly installed the current Release proxy, ABI10 AC7 plugin and
matching Rust overlay in the user-named AC7 installation. Installed SHA256 values match build
outputs. The deployment preflight loaded the real overlay and passed Insert open/close, visible
pixel rendering and swap-chain resize. Matching FSR/XeSS runtimes and notices were also installed
by the deployment procedure. Previous files are backed up under
`.local/deploy-backups/ac7-pair-20261001-195716-425` and
`.local/deploy-backups/ac7-sr-20261001-195716-201`. Native SR and UI behavior in AC7 remain unvalidated;
this overlay preflight is not a gameplay test.

## AC7 release

- [x] Prepare the 0.1.0 Windows x64 package with the accepted proxy/overlay, retail DLSS runtime,
      dependency notices, source-commit manifest and archive checksums. Installation, usage,
      supported scope and removal are documented in the release notes and packaged README.
      Packaging does not change rendering code. [Packaging procedure](dependencies.md#packaging-the-ac7-release).
- [x] Published [v0.1.0 for AC7](https://github.com/KillerPixelCrew/ReScaleFrame/releases/tag/v0.1.0)
      from `4386a9079d68df3f9f26e55f69d1a01f42bcb306`. Windows package, corresponding-source ZIP
      and SHA256SUMS uploaded; GitHub asset digests match the local files and the downloaded
      checksum file matches. Packaged retail runtime initialized and reported DLSS support in the
      hardware load/query test. Framework and AC7 READMEs are separated.

## Repository foundation

- [x] Native CMake targets for bootstrap, orchestrator, AC7 plugin, and launcher.
- [x] Minimal C ABI for plugin metadata and executable recognition.
- [x] Rust workspace with an egui status surface.
- [x] Architecture, UE4.18 source leads, and presentation research retained in the repository.
- [x] Local Release build, C/C++ SDK compatibility, plugin contract checks, Rust formatting, and Clippy verification.
- [x] GitHub Actions workflow for native and Rust verification; individual run results are tracked in Actions.
      Every run from 7 to 8 September failed at the first MSVC warning, the secure-CRT deprecation
      of `fopen`, because nothing in the tree had ever been built with MSVC. Fixed 26 September
      along with the three other things MSVC refused: a test variable named `small`, which a
      Windows header defines as a macro; a fixture that added `dllexport` to functions its header
      declared plainly; and a missing `stdlib.h`. The suite then passes on Windows, 22 of 22, with
      Visual Studio 2026 through the `-VS2026` presets. CI has not run since.
- [x] The frame tap survives the Windows D3D11 runtime. First MSVC run of `tests/frame_tap.cpp`
      failed 23 checks that had always passed under Wine, and the cause is a property of the stock
      runtime rather than of the tree: it rewrites the work-submission entries of its heap vtable on
      every flush, which discards patched hooks, so no Windows run of this project could ever have
      observed a draw after the first read-back. Measured with a probe on 26 September, fixed by a
      sentinel check on every hook entry and pass-through hooks on the flush-class calls, tap ABI 8.
      [Evidence](research/d3d11-runtime-vtable-rewrite.md).

## Native AC7 renderer refactor

- [x] SDK ABI 2 and runtime-owned plugin prepare/start/quiesce/stop/status; native preparation
      precedes graphics activation. Recognition still does not report rendering readiness.
- [x] Renderer-owned view sizing before allocation, native temporal preparation, pre-tonemap
      graph SR node with native spatial fallback and auxiliary dependencies, downstream
      descriptor/rectangle/uniform ownership and FXAA bypass. Native mode bypasses the binding
      matcher, GPU constant-buffer rewriting and UI/chain/reinsert ageing timers.
- [x] Copied queued RHI identity, render-thread pool-reference retirement and F9 native execution
      records. Windows MSVC Release gate: 33 passed, five explicit vendor/device experiments skipped.
      Independent Windows WARP graph/queue/pixel tests passed; no new AC7 run yet.
- [ ] Validate this native path in AC7: briefing, hangar, flight, pause/resume, preset transitions,
      lighting/reflections, UI sharpness and temporal stability. `rendering_ready` remains zero.
- [x] Continued source implementation: runtime-owned native configuration, transactional output
      resizing and a leased engine eye-adaptation guide converted to scalar exposure. Focused
      MSVC Release build succeeds; new image behavior and backend resize paths are not game-validated.
- [x] Lifecycle source integration: failed-prepare module retention, calls outside lifecycle locks,
      transition/status reader ownership, actual controller activity and deferred graphics-owner
      shutdown before backend release. MSVC Release build passes; live teardown remains unverified.
- [x] Cropped-view source path: region-local colour/depth/motion guides, rect-local backend
      evaluation, native rect reinsertion, rectangle history resets and separate whole-surface
      configuration. Primary constrained views are scaled from renderer-owned surface dimensions.
      MSVC Release build passes; actual cropped image behavior remains unverified.
- [ ] Complete native UI producer/isolation ownership, carrier cleanup and
      lifecycle integration. The active refactor goal remains unfinished.
- [ ] Validate exposure input ownership, output resizing, native UI isolation for
      FG and simulation-frame handoff. Velocity coverage/cloud reprojection remains separate work.
      [Implementation and evidence](research/ac7-native-renderer-refactor-20261001.md).

## First working target

- [x] AC7 upscaling accepted by the user on 29 September 2026, including stable full-output
      briefing terrain/icons, automatic startup/reinsertion and the simplified Insert overlay.
      The final capture verifies zero-jitter view twins in the terrain's hull/domain stages as
      well as VS/PS. Temporary automatic capture disabled after acceptance.
      [Final result and scope](research/ac7-consumer-session.md#accepted-result).


- [x] Decrypted module capture and import map. Cross-built, Wine-tested, and run in AC7 on 6 September; that run was not MSVC-verified. [Evidence](research/ghidra-tooling.md).
- [x] AC7 frame/resource analysis and live view-buffer mapping. Captures identify sparse velocity and a separate half-size mask, plus a temporal-filter candidate. [Evidence](research/ac7-frame-capture.md).
- [x] Temporal jitter enabled through the engine AA gate and measured in perspective views. Game-tested; the recorded patch build was not MSVC-verified.
- [x] Console-variable access and `r.ScreenPercentage` changes verified in game; the recorded build was not MSVC-verified.
- [x] Rust input model: quality levels, UE motion encoding, and all-blocker viability reporting. Unit-tested; no GPU calls. [Backend guide](../runtime/backends/README.md).
- [x] Rust jitter/motion unit conversions and scale-dependent jitter sequence length. Unit-tested against recorded values; live C/C++ sign/scale agreement remains open below.
- [x] Jitter sample count follows render scale; a timer restores scale after mission loading. Game-tested through a full mission.
- [x] Streamline DLSS adapter: loading, device handover, support/render-size queries, tags, constants, and evaluation. Runs in AC7.
- [x] View layout mapped through matrix identities, including camera basis, projection, and `ClipToPrevClip`. Offline check: 11 captured perspective views, no failures.
- [x] D3D11 motion decode with bias/scale parameters, unwritten sentinel, and compute-state handling. Cross-built and tested under Wine/DXVK with source-encoded values and an axis flip. Game-buffer dumps matched the reference range and unwritten fraction.
- [x] AC7 view reader with matrix/size checks, main-view classification, pixel jitter, and unjittered projection. Recorded dataset: 50 recognized buffers, ten perspective views, secondary views marked. The 7 September review (since removed) identified remaining validation defects.
- [x] `TemporalAAJitter` located at `0x720` by comparing pre/post-patch captures, then checked against projection entries and live pixel offsets.
- [x] Orchestrator frame assembly converts plugin camera/resource data into a DLSS frame and rejects unusable combinations. Unit-tested without GPU work.
- [x] Live DLSS evaluation. Initial run: 2,176 recognized passes, 2,175 evaluations, no refusals. Mission run on 7 September: 7,917 evaluations, no refusals, 1024Ã—576 input and 2048Ã—1152 output. Recorded images show recovered detail and a complete scene; flight showed no obvious smearing. F7 is a debug display; reinsertion, grading, HUD, and controlled motion validation remain pending. [Evidence](research/ac7-frame-capture.md).
- [x] Conditional composed-colour selection for the DLSS bridge. Persistent input watch and AC7
      recombine rule are cross-built and synthetic-tested under Wine. Each frame falls back to the
      identified colour unless a matching composition is observed; no new per-frame allocations.
      Briefing relief presence was reported game-tested on 7 September. Reconstruction quality,
      hangar/flight regression, resource overwrite timing, and F6 remain open. [Decision and checks](research/ac7-composed-scene-color.md).
- [x] Conditional translucent depth for the research DLSS bridge. IA/VS shadowing and immediate
      depth-only replay use startup allocations and restore disturbed state. Same-frame composed
      layer/source-depth identity gates backend selection; absent layers keep original depth.
      Synthetic pixel readback covers accumulation, opaque occlusion, frame reset and state
      restoration under Wine. Game-tested in the briefing on 7 September: 733,861 of 744,726
      candidate draws replayed. Flight regression remains unverified.
      [Decision and checks](research/ac7-translucent-depth.md).
- [x] Separate translucency at its own resolution. 4.18 halves the layer and doubles it back on
      composite, so at a 50% render scale the briefing relief reached any reconstruction as a
      quarter-resolution image. Patching the halving out fixed the relief and the cannon tracers at
      once. The scale is now a four-byte immediate inside the patched instruction, aligned so it can
      be rewritten while the game runs, and derived from the render scale in effect so it follows a
      quality level instead of being fixed. Going above the scene's resolution needs the engine to
      size the layer's depth to match, which four one-byte patches enable by narrowing `Scale < 1.f`
      to `Scale == 1.f`; they are no-ops for every scale the engine produces on its own.
      Game-tested on 7 September: the briefing relief draws at 2048Ã—1152 inside a 1024Ã—576 scene
      with a matching depth, and reaches the reconstruction. Flight, the post-mission replay and
      other heavy screens are unverified. [Evidence](research/ac7-frame-capture.md).
- [x] Consumer session controls: automatic DLSS startup and deferred reinsertion; Insert opens an
      overlay containing only Enable DLSS and presets. Choices persist per user. Repeated preset
      changes use the last applied screen percentage, reset history and rebuild reinsertion;
      disable restores native rendering. Built and synthetic-tested on Windows; game validation
      pending. [Evidence and checks](research/ac7-consumer-session.md).
- [x] Default separate-translucency path renders at nominal full output resolution across
      scene presets and uses unjittered VS/PS view twins before direct recombine. The previous 1:1
      DLSS layer resolve is opt-in. Built and synthetic-tested; engine padding, pass classification,
      the user reported the half-output briefing looks good; the requested full-output sharpness
      change and flight regression still require a new game run.
      [Decision and limits](research/ac7-consumer-session.md).
- [x] Correct pixel-to-world unjitter math after the full-output terrain jitter report. The old
      helper and fixture both applied the linear-depth screen-matrix correction to device-depth
      SVPosition. Corrected fixture fails before the fix; scaled-view/depth regressions and the
      Windows Release gate pass. Full-output visual retest pending.
      [Evidence](research/ac7-consumer-session.md#full-output-jitter-pixel-to-world-unjitter-correction).
- [x] Captured and corrected enlarged-layer view/depth selection: 1600x904 terrain draws had
      800x452 views despite unjittered twins. Seven further engine gates now select the sized view
      and sampled depth above scale one; a follow-up game capture verifies 1600x904 bound views.
      This alone did not resolve the user's shimmer report.
- [x] Extend unjitter to tessellation and geometry stages (tap ABI 13). The captured terrain uses
      12-control-point patches and a VS that hands positions to DS. Synthetic tessellation/GS
      pixel readback passes; the final all-stage capture and user visual acceptance confirm the briefing fix. Prevent
      stale view twins from replacing smaller material allocations after address reuse.
      [Evidence](research/ac7-consumer-session.md#captured-enlarged-view-mismatch-and-tessellation-gap).
- [ ] Game-validate automatic startup, all five presets, disable/re-enable, saved choices, and the
      briefing layer's fixed visible dimensions and temporal stability.
- [ ] Reinsert the result. A debug view exists behind F7 and is game-tested: a full screen draw over
      the back buffer from inside the Present hook, with a rough tonemap so linear scene colour is
      viewable. It is what showed the reconstruction moving, which is the only way ghosting and a
      motion vector's sign can be judged. It is not the real path, which reinserts the reconstructed
      scene before the game's own composite so the grade and the interface survive. That is the
      remaining structural piece and the reason the picture is ungraded and has no HUD.

      The whole path is built behind F6 and has been run against the game. It took three runs to get
      there and each failed differently, which is worth keeping because the failures were all the
      same mistake about bindings.

      First run: nothing happened at all. The tail walk had taken a 2048Ã—32 strip as the composite,
      a UI bar the final draw also reads, and promoted that. Zero gates opened, so F6 did precisely
      nothing. Fixed by rejecting any input less than half the height of the target it is drawn into.

      Second run: the panel said no tail. The rule required the final draw to have exactly one input,
      and it has seven, because D3D11 leaves shader resource slots bound until something replaces
      them. `frame_tap.h` warns about this in as many words and the tail code ignored it, so the tail
      had never been identified in any run. This is the same failure as the composite selection, the
      interface format and the layer identity: a running game binds more than it reads.

      Third run: the tail is found and reinsertion runs, and it blew up the interface. Later runs
      the same day fixed the blow-up (the plan went stale on screen changes and is now restaked)
      and left the picture cleaner but the interface soft, with the briefing's 3D environment
      missing under F6.

      Superseded, 7 September, and then reversed. The interface was never a target to promote by
      format: AC7 rasterizes it at a fixed 1920x1080 and, on the briefing and hangar, draws it as
      world-space widget quads into its own render-resolution `R8G8B8A8` layer, depth-tested
      against the scene, before compositing it itself. Extraction into a layer of our own was built
      and run under M2 below, and it showed the opposite of what was assumed here: the quads read
      the scene and its glow chain and the game keeps processing them, so taking them out
      discolours the frame. Promoting the layer they draw into, with the viewport scaled, is the
      route again, now as `scene_promote` with the layers named by the classifier rather than by a
      rule about formats. The account of the three runs stays because the failures were all the
      same mistake about bindings.

      Finding the tail: the frame tap shadows the output merger and describes the draws into a
      render target it is asked to watch, with extent, viewport, ordinal within the pass, and every
      pixel shader input with its slot number. The loader points it at the swap chain's back buffer,
      takes the composite among what that draw reads (eight-bit colour, at least half the target's
      height), then watches that. An "interface target" used to be picked out of the composite's
      inputs by its format; that rule is retired, since the surface it picked is a render-resolution
      target of unknown role and converter targets are 1920x1080. None of this is in a capture here,
      because the exported action list records render target bindings and not shader resource
      bindings, which [ac7-frame-capture.md](research/ac7-frame-capture.md) states as a limitation
      twice.

      Doing the substitution: `runtime/graphics/scene_reinsert` promotes the composite and the
      interface target to output resolution, points scene colour at the reconstruction, and hands
      the tap a plan. The tap then swaps those bindings before forwarding them and scales viewports
      and scissor rectangles while a promoted target is bound, so the game tonemaps and grades the
      reconstruction with its own shaders, draws its own interface over it at output resolution, and
      its final upscale into the back buffer becomes a copy.

      Two decisions in that, both load bearing. Scene colour is substituted only after the composite
      has been bound in the frame, because the scene passes read scene colour while they are still
      writing it and an ungated substitution is a feedback loop rather than an upscale. And the
      reconstruction now runs at that same moment rather than at Present, because it is the one
      point where the scene is finished and nothing downstream has read it; evaluating at Present
      would leave the scene a frame behind the interface drawn over it. The price is a mid-frame
      evaluate, so the whole pipeline is saved and restored around it through
      `runtime/graphics/d3d11_state`.

      Cross-built with mingw-w64 and tested under Wine on DXVK, against a real device: the watch
      across seven states, the substitution checked by asking the context what actually got bound,
      the state save checked stage by stage after being deliberately disturbed, and the plan checked
      for what it gates and what it leaves alone. What no test here can reach is whether the
      substitution produces a correct picture, which needs the game's own shaders reading the game's
      own constants.

      Known and not fixed: bloom is still computed from the render resolution scene, so the glow
      composited over the reconstruction is low resolution. Post process shaders that address texels
      rather than sampling normalised will address the wrong ones, because their constants still
      describe the buffer the engine believes it has. Both are visible only in a rendered result.
- [ ] In-game overlay. The three pieces are now joined by a caller: `loader/proxy/overlay_host`
      loads the egui DLL, builds the renderer against the game's device, subclasses the window the
      swap chain presents to, and lays out and draws one frame per Present. F5 opens it. It starts
      as soon as the game has a device rather than at F8, so the panel can be opened to see that
      the backend is not running and why, and it fills its refusal line in the order the pipeline
      actually fails.

      The bridge applies start, scale, debug view, reinsertion, dump and capture intents after
      drawing on the Present thread. Quality and the master enable toggle remain unwired.

      F5 game runs reached layout but failed in back-buffer view creation. The observer could
      select a helper device before the presenting device existed. The host now derives its
      device/context from the presenting chain, checks back-buffer ownership, and releases its
      target references each frame. The worker-thread target experiment was discarded.

      Cross-built with mingw-w64. A regression test creates the wrong observer device deliberately
      and checks actual rendered pixels, target restoration and ResizeBuffers. The real egui DLL
      also passes that test under Wine with DXVK and RenderDoc, without DLSS. The old host
      reproduces the view-creation access violation in that two-device setup. AC7 validation of
      the fix remains pending. See [the investigation](research/ac7-overlay-device.md).
## Representation

The [representation plan](representation-plan.md) covers everything after the SR input chain: UI
extraction into a mod-owned premultiplied layer, the DX11 to DX12 presentation bridge, and a
vendor-neutral contract that DLSS, FSR and XeSS implement for super resolution and frame generation.
Each milestone ends deployed to the game and is judged by the log lines named in the plan. Status
classes are the tracker's: built, synthetic-tested, game-tested, device-tested.

- [x] M0. Compile again and decide the four uncommitted files. Built and synthetic-tested
      (`ec7f156`).
- [ ] M1. Classify every UI draw per screen, change nothing. The mechanism is built and
      synthetic-tested; the run that answers the question has not happened.
  - [x] The classifier as a pure function over shadowed facts, in `games/ac7/src/ui_rules.cpp`
        with a no-device test (`445fc54`). That file no longer exists in the tree.
  - [x] Vertex declaration and widget-target fingerprints, verified against UE 4.18.3 at
        `0a14a8d537a3` rather than the checkout's default 5.8.2 branch, where the same structures
        have a different shape (`0b16d2c`).
  - [x] Observer creation hooks for input layouts and both shader stages, with the texture
        descriptor reported for every texture rather than only filtered ones. Observer ABI 5
        (`1599517`).
  - [x] Re-entry counted rather than flagged, so a hook may issue context calls (`ad16848`).
  - [x] The tap shadows the pixel shader, blend and depth-stencil state, and reports them with the
        layout, vertex shader, stride and topology it already held. Frame tap ABI 7 (`cc64734`).
  - [x] Membership sets held by address with eviction before reuse, and Castagnoli shader hashes
        with the published check value pinned (`9210a29`).
  - [x] A candidate prefilter inside the tap, so the classifier sees the few draws in a frame worth
        describing rather than a callback per draw (`3039edc`).
  - [x] The loader wires creation to classification and reports the counts, `RSF_UI_CLASSIFY` on by
        default because it changes nothing.
  - [x] The run, 7 Sep 2026. It killed two rules rather than confirming them: converter targets
        cannot be found by descriptor shape (over 180 textures matched, and Slate also draws into a
        1920x3304 target no size list would hold), and the frame's own target had been wired to the
        composite rather than the back buffer. Both corrected; a converter target is now confirmed
        by watching Slate write into it. Twelve Slate declarations were named correctly by their
        element signature, and seventeen addresses were forgotten on reuse, so the registry's
        eviction fires in a real frame.
  - [x] Shader hashes printed in the trace and named from settings, so a wrong rule can be
        corrected without a rebuild (`8ac6959`).
  - [ ] A second run under the corrected rules. The counts from the first are superseded and are
        not carried forward as measurements. Screens are still reported by extent rather than by
        name: which screen the game is on is M3's question.

M2, extraction. Built, game-tested, and the test changed the design: the mechanism works and the
insertion point is wrong. Five runs on 7 September 2026.

- [x] `fullscreen_pass`: one triangle, four modes, the premultiplied composite all three frame
      generation SDKs specify. Verified by breaking it (`e1572f4`).
- [x] `ui_layer`: `R8G8B8A8_UNORM` at back-buffer extent, cleared to zero, double buffered,
      shareable. Its test measures under DXVK that Unreal's translucent blend leaves coverage at
      zero and that the patched blend accumulates, which is what the divert rests on (`061f55b`).
- [x] The divert primitive: retarget through the originals, viewport scaled by the fraction covered,
      blend alpha patched from a cache, everything restored, refusals counted with a reason
      (`a45ce13`).
- [x] Wired end to end on F3 (`fd67216`).
- [x] The runs. The interface reaches the screen at native resolution, 59584 draws diverted with no
      refusals and every written frame composited, which is the thing promotion could not do. Three
      faults were found and two of them were mine: the composite read the tail walk's back buffer
      field, which that walk releases after thirty-two frames, so the interface was diverted and
      never put back; and the colour transform belonged at the composite rather than at the layer.
- [x] Measured against the game rather than assumed: AC7's interface blend is already
      `ONE / INV_SRC_ALPHA` on colour and alpha with write mask `0xf`, so coverage was never the
      problem. The quads read the scene and its blur and glow chain as inputs, at render resolution,
      which makes them composites rather than overlays.
- [x] **The route changes.** Compositing at present skips AC7's own UI composite, its glow and its
      grade, and on the title screen the diverted widget texture is the whole picture, so the frame
      comes out flat and discoloured. Promotion of AC7's interface target is the correction: the
      game composites it, so the colour and the glow are the game's, and the promoted target is
      itself the premultiplied layer frame generation wants. The argument recorded here against
      promotion was wrong on its premise and is marked superseded rather than deleted.
- [x] `scene_promote` replacing `scene_reinsert`, 26 September. The plan promotes the composite,
      the interface layers and the chain. A layer is a target the classifier has seen a widget quad
      drawn into, refreshed every frame and dropped after 120 presents without one, so a layer the
      pool retires ages out instead of holding a plan slot; a chain target is an eight-bit
      render-resolution input of a composite draw, confirmed by watching the draw that writes it
      read the composite, with the composite watched again every 300 presents so a chain that
      appears after the tail walk still rebuilds the plan. Every set change rebuilds the plan on the
      present thread. Deleted with it: the shape hunt and its collection, the format rule for the
      interface target, and the tail relooks; the tap has four watch slots and no hunt. Built and
      synthetic-tested with MSVC on Windows. Not game-tested. The run has to answer two things the
      code cannot: whether the intermediate between the tonemap and the UI composite is filled by a
      draw (then it is promoted) or by a copy (then the log says it was never drawn into while
      watched, and a `CopyResource` hook is the next piece), and whether dropping the scene depth at
      the quads costs anything visible on the briefing.
- [x] The first Windows game run, 26 September, which took the day: the game crashed at launch
      (Steam's overlay and our vtable hook on Present forwarding to each other), then presented
      nothing (the genuine entry is patched too, by RivaTuner on this machine), then found no
      scene pass (the swap chain size was read once, at its DPI-scaled startup size), then
      refused every F6 (typeless surfaces need typed views). Each is measured and fixed in
      [the coexistence note](research/windows-present-hook-coexistence.md). At the end of it:
      Streamline 2.14.1 loads, DLSS evaluates every frame at 800x450 to 1600x900 with zero
      refusals, the panel's mouse works the way SpecialK's does, and F6 promotion ran for over
      13,000 frames with the composite, the chain target and two interface layers promoted, two
      depth mismatches per frame where the quads drop the scene's depth, and the layers aging out
      of the plan when the game moved to a screen without widget quads. Whether the picture is
      right is the next line.
- [ ] The judgement: the front end sharp, and the menu shimmer gone without closing the jitter
      gate. Not yet written down; the run above ended with the picture in front of the user.
- [ ] egui drawn into the layer, so it rides generated frames later.

M4, the presentation bridge, has its riskiest piece answered as far as this machine can answer it.

- [x] `shared_surface`: D3D11 textures and a fence created shareable and opened on D3D12, with the
      export, open and signal round trip covered (`510281f`).
- [x] Measured, and the answer is yes. Under a prefix built by `eng/wine-test-prefix.sh` from an
      installed Proton's DXVK and vkd3d-proton, every stage passes: a D3D11 texture opens on a
      D3D12 device on the same adapter, and a fence signalled on one side is seen on the other.
      Risk 7 is retired. Under the default prefix WineD3D returns `E_NOTIMPL` and the fixture skips,
      which is why the script exists: a fixture that had only run there would have reported the
      bridge impossible and been wrong about the only environment that matters.
- [ ] `texture_dump` fails under DXVK with the subprocess killed, reproducibly, while passing under
      WineD3D. Unexamined.
- [ ] The swap chain facade, the ring, and the intercept.

M5, the vendor-neutral contract, is built and tested without hardware.

- [x] `backend.h`: reconstruction and generation providers, capabilities, resources with their
      D3D12 states and lifetimes, and the swap chain ownership every vendor takes differently.
- [x] `negotiate`: a pure function over what each vendor said, so the combinations nobody has the
      hardware to try are decided and tested here. The Streamline single-session conflict, the
      no-bridge refusal, the multiplier cap, and the two different causes that produce the same
      D3D12 route (`fc54132`).
- [ ] Wrapping today's Streamline path behind it, the orchestrator session, and SDK ABI 2.

M6 and M8 have their vendor structure, with no implementation behind it.

- [x] `rsf_backend_fsr` and `rsf_backend_xess`: providers that exist whether or not the SDK headers
      do, answering `NOT_COMPILED` rather than failing to link, with capabilities filled from what
      each SDK is rather than from what this machine has. Both branches compile (`fc54132`,
      `7fa92f0`).
- [ ] Everything that does the work.

M3 has its foundation only.

- [x] `game_frame.h`: the frame record, the screen classes, the eligibility rules, and
      `rsf_camera_frame` moved out of the orchestrator into the SDK where a plugin can see it
      (`b23d18d`).
- [ ] `screen_policy`: video, graphics context and loading facts from the game. Needs Ghidra work on
      the `UManaComponent` anchors, and is better done with the extraction result in hand, because
      it decides which screens extraction is armed on.
- [ ] `graphics_settings`: the per-context render scale through `FGraphicsSettingsManager`.
- [ ] M2. Divert into the UI layer and composite at present with FG off: the layer, `fullscreen_pass`,
      `composite`, the divert primitive with the alpha-op blend patch, `scene_promote` replacing
      `scene_reinsert` (interface targets deleted, chain targets added), egui in the layer.
- [ ] M3. Frame identity, eligibility, and the game's own per-context screen percentage table.
- [ ] M4. Presentation bridge with a pass-through present and no FG.
- [ ] M5. Migration: `backend.h`, game SDK ABI 2, orchestrator session, `dlss_bridge.c` deleted,
      overlay ABI 3; `rendering_ready` flips only with this milestone's evidence.
- [ ] M6. Frame generation, FidelityFX first (any D3D12 GPU, no XeLL, no Streamline device conflict).
- [ ] M7. Frame generation, DLSS-G; DLSS-SR moves to the D3D12 proxy while DLSS-G owns FG.
- [ ] M8. Frame generation, XeFG with XeLL, non-Intel mode on the development machine.
- [ ] M9. Super resolution per vendor behind `rsf_sr_provider` (FSR via the bridge, XeSS-SR D3D11
      on Arc).
- [ ] M10. Claw device run: XeSS-SR D3D11, XeFG 3x/4x, XeLL. The only device-tested milestone.

Retained from the earlier list and folded into those milestones: the loader and orchestrator
handshake (M5), plugin lifecycle (M5), the synthetic bridge (M4), XeLL and MFG on the Claw (M8,
M10), frame identity and scene/HUD boundaries (M1 to M3), reinsertion into post-processing (M2),
combined SR and MFG (M6 to M10). Still outside the plan:

- [ ] Standalone profiles, native egui rendering/input, and handheld controls.
- [ ] WSGM launch/profile integration, limiter coordination, and rendered-frame AutoTDP inputs.
- [ ] Matched-condition visual, frame-time, latency, and power measurements.

## AC7 motion and velocity improvements

14 October capture correction: early translucency samples consumed the readback budget before
flight particles, including unused IA slots. F9 now reserves per-producer budgets, reads declared
streams and actual previous-transform/bone buffer views, and preserves predication. The prior
flight capture proves VS 127 mesh-particle bindings but lacks their geometry samples. The newest
capture is briefing; affected weapon/vehicle/kill-cam/particle data still needs collection.
[Evidence](research/ac7-velocity-20261013.md#coverage-capture-correction-14-october).

14 October ocean-cutscene follow-up: identical modified PS/HS/DS objects are now shared across
material variants, alongside VS/GS/SO. A tessellated material-alias check causes zero additional
device shader creations. Indirect history dispatch uses the validated GPU record count, and fixed
producers avoid zero-tail copies. Slow-frame CPU summaries identify shader/resource preparation.
The user confirms the port/ocean cutscene regression is fully fixed in deployed `0af8c9e`;
cinematic FG is also game-confirmed. Affected-object visual motion coverage remains open.
[Evidence](research/ac7-velocity-20261013.md#ocean-cutscene-dips-and-remaining-work-cost-14-october).

14 October performance correction: cinematic FG is user-confirmed. The remaining FPS regression
exposed whole-allocation clears/copies for every small material draw after a large effect. Shared
SO storage now grows geometrically, uses one bounded zero copy, and exposes its output directly
to history compute through a read-only SRV. The RTX 4070 Laptop reproduction falls from roughly
14 ms to 3.4 ms for 100 tiny draws after large storage growth. The later ocean-cutscene follow-up
above records game-confirmed performance recovery.
[Evidence](research/ac7-velocity-20261013.md#per-draw-buffer-bandwidth-regression-14-october).

14 October follow-up: the new captures identify a rendered cinematic rejected as unknown despite
a player plane and known camera actor. That combination now selects replay FG, preserving pause,
transition and cut resets. Repeated per-material GS HLSL compilation is replaced by one fixed
algorithm with DXBC interface linking and shared shader objects. Release/WARP checks pass;
the later follow-up above records game-confirmed FPS recovery and cinematic FG activation.
[Evidence](research/ac7-velocity-20261013.md#rendered-cutscenes-and-compilation-stalls-14-october-follow-up).

The same-run corpus now validates the complete native PN VS/HS/DS chain and 29 ordinary
material shaders on WARP. Capture 6 has changing native component histories and written motion;
stationary hangar weapons and the incomplete flight capture leave affected-scene visual coverage
open. These captures precede the deployed performance/cinematic correction.

14 October: native beam, ribbon and animated-trail fills now supply stable counter/segment
identity. The material pass interpolates prior rendered curves across subdivisions and retains
surviving nodes when new heads appear. Native detour and WARP checks cover these paths, strips,
ordering, factory reuse, clipping and cuts. Affected weapon/vehicle/kill-cam scenes still lack
gameplay acceptance. [Evidence](research/ac7-velocity-20261013.md#beam-ribbon-and-animated-trail-producers-14-october).

Current increment: triangle tessellation carries stable control-point keys, captures bounded
native patch-corner history and preserves adaptive tessellation/material depth in the normal draw.
WARP checks changing density, independent domain motion, cuts, 12-point indirect submission and
state restoration. Retained native PN HS/DS variants create with matching synthetic VS inputs.
AlphaComposite also retains the reference pass's opacity behavior. The affected-scene coverage
audit and game checks remain open. [Evidence](research/ac7-velocity-20261013.md#tessellated-material-velocity).

Current increment: single-stream triangle native GS draws retain their own final generated
positions and material varyings. WARP checks combined VS/GS deformation, opacity clipping,
camera cuts and native-state restoration. Tessellation, multiple GS streams and GS instancing
still need their producer routes. Affected-game checks remain deferred; the goal is active.
[Current evidence](research/ac7-velocity-20261013.md#native-geometry-shader-producer).
The following dated paragraphs retain the status at each preceding increment.

Instanced mesh-particle correspondence now uses the native sorted previous-transform buffer and
full pose/vertex keys. Native queued-binding/lifetime and reordered-instance GPU fixtures pass.
GS/tessellation remain unfinished; gameplay checks remain deferred. See the current research
increment for exact native guards and ownership.

Indirect geometry now preserves GPU argument identity/offset, validates its copied native mesh
capacity on the GPU and replays without CPU readback. The full producer and actual tap fixtures
cover indexed/nonindexed submissions and bounds. Sorted sprites also pass independent-motion
validation with reversed ordering and recycled vertex-factory identity. Native GS/tessellation
and mesh-particle instance correspondence remain open; the goal is still active.

Later 13 October increment: added and connected a dedicated material velocity/depth producer
with opacity clipping, additive-opacity recovery, GPU generated-geometry history and a queued
commit into native inputs before post-processing. ABI 15 carries per-mesh owner/material settings.
The full GPU producer fixture, retained shader validation and Release gate pass (45 native tests,
seven opt-in skips). Native GS/tessellation/indirect routes and particle correspondence coverage
remain unfinished; affected-game testing is deferred because the human cannot test now. The
overall motion goal remains active. [Current source and proof limits](research/ac7-velocity-20261013.md).

13 October increment: native opaque velocity no longer depends on TAA/motion-blur selection,
small primitives are retained, and unchanged-root movable meshes reach native velocity only after
successful history lookup. F9 summaries now distinguish unwritten values from valid zero and
capture bounded native translucency vertex streams/layouts. Release verification passed (44
native tests passed, seven opt-in tests skipped). The full 4.27-style translucent velocity/depth
pass is still unimplemented; the experimental blend-gate patch does not replace it. Weapons,
vehicles, animated-mesh/kill-cam and particle coverage still require the affected native producer
data and game checks. [Current increment and exact remaining work](research/ac7-velocity-20261013.md).

The engine's camera transform is already available through `ClipToPrevClip`; camera motion is
not being estimated from images. The current DLSS path decodes the sparse object-velocity buffer
and asks Streamline to resolve unwritten pixels using depth and that transform. The tasks below
include completed offline investigation and proposed changes. The
[30 September research](research/ac7-motion-vectors.md) found a conversion discrepancy against
native shaders and a valid-zero limitation in the deployed Streamline kernel. Corrections and
producer extensions have not been game-tested.

- [x] Disassemble the 207 recorded native VS/PS blobs and the deployed Streamline motion kernel.
      The ordinary velocity producer stores total current-minus-previous NDC; the inspected
      temporal consumer replaces depth-derived camera motion at written pixels and exports colour
      only. The custom projection branch has different jitter selection and remains unidentified.
- [x] Compare RenoDX and Luma shader replacement at pinned revisions. Author an independent
      packed-output plus float-motion sidecar probe. It compiles as `ps_5_0` and creates on Windows
      D3D11 WARP; draw readback, binding integration and game validation remain undone.
- [x] Check captured `ClipToPrevClip` against both frames' unjittered translated projections.
      Maximum absolute matrix error is `1.44e-6` across 472 repeated bindings over two briefing
      frames. This is capture analysis, not a new stationary-camera or flight test.
- [x] Locate AC7's small-object velocity selection gate in the decrypted image. The known dynamic
      loop calls `ShouldRenderVelocity` at RVA `0x10fdc00`; size rejection is `76 38` at
      `0x10fdd0c`, followed by history/transform checks in `HasVelocity` at `0x1183820`.
      Native/source matched with Capstone and named/decompiled in the local Ghidra project.
      Eligibility bypass and affected-scene validation remain pending.
      [Evidence](research/evidence/ac7-velocity-coverage-20260930.json).
- [x] Build opt-in F9 motion capture with guarded engine observations, shader/CB records and
      lossless backend input samples. Windows WARP capture and readback tests pass; the Release
      verification gate passes (30 tests passed, four vendor-environment tests skipped).
      AC7 capture validation remains pending. See [capture procedure](../loader/README.md).
- [x] Analyze six 30 September F9 captures and isolate hangar colour posterization with a
      frozen-input RTX 4070 Laptop experiment. Performance preset K is smooth at unchanged
      800x452 input and 1600x900 output. Forced K was withdrawn because driver overrides can
      defeat it; actual NGX flags preserve HDR and the preset-independent fix remains open.
      R11/FP16/FP32 GPU input comparisons and FP32 output also preserve the same bands;
      widening formats does not solve this captured failure.
      A diagnostic perceptual-SDR input is smooth, but the actual game route is unimplemented.
      Bounded tonemap/scene-effect/HUD/composite snapshots now support that investigation.
      Recognize the captured fullscreen flight HUD producer
      and preserve its promoted output; add final-screen raw/preview captures. Windows Release
      verification passes. Corrected AC7 run and pause/resume validation remain pending.
      [Research](research/ac7-ui-hdr-20260930.md).
- [x] Measure current coverage and conventions from the 3 and 4 October F9 captures. In flight
      only the player aircraft and its attached weapons write velocity; the submitted dense
      field reproduces written vectors and depth reprojection to 0.000 px median error. The
      size gate drops only sub-3-pixel primitives. Translucent effects, the kill-cam and clouds
      (device depth 0) get camera motion only. Map all 4.18 velocity gates in the binary; this
      calls the 7 September translucent-velocity result into question pending a retest.
      [Research](research/ac7-motion-depth-20261004.md).
- [x] Store decoded motion in R32G32_FLOAT. Storing the resolved motion that way too broke SR in
      the 14:27 game run: R32G32_FLOAT is not D3D11 shareable, so the DLSS-G and FSR/XeSS
      transfers refused every frame. The resolved motion is R16G16_FLOAT again; the
      shared-host hardware test now covers this path. Redeployed; not yet game-tested.
- [x] Fill translucency hints from a scene-colour snapshot at the first translucency pass and
      the separate layer: DLSS transparency/bias/colour-before-transparency/layer tags, FSR
      reactive and transparency-and-composition, XeSS responsive mask. DLSS SR with current
      presets is not expected to read most of them. Built, WARP-tested, deployed; not
      game-tested.
- [x] Reproject unwritten pixels at TrueSky cloud depth, from a guarded relay at the
      composite_tile draw (DLL RVA `0xabc6b`). Built, resolve WARP-tested, deployed; the
      relay and conversion are not game-tested.
- [x] Port 4.27's material texture mip bias, `max(log2(render/output) - 0.3, -2)`, as
      biased sampler clones inside the primary view's base pass (`0xebf050`) and translucency
      scopes. `4.27-plus` (tip `41b2c549`, 15 September 2026) was checked as the newest UE4
      source; it changes no velocity or depth code. Built, hardware D3D11 tested, deployed; not
      game-tested.
- [x] Remove DLSS-only hangar shimmer and Performance/Ultra Performance banding without forcing a
      preset: the post-DLSS colour correction is off by default (`RSF_DLSS_COLOUR_CORRECTION`),
      and DLSS receives an invertible display-range encoding with HDR input off, decoded back to
      linear with highlight recovery (`RSF_DLSS_TONEMAP`). Probe-measured on the real runtime,
      WARP- and shared-host-tested, and game-confirmed by the user on 4 October.
      [Research](research/ac7-motion-depth-20261004.md).
- [ ] Run the hint and cloud build in flight near clouds and with smoke, on DLSS, FSR and XeSS.
- [ ] Retest the translucent-velocity gate with the two earlier rejections (`0x1184e4c`,
      `0x10fdc7c`) accounted for, or withdraw the 7 September result.
- [ ] Trial `ShouldRenderVelocities` and the `HasVelocity` always-velocity jump (`0x118384c`)
      separately for animated movable meshes and the kill-cam.
- [x] Fix the F9 recorder's `fraction_unwritten` summaries: select packed/decoded views for the
      corresponding textures, preserving valid decoded zero. Built and synthetic-tested on 13 October.
- [ ] Prioritize the reported carrier-launch and refuelling weapon/attached-missile omissions,
      then possibly missing moving ground vehicles. Match each visible colour draw to its
      velocity draw or exact rejection reason, separating per-primitive bounds from material/LOD
      sections. Confirm previous world transforms, attachments, bone motion and valid zero values.
      Only then apply a guarded size-gate bypass or class-specific producer change and measure cost.
- [ ] Audit TrueSky cloud motion with a stationary camera and with rotation/translation. The
      installed renderer has wind and cloud-reprojection string leads, not proven output vectors.
      Trace its own time/depth/history inputs; static density still needs camera motion and finite
      cloud depth. Independent drift/evolution and multilayer blending need separate validation.
- [ ] Capture flight particle producers. Stock CPU sprite streams expose `OldPosition` from
      `Particle.OldLocation`, although their velocity helper returns current position. Confirm
      AC7's input layout, history interval and previous billboard/deformation state before adding
      a VS/PS motion output. Beam/trail fill paths sometimes duplicate current into old position.

- [ ] Complete the engine path inventory in flight. The captured temporal and reflection consumers
      are inspected; compute/motion-blur and flight-specific shaders remain. Locate their per-pixel
      camera-motion calculation and establish whether a complete, reusable motion texture exists
      or the result is only an intermediate shader value. Record the pass, inputs, encoding,
      extent, timing, and lifetime. Follow the later correction in
      [ac7-frame-capture.md](research/ac7-frame-capture.md): resource 63083 was identified as a mask,
      not velocity flattening; capture resource IDs are not runtime identifiers.
- [ ] Choose the motion source from that evidence. Prefer reusing a suitable engine-produced
      full-motion texture. If the engine only computes motion inside a consuming shader, evaluate
      exporting that intermediate through a shader change versus retaining Streamline's existing
      resolve. Engine camera transforms still need depth to become per-pixel displacement.
      Do not assume an engine-produced result is more accurate without matching conventions.
- [ ] Establish the exact meaning of written object vectors. Determine whether they already
      use the verified ordinary total-motion path or AC7's unidentified custom projection path.
      Preserve valid zero motion separately from unwritten pixels, and never add camera movement
      twice. Verify the sentinel handling against the Streamline version actually loaded.
- [ ] Reconcile the Rust and live C motion conversions. At the time of this entry
      `MotionToPixels::unreal` (the `rsf-upscaler` crate, since removed) used half the viewport
      extent and a vertical sign flip, while `loader/proxy/src/dlss_bridge.c` and the DLSS
      pipeline (now `runtime/orchestrator/src/dlss_pipeline/`, with the conversions in
      `motion_decode.rs` and `motion_resolve.rs`) defaulted output/backend scales to
      one. Re-check against those files, then trace clip displacement, normalized UV displacement, pixel units, and temporal
      direction end to end. Measure aircraft or missile displacement on both axes before applying
      the proposed ordinary-path Streamline scale `(0.5, -0.5)`. Rust's helper expresses the
      opposite temporal direction from the FSR/XeSS resolve; distinguish direction from units.
      Matching a numeric range alone does not establish matching units.
- [ ] Verify jitter throughout reprojection. In the AC7 view code (formerly
      `view_uniforms.cpp`, now `games/ac7/src/view.rs`), establish
      whether the captured unjittered `ClipToPrevClip` result holds in stationary and flight views,
      and identify the custom producer's projection/jitter selection.
      Removing jitter from `ViewToClip` alone does not prove this. With a stationary camera and
      changing jitter, unjittered camera motion must remain zero. If necessary, remove both frames'
      jitter transforms and recompute the inverse. Explicitly match the backend's vector-jitter
      flag to the measured object-vector convention.
- [ ] Add motion diagnostics: raw/written-pixel coverage, decoded object vectors, camera-only
      vectors, resolved vectors, and previous-frame reprojection error. Expose the actual submitted
      scales, jitter, frame identity, and reset reason. Separate disocclusions and changing shading
      from vector errors; do not judge correctness from a vector colour plot alone.
- [ ] Propagate camera cuts and interrupted history through the AC7 camera frame. Prefer the
      engine's cut/history state, with evaluated-frame continuity tracking for missed frames.
      Cover mission loads, camera-mode switches, and resource/resolution changes. The pipeline
      currently adds a reset on rebuild; ordinary fast flight must not be treated as a cut.
- [ ] Audit geometry coverage using the diagnostics: aircraft, missiles, animated control surfaces,
      and other independently moving or deforming geometry. Where writes are missing, first look
      for an existing engine velocity path that can be enabled. Otherwise assess a shader change
      or additional velocity pass using previous object transforms or deformation state. Opaque
      depth alone cannot recover independent object movement.
- [ ] Investigate clouds, smoke, and contrails separately. Locate their own depth, history, and
      motion inputs, and assess whether they can supply useful motion for reconstruction.
      Validate sky reprojection at clear/reversed-Z depth separately from ordinary geometry.
      Do not assign opaque background motion to transparent layers as though it were exact.
- [ ] Confirm the screen-droplet/refraction pass and place it after reconstruction where feasible.
      Coordinate this with output reinsertion so the scene is reconstructed before the game's
      grade and HUD composite. Recheck all relevant extents at reduced render scale; full-resolution
      captures alone did not establish an output-resolution HUD path.
- [ ] Compare the existing explicit-sentinel dense resolve with Streamline's sparse resolve for
      DLSS, since the deployed kernel treats valid zero as unwritten. Keep this independent of
      producer/scale changes and measure GPU cost. If submitting a
      complete field, set backend metadata accordingly to prevent another camera-motion resolve.
      Validate depth-aware edge dilation and its metadata without applying it twice.
- [ ] Validate in controlled captures and live motion: stationary camera with jitter, horizontal
      and vertical pans, forward flight near terrain, roll/FOV changes, tracked aircraft, crossing
      missiles, clouds/contrails, and camera cuts at native and reduced render resolution.
      Check colour/depth/motion/camera frame alignment and GPU cost. Record synthetic-tested,
      capture-validated, and game-tested results separately before marking tasks complete.

## Reusable SR orchestrator

- [x] Game-independent SR session and D3D11/D3D12 transfer API. Transactional backend selection,
      requested/effective status, SDK version reporting and history reset/refusal handling.
- [x] FSR2, FSR3 and FSR4 family selection with version overrides and separate SDK runtime paths;
      XeSS D3D12 adapter. FSR2/FSR3/XeSS device-tested on Intel UHD and RTX 4070 Laptop. FSR4
      refusal tested on those adapters; FSR4 evaluation still requires compatible hardware.
- [x] Generic sparse-motion/depth preparation, WARP numeric fixture and controller rollback tests.
- [x] Compatibility path and Insert overlay selector for DLSS/FSR2/FSR3/FSR4/XeSS. Built;
      synthetic hardware sequence DLSS â†’ FSR2 â†’ FSR3 â†’ XeSS â†’ DLSS passed. Engine identity and
      world units are supplied by the integration. Existing AC7 startup still begins with DLSS.
- [ ] Game-test AC7 switching, motion, exposure, transitions and overhead. New FSR/XeSS game
      support is not claimed. Public plugin lifecycle migration, native XeSS D3D11, FG and latency
      remain separate work. [Research, revisions and limits](research/orchestrator-sr-switching.md).

## Engine integration improvements

The observed AC7 FSR/XeSS switch refusals were missing vendor DLLs (Windows error 126).
Signed SR runtimes and notices are now deployed with hash verification. The hardware fixture
passes DLSS -> FSR2 -> FSR3 -> XeSS -> DLSS using the installed paths. This is a deployment fix
and synthetic device evidence; fresh AC7 switching/visual validation remains pending.
[Evidence](research/sr-runtime-deployment.md).

The reusable FG contract, CPU frame ledger, ownership/fallback controller, FSR3/4 and XeSS FG
providers, and early D3D12 Streamline/DLSS-G host are implemented. Synthetic controller tests pass.
DLSS-G, FSR3 and XeFG passed disabled-presentation lifecycle probes on the RTX 4070 Laptop GPU;
FSR4 was refused. Enabled FG, game export/facade integration, independent PCL/pacing transitions,
shared D3D12 DLSS SR and latency/visual validation remain open. [Evidence and limits](research/orchestrator-fg-implementation.md).

Independent PCL and Reflex services now expose cold profiles, shared token ownership and bounded
status without requiring FG. PCL-only API/render/Present checks pass on NVIDIA and Intel with zero
sleep calls; Reflex Off/On/Boost checks pass on NVIDIA with one sleep per source frame. This is SDK
API evidence, not ETW validation or physical latency measurement. [Evidence](research/orchestrator-latency-services.md).

The Ghidra MCP extension and stdio bridge are installed and connected to the retained AC7 dump.
Six CPU boundary names pass byte-span checks and are recorded in a tracked replay manifest.
Auto-analysis finished and the database save succeeded. This is static research, not a
game-tested CPU/render handoff. [Recovery evidence](research/ac7-fg-cpu-boundaries.md#ghidra-recovery-and-repeatable-names).

The reusable render-link registry carries source IDs through engine-owned queued objects without
using the latest CPU frame. Delayed rendering, multiple submissions, capacity refusal and stale
pointer/ticket checks pass synthetic tests. Seven AC7 renderer/family/task functions are named,
byte-checked and saved. Native Release verification passed (31 tests, five opt-in fixtures skipped).
Game hooks, main-view selection, RHI handoff and final FG export remain unwired.
[Ownership trace and limits](research/ac7-render-frame-handoff.md).

The current [frame-generation orchestrator plan](frame-generation-plan.md) defines FG0-FG9 for
DLSS-FG/MFG, XeSS-FG/MFG, FSR3/FSR4 FG, Reflex/XeLL and independent PCL telemetry. Planning/source
inspection is recorded on 30 September 2026; subsequent implementation evidence is linked above.
Reuse the completed root UI work and finish its paired FG export. Shader replacement and
motion-quality improvements belong to the separate motion workstream; FG owns the input contract,
presentation integration and compatibility/acceptance checks.

Use the existing plugin/runtime ownership split. These tasks extend the first working target and
the motion investigations above; none is a claim of completed implementation.

- [ ] Capture view data on the CPU when UE4 constructs or uploads it, with the matching render-frame
      and view identity. Measure the current constant-buffer staging allocation, copy, and immediate
      Map cost before replacing it. Reusing staging allocations is an interim improvement only;
      do not introduce stale camera data to avoid a synchronous readback.
- [ ] Promote discovered AC7 passes into explicit, verified engine-function or shader identities,
      with resource checks as confirmation. Keep broad format/binding discovery as a diagnostic
      mode. Select resources for a known pass, view, and frame rather than the first plausible set.
- [ ] Establish a frame record with render-frame ID, view ID, valid rectangles, camera/exposure
      state, and resource-use boundaries. Distinguish rendered frames, Present calls, and generated
      frames. Define immediate-consumption versus copy-before-reuse obligations; retaining a
      texture's allocation does not preserve its contents.
- [ ] Complete reinsertion at the chosen scene reconstruction boundary before expanding into FG.
      Return an output-resolution result to downstream passes and preserve grading, effects, and
      an output-resolution HUD. Bypass only the original filtering/upscaling that SR replaces;
      investigate cloud-specific temporal accumulation before disabling any temporal pass.
      The substitution and the output-resolution HUD path are built behind F6 and described in the
      first working target above; what remains here is running it against the game, the bloom and
      texel-addressing consequences recorded there, and the cloud temporal question.
- [ ] Verify the engine's exposure and pre-exposure convention, frame alignment, and backend
      conversion. Identifying a 1x1 texture alone is insufficient. Compare against auto-exposure
      during bright/dark transitions and record the source and effective values in diagnostics.
- [ ] Verify texture mip selection at reduced render resolution. Apply any required bias through
      appropriate engine/material paths, restore it when SR is disabled, and compare fine-detail
      recovery against shimmer. Avoid indiscriminate global bias or sharpening as a substitute.
- [ ] Sequence the integration work around CPU-side view capture, explicit pass/frame identification,
      correct reinsertion, and exposure/mip tuning before additional backends and FG. Build the
      egui inspection and capture tools alongside these steps so they can validate each change.

## egui development and validation workflow

Use the prepared egui overlay as the main in-game development and validation interface as well as
the eventual player settings UI. Prioritize effective settings, buffer inspection, frame-time plots,
and capture of the next N frames; prove the capture format before building offline sequence replay.

- [ ] Connect the existing egui DLL, D3D11 renderer, and input hook through the runtime lifecycle.
      Support opening/closing the interface, correct input ownership, graphics-state restoration,
      and clean shutdown. Reuse the existing overlay implementation rather than creating another UI.
- [ ] Implement a bounded command/status path: egui requests changes, the render integration applies
      them at a defined frame boundary, and the UI reports effective settings or a refusal reason.
      Keep vendor calls and per-frame GPU work in the runtime, and game-specific preparation in AC7.
- [ ] Add a Compare view for native game output, native-resolution DLAA, reduced-resolution DLSS,
      and ordinary scaling at the same reduced resolution. Support split-screen or a movable divider
      where inputs are matched. Label a genuine native reference as a separate render or matched
      run; it cannot be recovered from the same low-resolution input.
- [ ] Make comparisons temporally valid. Handle history resets when changing backend or resolution,
      label warm-up periods, and compare settled results. Use independent histories if running
      multiple temporal configurations together. Record the extra cost of comparison mode.
- [ ] Add an Inspect view for scene colour, depth, raw/decoded/resolved motion, camera-only motion,
      written-pixel coverage, exposure, and reprojection error. Include pixel inspection, units,
      display scale, and resource/frame identity. Distinguish disocclusions and shading changes
      from motion errors. Use this view to deliver the motion diagnostics listed above.
- [ ] Separate freezing the displayed diagnostic image from pausing processing. Continue maintaining
      valid live history when only the display is frozen, and define reset/resume behaviour when
      processing stops. Never feed repeated or mismatched frames to a backend accidentally.
- [ ] Add a Capture view with capture-next-N-frames, progress, cancellation, and completion/error
      status. Save matching colour, depth, motion, available exposure, camera matrices, jitter,
      resets, frame IDs/timing, extents, formats, and relevant settings in a versioned sequence
      format. Include game fingerprint, RSF commit/build, backend/SDK version, adapter, driver,
      graphics API, and capture stage so results can be reproduced and compared.
- [ ] Use bounded GPU readback queues with completion tracking and background file writing.
      Configure memory/disk limits and report dropped or incomplete frames and their identities.
      Mark gaps that invalidate temporal replay. Avoid silently stalling gameplay and measure the
      capture overhead; GPU context work stays on its owning thread.
- [ ] Keep diagnostic UI out of captured scene inputs and backend history. Offer a separate
      annotated screenshot/export when overlay information is wanted. Preserve unmodified numeric
      buffer data alongside any tonemapped or colourized previews.
- [ ] Add a Performance view with frame-time history, CPU hook/readback time, GPU decode/SR time,
      resource rebuilds, and diagnostic overhead. Retrieve GPU timings without forcing immediate
      synchronization and identify unavailable/invalid measurements. Distinguish rendered and
      presented/generated rates; do not label either as input latency.
- [ ] Add a Status view showing selected pass/view, actual render/output sizes and valid rectangles,
      requested/effective configuration, frame continuity, history reset reasons, missing inputs,
      backend support, and capture queue/dropped-frame status. Bound logging and graph history.
- [ ] Once live capture is validated, implement offline replay of complete sequences through a
      supported backend with their original order, constants, exposure, and reset state. Reject
      incompatible/incomplete inputs or mark comparison limits explicitly. Use replay to compare
      motion conversions and backend settings without requiring another full game session.
- [ ] Define repeatable visual/performance runs using the motion scenarios above plus exposure
      transitions and fine-texture scenes. Compare native, DLAA, reduced-resolution DLSS, and
      ordinary scaling under matched conditions. Export settings, warm-up rules, capture identity,
      image comparisons, and timing summaries; separate backend cost from tooling overhead.
- [ ] Validate the initial egui workflow in game: change settings and confirm effective values,
      inspect buffers, capture a bounded sequence, exercise cancellation/queue overflow, and check
      that opening, freezing, or closing diagnostics does not corrupt history or game input.
      Record built, synthetic-tested, capture-validated, and game-tested status separately.

- [x] Repair the 30 September mixed proxy/overlay deployment: ABI 4 proxy paired with ABI 3
      panel prevented Insert startup. The rebuilt real Rust panel passes Insert, draw and resize
      checks; matched pair deployed with backups. Add explicit pair deployment/preflight tooling.
      Corrected AC7 run pending. [Research](research/ac7-consumer-session.md).

## Repository review follow-up

The [30 September renderer ownership audit](research/ac7-renderer-roots-20260930.md) changes
the SR integration work: late resource identities can alias an earlier GBuffer. Successful
backend evaluation is not evidence that the supplied scene includes intact lighting/reflections.

- [x] Capture the pooled GBuffer/tonemap alias and premature lighting/reflection SRV replacement.
      Gate composite/chain promotion by phase, refuse MRT promotion/gates and call shared gates
      once per binding. Windows MSVC Release built and synthetic regression passed: 31 tests
      passed, five vendor skips, Rust formatting/lint passed. User confirms lighting/reflections
      restored in the 19:09 game build. Jitter/shimmer returned and remain unresolved.
- [x] Map and name native post-processing, per-view renderer and widget converter roots in the
      decrypted Ghidra project, plus main temporal construction/Process/ComputeOutputDesc,
      composition descriptor gathering/execution, RHI commands and pre-visibility/jitter setup.
      Post-processing/widget F9 scopes game-captured in 14 sessions (42 paired samples). All 42
      backend jitter pairs match native view samples; sampled cuts are zero. CPU scopes end before
      the post-process draws, so TLS alone is insufficient. Expanded graph/RHI capture built and
      deployed with expected-byte guards; runtime validation pending.
- [x] Validate sampled graph-to-RHI command associations: nine completed process-215904 sessions,
      27 paired samples and 1119 matched draw/dispatch records with no native/command drops. Name
      Tonemap/FXAA/material/Nimbus HUD/composite descriptor/processing methods from runtime vtables.
      This sampled result does not establish all queue/Present identities.
- [x] Diagnose the pause-menu F9 crash using an identical-code linker map and minidump: route copy
      used an unretained borrowed translucency texture. Add owned retention/current-frame capture
      checks and pre-execution native checkpoints; emit a Release linker map. Windows MSVC Release
      verified, matching proxy/overlay deployed; corrected crash scene pending game validation.
      [Evidence](research/ac7-graph-capture-crash-20260930.md).
- [ ] Make the identified main temporal node and engine graph own SR inputs/output
      descriptors and rectangles. Flight tonemap/scene-effect still write 928x524 before 1600x900
      final composition; this is a measured extent problem, not the proven whole shimmer cause.
- [ ] Move UI resolution to widget producers and dependent downsample/glow allocations; preserve
      logical layout, refresh timing and real depth occlusion. Retire settling/discovery heuristics
      only after equivalent transition captures pass.
- [ ] Reassess remaining hangar banding using an intact input scene. Keep driver preset selection
      unrestricted. Post-tonemap SR is a possible experiment, not the established correction.

Open defects from the 7 September review (since removed). These are not fixed by the documentation rewrite.

- [ ] Move F8 startup and F7 state changes to a render-thread command boundary; eliminate concurrent immediate-context use.
- [ ] Reject non-finite camera, projection, reprojection, and jitter data in the reader/assembly path; add poisoned-input regressions.
- [ ] Roll back every observer hook after partial installation failure, and quiesce callbacks before teardown.
- [ ] Fix RGBA16F colour selection in the frame tap and test colour/history selection together.
- [x] Parse settings so explicit zero values work. `read_number` uses `strtoul` with base 0, so hexadecimal
      overrides and a present-and-zero value are honoured (7 September). Type/range validation and a
      `config_parse` test land with the representation plan's M5.
- [ ] Gate the debug blit on a successful evaluation of the current frame and reset history after gaps.
- [ ] Preserve input press/release events between frames so egui does not lose short clicks.
- [ ] Add Rust test execution and a pinned SDK-header compile job to CI; keep hardware evaluation a separate gate.
      Planned as the two-leg vendor matrix in the [representation plan](representation-plan.md).
- [ ] Make capture-timeline reads reflect inherited bindings at draws, or explicitly report unsupported tracking.
- [ ] Derive discovery extents from verified render data/backend planning so inputs below 50% can be selected.

The [validation plan](research/validation-plan.md) defines acceptance. Keep build, synthetic, game, and target-device results separate.

Native widget producer continuation: QueueRender/PrepareTargets/DrawScaledWindow now own physical
raster density while preserving logical layout; owned glow siblings resize and replacement painting
bypasses refresh skipping. Native settings stop writing screen-percentage cvars. FSR/XeSS receive
engine exposure with transactional context policy changes. MSVC Release built only; not deployed,
no new tests. Borrowed UI targets, native UI isolation and FG identity remain open.
[Evidence](research/ac7-native-renderer-refactor-20261001.md).

Native UI composition: ABI3 appends leased ui_input from the verified view-owned HUD target.
Runtime now owns demand-driven paired scene/UI/composed GPU snapshots with native scope identity;
F9 writes these layers. MSVC Release built, not deployed/game-tested. Raw UI alpha/effects and
simulation/Present identity remain unproven; these inputs do not authorize FG yet.

Native renderer identity continuation: ABI4 copies input-loop source frame and per-renderer
submission ID through native SR/HUD packets. Bounded constructor bindings retire before native
delete; stop separately drains the outer Tick return path after disabling hooks. Existing
post-SR native jitter removal/uniform rebuild confirmed. MSVC built only, no new tests/deployment.
Final Present association, vendor markers and borrowed UI allocation ownership remain open.

Shared UI producer migration now controls the verified game-instance mono/stereo canvas allocator,
keeps its1920x1080 logical layout and resizes before borrowed widget rendering. Replacement-frame
contributors repaint via native dirty state, with subsequent RefreshFPS preserved. MSVC Release
built only, no tests/deployment/game validation. Dormant/stereo/DPI/glow transitions and final
presentation/latency integration remain open. [Research](research/ac7-native-renderer-refactor-20261001.md).

Native ownership audit correction: renderer retirement drains final RHI pool releases before/after
its native wait/delete helper. Composition accepts only explicitly declared primary-view packets
and requires complete paired identity/rectangle equality; bounded capture counts failures too.
MSVC built only; no new tests/deployment. CPU semantic markers and final presentation remain open.

Native update association: derived/base GameEngine Tick and RedrawViewports hooks bind the
update-to-render phase into renderer identities and queued packets. Long-call guards cover
synchronous Present and retirement waits. MSVC built only, no tests/deployment/game execution.
Actual Reflex/PCL marker/sleep routing and final presentation association remain incomplete.

Native CPU event handoff now uses ABI5 copied callbacks for outer/input/simulation boundaries.
Runtime owns bounded CPU sequence state and a real-time optional consumer; F9 pairs source/QPC
metadata with native composition identity. MSVC built only, no tests/deployment/game execution.
Vendor sleep/marker consumer and final render/submission/Present association remain incomplete.

Main viewport submission provenance now binds through native FViewport Draw and renderer
construction (ABI6 viewport_key), queued packets/composition/F9 metadata. MSVC built only; no
tests/deployment/game execution. Slate's actual window/RHI Present handoff remains separate and
unfinished, along with vendor sleep/marker wiring and the final completion audit.

Pass completion correction: ABI7 separates semantic before/after callbacks from scope-state
restoration, resolves output resources again at end and removes an unused global pass copy.
MSVC built only, no tests/deployment. Slate window/task/RHI end-drawing functions are now mapped
and named; their queued source/swapchain handoff and vendor markers remain unfinished.

Queued Slate window ownership is implemented: bounded task-to-source binding, main-window checks,
leased native swapchain and execution-thread COM identity match at the existing Present observer.
ABI8. MSVC built only; no tests/deployment/game run. Shipped getter/layout, scene-resource agreement,
Present flags/result/generated handling and vendor Reflex/PCL consumer remain unfinished.

Actual Present completion contract implemented (observer ABI7, game ABI8 unchanged): original
interval/flags/HRESULT preserved, test calls bypass per-frame graphics work, runtime stores copied
numeric source/window completion/QPC evidence, and counter records accepted non-test calls.
MSVC built only; no tests/deployment/game run. Present1/generated handling, scene-resource agreement
and real vendor sleep/marker consumption remain incomplete.

Present1 coverage implemented through the shared overlay-aware installer/observer body (observer
ABI8). Original parameters survive forwarding; recursive internal calls do not duplicate events.
Route publication precedes activation and in-flight calls block uninstall. MSVC built only; no
tests/deployment/game execution. Scene agreement, vendor consumer and live coverage remain open.

Scene/window declaration agreement is implemented without capture copies: unique completed
primary composition matches the exact Present source/session/viewport and is rechecked after
return. MSVC built only, no tests/deployment. Actual sampled texture/final HUD-less resources,
vendor sleep/marker setup and full completion validation remain unfinished.

Final family surface producer implemented (ABI9): full native postprocess scope leases the real
family render target through RHI completion, replacing HUD-intermediate identity. No ordinary
GPU copies added. MSVC built only, no tests/deployment/game execution. Exact Slate sampling/late
canvas contributions and vendor sleep/markers remain incomplete.

Ordinary Slate texture binding path implemented (ABI10): candidate-only source-surface filtering,
leased native texture across queued bind commands, exact source/window comparison and separate
texture-bound Present evidence. MSVC built only, no tests/deployment/game run. Other consumers,
late canvas/HUD-less resources and vendor sleep/markers remain unfinished.

3 October DLSS-G/Reflex MVP (game ABI11, overlay ABI7): guarded primary RHI submission scope,
copied flight classification, one D3D12 presentation/SR host, coherent constants/CPU tokens,
leased FG inputs, physical Present markers and requested/effective/active controls. MSVC/Rust
checks and RTX synthetic generation passed: 16 tagged source frames, 32 SDK presents, 17 sleeps
and 96 markers. COM/resize and missing-runtime/Intel native fallback checked. No new AC7 game,
HUD, latency or pacing acceptance. UE4.18.3 Launcher FID reference built/installed with 123,308
signatures; user-completed analysis supplied confirmed camera/controller getter matches.
The first new game run retained native presentation because its 10-bit buffer was excluded.
R10G10B10A2 support now passes the same active 2x fixture. The redeployed ABI7 HUD separately
reports rendered/application and SDK aggregate presented FPS with FG activity, using QPC and
real counters. New game activation still requires a run. [Evidence](research/ac7-dlss-fg-20261003.md).

Facade startup corrected after the user's Waiting for renderer report: shared observer
presenter/device/output bookkeeping now runs before facade callbacks. An observer-installed
RTX fixture verifies startup readiness, source counters and active 10-bit 2x. Paired build
redeployed; the next game run is pending. Current full gate is blocked by unrelated concurrent
Unity-header compilation; focused ownership checks are recorded separately.

Latest FG correction: native Slate WINDOW/TEXTURE_BINDING scopes were always refused by a
scene-only family/view requirement, so Present could not retire SDK tokens and shared SR
stopped after filling all six slots. Role-specific owner validation now admits the native
viewless packets while preserving source/viewport/window checks. Regression and RTX fixtures
exercise the real AC7 queued scope path: 16 tags, 32 SDK source/generated presents, active 2x,
all tokens retired, 96 latency markers. Full VS2026 Release verification passed: 36 tests,
six opt-in skips, Rust format/lint. FG stays enabled with Reflex On; AC7 flight activation is
still pending. [Cause and evidence](research/ac7-dlss-fg-20261003.md#slate-scope-rejection-and-exhausted-frame-tokens).

The 22:37 AC7 run confirms matching CPU/RHI/window/scene identity and flight classification;
the remaining refusal is the sampled-scene-texture prerequisite. Added the engine's direct
backbuffer path using exact canonical COM identity and full output extent. The queued RTX
fixture activates FG for both sampled and direct paths, rejects missing/mismatched ownership,
and retires all tokens. Full Release verification passed (36 tests, six opt-in skips). Game
activation and visual/pacing acceptance remain pending. [Evidence](research/ac7-dlss-fg-20261003.md#direct-backbuffer-presentation-path).

AC7 flight FG is now game-confirmed: the 22:51 run matches the direct backbuffer and reports
SDK active 2x; the user confirms generation. Real FPS fluctuates roughly 60-170 (also in RTSS).
Pacing correction rotates the three command slots independently of fence serial, submits the
D3D11 signal before flushing, and isolates SR/upload waits from the FG queue, following local
OptiScaler revision 92337ebf. Added per-second timing evidence and guarded hangar/briefing
classification. The 240-frame RTX fixture passes all three scene classes and both presentation
paths. Native build passes; the shared full gate hits eight unrelated version-proxy collisions,
and all eight identical binaries pass in isolation. Rust tests/format/lint pass. Corrected
AC7 pacing and the two additional scenes await live validation.
[Evidence](research/ac7-dlss-fg-20261003.md#flight-activation-pacing-correction-and-additional-scenes).

The 23:27 pacing deployment hit a startup regression from the concurrently combined loader,
before FG initialization. A dedicated `rsf_proxy_ac7` carrier now preserves DirectInput ordinal
1 and the original AC7 entry path, while including the new pacing/scene code. Its isolated
DLL-load/observer/D3D11 startup test passes and the 23:38 pair is deployed with FG On. The generic
loader is preserved. AC7 launch/pacing/menu validation remains pending; the full shared gate
still encounters version-shim collisions outside the isolated tests.

4 October: user confirms AC7 startup plus hangar/flight FG; pacing improved but input-correlated
dips remain. Briefing is deferred at the user's request. Deployed source-timing instrumentation
at 00:07 to distinguish Reflex, engine/input, RHI and SR waits; no scheduling behavior changed
in this increment. Exact diagnosis and a corrected pacing run remain pending.

The hangar capture now measures up to roughly 29 ms in the Reflex begin path during 34 ms
source-frame intervals. Corrected its ordering: next-frame sleep/input waits for preceding
application Present plus SDK bookkeeping, rather than only scene RHI completion. Aborts
release the wait; sent window messages can progress without consuming posted input. A queued
two-thread regression proves next-token acquisition remains held until Present completion
for sampled/direct paths, and abort recovery passes. Full Release gate is green (37 tests,
six opt-in skips); the final wait adjustment passes focused build/ordering checks. Actual
hangar dip resolution remains pending. Briefing and additional PCL input wiring remain deferred.

The user rejected the full-Present join: it worsened dips, so that barrier was removed. User
reports Reflex Off eliminates them. Corrected the separate bug that promoted requested Off
to On during FG; SDK sleep and PCL calls still run in Off. Added applied-mode and split slow-call
timing logs. Official NVIDIA guidance plus local UE4.27.2 source identify frame-wide marker
boundaries that still need mapping to AC7 4.18; no verified 4.18 Reflex example was found.
Saved RTSS marker injection is enabled, but effective interference is unproven; no-RTSS test
requested. Full Release gate and Rust tests pass. Deployed 00:55, FG On; pacing remains open.

The user reproduced dips with RTSS off, ruling out RTSS as a necessary trigger. Split timing
shows 28-29 ms inside Reflex sleep. Reinvestigation in the user's AC7 Ghidra project verified
full native frame boundaries: copied BeginFrame task identity, queued RHI BeginFrame/EndFrame,
and pre-frame-sync simulation completion. Implemented full-frame markers, simulation start
before input, six-marker token retirement and removal of the extra CPU join. ABI12 adds
mouse/keyboard dequeue records, guarded controller-poll markers and SDK-registered PCL ping
routing. Build/native gate and device contracts pass; corrected AC7 pacing and input behavior
await a user-run hangar test. RTSS coexistence remains required, briefing remains deferred.
Final full Release gate: 39 executed tests, six opt-in skips. Device fixture also verifies
SimulationEnd after Present and token retention through EndFrame. Deployed 4 October 01:34,
matching hashes in `.local/deploy-backups/ac7-pair-20261004-013424-912/deployment.json`;
fixed 2x FG and Reflex On remain configured. No game pacing acceptance yet.

The 07:57 run confirms fewer hangar dips, almost none in flight, and all input/PCL paths;
On + Boost still dips. Remaining SDK sleeps reach 26-31 ms with short GPU-active work.
ABI13 now reserves the token before BeginFrame dispatch and sleeps at verified native engine
pacing RVA 0x1adbcb0, matching the engine-owned Reflex ordering. Added read-only actual driver
sleep-state diagnostics. Full gate passes 39 executed tests/six skips; retail device contracts
pass, including RHI begin before sleep and duplicate-sleep refusal. Deployed 08:16 with backup
`.local/deploy-backups/ac7-pair-20261004-081610-248`; next hangar run is pending.

The delegated [lighting investigation](research/ac7-lighting-shadow-20261004.md) finds stippling
already in pre-SR colour. Directional contact-shadow noise is a lead; the existing F9 captures
lack its live uniforms and all use Ultra Performance. Reserved existing capture quotas for
its pre/post-light colour, live CBs, depth and shadow inputs, included in the 08:16 deployment.
The lighting defect is unresolved; matched Ultra/Quality captures are requested.

The user counted eight hangar dips on the native-pacing build and none in flight. Driver
readback confirms 33,333-us sleep during a dip with low latency enabled, foreground true,
2x FG, no VRR/forced VSync/DFG, and only about 3.3 ms GPU-active work. The 08:45 build moves
the vendor RenderStart from pre-input BeginFrame to actual scene RHI submission, retaining
full EndFrame/Present coverage and one start per token. This targets empty-queue timing in
the cross-API proxy; actual resolution remains unverified.

Fresh lighting captures prove the directional contact draw introduces the dots with contact
length 0.04, flags 3 and advancing View phases 7/5/2. Applied a guarded DXBC transform that
adds the missing per-view phase to contact noise, preserving all contact rays and shader
signatures. Hooked the matched native pixel-shader factory and retained its resource metadata
and optional trailer. Disassembly, WARP/hardware shader creation and refusal/preservation
checks pass. Combined Release gate passes 39 tests/six skips; deployed 08:45 with backup
`.local/deploy-backups/ac7-pair-20261004-084546-571`. Hangar pacing and visible lighting
acceptance are pending; the latest F9 captures are all Ultra Performance.

The user reports both defects remain after 08:45. Shader creation did apply; an offscreen
execution probe proves its phase affects the contact branch, but moving-game quality remains
unresolved. The next F9 must confirm the bound patched shader and lighting delta.

09:20: restored the hidden native D3D11 swapchain/Present used by OptiScaler's DX11/DX12
reference wrapper. Our previous facade never ended a frame on its native D3D11 device.
Internal presents retain external hook forwarding but are explicitly excluded from application
callbacks and counters. Added bounded, non-filtering NVAPI caller/queue-state diagnostics.
Full gate passes 39 tests/six skips; hardware contracts verify no double-counting, resize and
marker lineage. Deployed with backup `.local/deploy-backups/ac7-pair-20261004-092012-652`.
Actual Reflex resolution and lighting correction remain open, pending the requested game run.

The 09:20 hidden-Present experiment worsened dips and was removed. Audited mode/marker callers
are Streamline with zero requested FPS limit; Reflex Sync feedback is disabled. Corrected the
legacy-to-flip VSync-off translation to query/enable supported tearing, use its Present flag
only with sync zero in windowed mode, and preserve the creation flag through resize. Full gate
and retail device presentation/resize/input contracts pass. Deployed 09:40 with backup
`.local/deploy-backups/ac7-pair-20261004-094032-444`; live acceptance remains open. Expanded
the bounded lighting capture to include missing material/GBuffer inputs and sampler states.

10:55: the Reflex sleep overlapped the previous frame. The game thread slept for frame N+1
while the render thread was still submitting and presenting N, and RenderSubmitEnd followed
PresentEnd. The game thread now waits for the previous source frame's Present to return (or
its native EndFrame or abandonment) before its one sleep, still ahead of input, and
RenderSubmitEnd precedes PresentStart. Simulation and input markers keep their real
positions. The wait is bounded and services sent window messages. `RSF_REFLEX_ASYNC=1`
restores the old order. Built; retail-runtime device fixture passes 17 sleeps/112 markers,
ordered sequence, single-sleep rejection and both join paths; full Release gate passes.
Deployed 11:01 with backup `.local/deploy-backups/ac7-pair-20261004-110157-411`; not yet
game-tested. Expected cost is lost game/render overlap in flight. Research:
`docs/research/ac7-dlss-fg-20261003.md`, "Ordered sleep after the previous Present".

11:15: the user's hangar run rejects the ordered sleep. It executed (join 2.9 ms per frame,
driver sleep about 0.7 ms) and five of 38 hangar seconds still stall at the driver's 33333 us
interval. The frame ownership audit is clean in the hangar: one scene, SR call, Present and
RHI frame per engine frame, no mismatches. Built, not deployed: a bounded dump of the driver's
64-frame latency ring at stall onset plus unstalled baselines, diagnostics only. Fixture and
Release gate pass. The cause of the driver-selected interval is still unknown.

11:31: deployed the latency-ring diagnostic build, backup
`.local/deploy-backups/ac7-pair-20261004-113112-520`. The 11:23 user run predates it and
repeats the 11:01 result (four of 36 hangar seconds stalled).

11:39 run on the diagnostic build: each of five hangar stalls follows, by exactly four
frames, one frame whose driver-reported cross-adapter copy time is invalid (`0x88000000` or
`0x90000000`). The machine is a hybrid laptop whose panel is driven by the Intel GPU. With
generation active the driver interval oscillates between about 4.8 and 7.1 ms and the delay
from PresentEnd to GPU end alternates between about 3.3 and 8.7 ms. The marker stream is
clean. Why the copy sample turns invalid is not yet established. A refresh cap written as a
test was removed undeployed at the user's direction. An accidental `git checkout` of
`dinput8_proxy.c` was reverted from a dangling blob and verified against the deployed binary.

12:17: added a user frame limit that applies to rendered frames before generation: ini
`RSF_FRAME_LIMIT_FPS`, an Insert panel control (overlay ABI 8) and a runtime conversion to
the driver's presented-frame limiter while generation is active. Measured on driver 616.92
in the visible fixture: a 20000 us rendered-frame limit at 2x paced 238 generating frames at
19.90 ms. Reflex mode and limit changes no longer reset generation history. Release gate,
overlay Rust tests, format and Clippy pass. Deployed with backup
`.local/deploy-backups/ac7-pair-20261004-121734-929`. Whether a limit removes the hangar
stalls is not yet tested. An online search for the driver's invalid cross-adapter copy record
found no public report of it.

12:20: the panel's frame limit used a typed value box, which cannot work because the overlay
has no keyboard input. Replaced with Off, minus, plus and a slider. Deployed with backup
`.local/deploy-backups/ac7-pair-20261004-122029-147`; not yet tried in game.

12:23: limit row simplified to a draggable value, a VRR button (OptiScaler's cap: presented
interval 0.3 ms over the refresh interval, converted to rendered frames) and Off. ABI 8 limit
fields now carry microseconds and the stats report the display refresh rate. Typing in the
panel remains impossible: no text input in the overlay contract and AC7 reads the keyboard
through DirectInput. Deployed with backup `.local/deploy-backups/ac7-pair-20261004-122354-572`.

12:26 run with the VRR limit: the driver's 33333 us stall did not appear in the 12 seconds
with generation active (too short to conclude), while a separate dip did: two adjacent
seconds in which the render thread's scene submission ran at 8.7 and 13.3 ms per frame with
52 and 55 ms peaks. The same pair of seconds exists in four of six earlier runs, once per
session, and was being counted with the driver stalls. 12:29: deployed a limit-aware stall
detector and a debug-only sampler that logs where the render thread is executing during such
a hitch; backup `.local/deploy-backups/ac7-pair-20261004-122951-223`. Cause of the submission
slowdown unknown.

12:41 run, limit on, 101 generating hangar seconds: pacing is steady under the limit and one
driver stall still occurred, again three frames after an invalid cross-adapter copy record,
this time following a late frame that lost one of its two presents. Over-presenting is ruled
out as the cause. Fixed my own activation hitch: the limit conversion lagged the SDK's activity
report by a frame and the driver doubled the interval once per activation. The aircraft viewer
was refused as an unknown screen because classification accepts only two view-target classes;
added the plane selector (RVA 0x925e10, cache 0x3a82158) and the hangar pawn as possessed
pawn, plus a log line stating each screen decision. The hitch sampler now waits for a settled
generating screen. Deployed 12:50 with backup
`.local/deploy-backups/ac7-pair-20261004-125005-200`; these changes are untested in game.

13:10: with Optimus off the user's 12:58 run has no driver stall at all (driver reports VRR and
independent flip for the first time), confirming the hybrid presentation path as that cause.
The aircraft viewer was refused because its camera owner is none of the hangar classes; the
hangar is now recognised by the world's game mode (`ANimbusHangarGameMode`), and history resets
on any change of camera owner. The alt-tab hitch is inside Streamline's re-activation. Deployed
with backup `.local/deploy-backups/ac7-pair-20261004-131031-130`; viewer untested in game.

13:21: contact-shadow stippling corrected in the shader. The ray now starts half a texel's depth
change above the surface, measured from the pixel's four neighbours, which removes the false
self-shadowing that point-sampled depth causes at reduced internal resolution. GPU replay on all
six captured frames: ground stipple gone, aircraft and vegetation contact shadows kept,
bit-identical output outside the contact branch. New transformed CRC 4154163049. Deployed with
backup `.local/deploy-backups/ac7-pair-20261004-132153-981`; not yet seen in game. Research:
`docs/research/ac7-lighting-shadow-20261004.md`.

## Codebase review pass (2026-10-09)

Implemented the 9 October codebase review (since removed): shared helpers for D3D12, logging, shader compile, SRV formats and plugin boilerplate; the FG bridge reads engine identity from setup and has one retire export; the frame tap uses a game-supplied role table; per-frame cost reductions in the tap, SR bridge and Unity managed code; dead code removed.

Status: built (Release, MSVC) and synthetic-tested (ctest 49/49, 7 hardware-gated tests skipped; cargo fmt, clippy and test clean; RTX shared-host test passed). NOT game-tested.

ABI: frame tap ABI 14 (role table, removed override target and UAV refusal). Unity bridge ABI 2 and native ABI 3; rsf_unity_set_policy is now rsf_unity_set_engine_spatial. Deploy the Unity plugin and ReScaleFrame.Unity.Managed.dll together.

Behaviour changes to watch in the next game run:
- AC7 FG needs dinput8_proxy to set units and identity; "units_to_meters must be positive" in the log means FG is off. SR engine version is now 4.18.3.
- Unity FG depends on pass.screen being FLIGHT. AC7 replay and other non-menu screens are now FG-eligible.
- DLSS-G and XeSS get depth and motion in NON_PIXEL_SHADER_RESOURCE; check for D3D12 validation errors.
- DLSS SR no longer resets history every frame while FG is requested but inactive. With FG off there is no HUD-less copy.
- Retire now joins on the provider queue (Unity DLSS-G): look for hitches or 10 s stalls. Trailing Flushes were removed; CPU waits flush first.
- On AMD and Intel there must be no Streamline load attempts. On RTX without a usable Streamline folder, FSR/XeSS/Off stay selectable.
- The interposer loads with DLL_LOAD_DIR and SYSTEM32; watch for "could not load ... (Windows error ...)".
- DLSS SR on native D3D12 now rejects invalid frames (pre_exposure, frame time, resource states).
- FSR/XeSS: exposure appearing or disappearing should not pump brightness; at most one provider reopen at start.
- Nested fullscreen passes no longer restore between each other (3.10): look for flicker, missing UI or SR corruption.
- Frame tap in compat mode: sampler bias, constant-buffer size patches and view constants (3.1 to 3.3); the "reconstruction input set" line must still appear.
- Pixel-binding diagnostic log lines are off by default (RSF_AC7_PIXEL_DIAGNOSTICS=1 enables them).
- The FG choice is saved only after a successful switch. A failed overlay start is final until the overlay is stopped.

### Shared sharpening prototype (2026-11-12, incomplete)

[Shader contract and open integration work](research/sharpening.md): OptiScaler
2fff542 RCAS/DA RCAS/DA DAS ports, perceptual HDR transport, internal constants,
D3D11 helper, embedded SPIR-V and regeneration script. The focused D3D11 WARP
fixture passes. Production pipelines, shared settings, live overlay controls,
engine surfaces, vendor descriptor plumbing and D3D12/Vulkan helpers are not
implemented. This is not game-tested or deployable sharpening support.

### Shared sharpening milestone 1 (2026-11-12)

Supersedes the isolated prototype status above: shared saved settings and overlay
ABI 15 controls now drive the D3D11 production pipeline, and AC7 forwards/persists
the same values. FFX native sharpening is mutually exclusive with custom passes.
[Modes, defaults, execution, ABI changes and evidence](research/sharpening.md).
The production synthetic fixture establishes an edge change and byte-identical
Off/zero-strength output. D3D12/Vulkan/GL and the remaining host/settings surfaces
are milestones 2 and 3. No game deployment or game-tested acceptance is claimed.

### Shared sharpening milestone 2 (2026-11-12)

D3D12 `rsf_sr12` now runs the shared post pass after vendor evaluation and before
copy back, with inline root constants and per-slot descriptors/scratch. The
RDR2 and Unity Mono native-SR hosts apply and save settings live without
rebuilding the SR context. Native FFX sharpening is exclusive with custom
passes. [Execution, ownership and device evidence](research/sharpening.md).
The WARP fixture covers HDR/SDR, flat/edge/alpha behavior, disabled bypass,
missing-depth fallback and three unsubmitted slots with different settings.
Vulkan, GL option forwarding and engine surfaces remain for milestone 3. The
engine-owned spatial/FSR1 branch remains outside the native temporal pass.
No deployment or new game-tested acceptance is claimed by this milestone.


### Shared sharpening milestone 3 (2026-11-12)

Vulkan post-upscale sharpening is built for FFX2/3, DLSS, XeSS and the FSR4
continuation path, with per-recording descriptors/constants and explicit GPU
retirement. GL forwards live settings to its SDR D3D12 path. Godot Resources,
Unity URP Options assets and Minecraft Sodium settings expose all 12 values;
engine-owned spatial FSR1 retains its engine sharpening control. The device
fixture covers HDR bounds, alpha, monotonic edges, MAS, missing-depth fallback,
hard depth boundaries and simultaneous recordings. Engine settings have ABI and
round-trip tests. Validation receipts and limits are in the milestone 3 report;
this describes synthetic and device evidence, not new game acceptance or a
deployment. See [Sharpening](sharpening.md) for every user option.

Milestone 3 receipts: MSVC Release gate 202 executed passes / 11 default opt-in
skips (213 discovered), 66 Rust tests, formatting and Clippy clean; Vulkan
opt-ins 3/3 after supplying runtimes; FSR4 continuation fixture six completed
frames; Khronos synchronization validation clean for the sharpening fixture.
Godot engine and Unity managed package builds passed; Godot Resource, Unity
managed/native ABI and Minecraft settings tests passed (Minecraft 44/44).
RDR2 host backends 1/3/4/5 and both D3D11 bridge variants passed with the release
overlay. The bridge's foreground-game DLSS activity check was not run after
foreground ownership was denied. These remain device/synthetic results.

### Managed Vulkan notice cleanup (2026-11-15)

Removed the managed Vulkan migration notice and its README license exception
after the owner confirmed VulkanStory is their own source code. This is a
documentation-only correction. Checked the diff and remaining notice references;
no build, deployment or runtime validation was needed.

## Native Vulkan DLL exports for external engines, 15 November 2026

The runtime DLL now retains the entire native Vulkan archive. Previously its link
retained only objects referenced internally, leaving SR, FG and latency entry
points unavailable to external engines. The standalone split facade is no longer
compiled a second time into the DLL. Release rsf_orchestrator builds, the new
native_vulkan_dll_exports test passes, and a separate process resolves all 22
entry points required by the TotK adapter under development. This is build and
DLL-contract evidence only; no TotK provider or game validation is claimed.
The full eng/verify.ps1 Release gate is still running and has reported Anomaly
FG device failures (active/generated-frame assertions). It is not a passing gate;
see build/totk-native-export-verify.log for the result.

## Mandatory integration shader-input audit, 15 November 2026

The shared game-render-analysis skill now requires an upfront shader-buffer,
depth, motion and material-coverage audit for every SR/FG integration or migration,
without waiting for a user-reported symptom. Codex uses the canonical .agents
skill; Claude has a discoverable forwarding skill pointing to the same file.
The UE4 integration skill explicitly invokes the shared audit. This is a
workflow correction, not evidence that existing integrations' shader gaps are
fixed. All three skill folders passed skill-creator quick_validate.py, the
Claude reference resolves, and the focused diff check passes. No runtime changes
or game deployment are included in this documentation commit.

### Fallout 4 worker join snapshot correction, 16 November 2026

Corrected the stale joining snapshot path described in
[the dropout investigation](research/fallout4-sr-dropout-20261116.md).
A selected worker revalidates its exact predecessor join before retrying the
complete native proof. Moving-game dropout acceptance remains pending.

Fallout4 join retry trial PID18964 failed user Quality1 acceptance; stale-mode
refusal and temporal/spatial alternation persist. Partial capture and close AV
are retained in the dropout investigation. The proposed unlimited predecessor
wait was built but never deployed, then removed after finding deferred abort
while the callback is busy. Runtime rebuilt with the original bounded behavior;
source cancellation and token lifetime remain required repairs. NVIDIA's four
skill junctions and both checklists for each were verified readable.

Fallout4 cancellation delivery now reaches a busy synchronous RESERVE callback
without retiring its ticket. Shared pacing defers cancellation-driven token
retirement until callback return. Release build and focused reservation/worker
contracts pass, including cross-thread cancellation during RESERVE. No new
game trial;20ms dependency deadline and visual acceptance remain unresolved.

Cancellable predecessor wait deployed in PID62468 after protecting in-flight
pacing from capacity retirement/slot reuse and preserving concurrent cancellation
across token acquisition. User reports improved rendering but backend-switch hang.
Dump retained; process exited before agent kill attempt, controller exit0/restored.
SR quality, switching stability and FG remain incomplete.

Fallout4 closes an unsealed predecessor by cancelling its exact reserved
successor before native worker join. This addresses the source-level wait cycle
identified after PID62468. Matching Runtime REA/IDA evidence is retained in the
trial report. Adapter built; existing focused contracts pass; switch retest pending.

PID65288: user confirms backend switching works after exact-successor
cancellation, but rejects SR below DLAA. No counted evaluation refusals in the
retained transitions; reduced-path image quality remains failed. This narrows
next work to skipped producer paths, temporal inputs/history and downstream
consumers, with complete same-frame capture still missing. FG remains unvalidated.

Reduced-only follow-up: bounded native TAA-gate receipts built into the Fallout4
adapter to correlate actual TAA admission with reconstruction/source identity.
No rendering behavior changed; capture and game validation still pending.

PID50468 now supplies a complete reduced capture at source7833/native8145,
1707x1067 to2560x1600, SR0 and matched Present0 with final image. Static output
is populated; user still rejects temporal dropout. Reset1 in this focus-transition
sample requires settled adjacent-frame history investigation, not acceptance.

Fallout4 reset reasons and producer-snapshot refusal are now separately observable
through bounded receipts. TAA receipts no longer share the16-message generic
budget. Build and camera contract passed; rendering predicates unchanged.

Confirmed reduced-SR refusal: PID8348 native2739 changed only timing18ms->34ms
inside the same native frame. Input identity now excludes that mutable timing
sample while retaining all render/input guards and first-snapshot frame delta.
Shared D3D11 automatic failure capture added with saved overlay control, exact
failure-source resources,3/session cap and explicit temporal failure on spatial
recovery. Release builds and3 focused contracts pass. Neither change deployed;
sequence capture and full capture-content/game validation remain required.

Shared diagnostics now provide Capture4readySRframes through the overlay. It
waits for ready unchanged gameplay configuration, preserves manual captures,
and excludes duplicate source passes. Runtime build and capture-policy contract
pass. tools/analyze-sr-captures.py distinguishes actual evaluated/Presented output
from spatial recovery despite the old misleading SR0 metadata, checked on two
retained real bundles. No new game/device trial; timing repair remains undeployed.

Capture harness automation: independently versioned16-byte capture-control C ABI
and maintained tools/runtime-action.py expose shared failure/sequence controls.
tools/capture-sr-sequence.py waits for stable foreground SR, arms one sequence,
collects exact-PID tagged bundles and writes success/failure/timeout reports.
Runtime build, rebuilt host ABI and capture-policy contracts pass; Python fake-
runtime completion/timeout/report/cleanup tests pass. First ABI test build failed
on a local variable name collision and was corrected before the passing rebuild.
No new game or device fixture was run. Timing-fix game acceptance remains pending.

PID74532 exercised automatic SR-failure capture:3exact-source recovery bundles
retained and cap enforced, now with truthful SR-3 metadata. The timing-only
reread failure was not logged; remaining native1933 rejection is depth-producer
lease validation. Sequence report retained process-exit failure; controller
exit0/restored, no root close. Depth-lease branch/change receipts built for
remaining diagnosis, guards unchanged. SR/FG acceptance remains incomplete.

Capture follow-up: fixed input_dump_result silently rejecting the new sequence
and failure marker names. A real filesystem-only capture_metadata_contract now
verifies emitted marker files and SR-3 preservation, without creating a device.
Runtime build and metadata/policy contracts pass. Fallout4 now offers exact-owner
recovery_native_output before Present for active failed-reduced captures; no
FG admission changed. Adapter builds; native content verification pending.

PID55388 proves depth snapshot equality can pass while CPU input provenance
fails. Added a separate existing-render lease with identity/thread/native-frame/
lifecycle guards and retained independent camera/resource checks. CPU timing
and FG admission remain strict. SR now propagates the already verified gameplay
screen to unblock capture-sequence selection. Adapter builds; existing focused
contracts pass. Undeployed corrections; live validation remains required.

PID57728 automated four consecutive Quality frames complete with reset0. DLSS-G
became active with valid2x output telemetry and repeated tagged sources, but user
reports motion suspension. Exact swap-claim receipt rejects consumed2845 because
new queue tail2846 arrived. Post-consumption handoff now checks the consumed
cursor and existing generation/owner checks instead of requiring an empty queue.
Adapter built and existing worker contract passed; moving FG retest pending.

PID27512 with consumed-cursor correction supplies another four complete reset0
SR frames; static FG remains active. Computer Use plugin was selected and its
absolute drag/key actions exercised, but did not establish camera motion.
Relative-input exception is pending user response; no synthetic motion acceptance.
Added --require-fg to capture harness and fixed FG capture identity: populate FG
view_id, join exact pass identity instead of comparing SR/FG pool generations.
Runtime build and real file-output regression pass, including mismatched-view
refusal. FG capture identity correction is not yet deployed.

Explicitly authorized relative camera pan now automated in tools/pan-game-camera.py.
PID27512 camera movement visually confirmed;6/32FG-active status samples, motion
still fails. Removed old consumed-predecessor raw/tail comparisons from next-poll
reservation/protection, retaining consumed-cursor/generation and fresh-poll guards.
Build and updated regression pass; undeployed. Interrupted trial restored21entries
with reusable hash-checked restore-capture-trial.ps1 after game exit. No new trial.

User accepted the tested SR/FG path and directed work to Reflex/PCL/XeLL/Anti-Lag,
without more exhaustive SR/FG tests. User then disabled automatic capture due to
loading stalls. No Fallout4 or capture runner was active at the check; restored
installation had no RSF INI enabling capture. Trial startup now explicitly writes
CaptureSRFailures=0 and scripted capture is opt-in via CaptureScene. Future
latency runs use lightweight logs/status. Synchronous capture can perturb loading
and pacing, so prior capture-run FPS is not an unperturbed latency benchmark.

Actual-only latency policy is now explicit in AGENTS. Shared D3D/Vulkan marker
admission rejects synthetic/substitute timing; missing actual boundaries are not
manufactured at render submit or input sample. Game ABI24 adds optional version3
receipt provenance and core dedup/counts, not yet emitted/routed to vendors.
Runtime build and three focused CPU contracts pass. See
[actual latency boundary research](research/fallout4-actual-latency-boundaries-20261116.md).
Address Library and Community Shaders identity reverified; matching EXE IDA query
in flight, existing matched dossiers reused. No autocapture or live test.

Fallout4 actual receipt producers now use optional eventv3: monotonic receipt IDs,
observed MSG.hwnd or unknown0, source0 and real callback QPC. Core receipt counts
are queryable through tools/runtime-action.py receipts-status, independent from
sampled frame input. Adapter build and three focused contracts pass; no game
run, no vendor notification association yet. Actual simulation-boundary analysis
continues in the existing live REA/IDA request; no synthetic marker fallback.

Actual-only latency follow-up: XeLL Vulkan markers now follow actual input/sample
and simulation callbacks; sleep no longer implies simulation-start. Submission
end requires its own callback instead of synthesis at Present. Required pacing
ownership remains unchanged. Runtime build and four focused CPU/mock contracts
pass, including Anti-Lag unsupported/failure and no-second-pacer cases. Native
FO4 simulation boundaries, PCL routing and hardware verification remain open.

Fresh matched-EXE REA/IDA confirms native input wrapper, worker update and main
Swap rendering boundary. Fallout4 now reports actual PlayerControls-entry and
pre-Swap simulation events for the exact consumed source. Core forwards observed
replacements of derived bookkeeping; only observed timing authorizes markers.
Runtime/adapter build and3focused CPU contracts pass. Live verification pending;
autocapture remains disabled. Evidence: actual-simulation-boundaries-rea-20261116.json.

Native actual-marker trial PID68740: Reflex On/Boost apply; Off with FG disabled
reports mode0 and continued sleep calls. Gameplay/pan telemetry shows real marker
calls, zero derived boundaries and zero order violations. Receipt counters now
observe actual keyboard/mouse/dequeued messages separately; PCL SDK notification
routing remains incomplete. Autocapture off. Prior stale-carrier ABI refusal was
restored; rsf_fallout4_trial now builds coherent carrier/adapter/runtime artifacts.
No end-to-end latency or XeLL/Anti-Lag hardware acceptance claimed.

PCL receipt routing implemented centrally: verified bound window/thread, unique
existing actual CPU-phase source, session/provider-generation/time checks, no
new token or synthesized marker. Notification calls use a generation-pinned
provider operation. Pure selection contract passes; core/host build corrected
and passing. Live notification and UI telemetry verification remain pending.

XeSS-FG switch (2026-11-16): user-reported hang remains failed acceptance. Shared XeLL sleep/marker lock split and bounded concurrency regression implemented; native retest pending. Recurrence prevention recorded in the rendering skill's latency-sleep-locks reference and linked Reflex/PCL skill. See docs/research/fallout4-actual-latency-boundaries-20261116.md.

Fallout4 XeSS-FG 128-frame stall: CPU dump and REA confirmed a Steam Present lock cycle. Shared Steam facade dispatch now occurs before its lock; fixed live run passed 784 tagged frames, switched Off and back to XeSS, reported 28/56 FPS and 950 XeLL sleeps. Full visual/latency acceptance remains separate. Evidence: docs/research/fallout4-actual-latency-boundaries-20261116.md.

Fallout4 XeSS-FG performance: physical Present interval3 violated XeLL's interval1 requirement. Runtime normalization built and game-observed in native-raster-20261116-233650-937:82 base/164 presented FPS, XeSS FG active2x, SDK results0. User: Much better now. This is sampled performance/user acceptance, not a controlled benchmark. Autocapture off.

XeLL settings completion guard: actual sleep-parameter changes now require bounded completion on the supplied D3D12 queue before xellSetSleepMode. Busy sleep defers without blocking earlier-frame progress. Release build and focused CPU regression pass; new guard awaits game settings-switch verification. Current live game retains the accepted interval fix.

User acceptance, deployed Fallout4 trial233650: Everything seems to work perfectly fine now. Recorded in engine.json and actual-latency research. Additional XeLL settings guard remains built-only and is excluded from this deployed acceptance.

PCL telemetry: overlay ABI18 now carries actual keyboard/mouse/controller receipts and routed/failed/unmatched notification counts. Panel states SDK coalescing explicitly. Runtime/overlay Release builds and56 Rust tests passed; live UI verification pending. NVIDIA verification executable not found in searched local SDK and standard install directories; vendor/controller/lifecycle acceptance remains open.

NVIDIA PCL tools located in official Reflex revision c2522cee75be7a952ab29281c4cf6d978c5e2e0e. PrintPCL failed FvSDK_CreateSession -1; full validation requires FrameView SDK setup/system restart per consumed NVIDIA guide. No installer, setup batch, reboot or vendor-tool acceptance performed.

Session stopped at user request. User accepts the deployed SR/FG state as sufficient. PCL overlay ABI18 is built and CPU-tested; new overlay and XeLL settings guard were staged in trial235214, but gameplay/UI/settings verification was interrupted and remains incomplete. The stopped trial's21 manifest entries were restored and hash-verified by tools/restore-capture-trial.ps1 (resumed-restoration-20261116-235448-824.json). No FrameView installer, verification setup, reboot, full eng/verify.ps1 suite, release or readiness promotion performed. All current tracked changes and source diagnostics are checkpointed; licensed binaries, external references and captures remain ignored.
