// SPDX-License-Identifier: MIT
#pragma once
#include <rescaleframe/runtime.h>
#include <rescaleframe/sharpening_settings.h>
#include <rescaleframe/sr_session.h>
#include <rescaleframe/dlss.h>
#include <rescaleframe/game_renderer.h>
#include <rescaleframe/ray_reconstruction_d3d12.h>

typedef struct rsf_sr12 rsf_sr12;
typedef struct rsf_sr12_setup {
    uint32_t struct_size, abi_version;
    void* device;
    uint32_t backend, quality, output_width, output_height;
    uint32_t inverted_depth;
    const char* fsr2_directory_utf8;
    const char* fsr3_directory_utf8;
    const char* fsr4_directory_utf8;
    const char* xess_directory_utf8;
    rsf_dlss_setup dlss;
    rsf_backend_log_fn log;
    void* user;
    /* Backend zero normalizes inputs only. These extents may differ from output (FSR1). */
    uint32_t render_width, render_height;
    void* streamline_host;
    /* Zero preserves the existing HDR contract; OpenGL SDR scenes set this to one. */
    uint32_t input_sdr;
    /* ABI 2 only: use the engine's active input extents instead of optimal-size rounding.
       Vendor contexts still use the selected quality and output extent. Dynamic input sizes
       must be supported by that provider. ABI 1 retains its original planning behavior. */
    uint32_t engine_input_extents;
    /* ABI 2: consume the first component of a 1x1 floating-point pass.exposure,
       NON_PIXEL_SHADER_RESOURCE, normalized to R32_FLOAT for every backend.
       Fixed for the lifetime of this context. */
    uint32_t external_exposure;
    /* ABI 2: borrowed rsf_dlss_native12_registration, retained by its per-feature context.
       Keeps the game's native NGX handles alive while SR backends/presets/resolution change. */
    void* dlss_registration;
    /* ABI 2, appended: an older ABI 2 caller may end its structure before this field. Nonzero:
       pass.color_output is in UNORDERED_ACCESS and the provider writes it itself, in the
       texture's own format, instead of a private RGBA16F texture that is copied there. Saves
       the copy and the texture. The engine's texture is then undefined after an evaluation
       that failed. Refused for backends zero and spatial, which have no provider. */
    uint32_t output_unordered;
    /* Appended with output_unordered. The model of DLSS ray reconstruction (4 to 6 are D, E and
       F); zero lets the SDK choose. */
    uint32_t dlss_rr_preset;
} rsf_sr12_setup;

/* How many recorded evaluations of one context may be unfinished on the GPU at once. */
#define RSF_SR12_COMMAND_SLOTS 8u

#define RSF_SR12_PLAN_ABI_VERSION 1u
typedef struct rsf_sr12_plan_result {
    uint32_t struct_size, abi_version;
    uint32_t backend, render_width, render_height;
    rsf_backend_result requested_result;
} rsf_sr12_plan_result;

#ifdef __cplusplus
extern "C" {
#endif
RSF_RUNTIME_API rsf_backend_result rsf_sr12_create(const rsf_sr12_setup*, rsf_sr12**);
/* Validates an explicit request, or defers Auto's provider-specific admission until the
   device is known. */
RSF_RUNTIME_API uint32_t rsf_sr12_quality_supported(uint32_t backend, uint32_t quality);
/* Chooses Auto for setup.device, then plans the selected provider. On provider refusal
   tries backend zero and reports the original refusal in requested_result. A successful
   result owns a usable context and returns its effective backend and input dimensions. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_create_planned(const rsf_sr12_setup*,
    rsf_sr12_plan_result*, rsf_sr12**);
RSF_RUNTIME_API rsf_backend_result rsf_sr12_plan(const rsf_sr12*, uint32_t* width, uint32_t* height);
// Input states NON_PIXEL_SHADER_RESOURCE, game output COPY_DEST (UNORDERED_ACCESS with
// output_unordered). The private staging output reaches the engine only on accepted evaluation.
// Caller drains the slot before reusing its descriptors, and all submitted work before
// resize/destroy. Command slot is below RSF_SR12_COMMAND_SLOTS.
RSF_RUNTIME_API rsf_backend_result rsf_sr12_evaluate(rsf_sr12*, void* command_list,
    const rsf_game_render_pass*, uint32_t command_slot);
/* The engine drives the leased textures with enhanced barriers: the Runtime records no legacy
   barrier on them. Frame captures then leave out the engine's own textures, and the motion
   check its raw motion. */
#define RSF_SR12_INPUT_ENHANCED_LAYOUTS 0x1u
/* The provider reads pass.motion itself, scaled by motion_to_uv, in place of the Runtime's copy
   in render pixels: half floats are then rounded once, by the engine, and the picture is the one
   of an integration of the vendor's own. It has to be whole (motion_camera_included) and upright;
   a value that is not finite reaches the provider. Frame generation still gets the copy. */
#define RSF_SR12_INPUT_MOTION_AS_IS 0x2u
/* Frame generation gets nothing from this evaluation: the engine hands it depth and motion itself
   (rsf_fg12_capture), under the number the frame has at its Present. For an engine that records
   its upscaling before that number is known. */
#define RSF_SR12_INPUT_NO_GENERATION 0x4u
/* What a ray-tracing engine knows of the surfaces it drew, for DLSS ray reconstruction:
   ID3D12Resources covering the render extent from the origin, in NON_PIXEL_SHADER_RESOURCE.
   Albedo is linear; normals are in world space. */
typedef struct rsf_sr12_rr_guides {
    uint32_t struct_size;
    void* diffuse_albedo;
    /* The specular albedo integrated over the view and the roughness, not F0. */
    void* specular_albedo;
    void* normals;
    /* Linear roughness. Null: it is the fourth channel of the normals. */
    void* roughness;
    /* Optional: the length of the specular ray in world units. It is read with
       world_to_view and view_to_clip of the pass's camera, which then have to be real. */
    void* specular_hit_distance;
    /* Optional, in place of the hit distance: the motion of what is seen in the reflection, in
       the unit of the motion the provider reads: previous minus current in pixels of the render
       extent, or as pass.motion with RSF_SR12_INPUT_MOTION_AS_IS. */
    void* specular_motion;
} rsf_sr12_rr_guides;
/* What one evaluation can be given beyond the pass. Zeroed fields are absent. */
typedef struct rsf_sr12_inputs {
    uint32_t struct_size;
    uint32_t flags;
    /* What the engine already multiplied the colour with. Zero, negative or not finite: 1. */
    float pre_exposure;
    /* DLSS only: an ID3D12Resource with one channel in [0, 1] over the render extent, in
       NON_PIXEL_SHADER_RESOURCE: how far the current colour is preferred to the history.
       Other providers have reactive_mask of the pass. */
    void* bias_current_color;
    /* Null where the engine has none this frame. With them a DLSS context reconstructs the
       frame by ray reconstruction where the registration has it, and by super resolution
       otherwise; each change between the two resets the history. */
    const rsf_sr12_rr_guides* rr_guides;
    /* The engine's unit of length in metres, for FSR. Zero, negative or not finite: 1. */
    float view_space_to_meters;
    /* Appended: an older caller may end its structure before this field. Set both, or neither.
       The Runtime then decides by the frame's rsf_rr12_begin_frame whether this evaluation is ray
       reconstruction, and rr_guides has to be null. A frame that was not begun is refused. */
    rsf_rr12* ray_reconstruction;
    const rsf_rr12_frame* rr_frame;
} rsf_sr12_inputs;
/* rsf_sr12_evaluate with more inputs; null inputs are the same call. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_evaluate_inputs(rsf_sr12*, void* command_list,
    const rsf_game_render_pass*, uint32_t command_slot, const rsf_sr12_inputs*);
/* A DLSS registration for rsf_sr12_setup.dlss_registration that outlives single contexts.
   engine_module is the interposer the engine itself initialised with DLSS among its features;
   every pass then carries the engine's frame token in native_frame_context. Null: the Runtime
   loads and owns Streamline. Release it after the last context is destroyed. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_dlss_register(void* device, const rsf_dlss_setup*,
    void* engine_module, void** registration);
/* The same through NGX itself, without Streamline: plugin_directory_utf8 of the setup names the
   folders of the models, and interposer_path_utf8 is not read. The features are made for the
   extents of the first frame, whatever NVIDIA plans for the mode, which ray reconstruction needs
   where an engine rounds its extent; a context is for one extent. No frame token is needed. NGX is
   started once for the process, on one device, and stays. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_dlss_register_ngx(void* device, const rsf_dlss_setup*,
    void** registration);
RSF_RUNTIME_API void rsf_sr12_dlss_release(void* registration);
/* Whether ray reconstruction can run: its plugin is loaded and the card and driver take it. */
RSF_RUNTIME_API uint32_t rsf_sr12_dlss_rr_supported(const void* registration);
/* Whether the last accepted evaluation was ray reconstruction. */
RSF_RUNTIME_API uint32_t rsf_sr12_ray_reconstructed(const rsf_sr12*);
/* Thread safe; snapshots apply without recreating the vendor context. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_set_sharpening(rsf_sr12*, const rsf_sharpening_options*);
RSF_RUNTIME_API void rsf_sr12_destroy(rsf_sr12*);
RSF_RUNTIME_API rsf_backend_result rsf_sr12_present(rsf_sr12*, void* swapchain,
    uint32_t sync_interval, uint32_t flags, uint32_t begin);
/* Optional bounded original-pixel evidence. Configure before evaluation; the ordinary slot
   completion protocol also retires these readbacks. No work is recorded when unconfigured. */
/* Empty directory and zero frames stop new captures while submitted readbacks retire. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_capture(rsf_sr12*, const char* directory_utf8,
    uint64_t first_frame, uint32_t frames);
/* Caller has observed this slot's submitted fence completion, including failed evaluations. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_capture_flush(rsf_sr12*, uint32_t command_slot);
/* Borrow the accepted SR slot's copied camera/frame identity for a later scene-output copy on
   the same still-unsubmitted command-list recording. The ordinary slot fence retires it. */
RSF_RUNTIME_API rsf_backend_result rsf_sr12_capture_scene(rsf_sr12*, void* command_list,
    const rsf_game_render_pass*, uint32_t command_slot);
#ifdef __cplusplus
}
#endif
