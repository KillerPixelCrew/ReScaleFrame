/* SPDX-License-Identifier: MIT */
#pragma once
#include <rescaleframe/backend.h>
#include <rescaleframe/game_frame.h>
#include <rescaleframe/native_sr_vulkan.h>
#include <rescaleframe/ray_reconstruction.h>
#include <rescaleframe/runtime.h>
#include <wchar.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Ray reconstruction on Vulkan 1.2, in the same steps as ray_reconstruction_d3d12.h and by the same
   decision.

   Before it makes its instance and its device, an engine asks what they have to have:
   rsf_rrvk_instance_requirements and rsf_rrvk_device_requirements.

   Before the first frame, and whenever it changes, the engine names its size: rsf_rrvk_set_size.

   Then, for every frame of its main view:

     1. rsf_rrvk_begin_frame, before it traces. The decision says which signals have to stay as they
        were traced. For those the engine leaves its own denoiser and every filter in front of it
        out, for this whole frame. Without raw signals its denoiser runs as always.
     2. rsf_rrvk_denoise, where its denoiser would have run, if the decision asks for it. No provider
        on Vulkan does today.
     3. At the upscaler: rsf_rrvk_evaluate, in the place of super resolution, if the decision's kind
        is RSF_RR_KIND_JOINT. Otherwise the upscaler the decision names, as always.

   What a call records stays in use until the engine's timeline semaphore has reached the value that
   was given with the call. The engine signals that value with the submission of the command buffer,
   and also if it throws the command buffer away. Nothing here waits, submits or records a barrier on
   an image of the engine's.

   The calls for one context come one at a time. */
#define RSF_RRVK_ABI_VERSION 1u

/* Where NVIDIA's library finds things. The texts are copied. */
typedef struct rsf_rrvk_runtime {
    uint32_t struct_size, abi_version;
    /* Holds nvngx_dlssd.dll. */
    const char* directory_utf8;
    /* NVIDIA's library writes its logs here. Null: the user's folder for temporary files. */
    const char* log_directory_utf8;
    /* Of the form "a0f57b54-1daf-4934-90ae-c4035c19df04": NVIDIA's driver checks it. */
    const char* project_id_utf8;
    const char* engine_version_utf8;
} rsf_rrvk_runtime;

/* Device features, of VkPhysicalDeviceVulkan12Features. */
#define RSF_RRVK_FEATURE_TIMELINE_SEMAPHORE 0x1u
#define RSF_RRVK_FEATURE_BUFFER_DEVICE_ADDRESS 0x2u

/* What to enable. The names live until the process ends. */
typedef struct rsf_rrvk_requirements {
    uint32_t struct_size;
    /* RSF_RR_REASON_NONE: a provider can run with this. Otherwise there are no extensions to enable,
       and the engine makes its instance or device as it would have. */
    rsf_rr_reason reason;
    const char* text_utf8; /* The reason in words. */
    uint32_t extension_count;
    uint32_t features; /* RSF_RRVK_FEATURE_*; zero for an instance. */
    const char* const* extensions;
} rsf_rrvk_requirements;

/* No instance or device is made, and NVIDIA's library is not started. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_instance_requirements(const rsf_rrvk_runtime*,
    rsf_rrvk_requirements*);
/* instance has what the call before asked for. Asks the card and its driver too. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_device_requirements(const rsf_rrvk_runtime*,
    void* instance, void* physical_device, rsf_vk_get_proc instance_proc, rsf_rrvk_requirements*);

typedef struct rsf_rrvk rsf_rrvk;
typedef struct rsf_rrvk_setup {
    uint32_t struct_size, abi_version;
    /* Null: DLSS is not there. */
    const rsf_rrvk_runtime* runtime;
    void* instance;
    void* physical_device;
    void* device;
    rsf_vk_get_proc instance_proc, device_proc;
    /* What the device was made with: its extensions by name and RSF_RRVK_FEATURE_*. A provider that
       lacks one of what it needs is refused and names it. */
    const char* const* extensions;
    uint32_t extension_count, features;
    /* A VkSemaphore of type VK_SEMAPHORE_TYPE_TIMELINE, borrowed until rsf_rrvk_destroy succeeds. */
    uint64_t timeline;
    /* Nonzero: the scene is tone mapped before it is upscaled. */
    uint32_t input_sdr;
    /* Nonzero: something else in this process uses NVIDIA's NGX on this device, such as Streamline.
       It is then left running. Otherwise it ends with the last context of the device. */
    uint32_t ngx_shared;
    /* Where the settings are read from at creation and saved to at every change. Both null: they
       live as long as the context. */
    const wchar_t* configuration_path;
    const wchar_t* configuration_section;
    /* Used where nothing is saved. Null: automatic, with every provider's defaults. */
    const rsf_rr_options* defaults;
    rsf_backend_log_fn log;
    void* user;
} rsf_rrvk_setup;

/* Makes the context and asks every vendor's library whether it can run on this device. A card
   without a provider is no error: the context then decides for the engine's own denoiser. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_create(const rsf_rrvk_setup*, rsf_rrvk**);
/* Before the device goes. RSF_BACKEND_ERROR_NOT_READY: the timeline has not reached the last value
   given, and the context is still there. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_destroy(rsf_rrvk*);

/* The output size and RSF_QUALITY_* of the frames from now on, and the engine's input extent, as in
   rsf_srvk_create_inputs: zero takes NVIDIA's plan, and the range is written. An extent outside it is
   refused with both numbers (RSF_BACKEND_ERROR_NOT_SUPPORTED); decisions then leave the rays to the
   engine's own denoiser and say so, until another size is taken. The same without a provider, where
   no range is written. external_exposure is of no use: DLSS Ray Reconstruction reads no
   exposure, which the log says; pre_exposure of the frame counts. DLSS Ray Reconstruction has no dynamic resolution: each other size makes its
   network anew. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_set_size(rsf_rrvk*, rsf_quality,
    uint32_t output_width, uint32_t output_height, rsf_srvk_engine_inputs*);

/* Decides for one whole frame; asking again for the same frame gives the same answer. Changed
   settings count from the next frame on. The request's extent is the one rsf_rrvk_set_size took;
   with another one no provider takes the frame. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_begin_frame(rsf_rrvk*, const rsf_rr_request*,
    rsf_rr_decision*);

/* A two-dimensional, single-sampled image of the context's device with its view, borrowed until the
   timeline has reached the call's value. The view shows mip 0 of layer 0: the colour, or the depth
   alone of a format that has depth. All numbers are Vulkan's. All zero: not handed in. */
typedef struct rsf_rrvk_image {
    uint64_t image;
    uint64_t view;
    uint32_t format; /* VkFormat, of the view. */
    uint32_t width, height;
    uint32_t layout; /* VkImageLayout, during the call's commands and after them. */
    uint32_t usage;  /* VkImageUsageFlags the image was made with. */
    uint32_t reserved;
} rsf_rrvk_image;

/* The history cannot be used: a cut, a teleport. */
#define RSF_RRVK_RESET 0x1u
/* For a separate provider, as RSF_RR12_* of the same names. */
#define RSF_RRVK_DIFFUSE_HAS_ALBEDO 0x2u
#define RSF_RRVK_SPECULAR_HAS_ALBEDO 0x4u
#define RSF_RRVK_DIFFUSE_DISTANCE_IN_ALPHA 0x8u
#define RSF_RRVK_SPECULAR_DISTANCE_IN_ALPHA 0x10u

/* What one frame hands in. Only what the decision names has to be set. Every input is in
   VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, was made with VK_IMAGE_USAGE_SAMPLED_BIT, is readable by
   compute shaders and covers the render extent from its origin. The formats are those NVIDIA's guide
   names; sRGB formats are refused. */
typedef struct rsf_rrvk_frame {
    uint32_t struct_size;
    uint32_t flags; /* RSF_RRVK_* */
    uint64_t frame; /* That of the request. */
    /* Matrices without jitter, row major, for row vectors. Render and output extent are those of
       rsf_rrvk_set_size. */
    const rsf_camera_frame* camera;
    /* Makes the motion current minus previous in UV, Y down. */
    float motion_to_uv[2];
    /* What the colour was already multiplied with. Zero, negative or not finite: 1. */
    float pre_exposure;
    /* The engine's unit of length in metres, for a separate provider. */
    float view_space_to_meters;
    /* The lit scene with its noise, linear, before every effect of the lens and the tone mapping.
       R16G16B16A16_SFLOAT, R32G32B32A32_SFLOAT or B10G11R11_UFLOAT. */
    rsf_rrvk_image color;
    /* Device depth. R32_SFLOAT, R16_UNORM or a depth format, also one with a stencil. */
    rsf_rrvk_image depth;
    /* The whole motion, the camera's included. R16G16_SFLOAT or R32G32_SFLOAT. */
    rsf_rrvk_image motion;
    /* World space, unit length, as they are and not moved into 0 to 1; zero for the sky.
       R16G16B16A16_SFLOAT (advised), R32G32B32A32_SFLOAT, R16G16B16A16_SNORM or R8G8B8A8_SNORM. */
    rsf_rrvk_image normals;
    /* Linear, that is perceptual: its square is the alpha of GGX. First channel of any float or
       UNORM format. Not handed in: the fourth channel of normals. */
    rsf_rrvk_image roughness;
    /* Linear; base colour without its metallic part. One half for the sky. Three channels or more,
       float or UNORM. */
    rsf_rrvk_image diffuse_albedo;
    /* Linear; integrated over the view and the roughness, not F0. Zero for the sky. As above. */
    rsf_rrvk_image specular_albedo;
    /* Length of the reflected ray from the surface to what it hit, in the unit of the matrices; 65504
       or the largest float where it hit nothing. R16_SFLOAT or R32_SFLOAT. */
    rsf_rrvk_image specular_distance;
    /* Motion of what is seen in the reflection, in the unit of motion and in its formats. With it the
       distance is not needed. With neither, reflections smear while something moves. */
    rsf_rrvk_image specular_motion;
    /* For a separate provider only, as in rsf_rr12_frame: radiance of one ray a pixel, the length of
       the diffuse ray, and the mask of glass and water, which DLSS does not read. */
    rsf_rrvk_image diffuse, specular, diffuse_distance, transparency;
    /* rsf_rrvk_evaluate writes the picture here, over the output extent. In VK_IMAGE_LAYOUT_GENERAL,
       made with VK_IMAGE_USAGE_STORAGE_BIT, and none of the inputs. Formats as for color. */
    rsf_rrvk_image output;
    /* rsf_rrvk_denoise writes these over the render extent, in the same layout and usage. */
    rsf_rrvk_image diffuse_output, specular_output;
} rsf_rrvk_frame;

/* Record into a command buffer that is recording on a queue with compute, outside a render pass.
   Pipelines, descriptor sets and push constants are other ones afterwards. timeline_value is above
   zero and never falls from call to call.

   Anything but RSF_BACKEND_OK: the picture was not made, the provider is left alone, and the next
   decision says so and why. What was recorded is still sound to submit, and the value has to be
   signalled all the same. RSF_BACKEND_ERROR_NOT_READY alone says that the call did not follow the
   decision; the provider then stays. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_denoise(rsf_rrvk*, void* command_buffer,
    const rsf_rrvk_frame*, uint64_t timeline_value);
/* The first frame, and every change of size, quality, model or depth direction, makes the network
   anew here, which takes as long as NVIDIA's library takes. The one before goes once the timeline
   says that it is no longer in use. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_evaluate(rsf_rrvk*, void* command_buffer,
    const rsf_rrvk_frame*, uint64_t timeline_value);

RSF_RUNTIME_API rsf_backend_result rsf_rrvk_get_options(const rsf_rrvk*, rsf_rr_options*);
/* Counts from the next frame on, and is saved. A provider that failed is tried again. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_set_options(rsf_rrvk*, const rsf_rr_options*);
/* One provider on this device, whatever is chosen. */
RSF_RUNTIME_API rsf_backend_result rsf_rrvk_get_provider(const rsf_rrvk*, rsf_rr_choice provider,
    rsf_rr_provider*);
#ifdef __cplusplus
}
#endif
