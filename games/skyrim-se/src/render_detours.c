/* SPDX-License-Identifier: MIT */
/* Typed native render continuations and foreign exception guards (rescaleframe/foreign_guard.h:
   foreign C++ exceptions only; access violations and other faults still propagate).
   Activity and TAA restore scopes use __try/__finally where C++ destructors closed them on unwind. */
#include <rescaleframe/game_api.h>
#include <windows.h>
#include "cpu_call.h"
#include "observer_platform.h"
#include "postprocess_platform.h"
#include "render_observer_platform.h"
#include <rescaleframe/d3d11_host.h>

#if !defined(_MSC_VER)
#error "Foreign C++ exception containment needs MSVC structured exception handling"
#endif
#include <intrin.h>
#include <rescaleframe/foreign_guard.h>

bool rsf_skyrim_resolution_controls(uintptr_t state);
void rsf_skyrim_observer_enter(void);
void rsf_skyrim_observer_leave(void);

bool rsf_skyrim_render_pass_guarded(const rsf_game_host_services* host, void* context,
    const rsf_game_render_pass* pass, uint32_t begin)
{
    RSF_FOREIGN_TRY {
        host->render_pass(host->user, context, pass, begin);
        return true;
    } RSF_FOREIGN_CATCH {
        return false;
    }
}

int32_t rsf_skyrim_upscale_guarded(const rsf_game_host_services* host, void* context,
    const rsf_game_render_pass* pass)
{
    RSF_FOREIGN_TRY {
        return host->process_upscale(host->user, context, pass);
    } RSF_FOREIGN_CATCH {
        return RSF_ERROR_NOT_READY;
    }
}

int32_t rsf_skyrim_auxiliary_evaluate_guarded(uintptr_t address, void* user, void* context,
    const rsf_d3d11_auxiliary_pass* pass)
{
    typedef int32_t (*evaluate_fn)(void*, void*, const rsf_d3d11_auxiliary_pass*);
    RSF_FOREIGN_TRY { return ((evaluate_fn)address)(user, context, pass); }
    RSF_FOREIGN_CATCH { return RSF_ERROR_NOT_READY; }
}

int32_t rsf_skyrim_auxiliary_restore_guarded(uintptr_t address, void* user,
    const rsf_d3d11_auxiliary_scope* scope)
{
    typedef int32_t (*restore_fn)(void*, const rsf_d3d11_auxiliary_scope*);
    RSF_FOREIGN_TRY { return ((restore_fn)address)(user, scope); }
    RSF_FOREIGN_CATCH { return RSF_ERROR_NOT_READY; }
}

bool rsf_skyrim_render_config_guarded(const rsf_game_host_services* host, rsf_game_render_config* config)
{
    RSF_FOREIGN_TRY {
        (void)host->render_config(host->user, config);
        return true;
    } RSF_FOREIGN_CATCH {
        return false;
    }
}

/* Keep CS's extra fourth argument and its fifth stack byte in the native signature. */
typedef uintptr_t (*process_main_fn)(void*, uint32_t, uint32_t, uintptr_t, uint8_t);
typedef void (*update_jitter_fn)(void*);
typedef uintptr_t (*renderer_end_fn)(void);
typedef void (*upload_frame_fn)(void*, uint8_t);

/* The activity counter must drop even when the engine continuation raises. */
#define RSF_OBSERVER_ACTIVITY_TRY rsf_skyrim_observer_enter(); RSF_FOREIGN_TRY {
#define RSF_OBSERVER_ACTIVITY_END } RSF_FOREIGN_FINALLY { rsf_skyrim_observer_leave(); }

// Stack-owned only while the corresponding native processor or scaler is running.
static __declspec(thread) const rsf_game_render_pass* late_colour;
typedef struct { const rsf_game_render_pass* pass; uint32_t source; uint32_t dest; } scale_call;
static __declspec(thread) scale_call scale;

uint32_t rsf_skyrim_observe_scale(void* effect, uint32_t source, uint32_t dest, uint8_t full)
{
    const scale_call previous = scale;
    const uintptr_t caller = (uintptr_t)_ReturnAddress();
    uint32_t result = 0;
    RSF_OBSERVER_ACTIVITY_TRY
        const scale_call current = {late_colour && dest == 0 && full && rsf_skyrim_main_scale(caller) ? late_colour : NULL, source, dest};
        scale = current;
        RSF_FOREIGN_TRY {
            result = ((uint32_t (*)(void*, uint32_t, uint32_t, uint8_t))
                rsf_skyrim_observer_original(RSF_SKYRIM_OBSERVER_SCALE))(effect, source, dest, full);
        } RSF_FOREIGN_FINALLY { scale = previous; }
    RSF_OBSERVER_ACTIVITY_END
    return result;
}

uintptr_t rsf_skyrim_observe_scale_draw(void* shader, void* geometry)
{
    const uintptr_t caller = (uintptr_t)_ReturnAddress();
    uintptr_t result = 0;
    RSF_OBSERVER_ACTIVITY_TRY
        const scale_call current = scale;
        bool replaced = false;
        if (current.pass && current.pass == late_colour) {
            scale.pass = NULL;
            RSF_FOREIGN_TRY { replaced = rsf_skyrim_resolved_colour(current.pass, caller, current.source, current.dest); }
            RSF_FOREIGN_FINALLY { scale = current; }
        }
        if (!replaced) {
            result = ((uintptr_t (*)(void*, void*))rsf_skyrim_observer_original(RSF_SKYRIM_OBSERVER_SCALE_DRAW))(shader, geometry);
        }
    RSF_OBSERVER_ACTIVITY_END
    return result;
}

uintptr_t rsf_skyrim_observe_process(void* manager, uint32_t input, uint32_t output, uintptr_t argument4,
    uint8_t argument5)
{
    const uintptr_t caller = (uintptr_t)_ReturnAddress();
    rsf_skyrim_taa_receipt receipt = {0};
    rsf_game_render_pass late = {0};
    const rsf_game_render_pass* previous = late_colour;
    uintptr_t result = 0;
    volatile bool entered_original = false, returned = false;
    RSF_OBSERVER_ACTIVITY_TRY
        RSF_FOREIGN_TRY {
            const rsf_skyrim_cs_hdr_call call = {caller, (uintptr_t)manager, argument4, input, output, argument5};
            late_colour = NULL;
            rsf_skyrim_postprocess_prepare(&call, &receipt, &late);
            late_colour = late.struct_size ? &late : NULL;
            rsf_skyrim_processor_boundary(&receipt, 0);
            entered_original = true;
            result = ((process_main_fn)rsf_skyrim_observer_original(RSF_SKYRIM_OBSERVER_PROCESS))(
                manager, input, output, argument4, argument5);
            returned = true;
            if (late_colour && late.camera.render_width == late.camera.output_width && late.camera.render_height == late.camera.output_height)
                (void)rsf_skyrim_resolved_colour(&late, 0, output, output);
        } RSF_FOREIGN_FINALLY {
            late_colour = previous;
            if (entered_original) rsf_skyrim_processor_boundary(&receipt, returned ? 1u : 2u);
            rsf_skyrim_postprocess_restore(&receipt);
        }
    RSF_OBSERVER_ACTIVITY_END
    return result;
}

void rsf_skyrim_observe_jitter(void* state)
{
    RSF_OBSERVER_ACTIVITY_TRY
        ((update_jitter_fn)rsf_skyrim_observer_original(RSF_SKYRIM_OBSERVER_JITTER))(state);
        rsf_skyrim_render_jitter_observed((uintptr_t)state);
    RSF_OBSERVER_ACTIVITY_END
}

void rsf_skyrim_observe_resolution(void* state)
{
    RSF_OBSERVER_ACTIVITY_TRY
        if (!rsf_skyrim_resolution_controls((uintptr_t)state))
            ((update_jitter_fn)rsf_skyrim_observer_original(RSF_SKYRIM_OBSERVER_RESOLUTION))(state);
    RSF_OBSERVER_ACTIVITY_END
}

uintptr_t rsf_skyrim_observe_end(void)
{
    rsf_game_host_services host = {0};
    uintptr_t result = 0;
    RSF_OBSERVER_ACTIVITY_TRY
        rsf_skyrim_render_end_enter(&host);
        result = ((renderer_end_fn)rsf_skyrim_observer_original(RSF_SKYRIM_OBSERVER_END))();
        rsf_skyrim_render_end_leave(&host);
    RSF_OBSERVER_ACTIVITY_END
    return result;
}

void rsf_skyrim_observe_upload(void* renderer, uint8_t flags)
{
    rsf_skyrim_upload_observation observation = {0};
    RSF_OBSERVER_ACTIVITY_TRY
        const bool uploading = rsf_skyrim_render_upload_enter((uintptr_t)renderer, &observation);
        ((upload_frame_fn)rsf_skyrim_observer_original(RSF_SKYRIM_OBSERVER_UPLOAD))(renderer, flags);
        if (uploading) rsf_skyrim_render_upload_leave(&observation, flags);
    RSF_OBSERVER_ACTIVITY_END
}

bool rsf_skyrim_host_create_guarded(uintptr_t address, const rsf_d3d11_host_setup* setup,
    rsf_game_host_services* services, int32_t* result)
{
    RSF_FOREIGN_TRY {
        *result = ((int32_t (*)(const rsf_d3d11_host_setup*, rsf_game_host_services*))address)(setup, services);
        return true;
    } RSF_FOREIGN_CATCH {
        return false;
    }
}

bool rsf_skyrim_host_active_guarded(uintptr_t address, void* user, uint32_t active, int32_t* result)
{
    RSF_FOREIGN_TRY {
        *result = ((int32_t (*)(void*, uint32_t))address)(user, active);
        return true;
    } RSF_FOREIGN_CATCH {
        return false;
    }
}
