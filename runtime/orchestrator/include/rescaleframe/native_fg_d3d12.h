/* SPDX-License-Identifier: MIT */
#pragma once
#include <rescaleframe/native_fg.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Cold-start native D3D12 presentation. The plugin supplies real CPU events and copies
   normalized depth/motion on its owning queue; generation remains independent of SR. */
typedef struct rsf_fg12_setup {
    uint32_t struct_size, backend, max_generated_frames;
    const char* runtime_directory_utf8;
    rsf_native_fg_options options;
    uint32_t depth_inverted, depth_infinite;
    float units_to_meters;
    rsf_backend_log_fn log;
    void* user;
    int (*accept_window)(void*, void* hwnd);
    uint32_t runtime_switching, ui_mode;
    const char* fsr3_directory_utf8;
    const char* fsr4_directory_utf8;
    const char* xess_directory_utf8;
    const char* streamline_directory_utf8;
    /* Streamline engine identity (sl::EngineType value, version, project id), passed to the
       presentation bridge. Without version and project id there is no host and no DLSS-G. */
    uint32_t engine_type;
    const char* engine_version_utf8;
    const char* project_id_utf8;
} rsf_fg12_setup;
RSF_RUNTIME_API rsf_backend_result rsf_fg12_install(const rsf_fg12_setup*);
/* Same shared host with explicit engine-owned swapchain creation, without detours. */
RSF_RUNTIME_API rsf_backend_result rsf_fg12_install_explicit(const rsf_fg12_setup*);
RSF_RUNTIME_API void rsf_fg12_cpu(const rsf_game_cpu_event*);
/* Exact engine markers with explicit native pacing ownership. A handled result suppresses
   the engine operation; SDK failures invalidate/report that frame rather than sleeping twice. */
RSF_RUNTIME_API rsf_backend_result rsf_fg12_latency(const rsf_game_latency_event*);
/* Engine render-thread boundary, before rendering records commands for this source. */
RSF_RUNTIME_API rsf_backend_result rsf_fg12_render_begin(uint64_t session_id, uint64_t source_frame_id);
RSF_RUNTIME_API void rsf_fg12_capture(void* command_list, const rsf_frame_record*,
    void* depth, void* motion);
/* The same for motion that is not in render pixels: what it has to be multiplied with. An engine
   whose motion is a share of the screen then has it rounded once, by itself. Zero is refused at
   the Present. */
RSF_RUNTIME_API void rsf_fg12_capture_scaled(void* command_list, const rsf_frame_record*,
    void* depth, void* motion, float motion_scale_x, float motion_scale_y);
RSF_RUNTIME_API void rsf_fg12_hudless(void* command_list, const rsf_game_render_pass*);
/* The same for a color_input in another D3D12_RESOURCE_STATES than RENDER_TARGET. With COPY_SOURCE
   no barrier is recorded on it: for textures driven by enhanced barriers. color_format, unless
   zero, is the DXGI_FORMAT the copy gets: the back buffer's, for a typeless texture of its
   family. */
RSF_RUNTIME_API void rsf_fg12_hudless_from(void* command_list, const rsf_game_render_pass*,
    uint32_t color_input_state, uint32_t color_format);
/* Confirm that the list containing capture was actually submitted to the owning queue. */
RSF_RUNTIME_API void rsf_fg12_submitted(uint64_t session_id, uint64_t frame_id);
/* After quiescing render/Present callbacks and draining the caller's own recordings, retire
   this session's CPU tokens. Returns zero while the provider still holds tagged GPU inputs. */
RSF_RUNTIME_API int rsf_fg12_end_session(uint64_t session_id);
RSF_RUNTIME_API void rsf_fg12_window(const rsf_game_render_pass*);
RSF_RUNTIME_API int rsf_fg12_status(rsf_native_fg_status*);
/* Window/script-thread observer: returns zero instead of waiting for a graphics owner. */
RSF_RUNTIME_API int rsf_fg12_status_try(rsf_native_fg_status*);
/* Why the last Present was RSF_NATIVE_FG_REASON_NOT_PREPARED: the first fact its frame lacked, as
   the log's missing= has it ("window", "inputs", "cpu-failed", ...), "none" when it lacked none.
   Copied with its end into name, cut to capacity. Returns the length copied, zero for no room and
   instead of waiting for a graphics owner. */
RSF_RUNTIME_API uint32_t rsf_fg12_missing(char* name, uint32_t capacity);
RSF_RUNTIME_API void rsf_fg12_options(const rsf_native_fg_options*);
/* One interface for every maker's frame generation. A host names a maker, never a provider, a
   vendor file or a card rule: those are decided here. */
#define RSF_FG12_MAKER_NONE 0u
#define RSF_FG12_MAKER_NVIDIA 1u
#define RSF_FG12_MAKER_AMD 2u
#define RSF_FG12_MAKER_INTEL 3u
#define RSF_FG12_OFFER_READY 1u
/* Its files are not in the directories the setup names. */
#define RSF_FG12_OFFER_FILES 2u
/* It needs another maker's adapter. */
#define RSF_FG12_OFFER_ADAPTER 3u
/* Files and adapter are there and the presentation bridge refused it: an older card, a driver or
   a setting of the system. The log says which. Known only once there is a swapchain. */
#define RSF_FG12_OFFER_REFUSED 4u
/* What stands for or against a maker on this PC. The setup need not be installed: only its
   directories are read. device is the ID3D12Device, or null while there is none. Zero for an
   unknown maker or a short setup. Graphics-free and callable from any thread. */
RSF_RUNTIME_API uint32_t rsf_fg12_offer(const rsf_fg12_setup*, void* device, uint32_t maker);
/* The engine's swapchain, after rsf_fg12_install_explicit: an IDXGIFactory2, the direct queue, a
   window without another swapchain and a DXGI_SWAP_CHAIN_DESC1. out owns one IDXGISwapChain1
   reference. Its buffers stay the same objects over a change of maker. Returns an HRESULT. */
RSF_RUNTIME_API int32_t rsf_fg12_create_swapchain(void* factory, void* queue, void* window,
    const void* description, void** out);
/* Asks for a maker, or RSF_FG12_MAKER_NONE for the plain chain. Taken at the end of a Present. */
RSF_RUNTIME_API rsf_backend_result rsf_fg12_select(uint32_t maker);
typedef struct rsf_fg12_selection {
    uint32_t struct_size;
    /* The maker that presents now. */
    uint32_t maker;
    /* Of the last rsf_fg12_select: negative when it was refused. */
    int32_t result;
    /* Changes with each swapchain made below the engine's: counters start anew. */
    uint64_t generation;
} rsf_fg12_selection;
RSF_RUNTIME_API int rsf_fg12_selected(rsf_fg12_selection*);
/* Engine render-thread boundary: the last list of this source was submitted. */
RSF_RUNTIME_API void rsf_fg12_render_end(uint64_t session_id, uint64_t source_frame_id);
/* Opt-in bounded original final/HUD-less pixel pair, once per provider generation.
   Configure before graphics callers start. An empty directory disables it. */
RSF_RUNTIME_API rsf_backend_result rsf_fg12_capture_outputs(const char* directory_utf8);
#ifdef __cplusplus
}
#endif
