/* SPDX-License-Identifier: MIT */
#ifndef RSF_GAME_RENDERER_H
#define RSF_GAME_RENDERER_H
#include <stdint.h>
#include <rescaleframe/game_frame.h>
#ifdef __cplusplus
extern "C" {
#endif

/* Depth-only conversion at existing composed raster samples. No spatial reprojection.
   Matrices are row-major, multiplied by a source clip row vector. Producer clip includes
   its actual jitter; target clip is the enclosing camera's unjittered space, D3D Z [0,1].
   Transformed XY is not written or asserted. Different-FOV overlays remain a composed
   depth approximation and need independent native motion/quality validation. */
#define RSF_DEPTH_DOMAINS_VERSION 1u
#define RSF_DEPTH_DOMAIN_INCLUDE_MIN 1u
#define RSF_DEPTH_DOMAIN_INCLUDE_MAX 2u
typedef struct rsf_game_depth_domain {
    float classify_min;
    float classify_max;
    uint32_t endpoint_flags;
    uint32_t reserved;
    /* Actual source-allocation pixel viewport and sampled device-depth interval. */
    float viewport_xywh[4];
    float viewport_min_depth;
    float viewport_max_depth;
    float source_clip_to_target_clip[16];
} rsf_game_depth_domain;
typedef struct rsf_game_depth_domains {
    uint32_t struct_size;
    uint32_t version;
    uint32_t domain_count;
    uint32_t clear_enabled;
    /* Exact decoded UNORM clear, tested before domains; becomes target far clear. */
    float clear_value;
    uint32_t reserved[3];
    rsf_game_depth_domain domains[2];
} rsf_game_depth_domains;
/* Any nonzero byte requests mapping, including malformed descriptors. All-zero retains
   legacy exact-copy depth. ABI23 mapping supports only single-sample R16/R24 UNORM depth.
   Ordered disjoint intervals must cover [0,1], with optional clear-only endpoints/gap.
   Viewport unmapping permits at most one source-format quantization step at endpoints.
   CPU bounds validation guarantees finite arithmetic and positive W; Z/W is explicitly
   clipped to [0,1]. Unknown versions/partial coverage refuse, never fall back to raw.
   The Runtime defines this predicate; Rust callers use rsf_game_sys::depth_domains_requested. */
uint32_t rsf_game_depth_domains_requested(const rsf_game_depth_domains* value);

/* Copied engine rendering identity. Keys identify owners and must not be dereferenced by a host.
   native_frame is not an input/simulation frame ID and does not authorize frame generation. */
typedef struct rsf_game_render_pass {
    uint32_t struct_size;
    uint32_t role;
    uint64_t session_id;
    uint64_t family_key;
    uint64_t view_key;
    uint64_t pass_key;
    uint64_t native_frame;
    uint64_t scope_id;
    uint32_t resource_generation;
    uint32_t flags;
    int32_t render_rect[4];
    int32_t output_rect[4];
    /* Native graphics resources leased by the plugin until the matching end callback. */
    void* color_input;
    void* color_output;
    void* depth;
    void* motion;
    void* exposure;
    rsf_camera_frame camera;
    float previous_clip_to_clip[16];
    uint32_t camera_valid;
    uint64_t history_key;
    void* color_output_readable;
    /* Decoded game motion -> current-minus-previous UV, Y down. Sparse coverage may still need
       camera reconstruction even when written samples contain camera motion. */
    float motion_to_uv[2];
    uint32_t motion_camera_included;
    /* Raw engine-owned UI raster consumed by this native composition pass. Its alpha/effects
       conventions are game-specific; this alone does not promise a compositable FG UI layer. */
    void* ui_input;
    /* Bound during renderer construction inside the engine input frame, copied before renderer
       retirement. Zero means unassociated. Neither field establishes final Present ownership. */
    uint64_t source_frame_id;
    uint64_t submission_id;
    /* Engine game-viewport Draw ownership copied at renderer construction. Opaque and never
       dereferenced by the host; it does not identify the final Slate window or DXGI swapchain. */
    uint64_t viewport_key;
    uint64_t window_key;
    uint64_t rhi_viewport_key;
    /* Native DXGI swapchain leased through matching execution end. WINDOW scopes carry
       queued window ownership; matching actual Present still needs an execution-thread check. */
    void* swapchain;
    /* Actual family render-target surface leased through execution end, distinct from intermediate
       postprocess pools. FINAL_SCENE completion precedes Slate window composition. */
    void* scene_surface;
    /* Leased native texture supplied to a mapped ordinary Slate pixel-shader binding. */
    void* sampled_texture;
    uint32_t texture_slot;
    /* CPU-owned classification copied with the renderer. Unknown suspends interpolation. */
    uint32_t screen;
    /* TRANSLUCENT_MESH scopes surround the native material draw commands. Keys are copied
       engine identities, never dereferenced by the host. The opacity clip value is the material's
       own setting; blend mode follows the plugin convention (AC7: translucent=2, additive=3,
       modulate=4, alpha-composite=5). Native colour drawing remains unchanged. */
    uint64_t primitive_key;
    uint64_t vertex_factory_key;
    uint64_t material_key;
    uint64_t mesh_element_mask;
    uint32_t material_blend;
    float material_opacity_clip;
    /* Native mesh-element upper bound, in generated vertices before GS/tessellation expansion.
       Supplies storage for GPU-written indirect arguments without a CPU/GPU readback. */
    uint32_t geometry_capacity;
    /* Optional engine-owned frame context, leased only during this callback.
       Its interpretation is fixed by the adapter's host contract. Native-SDK
       adapters use it to share the engine's existing token, never minting a
       second identity for the same frame. It is not a retained resource lease. */
    void* native_frame_context;
    /* Adapter-selected material texture sampling bias. The runtime applies
       this value; engine-specific derivation and clamps belong to the adapter. */
    float material_texture_mip_bias;
    /* ABI 22: optional D3D11 ID3D11Texture2D temporal rejection mask, leased with
       the SR inputs and stable until synchronous process_upscale returns.
       Numeric float/UNORM/SNORM channels, without colour conversion. The runtime crops
       render_rect and computes saturate(dot(channels, temporal_mask_weights)). The
       result combines with existing reactive/bias hints by maximum; coverage stays
       independent. Null preserves the existing mask path. Weights must be finite
       and are adapter facts. A nonfinite weighted sample rejects history fully. */
    void* temporal_mask;
    float temporal_mask_weights[4];
    /* ABI23: copied current-source depth facts, leased with depth; render_rect and
       camera supply the active raster and target projection/jitter convention. */
    rsf_game_depth_domains depth_domains;
    /* ABI 26: optional D3D12 ID3D12Resource SR masks, leased with the SR inputs and in
       NON_PIXEL_SHADER_RESOURCE during process_upscale. 2D single-sample textures covering the
       render extent from the origin, as colour does; the first channel is read as a value,
       R8_UNORM, R16_UNORM, R16_FLOAT or R32_FLOAT. reactive_mask is [0, 0.9]: how far the
       current colour replaces history (FSR reactive, XeSS responsive pixel mask).
       transparency_mask is [0, 1]: translucent coverage (FSR transparency and composition).
       Null leaves the provider without that mask. D3D11 hosts ignore both; temporal_mask is
       the D3D11 hint. */
    void* reactive_mask;
    void* transparency_mask;
} rsf_game_render_pass;

#define RSF_GAME_RENDER_SR 1u
#define RSF_GAME_RENDER_UI_COMPOSITE 5u
#define RSF_GAME_RENDER_WINDOW 9u
#define RSF_GAME_RENDER_FINAL_SCENE 10u
#define RSF_GAME_RENDER_TEXTURE_BINDING 11u
#define RSF_GAME_RENDER_SUBMISSION 12u
/* Entire native RHI frame, including Slate and Present. No scene view is required. */
#define RSF_GAME_RENDER_FRAME 13u
/* One translucency pass of a primary scene view. color_input is scene colour, leased through end
   and resolved again there. Begin precedes every translucent draw of the pass, so scene colour at
   begin is the opaque-only image. With TRANSLUCENCY_LAYER the pass draws an offscreen layer
   instead, returned in color_output at end; it composites as scene * alpha + rgb. render_rect
   is the view rectangle in scene colour. Identity matches the view's later SR pass. */
#define RSF_GAME_RENDER_TRANSLUCENCY 14u
/* Volumetric cloud depth for motion, delivered inline on the graphics context when the clouds
   composite. depth is an R32_FLOAT device-depth texture in the scene's convention, zero where no
   cloud qualifies, borrowed for the callback. render_rect is the view rectangle it covers. The
   host reprojects pixels without object velocity at the nearer of this and scene depth. */
#define RSF_GAME_RENDER_CLOUD_DEPTH 15u
/* The material draws of a primary scene view rendered for reconstruction (the base pass).
   render_rect and output_rect give the reconstruction ratio. Material textures sampled inside
   this scope and TRANSLUCENCY scopes are resolved to output resolution afterwards. */
#define RSF_GAME_RENDER_MATERIALS 16u
/* Normalize depth/motion for generation without reconstructing scene colour. */
#define RSF_GAME_RENDER_FG_INPUTS 17u
/* Per-mesh geometry input production inside a primary TRANSLUCENCY pass. Includes copied
   material/primitive identity, camera, rectangles and native frame. All GPU work executes on
   the enclosing graphics stream; CPU mesh pointers are not borrowed into that stream. */
#define RSF_GAME_RENDER_TRANSLUCENT_MESH 18u
/* Queued before native post-processing. motion/depth are engine-owned leased targets; the
   completed translucent velocity/depth producer commits them before temporal/DoF consumers. */
#define RSF_GAME_RENDER_VELOCITY_FINALIZE 19u
/* Actual primary-window Present, paired on the execution thread. The copied
   session/source identity belongs to this output, independently of newer work. */
#define RSF_GAME_RENDER_PRESENT 20u
#define RSF_GAME_RENDER_RESET 1u
#define RSF_GAME_RENDER_PRIMARY 2u
/* Constructor followed the engine update-to-redraw boundary. This does not promise vendor
   marker submission or final Present ownership. */
#define RSF_GAME_RENDER_AFTER_SIMULATION 4u
/* TRANSLUCENCY scopes only: the pass renders an offscreen layer rather than into scene colour. */
#define RSF_GAME_RENDER_TRANSLUCENCY_LAYER 8u
/* This pass has usable SR inputs but cannot establish generation eligibility. */
#define RSF_GAME_RENDER_NO_FG 16u
/* D3D12 SR inputs whose active rows run bottom to top relative to final presentation.
   Camera matrices, jitter, motion_to_uv, and the reconstruction destination describe the
   presentation orientation. The adapter converts the result back for engine consumers. */
#define RSF_GAME_RENDER_COLOR_BOTTOM_UP 64u
#define RSF_GAME_RENDER_DEPTH_BOTTOM_UP 128u
#define RSF_GAME_RENDER_MOTION_BOTTOM_UP 256u
/* The adapter can supply a later colour lease after native AA. A spatial plan waits for it. */
#define RSF_GAME_RENDER_HAS_RESOLVED_SEAM 512u
/* Colour after engine AA, at the native final scale operation. The retained camera jitter
   describes scene sampling. No jitter offset applies to this resolved image. */
#define RSF_GAME_RENDER_RESOLVED_COLOUR 1024u
/* The render or output configuration is changing; do not evaluate or accept a reconstructed frame.
   A graphics-owner process_upscale callback may prepare its backend and publish render_config,
   while returning nonzero to retain native evaluation. Optional valid inputs are diagnostic only.
   Jitter lives in camera.jitter_pixels. */
#define RSF_GAME_RENDER_RECONFIGURE 0x80000000u
typedef struct rsf_game_render_config {
    uint32_t struct_size;
    uint32_t enabled;
    uint32_t output_width;
    uint32_t output_height;
    uint32_t render_width;
    uint32_t render_height;
    /* Game ABI 25. The SR backend the plan serves (RSF_SR_*, 0 for none) and its vendor's
       sampling rule at this ratio (rsf_game_sys::sampling::vendor_sampling): the Halton(2,3)
       jitter phases (1 means the scaler takes resolved colour) and the texture LOD bias the engine's samplers add. The
       integration applies both; it does not choose them. One phase is FSR1 (RSF_SR_SPATIAL),
       which has no history. Engines with native temporal AA keep their sampling and resolve
       at render scale before spatial upscaling, and a change in either direction restarts temporal history
       (rsf_game_render_config::jitters, rsf_game_sys::sampling::backend_jitters). */
    uint32_t sr_backend;
    uint32_t jitter_phases;
    float lod_bias;
} rsf_game_render_config;
/* Read on the engine producer thread. The host publishes a consistent settings snapshot. */
typedef int (*rsf_game_render_config_fn)(void* user, rsf_game_render_config* config);

typedef void (*rsf_game_log_fn)(void* user, const char* message);
/* Called on the graphics execution stream, before/after the engine pass's commands. The pass
   is borrowed only for the callback. The host restores its graphics state before returning. */
typedef void (*rsf_game_render_pass_fn)(void* user, void* native_command_list,
                                       const rsf_game_render_pass* pass, uint32_t begin);
#define RSF_GAME_CPU_FRAME_BEGIN 0u
#define RSF_GAME_CPU_INPUT_SAMPLE 1u
#define RSF_GAME_CPU_SIMULATION_BEGIN 2u
#define RSF_GAME_CPU_SIMULATION_END 3u
/* The producer thread has finished its work for the source, including recording and queueing its
   rendering. It says nothing about submission or Present: a render thread that runs behind the
   producer submits and presents the source later, and the Runtime observes both itself. The
   Runtime retires an ended source as abandoned only when the engine flags RENDER_SKIPPED or the
   render path has reported a newer source. */
#define RSF_GAME_CPU_FRAME_END 4u
#define RSF_GAME_CPU_INPUT_EVENT 5u
/* After native BeginFrame was queued, before the engine's time update and input handling. */
#define RSF_GAME_CPU_PACING 6u
/* CPU event version 1: engine facts, with pacing owned by the Runtime at INPUT_SAMPLE. */
#define RSF_GAME_CPU_EVENT_VERSION 1u
#define RSF_GAME_CPU_INPUT_KEYED 1u
/* Runtime-generated substitute for a missing input boundary, never a measured input poll. */
#define RSF_GAME_CPU_INPUT_SUBSTITUTE 2u
/* INPUT_EVENT with a delivered/dequeued message ID; source 0 means no engine frame owns it yet. */
#define RSF_GAME_CPU_WINDOW_MESSAGE 4u
/* FRAME_END: the engine did not render/present this source (for example an inactive update). Also
   taken for a source that the next FRAME_BEGIN has closed already: it gives its token back. */
#define RSF_GAME_CPU_RENDER_SKIPPED 8u
/* Received kind without an engine source yet; the core may associate it within its bounded window. */
#define RSF_GAME_CPU_INPUT_UNFRAMED 16u
/* Core-derived lifecycle boundary, distinct from a missing input poll. */
#define RSF_GAME_CPU_DERIVED_BOUNDARY 32u
#define RSF_GAME_INPUT_KEYBOARD 1u
#define RSF_GAME_INPUT_MOUSE 2u
#define RSF_GAME_INPUT_CONTROLLER 4u
typedef struct rsf_game_cpu_event {
    uint32_t struct_size;
    uint32_t stage;
    uint64_t session_id;
    uint64_t source_frame_id;
    uint64_t timestamp_qpc;
    uint64_t qpc_frequency;
    /* At FRAME_END, number of primary renderers submitted with this source identity.
       This is an ownership fact, not a request to add a CPU or GPU wait. */
    uint32_t render_expected;
    /* INPUT_EVENT only. Zero kind with a registered Windows message is a latency-tool ping
       candidate. The runtime validates its SDK message ID. Never contains key/button values. */
    uint32_t input_kind;
    uint32_t message_id;
    /* Game ABI 21, append-only. Zero version retains the legacy pre-input PACING fact.
       Version 1 INPUT_KEYED frames pace at the actual INPUT_SAMPLE callback, once per source. */
    uint32_t event_version;
    uint32_t flags;
} rsf_game_cpu_event;
/* Runs at the actual native CPU boundary. Borrowed only during the call; no graphics-context
   work may be performed here. FRAME_END closes CPU ownership, not GPU or Present ownership. */
typedef void (*rsf_game_cpu_event_fn)(void* user, const rsf_game_cpu_event* event);
/* CPU event version 2, append-only and delivered through the same cpu_event callback:
   prospective source lifetimes. These stages exist only in rsf_game_cpu_source_event, whose
   header.struct_size covers the extension and whose header.event_version is 2. Version 2 is
   not valid for stages 0..6, and these stages are not valid with versions 0 or 1. A runtime
   that predates them refuses the packet; it never reads past header.struct_size.

   A reservation records an actual native input poll whose consuming engine update is not yet
   known. header.source_frame_id names the future source P, from the same identity namespace as
   FRAME_BEGIN; P must be newer than every source begun so far and is never reused, including
   after an abort. A reservation is not FRAME_BEGIN, INPUT_SAMPLE, SIMULATION_BEGIN or any
   Present marker. The runtime retains these facts and may use the synchronous RESERVE
   boundary for its pacing policy; the integration does not request a pacing technology. */
/* RESERVE runs synchronously before the native poll; its timestamp is when the reservation
   opened, before anything the runtime does inside this callback. The poll starts only after the
   callback returns. SAMPLED follows the poll's return and carries poll_begin_qpc, the moment the
   unchanged native poll was entered after RESERVE returned: the actual input sample time. Neither
   is the source's simulation begin, which happens in its own engine update. */
#define RSF_GAME_CPU_SOURCE_RESERVE 7u
#define RSF_GAME_CPU_SOURCE_SAMPLED 8u /* after that poll returned; input_kind lists delivered kinds */
/* The proven native branch at which the open source P, begun with the reserved identity,
   starts consuming the sampled state. Binding asserts ownership of that poll, not that every
   consumer of it has already run or has been observed. */
#define RSF_GAME_CPU_SOURCE_BIND 9u
#define RSF_GAME_CPU_SOURCE_ABORT 10u /* explicit withdrawal before or after binding */
#define RSF_GAME_CPU_EVENT_VERSION_SOURCE 2u
/* SOURCE_RESERVE: the poll may run while the predecessor still renders and presents. */
#define RSF_GAME_CPU_SOURCE_OVERLAPS_PREDECESSOR 64u
/* SOURCE_SAMPLED: the poll completed the engine's control state without an overlapping poll. */
#define RSF_GAME_CPU_SOURCE_PRODUCED 128u
#define RSF_GAME_CPU_ABORT_UNSPECIFIED 0u
#define RSF_GAME_CPU_ABORT_INTERVENING_POLL 1u
#define RSF_GAME_CPU_ABORT_NOT_PRODUCED 2u
#define RSF_GAME_CPU_ABORT_NOT_CONSUMED 3u
#define RSF_GAME_CPU_ABORT_STATE_CHANGED 4u
#define RSF_GAME_CPU_ABORT_QUIESCE 5u
#define RSF_GAME_CPU_ABORT_SUPERSEDED 6u
#define RSF_GAME_CPU_ABORT_OVERLAP 7u
typedef struct rsf_game_cpu_source_event {
    rsf_game_cpu_event header;
    /* RESERVE: the source whose actual Present this poll may overlap, or 0 when none is known.
       It is a dependency fact for the runtime, not a request to wait. */
    uint64_t predecessor_source_id;
    /* RESERVE/SAMPLED: the adapter's monotonic native poll generation; opaque to the runtime. */
    uint64_t native_generation;
    uint32_t reason; /* ABORT: RSF_GAME_CPU_ABORT_* */
    uint32_t reserved;
    /* Appended. SAMPLED only: QPC immediately before the unchanged native poll call, taken after
       the RESERVE callback returned. Zero elsewhere. Packets ending before this field are valid
       and report the sample time as unknown. A packet containing only part of this field is refused. */
    uint64_t poll_begin_qpc;
} rsf_game_cpu_source_event;
/* Size of the first version of rsf_game_cpu_source_event, before poll_begin_qpc. */
#define RSF_GAME_CPU_SOURCE_EVENT_SIZE_1 (sizeof(rsf_game_cpu_event) + 24u)

/* Actual receipt only, never sampled frame input. Uses the existing INPUT_EVENT
   callback with source_frame_id=0 and INPUT_UNFRAMED. Receipt IDs are nonzero
   monotonically allocated within one session; duplicate reports keep their ID.
   window_key is the actual message HWND, or zero when no target was observed. */
#define RSF_GAME_CPU_EVENT_VERSION_RECEIPT 3u
typedef struct rsf_game_cpu_receipt_event {
    rsf_game_cpu_event header;
    uint64_t receipt_id;
    uint64_t window_key;
} rsf_game_cpu_receipt_event;

/* Synchronous replacement of an engine upscale. Zero accepts the replacement only after the
   host has recorded a complete output. Any other result leaves native evaluation enabled.
   D3D12 inputs are NON_PIXEL_SHADER_RESOURCE and output is COPY_DEST during this callback. The
   plugin restores their engine states; the enclosing engine wrapper restores pipeline state.
   D3D11 supplies its immediate context and leased textures; the host restores all bindings.
   Even a refused evaluation may record GPU work and therefore needs submission retirement. */
typedef int32_t (*rsf_game_process_upscale_fn)(void* user, void* native_command_list,
                                              const rsf_game_render_pass* pass);
/* The actual ExecuteCommandLists call, before (begin=1) and after (begin=0). Lists are borrowed
   during this callback and cannot be retained as recording identities after engine recycling.
   submission_id pairs these two callbacks, including nested submissions. */
typedef void (*rsf_game_submit_fn)(void* user, void* native_queue, uint64_t submission_id,
                                 uint32_t count, void* const* native_lists, uint32_t begin);
/* Actual Present before/after, preserving the native swapchain and overlay call chain. The
   callback observes bookkeeping boundaries; it cannot replace the engine's Present result. */
typedef void (*rsf_game_present_fn)(void* user, void* native_swapchain, uint32_t sync_interval,
                                  uint32_t flags, uint32_t begin);
/* Native engine latency boundaries. Markers 0..6 follow game_frame.h; SLEEP precedes input.
   MODE reports an attempted native pacing-policy write, which an active host may replace.
   A zero callback result means the host owns this operation, including reporting its errors;
   the plugin must not perform a second native sleep or duplicate the marker/mode write. */
#define RSF_GAME_LATENCY_SLEEP 0x100u
#define RSF_GAME_LATENCY_MODE 0x101u
typedef struct rsf_game_latency_event {
    uint32_t struct_size;
    uint32_t marker;
    uint64_t session_id;
    uint64_t source_frame_id;
    uint64_t timestamp_qpc;
    uint64_t qpc_frequency;
} rsf_game_latency_event;
typedef int32_t (*rsf_game_process_latency_fn)(void* user, const rsf_game_latency_event* event);

/* Current renderer admission, reported even when no usable pass can be published. */
#define RSF_GAME_RENDER_FEEDBACK_ACCEPTED 0u
#define RSF_GAME_RENDER_FEEDBACK_INPUT_UNSUPPORTED 1u
#define RSF_GAME_RENDER_FEEDBACK_SUBRECT_UNSUPPORTED 2u
#define RSF_GAME_RENDER_FEEDBACK_CAMERA_UNAVAILABLE 3u
#define RSF_GAME_RENDER_FEEDBACK_OUTPUT_UNSUPPORTED 4u
#define RSF_GAME_RENDER_FEEDBACK_CAMERA_JITTER_INVALID 5u
#define RSF_GAME_RENDER_FEEDBACK_PRESENT_UNAVAILABLE 6u
#define RSF_GAME_RENDER_FEEDBACK_HOST_REFUSED 7u
typedef struct rsf_game_render_feedback {
    uint32_t struct_size, reason;
    uint64_t session_id, native_frame;
} rsf_game_render_feedback;
typedef void (*rsf_game_render_feedback_fn)(void* user, const rsf_game_render_feedback* feedback);

typedef struct rsf_game_host_services {
    uint32_t struct_size;
    uint32_t abi_version;
    uint64_t session_id;
    rsf_game_log_fn log;
    rsf_game_render_pass_fn render_pass;
    void* user;
    rsf_game_render_config_fn render_config;
    rsf_game_cpu_event_fn cpu_event;
    /* Optional current-scope observer for diagnostics. At end it receives the restored parent
       (or a zero scope). render_pass still receives the pass that actually completed. */
    rsf_game_render_pass_fn scope_state;
    rsf_game_process_upscale_fn process_upscale;
    rsf_game_submit_fn submit;
    rsf_game_present_fn present;
    rsf_game_process_latency_fn process_latency;
    rsf_game_render_feedback_fn render_feedback;
} rsf_game_host_services;
typedef struct rsf_game_prepare_args {
    uint32_t struct_size;
    uint32_t abi_version;
    const rsf_game_host_services* host;
} rsf_game_prepare_args;
typedef struct rsf_game_start_args {
    uint32_t struct_size;
    uint32_t abi_version;
} rsf_game_start_args;
typedef struct rsf_game_control_args {
    uint32_t struct_size;
    uint32_t abi_version;
} rsf_game_control_args;
typedef struct rsf_game_renderer_status {
    uint32_t struct_size;
    uint32_t abi_version;
    uint32_t prepared;
    uint32_t active;
    uint32_t rendering_ready;
    const char* reason;
} rsf_game_renderer_status;
#ifdef __cplusplus
}
#endif
#endif
