// SPDX-License-Identifier: MIT
#pragma once
#include <rescaleframe/native_sr_vulkan.h>

#define RSF_SLVK_ABI_VERSION 1u
#define RSF_SLVK_DLSS_SR 1u
#define RSF_SLVK_DLSS_FG 2u

/* rsf_slvk_generation_support: what stands against DLSS frame generation on one card. */
#define RSF_SLVK_GENERATION_OK 0u
#define RSF_SLVK_GENERATION_CARD 1u       /* no card of the maker's that has it */
#define RSF_SLVK_GENERATION_DRIVER 2u     /* the graphics driver is too old */
#define RSF_SLVK_GENERATION_SYSTEM 3u     /* the operating system is too old */
#define RSF_SLVK_GENERATION_SCHEDULING 4u /* hardware-accelerated GPU scheduling is off */
#define RSF_SLVK_GENERATION_FILES 5u      /* its plugin is missing or did not load */
#define RSF_SLVK_GENERATION_OTHER 6u

typedef struct rsf_slvk_setup {
    uint32_t struct_size, abi_version;
    const char* runtime_directory_utf8;
    const char* project_id;
    uint32_t features;
} rsf_slvk_setup;

typedef rsf_backend_result (*rsf_slvk_callback)(void* sdk_module, uintptr_t frame_token, void* user);
typedef struct rsf_slvk_call {
    uint32_t struct_size, abi_version;
    uint64_t session_id, frame_id;
    rsf_slvk_callback callback;
    void* user;
} rsf_slvk_call;

#ifdef __cplusplus
extern "C" {
#endif
/* PCL/Reflex and selected providers share one early Vulkan SDK initialization.
   The legacy latency setup remains ABI 1 and requests no SR providers. */
RSF_RUNTIME_API rsf_backend_result rsf_slvk_initialize(const rsf_slvk_setup*);
/* Serialized synchronous SDK lease. Both identities zero permits non-frame
   operations. Otherwise the original CPU token must still match both IDs.
   The callback must not reenter this service or PCL. Module/token are borrowed
   only during the call; the current CPU token is never replaced by this API. */
RSF_RUNTIME_API rsf_backend_result rsf_slvk_invoke(const rsf_slvk_call*);
/* Synchronous per-thread suppression of DLSS-G WSI hooks for a foreign owner.
   Common SDK/PCL hooks stay enabled. No service mutex spans the callback;
   retain the initialized session and never shut it down from this callback.
   NVIDIA's signed SDK cannot suppress them: a session with RSF_SLVK_DLSS_FG then
   refuses with VK_ERROR_EXTENSION_NOT_PRESENT, and one without it, which has no
   such hooks, runs the callback. */
RSF_RUNTIME_API int32_t rsf_slvk_without_dlssg(int32_t (*callback)(void*), void* user);
/* After rsf_slvk_initialize with RSF_SLVK_DLSS_FG; needs no device. physical_device is the
   VkPhysicalDevice. Writes one RSF_SLVK_GENERATION_* to reason, and the SDK's own number to
   sdk_result unless that is null. Not ready: no session, or none that can be asked now. */
RSF_RUNTIME_API rsf_backend_result rsf_slvk_generation_support(void* physical_device, uint32_t* reason,
    int32_t* sdk_result);
#ifdef __cplusplus
}
#endif
