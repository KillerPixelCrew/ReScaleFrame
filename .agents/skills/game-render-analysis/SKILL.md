---
name: game-render-analysis
description: Integrate or investigate ReScaleFrame rendering through complete reference inventories, shader and buffer audits, verified engine producers and bounded captures. Use for SR/FG/latency integrations, executable analysis, upscaler defects and graphics interoperability. Route Unreal 4 and TrueSky details to their repository skills.
license: MIT
---

# Game render analysis

Read [AGENTS.md](../../../AGENTS.md) for ownership, ABI, patch and delivery rules. Commands
run from the repository root. This skill supplies a research workflow, not permission to
launch a game, modify an unrelated installation or publish a release. Follow the current
user's scope; AC7 testing in this session is user-run, without autonomous launch or termination.

## Decide where the defect lives first

AGENTS.md Rule 5 is the boundary for every change this skill leads to. The integration prepares
the inputs and presents the output; every technique between them is the core, shared by all games.
Classify a defect before touching code:

- **Input defect, fix in the integration.** Something that reaches ReScaleFrame is missing, wrong,
  stale or reported at the wrong moment: no object or camera motion for a material, a depth domain
  or jitter the engine applies differently, a buffer captured before its producer ran, a shader
  that lacks a motion pass, a HUD-less frame taken after UI, an engine event reported early or
  late. Repair it at the source in `games/<id>/` or the engine integration, so the core receives
  correct inputs. Do not teach the core to compensate for one game's input.
- **Technique defect, fix in the core.** The inputs are right and an upscaler, frame generator,
  sharpening mode, latency or pacing technology still misbehaves: marker order, frame-end and
  pacing rules, history resets and aborts, provider switching, presentation fallback, device
  creation timing. That is fundamental. Fix it in the Runtime or the shared loader so every game
  inherits it; never patch around it inside one adapter. The test: would another engine with the
  same property hit it? Then it is core.
- **Parity.** Every integrated game offers the same features. A feature or option that works in
  one game and is absent or greyed in another is a defect unless the hardware or the vendor makes
  it impossible on that machine. Look for the logic that leaked into an adapter or a host.

To tell the two apart, compare the same technique in a second game or host, and compare the
inputs against what the vendor requires (the shader-input audit below). A symptom that follows the
technique across games is core; one that follows the game across techniques is its inputs. A
symptom that differs per vendor in one game usually means an input that some vendors reconstruct
and others consume as given (for example frame generators that rebuild camera motion from matrices
versus ones that use the motion texture alone).

When judging a regression, the reference is the build that was last installed and working in that
game (its deploy backup), mapped to a commit, not the tip of the main branch. That reference only
dates a change. It is never the definition of correct: code that equals the old build is a
faithful port, not correct inputs, and a fact neither version carries (a texture's row order, a
pass that runs later than assumed) is invisible to a diff. Establish what the game produces from
the game itself first: its installed assemblies, assets and shaders, the passes that write each
input, and each input's orientation, format, extent and space. Then check our code against that.

## Resume from evidence

Before proposing an experiment, read the current game evidence, implementation tracker and
relevant research's latest correction. Review the conversation or a targeted transcript excerpt
when a previous attempt or acceptance is unclear. Preserve failed approaches so context loss
does not restart disproven experiments.

- [Session lessons](references/session-lessons.md): accepted AC7 mechanisms, failures and limits
  from 30 September to 2 October 2026. Read for AC7 regressions or backend refusals.
- [Methodology](../../../docs/research/methodology.md): build identification and evidence standards.
- [Tooling](../../../docs/tooling.md): Ghidra MCP, installed tooling and authorized source.
- [Research index](../../../docs/research/README.md): select the smallest relevant evidence set.
- [Implementation tracker](../../../docs/implementation.md) and `games/<id>/engine.json`:
  current status and fingerprints. Early pending entries may be historical.

For shared UE4 graph/view/UI/RHI concepts, use [unreal4-render-integration](../unreal4-render-integration/SKILL.md).
For the matched 4.18 branch and AC7 private implementation, use
[ue418-render-integration](../ue418-render-integration/SKILL.md). For cloud/depth/history work,
use [truesky-render-integration](../truesky-render-integration/SKILL.md).

## Work backward to the producer

### Inventory the working implementation before adapting it

For a new integration or a requested full audit, read
[reference and shader audit](references/reference-and-shader-audit.md). Record the complete
reference implementation and consumed dependencies at pinned revisions before choosing its
integration architecture. Include engine preparation, shader changes, intermediate resources,
post-processing, failure recovery, UI, input, lifecycle and presentation. Compare each mechanism
with RSF and retain missing or unverified items as work, rather than treating a few matching
hooks or a successful SDK dispatch as parity. Reuse this inventory until source changes or
contradictory evidence require review.

Verify executable-dependent claims against the matched binary and native shader bytecode.
Use REA for native semantics and preserve its actual evidence or failure; independent
disassembly is useful evidence but must not be described as successful REA decompilation.
Related engines and anniversary updates supply search leads, not verified ABI or render order.

### Audit shader inputs as part of every integration

For each SR/FG integration or migration, audit shader inputs and motion coverage
without waiting for the user to name a broken effect. This is integration work,
not an optional investigation after vendor initialization succeeds. Apply it to
the source/render paths available in the current task; use bounded captures to
resolve unknown active paths when the authorized environment permits them.

- Inventory participating passes and shader stages, including static/instanced,
  skinned, terrain, GPU-driven, translucent, particle and volumetric geometry.
  Identify UI and camera-free paths that must retain native behavior.
- Trace required constant/storage/vertex/index buffers, descriptors, textures,
  depth, exposure, current/previous transforms, bones and deformation data to their
  producers and actual consumers. Check slot/array mappings, ranges, formats,
  precision, dimensions, view/frame identity, synchronization and resource leases.
- Verify depth and motion production separately. Distinguish valid zero velocity,
  unwritten pixels, missing bindings and invalid history. Camera reprojection is
  not independent object/deformation motion; replacing missing buffers with zeros
  or substituting current bones for previous bones does not establish coverage.
- Check auxiliary consumers after SR and inputs before FG: bloom/exposure, DoF,
  reflections, translucency, clouds, particles, depth-dependent effects and UI.
  Repair verified missing producers/bindings or shader variants at their owner;
  propagate the correction through backend switches, resize and history reset.
- Record a coverage table in the integration's evidence: pass/material class,
  required inputs, producer/binding, missing or corrected inputs, remaining gaps
  and validation. A source review, synthetic shader test and moving-game capture
  are different evidence. Keep unverified paths explicit; do not silently exclude
  them or claim all shaders fixed from one successful SDK call or clean frame.

Before calling an integration complete, account for the audit's missing buffers,
vectors and coverage gaps. Fix verified defects within the requested integration;
unsupported paths need an explicit native path/refusal and a recorded limitation.
Do not ask the user for a symptom as a prerequisite to this general audit.
Cover all participating VS/HS/DS/GS/PS/CS stages and variants, including generated and
compute-deformed inputs. A full bytecode inventory is not complete runtime coverage: resolve
actual bindings, writes, history owners and late consumers. Required shader or buffer repairs
remain completion blockers until implemented and validated; do not close them with zero
vectors, current-as-previous data, or stationary-only captures.

Use a draw, dispatch, shader or final image to find the affected data. Walk callers, dependencies
and resource ownership back to the subsystem that creates the state. Determine where resolution,
precision, coverage or lifetime information is lost before choosing a hook.

Establish the engine owner, allocation descriptor and actual producer/consumers; frame/view/
renderer/history identity; allocation versus active rectangles; format, units and later writes;
and every downstream branch affected, including exposure, bloom, reflections, transparency and UI.
Ask whether the proposed change repairs production or only processes already damaged data.

A convenient D3D bind is an observation point. Native allocation, per-view setup and graph nodes
are preferable when they expose the owner's intent. Creation order, capture resource IDs, a 50%
size floor and a fixed SRV slot are not general identifiers. An AddRef preserves allocation,
not frame contents. Keep game conventions in `games/<id>` and vendor/GPU services in `runtime/`.

## Match the build and source

Fingerprint the executable before trusting offsets:

```powershell
python tools/inspect-game.py game.exe .local/fingerprint.json
```

Create the output directory first. This tool reads PE metadata, strings and hashes, not entropy.
Confirm a decrypted dump through readable instructions and import/call references. Record load
base, RVA mapping and dump hash. Keep binaries and licensed data untracked.

Search existing `references/`, vendor checkouts and research first. When a gap remains, search
source hosting for matching engine branches, middleware integrations, public projects and
existing decompilations; obey explicit requests for online research. Record origin and revision.
Use Ghidra for native code, ILSpy for managed code and shader disassembly as appropriate.
Reference source is a lead, not code to copy into this repository.

Confirm the selected Ghidra program/module before using MCP. Match control flow, calling
convention and layouts to instructions; nearby source, strings and Function ID alone do not
prove a hook. Name/save matched functions. See [Ghidra tools](../../../tools/ghidra/README.md).

When engine behavior must stop, follow the expected-byte code-patch approach after decryption.
Do not repeat console/config overrides the game can overwrite. Preflight sites for the matching
module, announce success/refusal and document restoration/lifetime. Never bypass a failing guard.

## Capture the active path

Capture the actual evaluation handoff. Preparation-only calls must not consume its request;
check the saved source/view, render/output rectangles, resources and matched Present before
relating a capture to a user image. A partial or different-frame capture is narrower evidence.

Choose existing bounded instrumentation when an external debugger cannot capture the active
upscaler. AC7 F9 already records raw colour/depth/motion, constants, shaders/bindings and native
metadata. Check enabled settings, captured images and completeness before asking the user to
map scenes. Use [the F9 procedure](../../../loader/README.md) and
`tools/analyze-ac7-motion-capture.py`. Previews can conceal precision loss; inspect raw values.

RenderDoc remains useful for supported runs and shader topology. The observed DLSS capture
restriction and Steam/Nsight attachment failures concern that setup; they are not reasons to
stop producer analysis or impose a new debugger workflow on the user.

Capture at actual use after inherited bindings and implicit unbinding. Inspect all relevant
shader stages, SRV slots, deferred/RHI work, UAVs and constants. The XML parser is a candidate
timeline, not a complete state model. Separate sessions and report drops, resets and effective settings.

## Preserve temporal, colour and execution contracts

For latency pacing, XeLL/XeSS-FG switches, or a threaded render hang, read
[latency sleep lock hazards](references/latency-sleep-locks.md) before changing code.
This is a shared provider requirement for every integration, not a per-game fix.

Preflight recovery before committing reduced native rendering. After commitment, a failed or
skipped SR call cannot be assumed to produce a correct full-size native frame. Trace its
reconstruction, geometry, viewport and downstream state through the last real consumer, then
validate both success and failure paths. Report spatial recovery separately from vendor SR.

Record motion bias/scale, direction, units, camera inclusion, jitter and unwritten encoding.
Test validity before decoding; decoded zero can be valid motion. Depth/camera reprojection
cannot invent independent object motion or geometry absent from a velocity pass. Keep diagnostic
colours out of temporal inputs.

Distinguish linear scene radiance from display HDR. SDR AC7 still uses float pre-tonemap colour.
A higher-precision copy cannot restore precision lost at production. Preserve native bloom,
exposure and tonemapping. A backend flag/preset is not proof of cause; users can override DLSS
models at driver level.

Queue copied frame/view metadata with owned resource leases. CPU graph completion is not RHI
execution, and recording completion is not GPU completion. Retire pool references on their owner.
Restore touched graphics state, including high inherited SRV slots and UAV counters. Avoid locks
across reentrant graphics calls.

For DX11/DX12 SR, use same-adapter shared resources and ordered GPU fences. CPU waits belong at
busy command-slot reuse or resource/context retirement. Failed dispatch still needs ordering
before the next upload. Check effective provider and output rather than inferring execution
from FPS. See [interop evidence](../../../docs/research/sr-interop-performance-20261002.md).

## Validate and record

State a hypothesis, its rejection condition and a bounded experiment. Update the model when
evidence disagrees. Unsupported by a default path is not impossible; FSR4's guarded INT8 route
proved the distinction. Do not relabel an internal FSR3 fallback as FSR4.

Compare settled matched scenes with SR off and multiple scales. Check static jitter, pans,
roll/FOV, cuts, independent motion, cloud/aircraft overlap, pause/resume, backend/quality switches,
resize and teardown. A clean aircraft with missing clouds is a regression.

Update research, engine evidence and tracker with question, rationale, discovery, revisions,
units, identities, lifetimes, failed attempts, runtime use and uncertainty. Separate source review,
build, synthetic/device fixtures, captured game data and user-run visual acceptance. Numeric
fixtures do not prove moving-game quality, FPS gains or latency. FG/Reflex acceptance and missing-object motion coverage require their own evidence. Current
AC7 DLSS-G and final Unity FG corrections have recorded acceptance; higher MFG, new AC7 vendor FG,
Claw and measured latency claims remain separate gaps. See [current status](../../../docs/current-status.md).

During development, use focused builds and non-disruptive checks relevant to the change.
Run the full `eng/verify.ps1` suite only at the end of a work session before releasing.
Do not run device, visible-window, or unrelated integration fixtures mid-session unless the user
explicitly requests them. Rust behavior also requires `cargo test --workspace --locked` before
release. Use focused checks for documentation. Verification must not alter a game installation.
