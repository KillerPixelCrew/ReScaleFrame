// SPDX-License-Identifier: MIT
// Sums over a picture by what each pixel shows, as 64-bit fixed point counters.
cbuffer Measure : register(b0) {
    uint2 extent; uint first; float gain;
};
Texture2D<float4> shown : register(t0);
Texture2D<float4> truth : register(t1);
Texture2D<float4> errorBefore : register(t2);
Texture2D<uint> kinds : register(t3);
Texture2D<float2> moved : register(t4);
SamplerState linearClamp : register(s0);
RWTexture2D<float4> errorNow : register(u0);
RWByteAddressBuffer counters : register(u7);

#define KINDS 10
// Squared error, squared change of the error since the frame before (looked up
// where the surface was then), steepness of the picture and of
// the truth, squared error of the steepness; then the count and values that are no numbers.
#define SUMS 5
groupshared float sums[64][SUMS];
groupshared uint which[64];

float3 display(float3 c) {
    c = max(c * gain, 0);
    return pow(c / (1 + c), 1 / 2.2);
}
float grey(float3 c) { return dot(display(c), float3(0.299, 0.587, 0.114)); }
void add(uint at, uint value) {
    uint old;
    counters.InterlockedAdd(at, value, old);
    if (old + value < old) counters.InterlockedAdd(at + 4, 1);
}
bool bad(float3 c) { return any(isnan(c)) || any(isinf(c)); }

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex) {
    which[index] = 0xffffffff;
    [unroll] for (uint s = 0; s < SUMS; s++) sums[index][s] = 0;
    if (all(id.xy < extent)) {
        int3 p = int3(id.xy, 0);
        float3 c = shown[p.xy].rgb;
        bool wrong = bad(c);
        if (wrong) c = 0;
        float3 e = display(c) - display(truth[p.xy].rgb);
        float3 change = first ? 0 : e - errorBefore.SampleLevel(linearClamp, (p.xy + 0.5) / extent - moved[p.xy], 0).rgb;
        int2 right = min(p.xy + int2(1, 0), int2(extent) - 1), down = min(p.xy + int2(0, 1), int2(extent) - 1);
        float2 slope = float2(grey(shown[right].rgb), grey(shown[down].rgb)) - grey(c);
        float2 real = float2(grey(truth[right].rgb), grey(truth[down].rgb)) - grey(truth[p.xy].rgb);
        if (any(isnan(slope))) slope = 0;
        errorNow[p.xy] = float4(e, 1);
        which[index] = kinds[p.xy] | (wrong ? 0x100 : 0);
        sums[index][0] = dot(e, e) / 3;
        sums[index][1] = dot(change, change) / 3;
        sums[index][2] = dot(slope, slope);
        sums[index][3] = dot(real, real);
        sums[index][4] = dot(slope - real, slope - real);
    }
    GroupMemoryBarrierWithGroupSync();
    // Each thread below KINDS adds up one kind of the group.
    if (index >= KINDS) return;
    float total[SUMS] = { 0, 0, 0, 0, 0 };
    uint count = 0, broken = 0;
    for (uint i = 0; i < 64; i++) {
        if ((which[i] & 0xff) != index) continue;
        count++;
        broken += which[i] >> 8 & 1;
        [unroll] for (uint k = 0; k < SUMS; k++) total[k] += sums[i][k];
    }
    if (count == 0) return;
    uint at = index * 64;
    [unroll] for (uint k = 0; k < SUMS; k++) add(at + k * 8, uint(total[k] * 1048576.0 + 0.5));
    add(at + SUMS * 8, count);
    add(at + SUMS * 8 + 8, broken);
}
