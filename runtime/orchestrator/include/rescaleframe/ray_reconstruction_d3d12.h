/* SPDX-License-Identifier: MIT */
#pragma once
#include <rescaleframe/backend.h>
#include <rescaleframe/game_frame.h>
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

/* New providers get the next number: a separate one for every card has its place there. */
typedef uint32_t rsf_rr_choice;
#define RSF_RR_OFF 0u
#define RSF_RR_AUTO 1u
#define RSF_RR_DLSS 2u /* DLSS Ray Reconstruction, joint. NVIDIA RTX. */
#define RSF_RR_FSR 3u  /* FSR Ray Regeneration, separate. AMD Radeon RX 9000 and later. */
#define RSF_RR_CHOICES 4u

typedef uint32_t rsf_rr_kind;
#define RSF_RR_KIND_NONE 0u
#define RSF_RR_KIND_JOINT 1u
#define RSF_RR_KIND_SEPARATE 2u

/* Why no provider, or not the one asked for, takes the frame. */
typedef uint32_t rsf_rr_reason;
#define RSF_RR_REASON_NONE 0u
#define RSF_RR_REASON_OFF 1u             /* Switched off. */
#define RSF_RR_REASON_CARD 2u            /* This card cannot run it. */
#define RSF_RR_REASON_RUNTIME_MISSING 3u /* The vendor's library or model is not there. */
#define RSF_RR_REASON_REFUSED 4u         /* The vendor's own query says no: card, driver or Windows. */
#define RSF_RR_REASON_INPUTS 5u          /* The engine does not hand in what it needs; see missing. */
#define RSF_RR_REASON_UPSCALER 6u        /* Automatic keeps the chosen upscaler; the card's provider is
                                            joint and would replace it. Choosing it by name does. */
#define RSF_RR_REASON_SDR 7u             /* It needs a scene that is not tone mapped yet. */
#define RSF_RR_REASON_FAILED 8u          /* It failed while running and is left alone until it is chosen
                                            again or the context is made anew. */
#define RSF_RR_REASON_NO_PROVIDER 9u     /* Automatic: this card has none. */

/* What an engine can hand in, as bits. */
#define RSF_RR_INPUT_COLOR 0x1u             /* The lit scene with its noise, as the upscaler's input. */
#define RSF_RR_INPUT_DIFFUSE 0x2u           /* Diffuse radiance. */
#define RSF_RR_INPUT_SPECULAR 0x4u          /* Specular radiance. */
#define RSF_RR_INPUT_DIFFUSE_DISTANCE 0x8u  /* Length of the diffuse ray. */
#define RSF_RR_INPUT_SPECULAR_DISTANCE 0x10u /* Length of the specular ray. */
#define RSF_RR_INPUT_NORMALS 0x20u
#define RSF_RR_INPUT_ROUGHNESS 0x40u
#define RSF_RR_INPUT_DEPTH 0x80u
#define RSF_RR_INPUT_MOTION 0x100u
#define RSF_RR_INPUT_CAMERA 0x200u          /* The matrices and the jitter of rsf_camera_frame. */
#define RSF_RR_INPUT_DIFFUSE_ALBEDO 0x400u
#define RSF_RR_INPUT_SPECULAR_ALBEDO 0x800u
#define RSF_RR_INPUT_SPECULAR_MOTION 0x1000u
#define RSF_RR_INPUT_TRANSPARENCY 0x2000u   /* Mask of glass and water. */
#define RSF_RR_INPUT_MOTION_DEPTH 0x4000u   /* Change of depth in the third channel of the motion. */

/* The settings of all providers. The Runtime's overlay edits the same ones. */
#define RSF_RR_FSR_NORMAL_STRENGTH 0u        /* 0 to 1 */
#define RSF_RR_FSR_STABILITY_BIAS 1u         /* 0 to 1 */
#define RSF_RR_FSR_MAX_RADIANCE 2u           /* 0 to 65504 */
#define RSF_RR_FSR_RADIANCE_CLIP 3u          /* Standard deviations, 0 to 65504 */
#define RSF_RR_FSR_KERNEL_RELAXATION 4u      /* 0 to 1 */
#define RSF_RR_FSR_DISOCCLUSION_THRESHOLD 5u /* 0.01 to 0.05 */
#define RSF_RR_FSR_VALUES 6u
typedef struct rsf_rr12_options {
    uint32_t struct_size;
    rsf_rr_choice choice;
    /* The model of DLSS ray reconstruction (4 to 6 are D, E and F); zero lets NVIDIA choose. */
    uint32_t dlss_preset;
    /* By the RSF_RR_FSR_* numbers. Negative or not finite: AMD's default. */
    float fsr[RSF_RR_FSR_VALUES];
    /* AMD's header wants the jitter in pixels, AMD's sample hands it over in clip space. Zero
       follows the header. */
    uint32_t fsr_jitter_as_in_sample;
} rsf_rr12_options;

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

typedef struct rsf_rr12_request {
    uint32_t struct_size;
    /* The upscaler that is chosen, an RSF_SR_* number, RSF_SR_AUTO included. */
    uint32_t sr_backend;
    /* The frame's number: native_frame of the pass that will upscale it. */
    uint64_t frame;
    /* RSF_RR_INPUT_*: everything the engine can hand in for this frame. */
    uint32_t inputs;
    uint32_t render_width, render_height;
} rsf_rr12_request;

typedef struct rsf_rr12_decision {
    uint32_t struct_size;
    rsf_rr_choice provider; /* RSF_RR_OFF: none. */
    rsf_rr_kind kind;
    /* Why provider is not what was chosen; with automatic, why it is none. */
    rsf_rr_reason reason;
    /* RSF_RR_INPUT_DIFFUSE and _SPECULAR: signals that must reach the provider as they were
       traced. Zero: the engine's own denoiser runs. A signal that is not named keeps its own. */
    uint32_t raw_signals;
    /* Nonzero: call rsf_rr12_denoise for this frame. */
    uint32_t denoise;
    /* The upscaler this frame needs: RSF_SR_DLSS with a joint provider, otherwise the chosen one. */
    uint32_t sr_backend;
    /* RSF_RR_INPUT_*: what the provider reads of what was offered. The rest need not be made. */
    uint32_t inputs;
    /* RSF_RR_INPUT_* that a provider lacks, with RSF_RR_REASON_INPUTS. */
    uint32_t missing;
    /* Nonzero in the first frame of another provider, or of none: whoever denoises now has no
       history of the frame before, the engine's own denoiser included. */
    uint32_t history_reset;
    /* The reason in words, for a log or a menu. Lives until the next call for this context. */
    const char* text_utf8;
} rsf_rr12_decision;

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
typedef struct rsf_rr12_provider {
    uint32_t struct_size;
    rsf_rr_kind kind;
    /* RSF_RR_REASON_NONE: it can run. */
    rsf_rr_reason reason;
    /* What it cannot do without, and what it takes in addition. A separate one needs what belongs to
       a signal only where the signal is offered, and one signal at least. */
    uint32_t required, optional;
    const char* name_utf8;
    const char* text_utf8; /* The reason in words. Lives as long as the context. */
} rsf_rr12_provider;
RSF_RUNTIME_API rsf_backend_result rsf_rr12_get_provider(const rsf_rr12*, rsf_rr_choice provider,
    rsf_rr12_provider*);
#ifdef __cplusplus
}
#endif
