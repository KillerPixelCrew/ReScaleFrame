/* SPDX-License-Identifier: MIT */
#pragma once
#include <rescaleframe/runtime.h>
#include <stdint.h>
/* STUAA, the Runtime's own temporal upscaler and antialiasing (docs/stuaa.md). Its options hold
   for the process, whichever host runs it; the overlay shows and saves them. */
#define RSF_STUAA_ABI_VERSION 1u
/* How many frames are kept. Each is kept on its own, so memory and time grow with them, and what
   is wrong in one is gone after as many frames. Zero is the Runtime's choice: 8 at full size,
   16 when upscaling. */
#define RSF_STUAA_FRAMES_AUTO 0u
#define RSF_STUAA_FRAMES_MIN 4u
#define RSF_STUAA_FRAMES_MAX 16u
typedef struct rsf_stuaa_options {
    uint32_t struct_size, abi_version;
    uint32_t frames;
    /* Nonzero keeps the colours in 64 bits a pixel in place of 32, for a third more memory. */
    uint32_t wide_color;
    /* Nonzero shows how many kept frames each pixel has in place of the picture: red one, green
       all. White are edges that move over something else. */
    uint32_t debug;
} rsf_stuaa_options;
#ifdef __cplusplus
extern "C" {
#endif
/* Thread safe. They apply at the next evaluation; another number of frames or another format
   starts without a history. Nothing is saved: that is the overlay's. */
RSF_RUNTIME_API int32_t rsf_stuaa_set_options(const rsf_stuaa_options* options);
RSF_RUNTIME_API int32_t rsf_stuaa_get_options(rsf_stuaa_options* options);
#ifdef __cplusplus
}
#endif
