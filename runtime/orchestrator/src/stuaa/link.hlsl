// Takes a frame in: keeps its colour as it is, and beside it what each sample knows of its surface:
// how it moved, how near it is and how bright it is around (gather.hlsl reads both).
Texture2D<float4> color : register(t0);
Texture2D<float> depth : register(t1);
Texture2D<float2> motion : register(t2);
Texture2D<float> reactive : register(t4);
Texture2D<float> transparency : register(t5);
Texture2D<float> ignore : register(t6);
FORMAT(KEPT_FORMAT) RWTexture2DArray<KEPT> keptColor : register(u0);  // the slice of this frame
FORMAT("rgba16ui") RWTexture2DArray<uint4> keptFacts : register(u1);
FORMAT("r32f") RWTexture2D<float> keptGain : register(u3);           // row 0: the gain, row 1: what the pre-exposure is taken off by

[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    int2 q = id.xy, last = int2(render) - 1;
    if (any(q > last)) return;
    float gain = gainOf();
    if (all(q == 0)) {
        keptGain[uint2(newest, 0)] = gain;
        keptGain[uint2(newest, 1)] = 1 / preExposure;
    }
    float near[9];
    int i;
    [unroll] for (i = 0; i < 9; i++) near[i] = nearness(depth[clamp(q + int2(i % 3, i / 3) - 1, 0, last)]);
    Facts f;
    f.near = near[4];
    // Brightness of the same surface around: a mean that jitter hardly moves.
    float slack = slackOf(near), least = near[0], most = near[0];
    [unroll] for (i = 1; i < 9; i++) { least = min(least, near[i]); most = max(most, near[i]); }
    f.even = most - least <= 2 * slack;
    float mean = 0, square = 0, weight = 0;
    [unroll] for (i = 0; i < 9; i++) {
        if (abs(near[i] - near[4]) > slack) continue;
        float b = peak(usable(color[clamp(q + int2(i % 3, i / 3) - 1, 0, last)].rgb)) / preExposure * gain;
        b = b / (1 + b);
        mean += b; square += b * b; weight += 1;
    }
    f.mean = mean / max(weight, 1);
    f.spread = sqrt(max(square / max(weight, 1) - f.mean * f.mean, 0));
    f.moved = motion[q] * motionScale;
    if (!all(abs(f.moved) < BROKEN * 0.5)) f.moved = BROKEN;
    // 1: nothing of the past belongs to this sample. A mask of the host's for quicker reaction
    // ends at 0.9, as the vendors have it.
    f.react = 0;
    if (flags & HAS_REACTIVE) f.react = saturate(reactive[q] / 0.9);
    if (flags & HAS_TRANSPARENCY) f.react = max(f.react, 0.5 * saturate(transparency[q]));
    if (flags & HAS_IGNORE) f.react = max(f.react, saturate(ignore[q]));
    // As it comes: without its pre-exposure a bright scene is past what the kept format holds.
    float3 c = usable(color[q].rgb);
    if (flags & COMPACT) {
        // Six bits of fraction for red and green and five for blue: noise spreads what they lose
        // over the frames, whose mean then has it.
        float noise = frac(52.9829189 * frac(dot(q + 5.588238 * (turn & 63), float2(0.06711056, 0.00583715)))) - 0.5;
        c = unpackBits(packBits(c * (1 + noise * float3(1, 1, 2) / 96)));
    }
    keptColor[int3(q, 0)] = packColor(c);
    keptFacts[int3(q, 0)] = packed(f);
}
