// SPDX-License-Identifier: MIT
#pragma once
#include <rescaleframe/game_renderer.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// The direct Skyrim call and the Community Shaders HDR wrapper share this call shape.
typedef struct rsf_skyrim_cs_hdr_call {
    uintptr_t caller, manager, argument4;
    uint32_t input, output;
    uint8_t argument5;
} rsf_skyrim_cs_hdr_call;
typedef struct rsf_skyrim_taa_receipt {
    uintptr_t manager, taa;
    uint8_t enabled;
    uint64_t trace_frame;
} rsf_skyrim_taa_receipt;

_Static_assert(sizeof(rsf_skyrim_cs_hdr_call) == 40 && offsetof(rsf_skyrim_cs_hdr_call, argument5) == 32,
    "Skyrim HDR call layout");
_Static_assert(sizeof(rsf_skyrim_taa_receipt) == 32 && offsetof(rsf_skyrim_taa_receipt, enabled) == 16,
    "Skyrim TAA receipt layout");

void rsf_skyrim_postprocess_prepare(const rsf_skyrim_cs_hdr_call*, rsf_skyrim_taa_receipt*, rsf_game_render_pass* late);
bool rsf_skyrim_main_scale(uintptr_t caller);
bool rsf_skyrim_resolved_colour(const rsf_game_render_pass*, uintptr_t draw_caller, uint32_t source, uint32_t dest);
void rsf_skyrim_processor_boundary(const rsf_skyrim_taa_receipt*, uint32_t);
void rsf_skyrim_postprocess_restore(const rsf_skyrim_taa_receipt*);
