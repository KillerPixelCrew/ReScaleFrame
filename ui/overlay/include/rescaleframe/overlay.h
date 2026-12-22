/* SPDX-License-Identifier: MIT */
/* The in-game overlay: what it draws, what it was told, and what the user asked for.

   The split follows the same line as the rest of the project. egui owns the interface itself, in
   Rust, where widget state and layout are pleasant to write and testable without a GPU. D3D11 owns
   the drawing, in C++, inside the game's own frame. Between them is this header: triangles, a
   texture atlas, and the two small structures that carry state in and intent out.

   That boundary is not just taste. An overlay drawn inside somebody else's frame has to leave the
   pipeline exactly as it found it, and that is C++ work against a device the game owns. Deciding
   what a quality dropdown does is not.

   Nothing here allocates for the caller. The vertex, index and draw call arrays returned by
   `rsf_overlay_frame` are owned by the overlay and stay valid until the next call to it, which is
   the only lifetime a per frame interface needs. */

#ifndef RSF_OVERLAY_H
#define RSF_OVERLAY_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 2: the panel drives the session rather than reporting on it, so intent gained start, debug view,
   reinsert, render scale and capture, and stats gained what is actually in effect. Both structs
   were extended by appending, which is the only way they are allowed to change. */
/* 5: input gains a host-timed, noninteractive startup hint opacity. */
/* 16: the touch panel. Stats carry an opaque layout word the host stores, and intent can ask to
   close the panel and to store a new layout word. */
#define RSF_OVERLAY_ABI_VERSION 22u
/* 17: latency pacing owner and accepted pacing count follow the layout preferences. */
#define RSF_OVERLAY_FG_RUNTIME_SWITCH 0x80000000u

typedef int32_t rsf_overlay_result;
#define RSF_OVERLAY_OK ((rsf_overlay_result)0)
#define RSF_OVERLAY_ERROR_INVALID_ARGUMENT ((rsf_overlay_result)-1)
#define RSF_OVERLAY_ERROR_ABI_MISMATCH ((rsf_overlay_result)-2)
/* The Rust side panicked and was caught at the boundary. The overlay is left in a state where it
   can be destroyed, and nothing else should be called on it. A panic must never unwind into a
   game's render thread, so it becomes this instead. */
#define RSF_OVERLAY_ERROR_PANICKED ((rsf_overlay_result)-3)

/* Quality levels, in the same order as the Rust model's `Quality` and the DLSS backend's
   `rsf_dlss_quality`, because a value that means different things in three places is a bug waiting
   for someone to add a level. */
typedef uint32_t rsf_overlay_quality;
#define RSF_OVERLAY_QUALITY_NATIVE ((rsf_overlay_quality)0)
#define RSF_OVERLAY_QUALITY_QUALITY ((rsf_overlay_quality)1)
#define RSF_OVERLAY_QUALITY_BALANCED ((rsf_overlay_quality)2)
#define RSF_OVERLAY_QUALITY_PERFORMANCE ((rsf_overlay_quality)3)
#define RSF_OVERLAY_QUALITY_ULTRA_PERFORMANCE ((rsf_overlay_quality)4)
#define RSF_OVERLAY_QUALITY_ULTRA_QUALITY 5u
#define RSF_OVERLAY_SR_QUALITY_STANDARD_MASK 0x1fu
#define RSF_OVERLAY_SR_QUALITY_EXTENDED_MASK 0x3fu

/* SR quality and enable edit result. Zero means no receipt. */
#define RSF_OVERLAY_SR_CHANGE_APPLIED 1u
#define RSF_OVERLAY_SR_CHANGE_PENDING 2u
#define RSF_OVERLAY_SR_CHANGE_REFUSED 3u
/* Stored in FrameLimitUs to request display-relative pacing. */
#define RSF_OVERLAY_FRAME_LIMIT_VRR 2147483647u

/* What the overlay is told about the session, once per frame.

   Every field here is something the project can actually answer. There is deliberately no frames
   per second gain, no latency figure and no quality score: a presentation counter is not a latency
   measurement, and this project does not get to imply otherwise on its own status panel. */
/* ABI 14. One option the host defines and the panel draws under "Advanced". The panel knows
   nothing about what it does. Borrowed for the frame call. */
#define RSF_OVERLAY_HOST_OPTION_TOGGLE 0u /* value is 0 or 1 */
#define RSF_OVERLAY_HOST_OPTION_NUMBER 1u /* minimum..maximum in steps, shown as value / divisor */
typedef struct rsf_overlay_host_option {
    const char* label;
    uint32_t kind;
    int32_t value, minimum, maximum, step;
    uint32_t divisor;
    /* Nonzero when a change only applies at the next start; the panel says so. */
    uint32_t restart;
    uint32_t reserved;
} rsf_overlay_host_option;

/* ABI 20 saved option rows. Text is UTF-16 with an explicit unit count and
   is borrowed for this frame. The legacy host_options array is unchanged. */
#define RSF_OVERLAY_SAVED_TOGGLE 0u
#define RSF_OVERLAY_SAVED_NUMBER 1u
#define RSF_OVERLAY_SAVED_TEXT 2u
#define RSF_OVERLAY_SAVED_SET 1u
#define RSF_OVERLAY_SAVED_PASTE 2u
#define RSF_OVERLAY_SAVED_CLEAR 3u
#define RSF_OVERLAY_SAVED_ROW_LIMIT 64u
typedef struct rsf_overlay_saved_row {
    const char* label;
    const uint16_t* text;
    uint32_t text_length, kind, restart;
    int32_t value, minimum, maximum, step;
    uint32_t divisor;
    int32_t last_result;
} rsf_overlay_saved_row;

/* ABI 22. Ray reconstruction is a choice beside the upscaler; the numbers are those of
   ray_reconstruction_d3d12.h: 0 off, 1 automatic, then one for each provider. */
#define RSF_OVERLAY_RR_LIMIT 8u
typedef struct rsf_overlay_stats {
    uint32_t struct_size;

    /* Whether a backend is loaded at all, and whether the driver said yes to it. */
    uint32_t backend_loaded;
    uint32_t backend_supported;
    /* Vendor name and the reason a backend is unusable, when there is one. Borrowed for the
       duration of the call. Null is allowed and means "nothing to say". */
    const char* backend_name;
    const char* refusal_reason;

    uint32_t render_width;
    uint32_t render_height;
    uint32_t output_width;
    uint32_t output_height;

    /* Counters rather than rates. The overlay turns them into rates itself if it wants to, and a
       counter cannot be wrong in a way a rate can. */
    uint32_t frames_presented;
    uint32_t frames_evaluated;
    uint32_t frames_refused;
    /* The backend's own last result code, so a refusal can be named rather than counted. */
    int32_t last_result;

    /* The inputs, as found this frame. These are what a support question actually comes down to,
       and each was at some point assumed rather than checked in this project. */
    uint32_t have_scene_color;
    uint32_t have_depth;
    uint32_t have_motion;
    uint32_t have_exposure;
    uint32_t motion_decoded;
    uint32_t jitter_active;
    float jitter_pixels[2];

    /* Current quality, so the interface can show what is in effect rather than what was last
       clicked. Those differ whenever a change has been requested and not yet applied. */
    rsf_overlay_quality quality;
    uint32_t enabled;
    /* Appended in ABI 2. What is actually in effect, so the panel shows the session rather than
       its own last click. `render_scale_percent` is zero when nothing has set one. */
    uint32_t debug_view_on;
    uint32_t reinsert_on;
    uint32_t reinsert_available;
    uint32_t render_scale_percent;
    uint32_t captures_written;
    /* Appended in ABI 3. Whether the engine's temporal jitter gate is open right now, and whether
       there is a gate to open at all: the patch verifies its site at startup and a game update
       that moved the code leaves `jitter_available` zero, which the panel must show rather than
       offering a switch that does nothing. */
    uint32_t jitter_on;
    uint32_t jitter_available;
    /* 1 DLSS, 2 FSR2, 3 FSR3, 4 FSR4, 5 XeSS. */
    uint32_t backend;
    uint32_t requested_backend;
    int32_t last_switch_result;
    /* ABI 6: requested, effective and SDK-observed presentation are separate. */
    uint32_t fg_available, fg_requested_mode, fg_requested_generated;
    uint32_t fg_effective_mode, fg_effective_generated, fg_active, fg_max_generated;
    uint32_t reflex_available, reflex_requested_mode, reflex_effective_mode;
    uint32_t fg_reason;
    int32_t fg_last_result;
    uint64_t fg_total_presented;
    /* ABI 7: real application Present and SDK aggregate counters, sampled against QPC. */
    uint64_t application_presented_frames, sample_qpc, qpc_frequency;
    uint32_t show_performance_hud, fg_present_count_valid;
    /* ABI 8: requested minimum interval between rendered frames, before generation, in
       microseconds (zero is unlimited), and the refresh rate of the display showing the game in
       millihertz (zero when unknown). */
    uint32_t frame_limit_us;
    uint32_t display_refresh_mhz;
    /* ABI 9: active provider, saved provider, implemented provider IDs as bits.
       Zero is Off. GPU compatibility is checked at startup. */
    uint32_t fg_backend, fg_requested_backend, fg_backend_choices;
    int32_t fg_selection_result;
    /* ABI 10: super-resolution backend IDs the host can switch to, as bits (bit n is backend ID n,
       matching `backend`). Zero means the host offers no super resolution: the panel draws no
       enable toggle, backend or quality choice. Every host that has SR must send its mask. */
    uint32_t sr_backend_choices;
    /* ABI 11. Requested DLSS model, and whether this host implements selection. */
    uint32_t dlss_preset, dlss_preset_available;
    /* ABI 12. RTX 40 MFG unlock: 0 not applicable, 1 ready, 2 refused. */
    uint32_t fg_mfg_unlock_status;
    /* ABI 13. The engine owns input resolution; quality is informational. Zero preserves
       existing hosts' quality controls. */
    uint32_t sr_quality_locked;
    /* ABI 14. Host-defined options; zero draws no section. */
    uint32_t host_option_count;
    const rsf_overlay_host_option* host_options;
    /* ABI 15. Shared post-upscale sharpening. Zero availability hides controls. */
    uint32_t sharpening_available;
    uint32_t sharpening_mode;
    float sharpening_sharpness;
    uint32_t sharpening_mas;
    float sharpening_motion_sharpness;
    float sharpening_motion_threshold;
    float sharpening_motion_scale_limit;
    uint32_t sharpening_contrast_enabled;
    float sharpening_contrast;
    float sharpening_depth_scale;
    float sharpening_depth_bias;
    uint32_t sharpening_clamp_output;
    uint32_t sharpening_debug;
    /* ABI 16. Panel layout preferences, owned by the overlay and opaque to the host: send back
       the last `intent.ui_preferences` the host stored, or zero for the defaults. Hosts save it
       next to the FPS overlay switch. */
    uint32_t ui_preferences;
    /* ABI 17. Latency technology that owns pacing (0 none, 1 NVIDIA Reflex, 2 Intel XeLL, 3 AMD Anti-Lag 2, 4 AMD Vulkan Anti-Lag) and the
       frames it has actually paced. A rising count shows the SDK is running. */
    uint32_t latency_pacing_owner;
    uint32_t latency_reserved;
    uint64_t latency_paced_frames;
    /* ABI 18. Actual input receipts and notification routing, not unique SDK marker counts. */
    uint32_t pcl_available, pcl_reserved;
    uint64_t input_receipts[3];
    uint64_t pcl_routed, pcl_failed, pcl_unmatched;
    /* ABI 19. Bit n offers quality n for the active SR backend. */
    uint32_t sr_quality_choices;
    /* Last quality or enable edit, keyed by the panel's request ID. */
    uint32_t sr_change_id, sr_change_status;
    uint32_t saved_row_count;
    const rsf_overlay_saved_row* saved_rows;
    /* ABI 21. Why frame generation is not offered on this host (for example the presentation
       bridge was refused); null when it is offered or nothing is known. Borrowed for the call. */
    const char* fg_unavailable_reason;
    /* ABI 22. Ray reconstruction. Bit n of rr_choices: choice n exists; zero draws no section, for
       an engine that traces no rays. Bit n of rr_offered: this card and driver can run it. */
    uint32_t rr_choices, rr_offered;
    /* What is chosen, and the provider that took the last frame (zero: the game's denoiser). */
    uint32_t rr_requested, rr_effective;
    /* The model of DLSS ray reconstruction: zero is NVIDIA's choice, 4 to 6 are D, E and F. */
    uint32_t rr_dlss_preset;
    /* Values of the provider that runs. */
    uint32_t rr_option_count;
    const rsf_overlay_host_option* rr_options;
    /* What happens to the frame and why; then, by choice, why one is not offered. Borrowed for the
       call, null where there is nothing to say. */
    const char* rr_status;
    const char* rr_reasons[RSF_OVERLAY_RR_LIMIT];
} rsf_overlay_stats;

/* What the user asked for, this frame. A `*_changed` flag rather than a comparison against the
   previous value, so a caller can act once instead of every frame after a click. */
typedef struct rsf_overlay_intent {
    uint32_t struct_size;
    uint32_t quality_changed;
    rsf_overlay_quality quality;
    uint32_t enabled_changed;
    uint32_t enabled;
    /* The user asked for the current frame's inputs to be written out, which is how a picture gets
       checked rather than assumed. */
    uint32_t dump_requested;
    /* Appended in ABI 2, when the panel took over from the hotkeys.

       Each is a request made once, on the frame the user clicked, and none of them is a statement
       about what happened: the host decides, and says so through the stats and its refusal line.
       Start is separate from `enabled` because bringing a backend up and choosing to reconstruct
       are different acts, and the first can fail in ways the second cannot. */
    uint32_t start_requested;
    uint32_t debug_view_changed;
    uint32_t debug_view;
    uint32_t reinsert_changed;
    uint32_t reinsert;
    /* Apply the render scale below, as a percentage. Zero percent is not a request. */
    uint32_t scale_requested;
    uint32_t scale_percent;
    uint32_t capture_requested;
    /* Appended in ABI 3. */
    uint32_t jitter_changed;
    uint32_t jitter;
    uint32_t backend_changed;
    uint32_t backend;
    uint32_t fg_changed, fg_mode, fg_generated;
    uint32_t reflex_changed, reflex_mode;
    uint32_t performance_hud_changed, performance_hud;
    /* ABI 8. A fixed rendered-frame interval in microseconds, zero for Off,
       or RSF_OVERLAY_FRAME_LIMIT_VRR for a display-relative limit. */
    uint32_t frame_limit_changed, frame_limit_us;
    uint32_t fg_backend_changed, fg_backend;
    uint32_t dlss_preset_changed, dlss_preset;
    /* ABI 14. The user changed host option `host_option_index` to `host_option_value`. */
    uint32_t host_option_changed, host_option_index;
    int32_t host_option_value;
    /* ABI 15. Atomic snapshot of all sharpening controls. */
    uint32_t sharpening_changed;
    uint32_t sharpening_mode;
    float sharpening_sharpness;
    uint32_t sharpening_mas;
    float sharpening_motion_sharpness;
    float sharpening_motion_threshold;
    float sharpening_motion_scale_limit;
    uint32_t sharpening_contrast_enabled;
    float sharpening_contrast;
    float sharpening_depth_scale;
    float sharpening_depth_bias;
    uint32_t sharpening_clamp_output;
    uint32_t sharpening_debug;
    /* ABI 16. The close button or a tap outside the panel: hide it. */
    uint32_t close_requested;
    /* ABI 16. Store `ui_preferences` and send it back in the stats. */
    uint32_t ui_preferences_changed, ui_preferences;
    /* ABI 19. Nonzero for an SR quality or enable request. */
    uint32_t sr_change_id;
    uint32_t saved_action, saved_index;
    int32_t saved_value;
    /* ABI 22. Ray reconstruction: another choice, another DLSS model, or a value of rr_options. */
    uint32_t rr_changed, rr_choice;
    uint32_t rr_dlss_preset_changed, rr_dlss_preset;
    uint32_t rr_option_changed, rr_option_index;
    int32_t rr_option_value;
} rsf_overlay_intent;

/* Mouse buttons, as a bit field. */
#define RSF_OVERLAY_MOUSE_LEFT 0x1u
#define RSF_OVERLAY_MOUSE_RIGHT 0x2u
#define RSF_OVERLAY_MOUSE_MIDDLE 0x4u

typedef struct rsf_overlay_input {
    uint32_t struct_size;
    /* Physical pixels, in the presented image's coordinates. */
    float mouse_x;
    float mouse_y;
    uint32_t mouse_buttons;
    float scroll_delta;
    uint32_t display_width;
    uint32_t display_height;
    /* Seconds since the previous frame. egui uses it for animation, and a zero is survivable. */
    float delta_seconds;
    /* When zero, only the optional startup hint is drawn. Widget state survives. */
    uint32_t visible;
    /* Appended in ABI 5. Zero hides the hint; 0..1 controls its fade. No input is captured. */
    float startup_hint_alpha;
} rsf_overlay_input;

/* One vertex, in the layout egui produces: position in physical pixels, texture coordinate, and a
   premultiplied colour as RGBA bytes in a machine word. */
typedef struct rsf_overlay_vertex {
    float x;
    float y;
    float u;
    float v;
    uint32_t color;
} rsf_overlay_vertex;

typedef struct rsf_overlay_draw_call {
    uint32_t index_offset;
    uint32_t index_count;
    uint32_t vertex_offset;
    /* Scissor rectangle in physical pixels. egui relies on it, so a renderer that ignores this
       draws text spilling out of its panel. */
    uint32_t clip_x;
    uint32_t clip_y;
    uint32_t clip_width;
    uint32_t clip_height;
    /* Which texture to bind, matching an id from `rsf_overlay_texture_update`. */
    uint64_t texture_id;
} rsf_overlay_draw_call;

typedef struct rsf_overlay_draw_data {
    uint32_t struct_size;
    const rsf_overlay_vertex* vertices;
    uint32_t vertex_count;
    const uint32_t* indices;
    uint32_t index_count;
    const rsf_overlay_draw_call* calls;
    uint32_t call_count;
} rsf_overlay_draw_data;

/* A change to the overlay's texture atlas. The font atlas arrives as a full update on the first
   frame and as partial ones afterwards, so a renderer that only handles full updates will look
   correct until the moment a glyph is first used. */
typedef struct rsf_overlay_texture_update {
    uint64_t id;
    /* Where the patch goes in the destination texture, and how big it is. A full update has
       offsets of zero and dimensions equal to the whole texture. */
    uint32_t x;
    uint32_t y;
    uint32_t width;
    uint32_t height;
    /* Tightly packed RGBA bytes, width * height * 4 of them. Borrowed until the next call to
       `rsf_overlay_frame`. */
    const uint8_t* pixels;
    /* Whether the destination has to be created or recreated at this size before the patch. */
    uint32_t is_whole_texture;
} rsf_overlay_texture_update;

typedef struct rsf_overlay rsf_overlay;

/* Create the overlay. Returns null on an ABI mismatch or an allocation failure. */
rsf_overlay* rsf_overlay_create(uint32_t abi_version);
void rsf_overlay_destroy(rsf_overlay* overlay);

/* Lay out one frame.

   `draw_data` and `intent` are filled in. Both may be null if the caller wants only the other. The
   arrays in `draw_data` belong to the overlay and are valid until the next call to this function,
   so a renderer must consume them before the next frame rather than remember them. */
rsf_overlay_result rsf_overlay_frame(rsf_overlay* overlay, const rsf_overlay_input* input,
                                     const rsf_overlay_stats* stats,
                                     rsf_overlay_draw_data* draw_data,
                                     rsf_overlay_intent* intent);

/* Collect texture atlas changes produced by the last `rsf_overlay_frame`, and the ids of textures
   the overlay has finished with.

   Writes up to `max_updates` entries and returns how many were written. Call it after every frame:
   egui grows its atlas as glyphs are first used, so updates arrive long after startup. */
uint32_t rsf_overlay_texture_updates(rsf_overlay* overlay, rsf_overlay_texture_update* updates,
                                     uint32_t max_updates);
uint32_t rsf_overlay_textures_to_free(rsf_overlay* overlay, uint64_t* ids, uint32_t max_ids);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* RSF_OVERLAY_H */
