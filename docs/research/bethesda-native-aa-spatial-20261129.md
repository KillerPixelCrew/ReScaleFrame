# Native AA before FSR1 in Skyrim SE and Fallout 4

The earlier FSR1 changes at 7050a55c and c426ac26 removed camera jitter but still fed pre-AA
scene colour to EASU. This revision preserves native temporal sampling through imagespace and
replaces the final scale draw. The temporal vendor path still consumes the early scene lease.

## Evidence

Targeted Capstone reads used the installed PE files, their RTTI and the argument and return sites
below. The addresses are RVAs for these inputs. Discovery uses unique masked instructions,
decoded relative calls and, in Fallout 4, a named RTTI vtable. The hashes record the inputs.

| Input | Version or member | SHA-256 |
| --- | --- | --- |
| SkyrimSE.exe | 1.7.104.0 | 846efccf0c1374d71f892907f46549560f2fcb0a75cb87a3eed438baa0f1402f |
| Fallout4.exe | 1.11.240.0 | fdcef37ac1230af6d0b0050eb2142b139ef3a867b37b9211fb6edfcc646072f8 |
| Skyrim - Shaders.bsa | shadersfx/shaders011.fxp | 72cfc73eb0938d5949f0b3a8683722a33b671a34b41b750ba138de8d154c5fbc |
| Fallout4 - Shaders.ba2 | ShadersFX/Shaders011.fxp | 13569a497f9ba091a2be293859bcf5585ad8faa8fc1d3ad74991b8512eea125b |

Both FXPs contain the same four-instruction pixel shader. D3DDisassemble returns a UV multiply
by cb2[0].xy, a minimum with cb2[0].zw, one sample of t0/s0 into all four target channels, and
return. Its DXBC SHA-256 is cf04b58ff4a02d1ac74edf5bce9839a5e4cedca66082c1f44a41e529d6fbaf99.
It occurs at member offset 0x409da64 in Skyrim and 0xc1fe10 in Fallout. The independent match
between these constants and the native scaler uploads below supports the shader attribution.
The filter comes from the runtime sampler. Bytecode alone cannot identify that sampler's live
descriptor or prove which program a third-party shader replacement binds.

### Skyrim SE

* The native jitter update at 101e360 checks the TAA object's +18 enable byte, advances its
  eight-sample index and writes projection offsets at +44/+48 and +4c/+50. Its own normalization
  uses the dimensions at +24/+28. The adapter preserves all four native words on a resolved
  plan. On a change of sampling owner or render extent it uses the existing native history-clear
  path. The TAA function consumes its +30 clear mask at 1544df4 and selects main histories 81/82.
* At 14edce0 MainProcess checks the primary-resolution lock and both active ratios. With reduced
  ratios it sends the HDR/copy result to target 41. The call at 14eddbf runs the enabled TAA
  on that image into target 42. Deferred effects can swap the two targets before the final
  call at 14edf9c. The actual EDX source is authoritative. Native setup stores the scaler wrapper
  at manager+1f8 at 14f3f69. Its constructor at 1546490 stores the shader and sets +8 enabled.
* At 1546520 the scaler takes source, destination and viewport mode. It computes the UV scale
  and upper limit from the source dimensions and ratios, selects the caller's output at
  1546609, loads the source SRV from renderer+a70+slot*30h, establishes the viewport and calls
  the shader helper at 1546672. The primary Process caller supplies destination 0. The primary
  scaler and draw call returns must both match before RSF substitutes the draw. The remaining
  native target setup and SRV cleanup still run. Failed host evaluation runs the original draw.
* At 1:1 the reduced branch is absent. The primary processor's normal return supplies completed
  target 0 before UI. Its native output remains valid if sharpening or reconstruction is refused.
  The producer reads the actual destination RTV and optional readable copy. A synchronous
  thread-local scope binds the final draw to the particular outer processor, including unwind
  and nested calls.

### Fallout 4

* WorldBegin calls the engine's temporal updater at 182d580. Its final stores at 182d647/64c
  write the jitter used by the camera and TAA. The active query 2214fc0 checks the native mode,
  effect enable and disable fields. The TAA parameter producer uses the current render target's
  dimensions and native sample at 2214b19..2214bd2. The effect render at 2214ff0 selects its
  own subpass/history via 2215220. The adapter leaves these owners and their reduced raster in
  place through both imagespace ranges.
* RenderUI calls 2185420 from 21fa283 for effects 0..13 and from 21fa2b7 for 15..21. The
  constructor call at 2187be5 and the following 0x12 slot selection identify normal TAA at 18.
  The call at 2187c7c constructs the RTTI-named ImageSpaceEffectUpsampleDynamicResolution in
  slot 21. Its vtable is 291ab08. Slot 8 at 225f190 unconditionally returns false in this
  Windows binary. Hooking its render alone would never select it. Its shader and parameter
  arrays are initialized by 225edd0, and 225f110 fills the scale and texel-limit constants.
* Under a reduced spatial plan only, the adapter enables that exact effect object during the
  primary second range. Both the planning loop at 218d982 and render loop at 2185505 see the
  same answer. The native range consequently routes TAA and subsequent effects through its
  intermediate targets and gives the final effect the resolved input and output. 218551c calls
  2185610 with the actual source and destination logical IDs. Their mapping through the target
  manager yields the leased SRV/RTV resources. Render dimensions describe the active top-left
  region of those allocations. Destination 0 is the full output framebuffer.
* The upsample effect invokes its shader from 225f22e. The native shader sets render targets at
  224e90e, selects the viewport, issues the draw at 224e9e0 and cleans up afterward. Only that
  draw inside effect 21 and the admitted range may be replaced. The dormant effect provides the
  native scale on host refusal. At 1:1 the completed target is available after the unchanged
  second range. The spatial path requires no temporal recovery reservation or full-output ratio
  override before TAA. A missing shader or parameter array refuses reduction before ratio writes.

A process-wide Fallout pattern for the second range was ambiguous. The shipped adapter resolves
it inside the already discovered RenderUI and verifies the rel32 target. The Skyrim scaler
and draw return sites also check the decoded target before activation. Missing optional final
scale sites are reported independently of the ordinary render hooks.

## Core and verification

The size-checked SR pass accepts an early lease tagged HAS_RESOLVED_SEAM and a later
RESOLVED_COLOUR lease. The effective backend selects the lease across backend changes. The
late pass accepts colour and verified rectangles without a motion, depth or camera requirement.
Available scene jitter remains real camera metadata. The GPU pass reads the active rectangle,
runs EASU into private output, preserves resolved alpha and uses shared sharpening and
reinsertion. These two final hooks lend colour. Depth-dependent sharpening follows the shared
RCAS fallback when the late lease has no normalized depth. A native-size framebuffer without an SRV bind is copied to a device-owned readable
texture first. The native draw remains the recovery path on refusal.

Windows checks covered rsf-game-sys, rsf-fallout4, rsf-skyrim-se and rsf-orchestrator with the
pinned 1.94.1 toolchain. Both games' discovery fixtures read the installed executables. The
Skyrim fixture checks four native jitter words through spatial and temporal planning. The
host fake checks both leases across a provider switch through the public callback. The pipeline
fake checks EASU, sharpening, publication, write refusal and retained nonzero camera jitter.
The shared D3D11 kernel compiled for cs_5_0. These checks did not launch a game, execute a
device fixture or measure moving-image quality.

In a reduced Skyrim frame the adapter should report `Skyrim final scale` with source_rt 41
or 42, output_rt 0, taa_enabled Some(1) and fsr1 true. Fallout should report `native_taa_runs=1`
for the native TAA query and `Fallout4 final scale` with output_rt 0, a reduced render size and
fsr1 true. The core should report `FSR1 resolved colour` with the same extents. A 1:1 path has
source_rt and output_rt both 0. A false result at a reduced draw selects the original scaler.
