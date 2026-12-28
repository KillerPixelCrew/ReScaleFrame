/* SPDX-License-Identifier: MIT */
#pragma once
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Ray reconstruction, as far as it is the same under every graphics interface: what can be chosen,
   what an engine offers, what is decided and why. ray_reconstruction_d3d12.h and
   ray_reconstruction_vulkan.h have the calls. */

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
#define RSF_RR_REASON_API 10u            /* Its maker has not published it for this graphics interface. */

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
typedef struct rsf_rr_options {
    uint32_t struct_size;
    rsf_rr_choice choice;
    /* The model of DLSS ray reconstruction (4 to 6 are D, E and F); zero lets NVIDIA choose. */
    uint32_t dlss_preset;
    /* By the RSF_RR_FSR_* numbers. Negative or not finite: AMD's default. */
    float fsr[RSF_RR_FSR_VALUES];
    /* AMD's header wants the jitter in pixels, AMD's sample hands it over in clip space. Zero
       follows the header. */
    uint32_t fsr_jitter_as_in_sample;
} rsf_rr_options;

typedef struct rsf_rr_request {
    uint32_t struct_size;
    /* The upscaler that is chosen, an RSF_SR_* number, RSF_SR_AUTO included. */
    uint32_t sr_backend;
    /* The frame's number: native_frame of the pass that will upscale it. */
    uint64_t frame;
    /* RSF_RR_INPUT_*: everything the engine can hand in for this frame. */
    uint32_t inputs;
    uint32_t render_width, render_height;
} rsf_rr_request;

typedef struct rsf_rr_decision {
    uint32_t struct_size;
    rsf_rr_choice provider; /* RSF_RR_OFF: none. */
    rsf_rr_kind kind;
    /* Why provider is not what was chosen; with automatic, why it is none. */
    rsf_rr_reason reason;
    /* RSF_RR_INPUT_DIFFUSE and _SPECULAR: signals that must reach the provider as they were
       traced. Zero: the engine's own denoiser runs. A signal that is not named keeps its own. */
    uint32_t raw_signals;
    /* Nonzero: call the denoise step of the graphics interface for this frame. */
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
} rsf_rr_decision;

/* One provider on this device, whatever is chosen. */
typedef struct rsf_rr_provider {
    uint32_t struct_size;
    rsf_rr_kind kind;
    /* RSF_RR_REASON_NONE: it can run. */
    rsf_rr_reason reason;
    /* What it cannot do without, and what it takes in addition. A separate one needs what belongs to
       a signal only where the signal is offered, and one signal at least. */
    uint32_t required, optional;
    const char* name_utf8;
    const char* text_utf8; /* The reason in words. Lives as long as the context. */
} rsf_rr_provider;
#ifdef __cplusplus
}
#endif
