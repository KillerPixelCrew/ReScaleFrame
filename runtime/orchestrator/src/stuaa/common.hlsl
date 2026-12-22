// SPDX-License-Identifier: MIT
// What the passes of STUAA share. docs/stuaa.md has the method and the measurements behind the
// numbers here.
cbuffer Stuaa : register(b0) {
    uint2 render, output;   // the frame's size and the picture's
    float2 motionScale;     // from the stored motion to pixels of the frame, before minus now
    float preExposure;
    float invNear, invFar;
    uint flags;             // see below
    uint newest, count;     // the slice of this frame, and how many slices hold a frame
    uint slices, turn;
    float2 unused;
    float4 frames[16];      // this one and those before it: jitter, size
};
#define INVERTED 1
#define HAS_EXPOSURE 2
#define HAS_REACTIVE 4
#define HAS_TRANSPARENCY 8
#define SHOW_COUNT 16
#define HAS_IGNORE 32
#define COMPACT 64

// Vulkan wants the format of what is written, and core Vulkan has none of 11 and 10 bits: there the
// packed colours (PACKED) are packed here, from the halves they are cut from.
#ifdef VULKAN
#define FORMAT(f) [[vk::image_format(f)]]
#else
#define FORMAT(f)
#endif
// 11, 11 and 10 bits as DXGI_FORMAT_R11G11B10_FLOAT has them, rounded to the nearest. Drivers differ
// in how they round, so both APIs keep what comes out here.
uint packBits(float3 c) {
    uint3 h = f32tof16(min(c, 63488));
    return (h.r + 8) >> 4 | (h.g + 8) >> 4 << 11 | (h.b + 16) >> 5 << 22;
}
float3 unpackBits(uint v) {
    return f16tof32(uint3((v & 0x7ff) << 4, (v >> 11 & 0x7ff) << 4, v >> 22 << 5));
}
#ifdef PACKED
#define KEPT uint
#define KEPT_FORMAT "r32ui"
uint packColor(float3 c) { return packBits(c); }
float3 unpackColor(uint v) { return unpackBits(v); }
#else
#define KEPT float4
#define KEPT_FORMAT "rgba16f"
float4 packColor(float3 c) { return float4(c, 1); }
float3 unpackColor(float4 v) { return v.rgb; }
#endif

Texture2D<float> exposureIn : register(t3);

// Stored in place of a motion that is none.
static const float BROKEN = 30000;
// How far samples of one surface may be apart in nearness, beside what its slope explains.
static const float DEPTH_SLACK = 0.015;

// Brings a kept colour, which is without pre-exposure, to a brightness where 1 is about white.
float gainOf() {
    float gain = (flags & HAS_EXPOSURE) ? exposureIn[int2(0, 0)] : preExposure;
    return isfinite(gain) && gain > 0 ? gain : preExposure;
}
float peak(float3 c) { return max(c.r, max(c.g, c.b)); }
float3 usable(float3 c) { return any(isnan(c)) || any(isinf(c)) ? 0 : max(c, 0); }

// One over the view depth. On a plane it changes evenly over the picture, so how much it may differ
// between samples of one surface follows from its slope there.
float nearness(float d) {
    if (!(flags & INVERTED)) d = 1 - d;
    return lerp(invFar, invNear, saturate(d));
}
float slackOf(float near[9]) {
    float slope = min(abs(near[3] - near[4]), abs(near[5] - near[4])) + min(abs(near[1] - near[4]), abs(near[7] - near[4]));
    return min(slope, near[4] * 0.1) * 1.5 + near[4] * DEPTH_SLACK;
}

// What a kept sample knows of its surface.
struct Facts {
    float2 moved;   // to its place in the frame before, in pixels of its frame
    float near;
    float mean;     // brightness of the surface around it, b / (1 + b)
    float spread;   // and how much that varies
    float react;    // how little the past is worth here
    bool even;      // no other surface shows in the samples next to it
};
uint4 packed(Facts f) {
    return uint4(f32tof16(f.moved), f32tof16(f.near),
        uint(saturate(f.mean) * 255 + 0.5) | uint(saturate(f.spread * 2) * 15 + 0.5) << 8 | uint(saturate(f.react) * 7 + 0.5) << 12 | (f.even ? 0x8000 : 0));
}
Facts unpacked(uint4 v) {
    Facts f;
    f.moved = f16tof32(v.xy);
    f.near = f16tof32(v.z);
    f.mean = (v.w & 255) / 255.0;
    f.spread = (v.w >> 8 & 15) / 30.0;
    f.react = (v.w >> 12 & 7) / 7.0;
    f.even = (v.w & 0x8000) != 0;
    return f;
}
