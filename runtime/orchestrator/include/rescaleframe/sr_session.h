/* SPDX-License-Identifier: MIT */
#ifndef RSF_SR_SESSION_H
#define RSF_SR_SESSION_H
#include <rescaleframe/backend.h>
#include <rescaleframe/runtime.h>
#ifdef __cplusplus
extern "C" {
#endif
/* 2: rsf_sr_open_desc grew inside the setup. */
#define RSF_SR_SESSION_ABI_VERSION 2u
typedef uint32_t rsf_sr_backend;
#define RSF_SR_NONE 0u
#define RSF_SR_DLSS 1u
#define RSF_SR_FSR2 2u
#define RSF_SR_FSR3 3u
#define RSF_SR_FSR4 4u
#define RSF_SR_XESS 5u
/* Engine spatial upscale: no jitter, no history. */
#define RSF_SR_SPATIAL 6u
/* Settings value, not a backend: let the host choose per GPU. Never reaches a session. */
#define RSF_SR_AUTO 7u
/* The Runtime's own upscaler and antialiasing (stuaa_settings.h); needs no vendor file. */
#define RSF_SR_STUAA 8u
/* What a host passes as its SR choices when it has no limit of its own: every backend id and Auto.
   The Runtime offers the ones this GPU, this package and the host's engine scaler serve. */
#define RSF_SR_CHOICES_ALL                                                                         \
    ((1u << RSF_SR_DLSS) | (1u << RSF_SR_FSR2) | (1u << RSF_SR_FSR3) | (1u << RSF_SR_FSR4) |       \
     (1u << RSF_SR_XESS) | (1u << RSF_SR_SPATIAL) | (1u << RSF_SR_AUTO) |                      \
     (1u << RSF_SR_STUAA))

typedef struct rsf_sr_session rsf_sr_session;
typedef struct rsf_sr_session_setup {
    uint32_t struct_size;
    uint32_t abi_version;
    rsf_sr_open_desc open;
    /* One directory per family permits SDK releases to coexist. Strings are copied at create. */
    const char* fsr2_directory_utf8;
    const char* fsr3_directory_utf8;
    const char* fsr4_directory_utf8;
    const char* xess_directory_utf8;
} rsf_sr_session_setup;
typedef struct rsf_sr_session_status {
    uint32_t struct_size;
    rsf_sr_backend requested;
    rsf_sr_backend effective;
    rsf_quality quality;
    rsf_backend_result last_switch_result;
    rsf_backend_result last_frame_result;
    uint32_t render_width;
    uint32_t render_height;
    uint64_t frames_evaluated;
    uint64_t frames_refused;
    uint64_t version_id;
    char version_name[128];
} rsf_sr_session_status;

/* All operations run on the graphics owner thread. A settings UI queues requests to that thread.
   Device and command context remain caller-owned and outlive the session. The caller must finish
   submitted GPU work before switch, resize, or destroy. No game identifiers or hooks enter here. */
RSF_RUNTIME_API rsf_backend_result rsf_sr_session_create(const rsf_sr_session_setup* setup,
                                                        rsf_sr_session** out);
/* Prepare and plan the replacement before committing. A refusal preserves the current session.
   NONE releases the active backend. Every successful change resets the next evaluated history. */
RSF_RUNTIME_API rsf_backend_result rsf_sr_session_select(rsf_sr_session* session,
                                                         rsf_sr_backend backend, rsf_quality quality,
                                                         uint64_t version_id);
/* Exposure policy is a context creation flag. Prepare a replacement before committing;
   refusal preserves the previous context. Caller completes submitted GPU work first. */
RSF_RUNTIME_API rsf_backend_result rsf_sr_session_set_auto_exposure(rsf_sr_session* session,
                                                                    uint32_t enabled);
RSF_RUNTIME_API rsf_backend_result rsf_sr_session_evaluate(rsf_sr_session* session,
                                                           void* command_context,
                                                           const rsf_sr_frame* frame);
/* One throwaway dispatch on the active backend, so that a vendor that builds pipelines lazily at its
   first dispatch (FSR4 spends tens of seconds there on a cold driver cache) does so here and not on
   the first frame that matters. `frame` is validated like an evaluate's. Nothing is counted: no
   frame id is consumed and the status is unchanged. The next real evaluate starts without history.
   Not an evaluate: nothing else may use the session while this runs. */
RSF_RUNTIME_API rsf_backend_result rsf_sr_session_warm_up(rsf_sr_session* session,
                                                          void* command_context,
                                                          const rsf_sr_frame* frame);
RSF_RUNTIME_API rsf_backend_result rsf_sr_session_get_status(const rsf_sr_session* session,
                                                             rsf_sr_session_status* status);
RSF_RUNTIME_API void rsf_sr_session_destroy(rsf_sr_session* session);
#ifdef __cplusplus
}
#endif
#endif
