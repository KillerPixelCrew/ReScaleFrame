// SPDX-License-Identifier: MIT
// What FSR Ray Regeneration reads, from what an engine has, and its answer back in the engine's
// terms. The conventions are those of the FidelityFX SDK 2.4.0: docs/techniques/denoising.md and
// denoisers/include/ffx_denoiser.h.
cbuffer Frame : register(b0) {
    row_major float4x4 clipToPrevious;
    uint2 extent;
    float2 motionToUv;      // Engine's motion to previous minus current in UV.
    float2 jitter;          // Pixels.
    float2 jitterChange;    // Previous minus current, pixels.
    float4 projection;      // view_to_clip [10], [14], [11] and [15].
    float metres;
    float depthBound;       // Metres; what lies beyond is passed through.
    float radianceIn;
    float radianceOut;
    uint flags;
    uint3 unused;
};
static const uint DIFFUSE = 1, SPECULAR = 2;
static const uint DIFFUSE_HAS_ALBEDO = 4, SPECULAR_HAS_ALBEDO = 8;
static const uint DIFFUSE_DISTANCE_IN_ALPHA = 16, SPECULAR_DISTANCE_IN_ALPHA = 32;
static const uint ROUGHNESS_IN_NORMALS = 64, TRANSPARENCY = 128;
static const uint MOTION_WHOLE = 256, MOTION_JITTERED = 512, MOTION_DEPTH = 1024;
static const uint HISTORY = 2048;

static const float LARGEST = 65504.0;       // AMD: a ray that hit nothing, and FP16's largest.
static const float LEAST_ALBEDO = 0.01;     // Divided and multiplied by alike.
static const float OWN_MOTION = 0.05;       // Pixels off the camera's: the surface moves itself.
static const float SAME_SURFACE = 0.1;      // Share of the depth it may have come nearer by.

Texture2D<float> depthIn : register(t0);
Texture2D<float4> motionIn : register(t1);
Texture2D<float4> normalsIn : register(t2);
Texture2D<float> roughnessIn : register(t3);
Texture2D<float4> diffuseAlbedoIn : register(t4);
Texture2D<float4> specularAlbedoIn : register(t5);
Texture2D<float4> diffuseIn : register(t6);
Texture2D<float4> specularIn : register(t7);
Texture2D<float> diffuseDistanceIn : register(t8);
Texture2D<float> specularDistanceIn : register(t9);
Texture2D<float> transparencyIn : register(t10);
Texture2D<float> previousDepth : register(t11);

RWTexture2D<float> depthOut : register(u0);
RWTexture2D<float4> motionOut : register(u1);
RWTexture2D<float4> normalsOut : register(u2);
RWTexture2D<float4> diffuseAlbedoOut : register(u3);
RWTexture2D<float4> specularAlbedoOut : register(u4);
RWTexture2D<float4> diffuseOut : register(u5);
RWTexture2D<float4> specularOut : register(u6);
RWTexture2D<float4> diffuseClean : register(u7);
RWTexture2D<float4> specularClean : register(u8);

bool fits(float value) { return (asuint(value) & 0x7fffffffu) <= asuint(LARGEST); }
bool finite(float value) { return (asuint(value) & 0x7f800000u) != 0x7f800000u; }

// As in AMD's manual, except that a zero counts as positive: with sign() the direction (0, 0, -1)
// would be encoded as its opposite.
float2 octahedron(float3 n) {
    n.xy /= abs(n.x) + abs(n.y) + abs(n.z);
    float2 side = float2(n.x >= 0 ? 1 : -1, n.y >= 0 ? 1 : -1);
    if (n.z < 0) n.xy = (1 - abs(n.yx)) * side;
    return n.xy * 0.5 + 0.5;
}

float3 leastAlbedo(float3 albedo) { return max(albedo, LEAST_ALBEDO); }

float4 signalOf(float4 radiance, float3 albedo, bool hasAlbedo, float distance) {
    float3 value = radiance.rgb * radianceIn;
    if (hasAlbedo) value /= leastAlbedo(albedo);
    value.r = finite(value.r) ? clamp(value.r, 0, LARGEST) : 0;
    value.g = finite(value.g) ? clamp(value.g, 0, LARGEST) : 0;
    value.b = finite(value.b) ? clamp(value.b, 0, LARGEST) : 0;
    distance *= metres;
    bool hit = fits(distance) && distance >= 0;
    return float4(value, hit ? distance : LARGEST);
}

[numthreads(8, 8, 1)] void PrepareMain(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= extent)) return;
    int3 at = int3(id.xy, 0);
    float2 size = float2(extent);

    float device = depthIn.Load(at);
    float z = (projection.y - device * projection.w) / (device * projection.z - projection.x);
    float w = z * projection.z + projection.w;
    float side = projection.z > 0 ? 1 : -1;
    bool sky = !finite(z) || !(w > 0) || !(abs(z) * metres <= depthBound);
    float linearDepth = sky ? side * depthBound * 2 : z * metres;
    depthOut[id.xy] = linearDepth;

    // Where the point was if it stands still, and how deep.
    float2 ndc = ((float2(id.xy) + 0.5 - jitter) / size - 0.5) * float2(2, -2);
    float4 before = mul(float4(ndc, device, 1), clipToPrevious);
    bool known = before.w > 0 && finite(before.w);
    float2 camera = known ? (before.xy / before.w - ndc) * float2(0.5, -0.5) : 0;
    if (!fits(camera.x) || !fits(camera.y)) { camera = 0; known = false; }
    float change = known && !sky ? ((before.w * w - projection.w) / projection.z - z) * metres : 0;

    float4 raw = motionIn.Load(at);
    float2 motion = raw.xy * motionToUv;
    bool given = fits(motion.x) && fits(motion.y) && ((flags & MOTION_WHOLE) || any(raw.xy != 0));
    if (!given) motion = camera;
    else if (flags & MOTION_JITTERED) motion -= jitterChange / size;
    if (flags & MOTION_DEPTH) {
        float told = raw.z * metres;
        if (given && !sky && fits(told)) change = told;
    } else if ((flags & HISTORY) && given && !sky && any(abs(motion - camera) * size > OWN_MOTION)) {
        // It moves itself. What was at its place is the same surface if it is about as deep.
        float2 from = float2(id.xy) + 0.5 + motion * size + jitterChange;
        if (all(from >= 0) && all(from < size)) {
            float was = previousDepth.Load(int3(from, 0));
            if (abs(was - linearDepth) <= SAME_SURFACE * abs(linearDepth)) change = was - linearDepth;
        }
    }
    motionOut[id.xy] = float4(motion, fits(change) ? change : 0, 0);

    float4 normal = normalsIn.Load(at);
    float roughness = (flags & ROUGHNESS_IN_NORMALS) ? normal.a : roughnessIn.Load(at);
    float length2 = dot(normal.xyz, normal.xyz);
    float3 direction = length2 > 1e-8 && finite(length2) ? normal.xyz * rsqrt(length2) : float3(0, 0, 1);
    // Four materials that are not mixed with each other; glass and water are the second.
    bool pane = (flags & TRANSPARENCY) && transparencyIn.Load(at) > 0.5;
    normalsOut[id.xy] = float4(octahedron(direction), saturate(roughness), pane ? 1.0 / 3.0 : 0);

    if (flags & DIFFUSE) {
        float3 albedo = diffuseAlbedoIn.Load(at).rgb;
        float4 radiance = diffuseIn.Load(at);
        float distance = (flags & DIFFUSE_DISTANCE_IN_ALPHA) ? radiance.a : diffuseDistanceIn.Load(at);
        diffuseAlbedoOut[id.xy] = float4(sqrt(saturate(albedo)), 0);
        diffuseOut[id.xy] = signalOf(radiance, albedo, (flags & DIFFUSE_HAS_ALBEDO) != 0, distance);
        diffuseClean[id.xy] = 0;
    }
    if (flags & SPECULAR) {
        float3 albedo = specularAlbedoIn.Load(at).rgb;
        float4 radiance = specularIn.Load(at);
        float distance = (flags & SPECULAR_DISTANCE_IN_ALPHA) ? radiance.a : specularDistanceIn.Load(at);
        specularAlbedoOut[id.xy] = float4(sqrt(saturate(albedo)), 0);
        specularOut[id.xy] = signalOf(radiance, albedo, (flags & SPECULAR_HAS_ALBEDO) != 0, distance);
        specularClean[id.xy] = 0;
    }
}

// The same root signature with other textures in its table.
Texture2D<float4> diffuseDone : register(t0);
Texture2D<float4> specularDone : register(t1);
RWTexture2D<float4> diffuseBack : register(u0);
RWTexture2D<float4> specularBack : register(u1);

float4 answer(float3 clean, float3 albedo, bool hasAlbedo) {
    return float4(clean * radianceOut * (hasAlbedo ? leastAlbedo(albedo) : 1), 1);
}

[numthreads(8, 8, 1)] void FinishMain(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= extent)) return;
    int3 at = int3(id.xy, 0);
    if (flags & DIFFUSE)
        diffuseBack[id.xy] = answer(diffuseDone.Load(at).rgb, diffuseAlbedoIn.Load(at).rgb,
            (flags & DIFFUSE_HAS_ALBEDO) != 0);
    if (flags & SPECULAR)
        specularBack[id.xy] = answer(specularDone.Load(at).rgb, specularAlbedoIn.Load(at).rgb,
            (flags & SPECULAR_HAS_ALBEDO) != 0);
}
