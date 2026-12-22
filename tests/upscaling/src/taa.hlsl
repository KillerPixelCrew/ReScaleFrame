// SPDX-License-Identifier: MIT
// The baseline the other methods are compared with: one accumulated picture, a tenth of the new
// frame a time, held to the colours around the pixel (variance clipping), as many games have it.
// It upscales by weighing the new samples by their distance to the output pixel.
cbuffer Taa : register(b0) {
    float2 render, output, jitter;
    uint reset; float unused;
};
Texture2D<float4> color : register(t0);
Texture2D<float> depth : register(t1);
Texture2D<float2> motion : register(t2);
Texture2D<float4> history : register(t3);
RWTexture2D<float4> result : register(u0);
RWTexture2D<float4> kept : register(u1);
SamplerState linearClamp : register(s0);

float3 squeeze(float3 c) { return c / (1 + max(c.r, max(c.g, c.b))); }
float3 spread(float3 c) { return c / max(1 - max(c.r, max(c.g, c.b)), 1e-3); }

float3 cubic(float2 uv) {
    float2 p = uv * output, c = floor(p - 0.5) + 0.5, f = p - c;
    float2 w0 = f * (-0.5 + f * (1 - 0.5 * f)), w1 = 1 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2 - 1.5 * f)), w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2;
    float2 t0 = (c - 1) / output, t3 = (c + 2) / output, t12 = (c + w2 / w12) / output;
    float4 sum = 0;
    sum += float4(history.SampleLevel(linearClamp, float2(t12.x, t0.y), 0).rgb, 1) * w12.x * w0.y;
    sum += float4(history.SampleLevel(linearClamp, float2(t0.x, t12.y), 0).rgb, 1) * w0.x * w12.y;
    sum += float4(history.SampleLevel(linearClamp, t12, 0).rgb, 1) * w12.x * w12.y;
    sum += float4(history.SampleLevel(linearClamp, float2(t3.x, t12.y), 0).rgb, 1) * w3.x * w12.y;
    sum += float4(history.SampleLevel(linearClamp, float2(t12.x, t3.y), 0).rgb, 1) * w12.x * w3.y;
    return max(sum.rgb / sum.a, 0);
}

[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(output))) return;
    float2 uv = (id.xy + 0.5) / output;
    float2 place = uv * render + jitter; // in the jittered raster
    int2 middle = int2(floor(place));
    float3 sum = 0, mean = 0, square = 0;
    float weights = 0, best = 0, nearest = -1;
    int2 from = middle;
    for (int i = 0; i < 9; i++) {
        int2 p = clamp(middle + int2(i % 3, i / 3) - 1, 0, int2(render) - 1);
        float3 c = squeeze(max(color[p].rgb, 0));
        float2 off = (p + 0.5 - place) * output / render;
        float w = exp(-dot(off, off) * 1.1);
        sum += c * w; weights += w; best = max(best, w);
        mean += c; square += c * c;
        float d = depth[p];
        if (d > nearest) { nearest = d; from = p; }
    }
    float3 now = weights > 1e-4 ? sum / weights : squeeze(max(color[clamp(middle, 0, int2(render) - 1)].rgb, 0));
    mean /= 9;
    float3 spreadOf = sqrt(max(square / 9 - mean * mean, 0)) * 1.25;
    float2 old = uv - motion[from];
    float3 shown = now;
    if (!reset && all(old > 0) && all(old < 1)) {
        float3 was = clamp(squeeze(cubic(old)), mean - spreadOf, mean + spreadOf);
        shown = lerp(was, now, max(0.1 * best, 0.02));
    }
    float4 c = float4(spread(shown), 1);
    result[id.xy] = c;
    kept[id.xy] = c;
}
