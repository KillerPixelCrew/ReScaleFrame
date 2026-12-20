/* SPDX-License-Identifier: MIT */
#pragma once
#include <rescaleframe/game_frame.h>
#include <rescaleframe/runtime.h>
#include <rescaleframe/backend.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Late frame warp on Direct3D 12: right before a picture is presented it is moved to the newest
   view the engine knows of, so that input sampled after the frame was simulated is still seen.

   The engine calls rsf_frame_warp12_record once for every frame it presents, after the scene is
   complete and before any interface goes over it, and rsf_frame_warp12_submitted when that list
   is with the queue. It reports where the camera is now; whether and how the picture is moved,
   and what frame generation is told of it, is decided here.

   Generation sees a warped frame as if it had been rendered from the newest view: picture,
   depth, motion and camera all belong to that view. */
#define RSF_FRAME_WARP12_ABI_VERSION 1u

typedef uint32_t rsf_frame_warp_backend;
#define RSF_FRAME_WARP_AUTO 0u
/* Reprojection by depth, on every Direct3D 12 card. */
#define RSF_FRAME_WARP_REPROJECTION 1u
/* NVIDIA Reflex 2 Frame Warp. No public SDK documents how it is called, so it is never started;
   this names its place. */
#define RSF_FRAME_WARP_NVIDIA 2u

/* Why a picture stayed where it was, or why a backend cannot be had. */
typedef uint32_t rsf_frame_warp_reason;
#define RSF_FRAME_WARP_OK 0u
#define RSF_FRAME_WARP_STILL 1u               /* The newest view is the rendered one. */
#define RSF_FRAME_WARP_RESET 2u               /* The record marks a cut. */
#define RSF_FRAME_WARP_TOO_FAR 3u             /* More would be uncovered than can be hidden. */
#define RSF_FRAME_WARP_BUSY 4u                /* Every recording slot is still with the card. */
#define RSF_FRAME_WARP_UNSUPPORTED_INPUT 5u   /* A format, size or projection it cannot take. */
#define RSF_FRAME_WARP_FAILED 6u              /* The device refused an object. */
#define RSF_FRAME_WARP_RUNTIME_MISSING 7u     /* The vendor's library is not there. */
#define RSF_FRAME_WARP_INTERFACE_NOT_PUBLIC 8u /* It is there and nobody may say how to call it. */
#define RSF_FRAME_WARP_UNKNOWN_BACKEND 9u

typedef struct rsf_frame_warp12_frame {
    uint32_t struct_size, abi_version;
    rsf_frame_warp_backend backend;
    /* Non-zero hands the frame to generation as well, in place of rsf_fg12_capture and
       rsf_fg12_hudless: warped or as it is. */
    uint32_t generate;
    /* The camera the picture was rendered with. view_to_clip, the sizes and, for generation,
       clip_to_previous_clip describe it; perspective projections only. */
    const rsf_frame_record* record;
    /* The finished scene, warped in place. It needs no flag for unordered access and returns in
       picture_state. picture_format is a typed format of its family. */
    void* picture;
    uint32_t picture_state, picture_format;
    /* Both in NON_PIXEL_SHADER_RESOURCE, their first render_width x render_height texels used.
       Motion may be null without generation. The scale turns it into render pixels, from this
       frame to the one before. */
    void* depth;
    void* motion;
    float motion_scale_x, motion_scale_y;
    /* Row major, vectors as rows: a point of the rendered view's space to the newest view's. A
       rotation, and a translation where the engine can vouch for one. */
    float view_to_newest_view[16];
    /* What is closer than this moves with the camera and stays where it is on the screen, such as
       held objects in first person. In the view's unit of length; zero for nothing. */
    float attached_distance;
} rsf_frame_warp12_frame;

typedef struct rsf_frame_warp12_result {
    uint32_t struct_size;
    uint32_t warped;
    rsf_frame_warp_reason reason;
    /* How far the middle of the picture moved, in output pixels, for what is far away. */
    float moved_x, moved_y;
    /* The share of the picture's width and height that was uncovered at its edges and is hidden
       by stretching the band beside them. */
    float uncovered_x, uncovered_y;
} rsf_frame_warp12_result;

/* Whether a backend can be had. vendor_directory_utf8 may be null. */
RSF_RUNTIME_API rsf_frame_warp_reason rsf_frame_warp12_backend(rsf_frame_warp_backend backend,
    const char* vendor_directory_utf8);
/* Anything but RSF_BACKEND_OK is a malformed call and records nothing. A picture that was left
   alone is no error: the result says why. */
RSF_RUNTIME_API rsf_backend_result rsf_frame_warp12_record(void* command_list,
    const rsf_frame_warp12_frame* frame, rsf_frame_warp12_result* result);
/* The list of the last record is with this queue. Every recorded list has to be submitted, in the
   order of recording and to one direct queue. */
RSF_RUNTIME_API void rsf_frame_warp12_submitted(void* command_queue);
#ifdef __cplusplus
}
#endif
