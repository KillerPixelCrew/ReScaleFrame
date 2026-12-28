/* SPDX-License-Identifier: MIT */
#pragma once
#include <rescaleframe/backend.h>
#include <rescaleframe/game_frame.h>
#include <rescaleframe/ray_reconstruction.h>
#include <rescaleframe/runtime.h>
#include <wchar.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Ray reconstruction on Direct3D 12: the noise of traced rays is taken out by the graphics card
   vendor's network in place of the game's own denoiser.

   It is a choice of its own beside the upscaler. A joint provider denoises and upscales in one and
   takes the upscaler's place. A separate one denoises at render size, and any upscaler follows.

   An engine calls, for every frame of its main view:

     1. rsf_rr12_begin_frame, before it traces. The decision says which signals have to stay as
        they were traced. For those the engine leaves its own denoiser and every filter in front
        of it out, for this whole frame. Without raw signals its denoiser runs as always.
     2. rsf_rr12_denoise, where its denoiser would have run, if the decision asks for it.
     3. rsf_sr12_evaluate_inputs with ray_reconstruction and rr_frame set. A joint provider works
        there, in the place of super resolution.

   The engine reports what it has. Which provider runs, and why none does, is decided here. */
#define RSF_RR12_ABI_VERSION 1u

/* The choice, the reasons, the inputs, the settings and the decision are those of every graphics
   interface: ray_reconstruction.h. */
typedef rsf_rr_options rsf_rr12_options;
typedef rsf_rr_request rsf_rr12_request;
typedef rsf_rr_decision rsf_rr12_decision;
typedef rsf_rr_provider rsf_rr12_provider;

typedef struct rsf_rr12 rsf_rr12;
typedef struct rsf_rr12_setup {
    uint32_t struct_size, abi_version;
    void* device; /* ID3D12Device */
    /* The largest render extent this context is used with. */
    uint32_t max_render_width, max_render_height;
    /* A registration of rsf_sr12_dlss_register or rsf_sr12_dlss_register_ngx, which outlives this
       context. Null: DLSS is not there. */
    void* dlss_registration;
    /* Holds amd_fidelityfx_loader_dx12.dll and amd_fidelityfx_denoiser_dx12.dll. May be null. */
    const char* fidelityfx_directory_utf8;
    /* Where the settings are read from at creation and saved to at every change. Both null: they
       live as long as the context. */
    const wchar_t* configuration_path;
    const wchar_t* configuration_section;
    /* Used where nothing is saved. Null: automatic, with every provider's defaults. */
    const rsf_rr12_options* defaults;
    /* Nonzero: the scene is tone mapped before it is upscaled. */
    uint32_t input_sdr;
    /* Nonzero: AMD's library checks every call and says what it does not like in the log. */
    uint32_t validate;
    rsf_backend_log_fn log;
    void* user;
} rsf_rr12_setup;

/* Makes the context and asks every vendor's library whether it can run on this device. The engine
   may have one for each view that it upscales by its own. */
RSF_RUNTIME_API rsf_backend_result rsf_rr12_create(const rsf_rr12_setup*, rsf_rr12**);
/* After everything recorded with it has run. */
RSF_RUNTIME_API void rsf_rr12_destroy(rsf_rr12*);

/* Decides for one whole frame; asking again for the same frame gives the same answer. Changed
   settings count from the next frame on. The first frame of a separate provider makes its context
   and pipelines here, which takes as long as the vendor's library takes. */
RSF_RUNTIME_API rsf_backend_result rsf_rr12_begin_frame(rsf_rr12*, const rsf_rr12_request*,
    rsf_rr12_decision*);

/* The radiance is already multiplied with the surface's albedo. Without the flag it is not, and
   neither is what comes back. */
#define RSF_RR12_DIFFUSE_HAS_ALBEDO 0x1u
#define RSF_RR12_SPECULAR_HAS_ALBEDO 0x2u
/* The length of the ray is the fourth channel of the radiance. */
#define RSF_RR12_DIFFUSE_DISTANCE_IN_ALPHA 0x4u
#define RSF_RR12_SPECULAR_DISTANCE_IN_ALPHA 0x8u
/* The history cannot be used: a cut, a teleport. */
#define RSF_RR12_RESET 0x10u

/* What one frame hands in. ID3D12Resources of the context's device, two-dimensional and covering
   the render extent from the origin, in NON_PIXEL_SHADER_RESOURCE; no barrier is recorded on them.
   Only what the decision names has to be set. */
typedef struct rsf_rr12_frame {
    uint32_t struct_size;
    uint32_t flags;
    uint64_t frame;
    /* As in rsf_game_render_pass: matrices without jitter, perspective projections only. */
    const rsf_camera_frame* camera;
    void* depth; /* Device depth. */
    /* As in rsf_game_render_pass: motion_to_uv makes it current minus previous in UV, Y down.
       motion_camera_included zero: a pixel without a motion of its own is zero in it and gets the
       camera's. A third channel, if there is one and RSF_RR_INPUT_MOTION_DEPTH is offered:
       previous minus current depth along the view's axis, in the engine's unit and with the sign of
       view space. */
    void* motion;
    float motion_to_uv[2];
    uint32_t motion_camera_included;
    /* World space, unit length. */
    void* normals;
    /* Linear, that is perceptual: its square is the alpha of GGX. Null: fourth channel of normals. */
    void* roughness;
    /* Linear; base colour without its metallic part. NVIDIA advises one half for the sky. */
    void* diffuse_albedo;
    /* Linear; integrated over the view and the roughness, not F0. */
    void* specular_albedo;
    /* Linear radiance, one ray a pixel or more. */
    void* diffuse;
    void* specular;
    /* From the surface to what the ray hit, in the engine's unit. 65504 metres or more, infinite,
       negative or not a number: it hit nothing. */
    void* diffuse_distance;
    void* specular_distance;
    /* Motion of what is seen in the reflection, in the unit of the motion the upscaler reads: see
       rsf_sr12_rr_guides. The way to right reflections in a pane whose depth is that of what lies
       behind it; without it NVIDIA wants depth, normal and distance of one and the same surface. */
    void* specular_motion;
    /* One channel, above one half on glass and water, which AMD's provider then does not mix with
       what lies beside them. Specular radiance, its albedo and distance, normal and roughness are
       those of the pane there; diffuse radiance is what shines through, with an albedo that
       carries how much of it. */
    void* transparency;
    /* rsf_rr12_denoise writes these over the render extent; in UNORDERED_ACCESS, in a format with
       typed stores, and not the inputs. The fourth channel is one. */
    void* diffuse_output;
    void* specular_output;
    /* What the engine already multiplied the radiance with. Zero, negative or not finite: 1. */
    float pre_exposure;
    /* The engine's unit of length in metres. Zero, negative or not finite: 1. */
    float view_space_to_meters;
} rsf_rr12_frame;

/* Records a separate provider into the engine's list. Descriptor heaps, root signature and pipeline
   are other ones afterwards. command_slot is that of the frame's rsf_sr12 evaluation: the caller has
   seen everything recorded with the slot before finish. Anything but RSF_BACKEND_OK has written
   nothing: the frame has no clean signals, and the next one is the engine's own denoiser's. */
RSF_RUNTIME_API rsf_backend_result rsf_rr12_denoise(rsf_rr12*, void* command_list,
    const rsf_rr12_frame*, uint32_t command_slot);

RSF_RUNTIME_API rsf_backend_result rsf_rr12_get_options(const rsf_rr12*, rsf_rr12_options*);
/* Counts from the next frame on, and is saved. A provider that failed is tried again. */
RSF_RUNTIME_API rsf_backend_result rsf_rr12_set_options(rsf_rr12*, const rsf_rr12_options*);

/* One provider on this device, whatever is chosen. */
RSF_RUNTIME_API rsf_backend_result rsf_rr12_get_provider(const rsf_rr12*, rsf_rr_choice provider,
    rsf_rr12_provider*);
#ifdef __cplusplus
}
#endif
