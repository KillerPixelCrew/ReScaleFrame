# Development and research tools

Check what is already installed and recommend only the tools needed for the current task. Building the runtime, examining a binary, and replaying a frame need different environments.

## Build

The repository pins Rust in `rust-toolchain.toml` and selects Visual Studio 2022 in `CMakePresets.json`, which is what CI's `windows-2022` runner has. A machine with Visual Studio 2026 instead uses the `windows-x64-vs18` presets, or `eng/verify.ps1 -VS2026`; the build is otherwise the same.

| Tool | Purpose |
| --- | --- |
| [Git](https://git-scm.com/downloads) | Repository and reference revisions |
| [Visual Studio / C++ Build Tools](https://visualstudio.microsoft.com/downloads/) | VS 2022 or 2026 C++ tools and Windows SDK for the reference x64 build |
| [CMake](https://cmake.org/download/) | A version supporting the selected VS generator (preset schema requires 3.25+; VS 2026 needs a newer generator-capable CMake). [MinHook](https://github.com/TsudaKageyu/minhook) v1.3.4 (BSD-2-Clause), for the Present and cursor detours, is the `vendor/minhook` submodule; CMake and Cargo build it from there. Only a checkout without that submodule fetches it from GitHub at the first configure or Cargo build |
| Vendor SDKs | `git submodule update --init --depth 1` checks out Streamline, FidelityFX (2.4.0 and 1.1.4), XeSS and MinHook under `vendor/` at their pinned revisions (about 950 MB); their headers switch the DLSS, FSR and XeSS backends on. `./eng/fetch-vendor.ps1` then fetches the signed Streamline runtime from the pinned 2.14.1 release zip into `vendor/streamline-sdk` and links the package layout into `vendor/runtimes`. See [Vendor SDKs](dependencies.md#vendor-sdks) |
| [Rust via rustup](https://rustup.rs/) | CMake invokes Cargo to build the orchestrator static library. The MSVC build uses the `x86_64-pc-windows-msvc` Rust target and the MinGW cross-build needs `x86_64-pc-windows-gnu`. Cargo also builds the overlay and upscaler. |
| [LLVM](https://github.com/llvm/llvm-project/releases/tag/llvmorg-22.1.8) 22.1.8 | `libclang.dll` for bindgen. The crates that own C headers generate their bindings in `build.rs` through `tools/bindgen`, so every Cargo build needs it. Install with `winget install --id LLVM.LLVM --exact --version 22.1.8` (puts it in `C:\Program Files\LLVM\bin`, which the build finds) or set `LIBCLANG_PATH` to the directory holding `libclang.dll`. bindgen also asks a `clang` executable for its builtin headers; `tools/bindgen` sets `CLANG_PATH` to the `clang` beside the libclang it loads, so a different LLVM first on PATH (LLVM-MinGW, for one) does not hand libclang headers it cannot parse. An explicit `CLANG_PATH` wins. CI installs the same release |
| [bindgen-cli](https://crates.io/crates/bindgen-cli) 0.72.1 | Only for the few bindings that stay committed (vendor SDK headers, bare-rustc builds): `cargo install bindgen-cli --version 0.72.1`, then run the generator named in each output's comment; `--check` compares without writing |
| [PowerShell](https://github.com/PowerShell/PowerShell) | `eng/verify.ps1` |
| [Python 3](https://www.python.org/downloads/) | PE, capture, and view-buffer tools |

Run `./eng/verify.ps1` and `cargo test --workspace --locked`. The script currently runs Clippy but does not execute Rust tests. Linux cross-builds additionally use MinGW-w64 and Wine; see [AGENTS.md](../AGENTS.md).

Unity managed builds also need a .NET SDK capable of building the netstandard2.1 helper, locked
Harmony 2.4.2, the researched game's Managed directory and Unity native rendering headers.
See [dependencies](dependencies.md) and [the build script](../eng/build-unity-sr.ps1).
CI checks out the vendor submodules, so it compiles and links the DLSS, FSR and XeSS paths, but it
does not fetch the Streamline runtime and has no vendor GPU. SDK/GPU/managed fixtures are separate
from that run; their availability depends on local hardware and untracked dependencies. Recorded runs in research are not automatic results for this workspace.

## Binary and frame analysis

Use [Ghidra](https://github.com/NationalSecurityAgency/ghidra) with PyGhidra and the JDK required by the installed release. The repository's scripts target Ghidra 12+. [The Ghidra tooling guide](../tools/ghidra/README.md) covers DirectX types and compiler-derived archives.

Use [RenderDoc](https://github.com/baldurk/renderdoc) for capture and replay. The recorded AC7 workflow used 1.45: the Windows DLL captured through DXVK under Proton, Windows `renderdoccmd` converted XML under Wine, and Windows replay supplied pixels. Keep this evidence separate from assumptions about other versions/platforms.

The accepted AC7 build uses [Streamline 2.14.1](https://github.com/NVIDIA-RTX/Streamline/releases/tag/v2.14.1)
and the runtimes recorded in [dependencies](dependencies.md). The vendor SDKs are submodules and a
verified fetch (see Build above); check existing local reference folders before recommending other
downloads. SDK headers, deployed DLLs and Ghidra tooling are distinct.

The Windows DLSS integration and the observed RenderDoc route did not coexist. AC7's bounded
F9 instrumentation supplies raw colour/depth/motion, constants, shader/binding facts and native
execution packets. Use that working path for producer questions rather than requiring a new
debugger. Steam launch/attachment and capture modules can affect external debugger tests;
record the actual setup instead of claiming an attachment succeeded. F9 usage is in
[the loader guide](../loader/README.md).

## Ghidra MCP and signatures

### REA for Codex and Claude Code

[REA](https://github.com/morluto/rea/releases/tag/rea-agents-6.8.0) 6.8.0 is a repository-local development tool,
pinned with its transitive dependencies in `tools/rea/package-lock.json`. Install with
`npm ci --prefix tools/rea`, then run `powershell.exe -NoProfile -File tools/rea/run.ps1 --help`.
This release requires Node.js `^22.23.4 || ^24.22.1 || >=26.12.1`. The launcher uses
`node` from PATH by default. Set `REA_NODE_EXE` in the ignored environment file below
to select a compatible private runtime for REA.
It is not a game/runtime dependency.

Claude Code reads the `rea` registration in `.mcp.json`; Codex reads
`.codex/config.toml`. Both launch the same package through `tools/rea/run.ps1`.
The existing Ghidra MCP registration is preserved. Restart/reconnect each client
after installation; a running chat does not gain new MCP tools automatically.
Codex uses a 360-second tool timeout for cold Ghidra imports.

Codex's configuration is ignored here and holds checkout-specific launch paths.
On another checkout, add the following table to `.codex/config.toml`, substituting
the absolute checkout path:

```toml
[mcp_servers.rea]
command = "powershell.exe"
args = ["-NoProfile", "-File", "D:/Coding/ReScaleFrame/tools/rea/run.ps1", "mcp"]
cwd = "D:/Coding/ReScaleFrame"
startup_timeout_sec = 30
tool_timeout_sec = 1800
```

Claude Code requires its normal one-time project-server approval before connecting.
No user-wide client configuration is changed by this installation.

Machine-specific provider paths stay in ignored `.local/rea/environment.json`:

```json
{
  "REA_ANALYSIS_PROVIDER": "ghidra",
  "GHIDRA_INSTALL_DIR": "C:\\tools\\ghidra_12.1.4_PUBLIC",
  "JAVA_HOME": "C:\\tools\\jdk-21"
}
```

The launcher sets these values only in its own process. Without the file, it uses
the inherited environment. Check the provider with
`powershell.exe -NoProfile -File tools/rea/run.ps1 doctor --provider ghidra --json`.
REA's client doctor currently checks user-wide registration paths, so verify these
project registrations with `codex mcp get rea` and `claude mcp get rea` instead.

The separately installed workflow and references are under
`.agents/skills/reverse-engineer-anything`, with its MIT license. Claude Code uses
one ignored directory junction to that shared skill. To create it on another checkout:

```powershell
New-Item -ItemType Directory -Path .claude/skills -Force
New-Item -ItemType Junction -Path .claude/skills/reverse-engineer-anything `
    -Target (Resolve-Path .agents/skills/reverse-engineer-anything).Path
```

Windows Ghidra support is experimental and read-only. It uses an existing Ghidra
12.1.x/full JDK installation and private headless projects; it does not attach to
the existing GUI analysis database. Keep the original Ghidra bridge for that workflow.
Provider readiness and MCP connection checks do not establish real-game analysis.

Update checks on 25 October 2026: repository and user-wide REA packages report 6.8.0.
The two repository registrations and four existing user-wide registrations passed
production stdio initialization, exact 229-tool/six-prompt catalog checks and a
target-free `binary_session` request. The global doctor passed Codex, Claude Code,
Claude Desktop and OpenCode registration checks plus Ghidra/IDA provider readiness.
The private Node 26.12.1 archive matched its published SHA-256; the system Node stayed
at 26.7.0. Existing separately installed skill copies remain at version 37. Clients
must reconnect to replace their loaded 6.4.0 server; no game or analysis target was run.

Installation checks on 8 October 2026: `npm ci` installed the locked package,
the launcher reported 6.0.0, and both clients resolved their project registration.
Production stdio checks through each registered command passed initialization,
139-tool/six-prompt catalog identity, and a target-free `binary_session` request.
Ghidra provider doctor passed with the existing 12.1.4 distribution and full x64
JDK 25.0.4.1. These checks did not launch or analyze a game. Claude's client-level
connection remains pending its project-server approval; the stdio check used an
independent MCP client.

### IDA Pro through REA and direct MCP

The 11 October setup uses the [REA IDA provider guide](https://github.com/morluto/rea/blob/main/docs/ida-provider.md)
and its verified upstream `ida-pro-mcp` revision, pinned in `tools/rea/ida-requirements.txt`.
Install its Python environment without changing user-wide activation or client configuration:

```powershell
uv venv --python 3.14 .local/rea/ida-venv
uv pip install --python .local/rea/ida-venv/Scripts/python.exe -r tools/rea/ida-requirements.txt
```

Add `IDADIR` and `REA_IDA_MCP_CONFIG` to `.local/rea/environment.json`. `IDADIR`
names the existing IDA Pro directory; `REA_IDA_MCP_CONFIG` names an absolute path
to the local upstream registration below. Set `REA_ANALYSIS_PROVIDER` to `ida`
for the default native provider, or select `provider_id: "ida"` in `open_binary`.
Ghidra remains available through its existing paths and explicit provider selection.
REA expects the original binary path, rather than an existing `.i64` database.

```json
{
  "command": "powershell.exe",
  "args": ["-NoProfile", "-File", "D:/Coding/ReScaleFrame/tools/rea/run-ida.ps1"],
  "mode": "headless",
  "timeoutMs": 1800000
}
```

The direct `ida-pro-mcp` registration in `.mcp.json` uses the same launcher.
For Codex, add a matching `[mcp_servers.ida-pro-mcp]` table to its local config,
using the REA table's checkout path and timeouts but the IDA launcher's arguments.
Set `tool_timeout_sec = 1800` on both Codex registrations, matching the 30-minute
REA upstream deadline and the supervisor's cold-import budget.
Large shipping executables can take longer than REA's default 300-second request
timeout. Reconnect existing MCP clients after changing these settings: the live
REA provider caches its registration and a failed startup. An immediate repeat of
the same failed call does not start a fresh analysis.
The supervisor admits one worker and requires the returned database ID on analysis
calls. Close owned databases explicitly; REA closes its private database without saving.
IDA licensing and engine binaries remain supplied by the installed IDA Pro distribution.

The launcher uses the base Python interpreter with the repo-local environment's
packages. Windows' venv redirector spawns another process: upstream otherwise owns
the redirector PID and can acknowledge closure while its IDA child still appears
in discovery. The direct reproduction returned a different worker PID and a stale,
inactive discovery entry immediately after close. Using the base interpreter fixes
process ownership; the immediate post-close inventory is empty, without a delay.

11 October verification: IDA library 9.3 build 260421 loaded under Python 3.14.7;
direct MCP advertised 66 tools and an empty session inventory. REA 6.4.0 advertised
170 tools/six prompts through both client launch commands. Provider checks for IDA
and Ghidra passed. REA imported a private copy of `whoami.exe`, listed functions,
decompiled the function at `0x140001010`, and closed the database successfully.
The original SHA-256 stayed `23240ef9f8b0a9a324110b1c2331de31dc1b0e08f5359cb707e51a939af56cd3`.
One intermediate startup returned an unsupported health payload; one retry passed
the complete flow. No game, GUI database or user-wide activation setting was changed.
Restart/reconnect the clients; Claude Code still needs its project-server approval.

Wingman verification on 11 October: the default 300-second upstream deadline
expired while IDA was still analyzing the 159,688,704-byte executable. The failed
startup was cached, so an immediate retry returned the same error. A fresh REA
connection with the longer deadline completed cold analysis and decompiled
`0x145c442b0` in 1208.678 seconds. Both surrounding health observations reported
completed auto-analysis, Hex-Rays readiness and the same private input. Normal
`close_binary` completed in 314 ms; its worker and private workspace were absent
afterward, and the original executable's SHA-256 was unchanged.

The validation helper also requested `read_bytes`, which the IDA adapter does
not declare. That operation returned `capability_unavailable`; it does not
invalidate the successful decompilation or cleanup. Use declared IDA operations
or the direct IDA MCP byte-reading tool. Local evidence is
`.local/rea/wingman-ida-validation.json`. The earlier timed-out worker was stopped
after parent/port ownership checks. Automatic approval review blocked deletion
of its retained workspace; it remains recorded in
`.local/rea/wingman-ida-recovery.json`.

Use [bethington/ghidra-mcp](https://github.com/bethington/ghidra-mcp) for agent access to Ghidra. Its bridge command matches this repo's `.mcp.json`: `bridge-mcp-ghidra --transport stdio`, with `GHIDRA_MCP_URL=http://127.0.0.1:8089`. Follow that project's installation guide for the extension and Python bridge; neither is installed by ReScaleFrame. Verify the selected program and connection before analysis. Keep local paths in client-local configuration.

The suggested signature library is [threatrack/ghidra-fidb-repo](https://github.com/threatrack/ghidra-fidb-repo), a collection of Ghidra Function ID databases. Attach the relevant `.fidb` through **Tools → Function ID → Attach existing FidDB** and run the appropriate analysis. Select databases for the architecture/compiler/library being investigated, record their revision, and inspect ambiguous matches.

Function signatures identify compiled library functions. They do not supply engine structure layouts or verify AC7 hook addresses. Ghidra `.gdt` files provide types; this repo generates DirectX archives from local headers and can export compiler-derived types. Keep both kinds of generated/downloaded data untracked. [Ghidra's Function ID documentation](https://github.com/NationalSecurityAgency/ghidra/blob/master/Ghidra/Features/FunctionID/src/main/doc/fid.xml) explains creating and sharing databases.

The 3 October Project Wingman investigation built local x64 databases for UE4.27.2 Launcher
modules (185,694 signatures), Windows DirectX libraries (34,795) and Vulkan loader 1.4.357
(3,985). Editable `.fidb` containers and exported raw `.fidbf` files are distinct: Ghidra's
FunctionID `data` directory discovers the raw files. Do not rename a packed container to create
one. [Project Wingman research](research/project-wingman-renderer.md) records provenance,
population corrections, matching limits and the ignored reference-workspace locations.

## A Wine prefix with DXVK, for the tests that need it

The 3 October AC7 reference uses Launcher UE4.18.3 changelist 3832480. Fourteen verified
x64 DLL/PDB pairs produced 123,308 signatures in `RSF_UnrealEngine_4.18.3_Launcher_Win64.fidbf`,
installed alongside its editable `.fidb` in FunctionID's data directory. Reference projects and
manifests remain ignored under `references/ghidra-ac7-ue4183-fid`. The user completed GUI
analysis; targeted `GetViewTarget` matches confirm camera/controller offsets. Editor signatures
still require shipping-game byte/source checks. [Evidence](research/ac7-dlss-fg-20261003.md).

`eng/wine-test-prefix.sh` builds `.local/wine-test-prefix` from an installed Proton, copying its
DXVK `d3d11`, `dxgi` and `d3d10core` and vkd3d-proton's `d3d12` and `d3d12core` over the prefix's
own and marking them native. Nothing is downloaded and nothing is added to the repository: these
are the same builds the game runs with.

```bash
eng/wine-test-prefix.sh            # once, or after Proton updates
ctest --preset linux-cross-dxvk    # the suite, in that prefix
ctest --preset linux-cross-debug   # the suite, in the default one
```

It exists because the two runtimes disagree about things this project depends on, and the default
prefix is the one that lies. Wine's own D3D11 does not implement shared NT handles, so
`shared_surface` skips there and the presentation bridge looks impossible; under DXVK every stage
passes and the bridge is possible. A fixture that had only run in the default prefix would have
reported the wrong answer about the only environment that matters.

The recorded September run found `texture_dump` passing under WineD3D and failing under DXVK
with the subprocess killed. That dated observation has not been rerun for this documentation audit;
check the actual environment before describing it as a current failure.

## Unreal source

Recommend authorized [Unreal Engine GitHub access](https://www.unrealengine.com/en-US/ue-on-github) for Unreal research. The AC7 reference is stock `4.18.3-release`, recorded in [the hook map](research/ue418-hook-map.md). It explains engine behaviour but is not the game's exact source or a guarantee of matching offsets.

The recorded AC7 reference checkout at `references/UnrealEngine` was a full clone with newer
branches, checked out at `4.18.3-release` (`0a14a8d537a3`). AC7/UE4.18 reads must use that tag;
Project Wingman uses its separately pinned UE4.27.2 reference. Inspect current availability and
revision rather than assuming the reference checkout exists or is still on the recorded branch. The engine's structures are not stable across that gap: `FSimpleElementVertex` alone gained a
`FDFVector4` position, which moves every offset after it, so a signature taken from the default
branch matches nothing in the game and fails silently. If the shared checkout has moved, read
through `git show 4.18.3-release:<path>` rather than silently changing another task's checkout.

For shared renderer concepts, use [the Unreal 4 skill](../.agents/skills/unreal4-render-integration/SKILL.md).
For version-specific source/private layouts, use [the UE4.18 skill](../.agents/skills/ue418-render-integration/SKILL.md).
For cloud projection, mixed-resolution effects and depth-bound precision, use
[the TrueSky skill](../.agents/skills/truesky-render-integration/SKILL.md). These share one source
under `.agents/skills`; the [analysis skill](../.agents/skills/game-render-analysis/SKILL.md)
routes research and validation. TrueSky reference folders may be source snapshots rather than
Git repositories; record their actual provenance/file hashes instead of inventing revisions.

Keep licensed source and captures outside Git. Commit the method, evidence references, conclusions, uncertainty, and implementation use as required by [the agent instructions](../AGENTS.md).

## Headless Streamline device verification

From a Windows checkout with the SDK headers and fetched vendor payload, run
`./eng/verify-device.ps1 -Configuration Release -VS2026`. Omit `-VS2026` for
the VS 2022 preset. `-BuildDirectory` accepts a configured out-of-tree build.
`-VendorRoot` accepts a directory containing `streamline`, `fidelityfx` and
`xess`. The runner copies these into build scratch space, builds the real panel
and fixtures, and treats exit 77 as incomplete. The same checks can follow the
normal verification suite with `./eng/verify.ps1 -Device`.

The D3D11 presentation fixture now builds in `fixtures/fg/<Config>`. Its
existing hidden-window ordering mode evaluates DLSS on the shared D3D12
device, reads the result back, supplies DLSS-G resources, checks source-frame
ordering and retires tokens. A hidden window can report zero active generated
frames. The shared-SR callback fixture also reads real reconstructed output
through a quality change. The standalone backend switch fixture checks
selection and serving-frame times while vendors prepare, including the first
switch from FSR3 into an uninitialized D3D11 Streamline host. A separate fresh
process checks explicit DLSS allocation on a private D3D12 queue.

CTest registers the following argument-driven fixtures without vendor paths
on a normal build. Their entry points return 77, registered as a skip in
`tests/CMakeLists.txt`.

| Fixture | Inputs for a hardware run |
| --- | --- |
| d3d11_present_bridge | Streamline directory, PCI vendor ID, optional mode. The runner uses `0x10de --ordering-only`. |
| sr_bridge | FidelityFX and XeSS directories, optional DXGI adapter index. |
| sr_pipeline | Streamline, FidelityFX and XeSS directories, in that order. |
| fg_provider | Numeric provider, matching runtime directory and PCI vendor ID. |
| shared_fg_present_bridge | Provider, runtime directory, vendor ID and `11`, `12` or `12-hot`, with optional XeSS and Streamline directories. |
| fg_switching | FidelityFX directory, XeFG directory and vendor ID. |
| latency_host | Streamline directory, vendor ID and profile (`1` Reflex or `2` PCL). |
| native_vulkan_device, native_vulkan_dlss_device | Vulkan headers at build time and `RSF_VULKAN_SR_RUNTIME`. DLSS additionally requires `RSF_VULKAN_SL_RUNTIME` and the matching selected-device Streamline build. |
| native_xess_vulkan_device | Vulkan headers and `RSF_VULKAN_XESS_RUNTIME`. |
| sr_backend_switch_device | Vendor root and mode. `tests/anomaly_support.cmake` registers hardware variants only when `RSF_ANOMALY_SR_VENDOR_ROOT` identifies the requisite files. The runner passes `select` directly. |

Other device fixtures have individual prerequisites.

| Device fixtures | Cause of a skip |
| --- | --- |
| native_reinsert, depth_scale, auxiliary_sr, sampler_bias | WARP D3D11 device creation failed. |
| anomaly_sr_roundtrip, anomaly_sr_jitter | No usable D3D11 device. The round-trip fixture also tries WARP. |
| anomaly_sr_temporal, anomaly_motion_tess | No hardware D3D11 device. The optional temporal provider mode also needs a vendor root. |
| anomaly_motion, anomaly_motion_far, anomaly_motion_tess_chain | Missing local motion shader deployment, device or required compiler. The tessellation-chain mode also checks its hull/domain shader roots and device support. |

The explicit shared-SR callback fixture is excluded from the default build
and has no default CTest registration. The shader-patch synthetic device and
Streamline selected-device contract register without a skip return code.
