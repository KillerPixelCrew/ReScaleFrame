// SPDX-License-Identifier: MIT
// STAA as it was made for VulkanStory, at full size: seven frames kept each on its own, all of
// them moved along with the picture (and so filtered) every frame, their plain mean shown with the
// new one. Written anew here from how it works, to measure what STUAA does otherwise.
// CUBIC: 16 single reads, 9 filtered reads that give the same, or 5 that leave the corners out.
cbuffer Staa : register(b0) { float2 size, jitter; uint reset; float3 unused; };
Texture2D<float4> color : register(t0);
Texture2D<float> depth : register(t1);
Texture2D<float2> motion : register(t2);
Texture2D<float> oldDepth : register(t3);
Texture2D<float> oldCount : register(t4);
Texture2D<float4> old[7] : register(t5);
Texture2D<float4> moved[4] : register(t12);
SamplerState linearClamp : register(s0);

float4 cubic(Texture2D<float4> t, float2 uv) {
    float2 p = uv * size, c = floor(p - 0.5) + 0.5, f = p - c;
    float2 w0 = f * (-0.5 + f * (1 - 0.5 * f)), w1 = 1 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2 - 1.5 * f)), w3 = f * f * (-0.5 + 0.5 * f);
#if CUBIC == 16
    float4 sum = 0;
    float2 w[4] = { w0, w1, w2, w3 };
    [unroll] for (int i = 0; i < 16; i++)
        sum += t[clamp(int2(c - 0.5) + int2(i & 3, i >> 2) - 1, 0, int2(size) - 1)] * w[i & 3].x * w[i >> 2].y;
    return max(sum, 0);
#else
    float2 w12 = w1 + w2, at[3] = { (c - 1) / size, (c + w2 / w12) / size, (c + 2) / size }, w[3] = { w0, w12, w3 };
    float4 sum = 0;
    float mass = 0;
    [unroll] for (int i = 0; i < 9; i++) {
        int x = i % 3, y = i / 3;
        if (CUBIC == 5 && x != 1 && y != 1) continue;
        float k = w[x].x * w[y].y;
        sum += t.SampleLevel(linearClamp, float2(at[x].x, at[y].y), 0) * k;
        mass += k;
    }
    return max(sum / mass, 0);
#endif
}

struct Guide { float2 uv; int count; bool whole; };
Guide guide(int2 q) {
    Guide g = (Guide)0;
    float nearest = -1;
    int2 from = q;
    for (int i = 0; i < 9; i++) {
        int2 p = clamp(q + int2(i % 3, i / 3) - 1, 0, int2(size) - 1);
        float d = depth[p];
        if (d > nearest) { nearest = d; from = p; }
    }
    g.uv = (q + 0.5) / size - motion[from];
    if (reset || any(g.uv < 0) || any(g.uv > 1)) return g;
    // The surface has to have been there: some depth around the old place is as near.
    float best = 1e9;
    int2 base = int2(floor(g.uv * size - 0.5));
    for (int k = 0; k < 16; k++) {
        float d = oldDepth[clamp(base + int2(k & 3, k >> 2) - 1, 0, int2(size) - 1)];
        best = min(best, abs(d - nearest));
    }
    if (best > 0.08 * nearest + 1e-4) return g;
    int least = 7, most = 0;
    for (int n = 0; n < 16; n++) {
        int c = int(oldCount[clamp(base + int2(n & 3, n >> 2) - 1, 0, int2(size) - 1)] + 0.5);
        least = min(least, c); most = max(most, c);
    }
    g.count = most; g.whole = least == most;
    return g;
}
float4 kept(Texture2D<float4> t, Guide g, int age, float4 now) {
    if (age >= g.count) return now;
    if (g.whole) return cubic(t, g.uv);
    // Only the places that have this age.
    float2 p = g.uv * size - 0.5, f = frac(p);
    int2 base = int2(floor(p));
    float4 sum = 0;
    for (int i = 0; i < 4; i++) {
        int2 q = clamp(base + int2(i & 1, i >> 1), 0, int2(size) - 1);
        float w = (i & 1 ? f.x : 1 - f.x) * (i >> 1 ? f.y : 1 - f.y);
        if (oldCount[q] > age + 0.5) sum += float4(t[q].rgb, 1) * w;
    }
    return sum.a > 1e-4 ? float4(sum.rgb / sum.a, 1) : now;
}
float4 fresh(int2 q) {
    float2 p = q + jitter, f = frac(p);
    int2 b = int2(floor(p)), l = int2(size) - 1;
    return lerp(lerp(color[clamp(b, 0, l)], color[clamp(b + int2(1, 0), 0, l)], f.x),
                lerp(color[clamp(b + int2(0, 1), 0, l)], color[clamp(b + 1, 0, l)], f.x), f.y);
}

#if STAGE == 0
RWTexture2D<float4> next[4] : register(u0);
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(size))) return;
    Guide g = guide(id.xy);
    float4 now = max(fresh(id.xy), 0);
    next[0][id.xy] = now;
    next[1][id.xy] = kept(old[0], g, 0, now);
    next[2][id.xy] = kept(old[1], g, 1, now);
    next[3][id.xy] = kept(old[2], g, 2, now);
}
#else
RWTexture2D<float4> next[3] : register(u0);
RWTexture2D<float> count : register(u3);
RWTexture2D<float> keptDepth : register(u4);
RWTexture2D<float4> result : register(u5);
[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(size))) return;
    int2 q = id.xy;
    Guide g = guide(q);
    float4 now = moved[0][q];
    float4 e = kept(old[3], g, 3, now), f = kept(old[4], g, 4, now), h = kept(old[5], g, 5, now);
    next[0][q] = e; next[1][q] = f; next[2][q] = h;
    float4 sum = now;
    if (g.count > 0) sum += moved[1][q];
    if (g.count > 1) sum += moved[2][q];
    if (g.count > 2) sum += moved[3][q];
    if (g.count > 3) sum += e;
    if (g.count > 4) sum += f;
    if (g.count > 5) sum += h;
    if (g.count > 6) sum += kept(old[6], g, 6, now);
    count[q] = min(g.count + 1, 7);
    keptDepth[q] = depth[q];
    result[q] = float4(sum.rgb / (min(g.count, 7) + 1), 1);
}
#endif
