# Bethesda first-world access violations, 29 November 2026

## Exit evidence and common D3D11 defect

The two 27696427 sessions have a native exit status even though Windows Error Reporting and the
Rust panic log supplied no stack. Steam's gameprocess_log records SkyrimSE.exe PID 108240 at
15:54:27 and Fallout4.exe PID 60596 at 15:56:54, both with exit code -1073741819 (0xc0000005).
Their launchers exited normally. Both installed Runtime DLLs have SHA-256
12d62577b26f8277b139dd3b95bcf83183e557889f0df8f68efc631f7f7c943f.

I read the installed app-local D3D11 proxies with pefile and Capstone. Their MSVC RTTI identifies
myID3D11DeviceContext. Looking up the pixel and vertex shader getters in that vtable yields:

| Binary | SHA-256 | Vtable, PSGetShader, VSGetShader (RVAs) | Class-array output |
| --- | --- | --- | --- |
| Skyrim d3d11.dll | bfb7ff22a962fff9a0faa6f07f5a43b96e4305cc5c9efb0eedcec8d218846677 | 18f9f8, 68b00, 68950 | When a wrapped shader is cached, 68b34/68b3b writes this+3cb0 into the caller's first PS element. 68984/6898b writes this+4498 for VS. Count is returned separately at 68b43 and 68993. |
| Fallout d3d11.dll | ac194bd525bb1c3cf363448f1d2b9f96dd859424e6feac00695b152b4b951388 | 114558, 35b50, 35990 | 35b8d/35b94 writes this+3c68 for PS. 359cd/359d4 writes this+4450 for VS. This happens even for a null shader. Counts come from +6bd8/+6bdc. |

The proxies AddRef the returned shader when present. These inline-array addresses receive **no**
AddRef and are not class interfaces. Fallout4.exe actually binds a vertex and pixel shader with
R8 and R9 both zero at 181d526 and 181d5c4. The corresponding getter can therefore return a
non-null class-array element with a count of zero.

Before this fix, runtime/graphics/rust/src/d3d11_state/native.rs (`read`) supplied the memory
of a 253-element array of owning Option<IUnknown> to every getter. Restore passed the reported
count to SetShader, then d3d11_state.rs (`give_back`) dropped every non-null array member. This
issues an invalid COM Release through proxy storage. The same destruction runs on successful
evaluation, a refused evaluation and explicit FG input capture. The code and binary contract
establish a concrete AV path in both installations. Neither historical session retained the
fault PC or register context needed to attribute that particular exit conclusively.

The shared snapshot now requests the outer shader identity and class count without supplying
an array. A zero count ends the query. Actual dynamic linkage uses the device's immediate
context, raw temporary slots and only the returned, bounded prefix. A failed capture leaves
nothing for the caller to restore. The proxy remains the setter of the original shader, and
zero classes restore with a null array. The fake COM fixture covers zero count, an out-of-prefix
non-interface value, balanced references and nested restore.

## Where the sessions diverged

**Skyrim.** The installed executable (1.7.104.0, 846efccf0c1374d71f892907f46549560f2fcb0a75cb87a3eed438baa0f1402f)
calls MainProcess at 153ade7. It invokes native TAA at 14eddbf if the effect's +18 enable byte
is set. The final scaler at 14edf9c requires both an enabled scaler and reduced ratios. Its draw
call is 1546672. In the recorded frame 728 the actual raster and output were both 2560x1600.
The new DLSS plan of 1707x1067 describes subsequent raster production. This frame passed the
backend's size-range check and reached motion normalization. The adapter used its native-size
callback, bypassing reduced auxiliary preparation and resolution enter/leave. The resolved
FSR1 callback was ineligible. The shared backend returned -8 (NOT_READY). The pipeline
reported -10 (EVALUATE_FAILED) to the host, which the adapter treated as false. This exits
native_sr::evaluate before
rsf_native_reinsert and history commit. Its outer SavedBindings still restores and releases the
snapshot. The TAA history/enable write in postprocess::bypass requires successful publication.
On the ordinary nonfaulting refusal path the engine gets its own TAA and imagespace continuation.

The installed log includes one line after `SR did not evaluate this frame (result -8)`: source
387 stage 10, abort reason 3 (NOT_CONSUMED). This source had already been bound. The outer frame
cleanup in cpu_events::finish_frame can emit that fact as a native exception unwinds.

**Fallout 4.** The installed executable (1.11.240.0, fdcef37ac1230af6d0b0050eb2142b139ef3a867b37b9211fb6edfcc646072f8)
calls the first and second imagespace ranges at 21fa283 and 21fa2b7. The second range's effect
21 has a constant-false PC predicate at 225f190. RSF activates it only for a committed reduced
spatial plan on that exact range. The recorded native frame 4251 was 2560x1600 at both ends
with ratios 1,1. The installed INI requested SR backend 3 and FG=1. The last session also
logged FG prepare receipts, which require requested FG. Effective generation was off. The
`render-input` -8 was a CPU attribution failure, not a DLSS evaluation result.

At the accepted screen receipt, the adapter still has the input lease. It next publishes
FG_INPUTS begin/end **before** SR evaluation. d3d11_host::passes can call
rsf_native_sr_capture_fg when FG is requested even if effective generation is off.
native_sr::capture_on_stream takes the shared D3D11 binding snapshot. This accounts for an AV path
before the first `scene admission begins`. The resolved final draw and effect-21 activation
cannot explain this frame. on_effects_owner compares source, view and renderer ownership before
committing, and the input COM references live on the outer stack through that check.

Source 3782's abort reason 4 is STATE_CHANGED. The previous `refused/unpresented SUBMISSION
balanced` message preceded close_submission. Its host callback records the end in the CPU ledger.
The submission-end callback increments scene_ends and sets render_complete in its ledger.
An open WINDOW would close next, then FRAME. FRAME end can finish the render marker, abort or
complete failed CPU ownership and audit it before recovery, auxiliaries and native resolution. There
is no unconditional next message. CarrierLog emitted the timestamp prefix and body in separate
writes. A terminal `[` does not identify the writer, the next message or the faulting instruction.

## Shared Streamline token

For source 387, reservation_state=1 means the prospective input poll was open.
predecessor_present=5 is UNVERIFIED: the owned chain presented without a window scope
attributing the result to that predecessor. In native_fg_cpu::join_predecessor, detail 4
means a terminal predecessor outcome other than PRESENTED. pace_frame marks the pace attempt
failed, calls abort(387), and returns before provider sleep. reserve() acquired the vendor
token before calling pace_frame. begin() later recognizes the prospective source and skips
reacquisition. A CPU frame thus exists even though its token was withdrawn. The original
sr-token reporter passed two empty diagnostic snapshots and zero generation unconditionally.
Its cpu_known=0 and reservation_known=0 do not prove that the CPU facts were absent. The
reporter now looks up the matching session/source and current generation. The original
predecessor refusal remains a valid pacing decision.

The D3D11 shared SR bridge previously required an exact CPU token before interop, checked
for the same token again in dlss_streamline and required that source's viewport constants.
That explains sr-token -8 before vendor evaluation. The native D3D12 SR route at d17c8b1a
can use the newest live token because its viewport is private (2 and above). D3D11 viewport
0 can also be used by DLSS-G. Reusing a predecessor's index there could mix constants and
resource tags from different frames.

The D3D11 bridge now pins the source's exact token when present, otherwise mints an SR-only
token from the same host's monotonic index. Streamline's slGetNewFrameToken implementation
rotates six physical handles. The host advances its cursor for every successful mint,
protects CPU-owned and SR-pinned slots, and releases the SR pin after the interop submission.
A token loan holds no frame-ledger mutex through GPU work. Graphics-only work uses private
SR surfaces and does not create a CPU frame, mark a predecessor presented, sleep or grant FG
eligibility. A busy slot or failed mint refuses that frame before copying or evaluation.
Transient NOT_READY also leaves the pipeline available for the following frame after any
number of such refusals. Other backend failures retain the existing failure limit.

The same bridge serves Fallout 4 and AC7 when they run DLSS through the shared D3D11 host.
The observed Fallout run never reached it. Fixtures cover source 387 with a live predecessor,
no CPU frame at all, SDK refusal then retry, ring protection after CPU retirement, repeated
SR-only use and a good frame after more than the consecutive vendor failure limit.

On a first gameplay source without a CPU token, expect
`DLSS SR acquired graphics-only token source=... native=...`, then
`SR submitted successfully` with the actual render/output sizes. A genuine token shortage
leaves a bounded sr-token diagnostic and retains native output. The pace-dependency receipt
may still appear independently.

## Skyrim refusal and native continuation

Success at native resolution allows bypass() to save and disable TAA, preserve other history
bits and mark the main history for reset. The native processor then runs once. Its finally
restores the saved enable byte. Refusal never enters bypass(). At reduced resolution the
adapter now acquires its ratio/viewport scope before the host can overwrite native colour.
Previously a successful host call could publish into the target and only then discover the
engine scope was unavailable. The saved producer ratios and upload flags are recorded before
the native writes. Native-size SR goes directly through the existing guarded callback.

A reduced refusal retires the host auxiliary lease and restores the engine's ratios and
viewport independently. A busy auxiliary restore keeps its receipt for retry while the game
runs its ordinary native processor with producer state. The host already captures the native
colour and readable alias before auxiliary evaluation. AuxiliarySr::restore uses the captured
backups on a failed transaction. The new typed C guards turn a foreign C++ exception in
auxiliary evaluation or restoration into an ordinary refusal. Access violations retain normal
Windows dispatch. The fake cleanup fixture refuses one GPU restore, verifies the engine state
is restored before continuing, then retries only the outstanding work.

Startup samples bracket the host handoff, the native output scope, cleanup, TAA bypass and
the actual imagespace call/return or unwind. On the historical native-size path, a refusal
should show `before native-size SR callback`, `SR refused, native TAA and final draw retained`,
`before native imagespace`, then `native imagespace returned`. A reduced refusal additionally
reports the full-output scope and producer ratio/viewport restore. There is no FSR1 dispatch
on either DLSS path.

## Fallout output ownership and retirement

The early lease still owns colour, depth, motion and context across both host callbacks.
At native size, a successful evaluation commits the full image under the matching World.
An ordinary refusal drains any auxiliary obligations and ends the native output override.
If a callback invalidates the World before commit, the adapter now restores the original
non-ticketed output transaction by session, CPU source, submission, native frame, view,
window, context and chain. It only drains auxiliaries matching the original transaction.
A replacement source keeps its state. An owned reduced recovery ticket retains its own
finish/retire path. A fixture checks that a replacement CPU source with all other keys
unchanged cannot match the earlier output owner.

The first in-world handoffs now bracket the FG input calls, output-scope preparation,
SR evaluation and commit or rollback. For a refused or unpresented source, receipts bracket
each outstanding submission, window, frame, auxiliary and ratio cleanup step. Expect
`before refused SUBMISSION end`, `refused SUBMISSION ended`, and the matching FRAME end
and native resolution restore. A completed call is reported after it returns.

## Native fault records and checks

The census VEH and the AC7 carrier had limited or game-specific destinations. The ordinary
Runtime DLL and the embedded AC7 runtime now install the shared x64 exception observer at
process attach and unregister it at detach. The per-binary Rust panic hook remains separate.
For a serious native exception, panic.log under the local ReScaleFrame application-data
directory records the Win32 thread ID, exception code, faulting module+RVA, memory access
kind/address where available, and up to 24 frames from the supplied exception CONTEXT.
The guarded OS unwinder stops on a damaged stack or missing readable memory. Recursion is
suppressed on the reporting thread. A carrier log line is assembled before appending it.

A vectored handler sees first-chance events, including those the application later handles.
It labels them accordingly, always continues Windows exception search and leaves the game's
top-level handler in place. A native failure should leave a line containing
`native first-chance exception=0xc0000005 thread=... fault=module+0x... read=... stack=...`
(or write/execute as appropriate). Match it to the terminating process and time. An external
termination or Windows fast-fail can bypass exception dispatch entirely.

An isolated console fixture registered the real VEH, raised a synthetic continuable access
violation, resumed it in a downstream handler, and verified one appended file record with the
specified access address and executable stack frame. A separate captured-CONTEXT test checked
the first PC and unwound callers. The first version of that test exposed the SDK's 16-byte x64
alignment requirement for RtlCaptureContext. The fixture now supplies an aligned structure.
The production handler receives the OS-owned context and the C unwinder uses a native CONTEXT
local. Focused Windows crate checks and Clippy passed with Rust 1.94.1. The two native DLL
entry files passed MSVC /std:c11 /W4 /WX syntax checks with the repository definitions. No
game was launched, no device or visible-window fixture ran and nothing was deployed.


Final focused suite on Windows: 32 Fallout adapter tests, 28 Skyrim adapter tests, 33 game
SDK tests, 4 shared graphics tests and 73 orchestrator tests (DLSS pipeline, Streamline
host, D3D11 host, CPU reservations, FG CPU ownership and FG admission). The 170 tests include
the installed executable signature checks. The full release/device suite was outside this run.
