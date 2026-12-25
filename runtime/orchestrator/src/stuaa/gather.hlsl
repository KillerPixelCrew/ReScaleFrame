// Shows a picture: each output pixel walks back through the kept frames with the surface it shows
// and takes from each the one sample that lies nearest, weighed by how near it lies. Nothing shown
// is kept, so nothing wrong lasts longer than the kept frames.
Texture2DArray<KEPT> colors : register(t7);
Texture2DArray<uint4> facts : register(t8);
Texture2D<float> gains : register(t9);
FORMAT("rgba16f") RWTexture2D<float4> result : register(u2);

// The kernel over the distance to the pixel's middle, in output pixels: exp(-sharp d^2). Above
// twice the size too few samples lie near for the narrow one, and edges come out jagged.
float sharpOf() { return lerp(5, 3, saturate(float(output.x) / render.x - 2)); }
// The same for the new frame's nine samples around, in pixels of the frame, which fill in.
static const float FILL_SHARP = 1;
// How much a bright sample counts less, so that it does not flicker: 1 / (1 + BRIGHT b).
static const float BRIGHT = 0.2;
// Surfaces whose motions differ by less than this move together, in pixels of the frame.
static const float TOGETHER = 0.03;

static float gain, sharp;

// The kept colour of a sample without its frame's pre-exposure.
float3 keptAt(int3 at) { return unpackColor(colors[at]) * gains[int2(at.z, 1)]; }

float brightWeight(float3 c) { return 1 / (1 + peak(c) * gain * BRIGHT); }

struct Walk {
    float4 sum;     // samples of what is followed
    float behind;   // the weight of samples that looked past it
    uint found;
};

// `ahead`: what is followed moves over something else, so a sample behind it tells how much of the
// pixel it covers. Otherwise a sample behind or in front that moves differently is left out.
Walk walk(float2 place, float slack, Facts now, bool ahead) {
    float near = now.near;
    float2 follow = now.moved;
    Walk w = (Walk)0;
    [loop] for (uint age = 0; age < count; age++) {
        float2 size = frames[age].zw, at = place * size + frames[age].xy;
        int2 q = clamp(int2(floor(at)), 0, int2(size) - 1);
        uint slice = newest >= age ? newest - age : newest + slices - age;
        float2 off = q + 0.5 - at;
        float3 c = keptAt(int3(q, slice));
        Facts f = unpacked(facts[int3(q, slice)]);
        bool taken = true;
        float worth = 1;
        [branch] if (abs(f.near - near) <= slack) {
            follow = f.moved;
            near = lerp(near, f.near, 0.5);
            // The light on it may have changed since: brighter or darker than the detail around
            // explains. Such a sample is brought to the light of now, and counts less.
            float then = f.mean / max(1.004 - f.mean, 0.004) * gain / gains[int2(slice, 0)];
            float mean = then / (1 + then);
            float explained = max(f.spread, now.spread) + 0.05 * (mean + now.mean) + 0.006;
            float alike = saturate(2 - abs(mean - now.mean) / explained);
            float bright = now.mean / max(1.004 - now.mean, 0.004);
            c *= lerp(clamp(bright / max(then, 0.004), 0.1, 10), 1, alike);
            worth = lerp(0.2, 1, alike);
        } else {
            // Something else is there. The surface may still show beside it and tell its motion.
            int2 to = int2(off.x > 0 ? -1 : 1, off.y > 0 ? -1 : 1);
            [unroll] for (uint i = 1; i < 4; i++) {
                int2 p = clamp(q + to * int2(i & 1, i >> 1), 0, int2(size) - 1);
                Facts n = unpacked(facts[int3(p, slice)]);
                if (abs(n.near - near) <= slack) {
                    follow = n.moved;
                    near = lerp(near, n.near, 0.5);
                    break;
                }
            }
            // What moves with it covers its part of the pixel in every frame alike.
            float2 apart = f.moved - follow;
            taken = dot(apart, apart) < TOGETHER * TOGETHER && !(ahead && f.near < near);
        }
        // What the host marked reacts at once, and does not stay in the pixels it leaves.
        if (age != 0) worth *= (1 - now.react) * (1 - now.react) * (f.react > now.react + 0.3 ? 0.05 : 1);
        off *= output / size;
        float weight = exp(-dot(off, off) * sharp) * worth * brightWeight(c);
        if (taken) { w.sum += float4(c, 1) * weight; w.found++; }
        else if (ahead && f.near < near - slack) w.behind += weight;
        if (follow.x == BROKEN) break;
        place += follow / size;
        if (any(place < 0) || any(place > 1)) break;
    }
    return w;
}

// The new frame spreads wide and counts little: it fills what no kept frame reaches, and smooths
// what only few do.
float fillOf(uint found) { return 0.01 + 0.1 * saturate(1 - (found - 1) / 3.0); }

[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= output)) return;
    float2 place = (id.xy + 0.5) / output; // of the picture's size, without jitter
    gain = gainOf();
    sharp = sharpOf();
    float2 at = place * render + frames[0].xy;
    int2 middle = int2(floor(at)), last = int2(render) - 1;
    float near[9];
    Facts known[9];
    int i, front = 4, back = 4;
    known[4] = unpacked(facts[int3(clamp(middle, 0, last), newest)]);
    [unroll] for (i = 0; i < 9; i++) { known[i] = known[4]; near[i] = known[4].near; }
    bool edge = false;
    float slack;
    [branch] if (known[4].even) {
        // One surface: only its slope is wanted.
        [unroll] for (i = 1; i < 9; i += 2)
            near[i] = f16tof32(facts[int3(clamp(middle + int2(i % 3, i / 3) - 1, 0, last), newest)].z);
        slack = slackOf(near);
    } else {
        [unroll] for (i = 0; i < 9; i++) {
            known[i] = unpacked(facts[int3(clamp(middle + int2(i % 3, i / 3) - 1, 0, last), newest)]);
            near[i] = known[i].near;
        }
        [unroll] for (i = 0; i < 9; i++) {
            if (near[i] > near[front]) front = i;
            if (near[i] < near[back]) back = i;
        }
        slack = slackOf(near);
        if (abs(near[4] - near[front]) > slack) back = 4;
        // An edge that moves over something else: both are followed, each with its own motion.
        float2 apart = known[front].moved - known[back].moved;
        edge = near[front] - near[back] > 2 * slack && dot(apart, apart) > TOGETHER * TOGETHER
            && known[front].moved.x != BROKEN && known[back].moved.x != BROKEN;
    }
    Facts ahead = known[front], behind = known[back];
    Walk w = walk(place, max(slack, ahead.near * DEPTH_SLACK), ahead, edge);
    float4 fill = 0, fillBack = 0;
    [branch] if (edge || w.found < 4 || w.sum.a < 0.5) {
        [unroll] for (i = 0; i < 9; i++) {
            float3 c = keptAt(int3(clamp(middle + int2(i % 3, i / 3) - 1, 0, last), newest));
            float2 off = middle + int2(i % 3, i / 3) - 0.5 - at;
            float4 part = float4(c, 1) * exp(-dot(off, off) * FILL_SHARP) * brightWeight(c);
            if (!edge || near[i] - near[back] > near[front] - near[i]) fill += part; else fillBack += part;
        }
    }
    w.sum += fill * fillOf(w.found);
    float3 shown = w.sum.rgb / max(w.sum.a, 1e-9);
    [branch] if (edge) {
        Walk b = walk(place, max(slack, behind.near * DEPTH_SLACK), behind, false);
        b.sum += fillBack * fillOf(b.found);
        float covered = w.sum.a / max(w.sum.a + w.behind + fillBack.a * 0.01, 1e-9);
        shown = b.sum.a > 0 ? lerp(b.sum.rgb / b.sum.a, shown, covered) : shown;
        w.found = min(w.found, b.found);
    }
    if (flags & SHOW_COUNT)
        shown = lerp(float3(1, 0, 0), float3(edge ? 1 : 0, 1, edge ? 1 : 0), (max(w.found, 1) - 1) / max(slices - 1.0, 1)) / gain;
    result[id.xy] = float4(shown * preExposure, 1);
}
