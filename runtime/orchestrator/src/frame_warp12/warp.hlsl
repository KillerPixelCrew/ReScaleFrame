// SPDX-License-Identifier: MIT
// A finished picture moved to a newer view, with the depth and motion that belong to it there.
//
// The maps are those of geometry.rs. For a pure rotation every pixel of the new picture knows its
// place in the old one. With parallax that place depends on depth as the new view sees it, so the
// old depth is scattered into the new view first, the closest surface winning (Mark, McMillan and
// Bishop, "Post-Rendering 3D Warping", I3D 1997), and the picture is then gathered through it,
// which keeps its filtering. Holes are filled from the surface behind what moved away.

cbuffer Frame : register(b0)
{
    float4 ToSource[4];
    float4 ToNewest[4];
    float4 ToPrevious[4];
    float4 PreviousToNewest[4];
    // Where each side's band begins, and its curve: right, left, top, bottom.
    float4 BandStart, BandCurve;
    float4 PreviousStart, PreviousBeyond;
    float2 Output, Render;
    float2 MotionScale;
    float DepthBias, DepthSlope;
    float Attached; // Inverse view depth from which a thing moves with the camera.
    uint Parallax;
    uint2 Unused;
};

Texture2D<float4> Picture : register(t0);
Texture2D<float> Depth : register(t1);
Texture2D<float2> Motion : register(t2);
// Inverse view depth in the new view, an offset in render pixels, and 1 for what is attached.
Texture2D<float4> Field : register(t3);

RWTexture2D<uint> Splat : register(u0);
RWTexture2D<float4> FieldOut : register(u1);
RWTexture2D<float> DepthOut : register(u2);
RWTexture2D<float2> MotionOut : register(u3);
RWTexture2D<float4> PictureOut : register(u4);

SamplerState Linear : register(s0);

static const float FAR = 1e-9;

float2 screen(float2 uv) { return float2(2 * uv.x - 1, 1 - 2 * uv.y); }
float2 share(float2 at) { return float2(0.5 * at.x + 0.5, 0.5 - 0.5 * at.y); }

float3 map(float4 rows[4], float2 at, float w)
{
    return at.x * rows[0].xyz + at.y * rows[1].xyz + rows[2].xyz + w * rows[3].xyz;
}

// Both sides of both axes at once: x holds right and left, y top and bottom.
float2 pull_in(float2 at)
{
    float4 into = max(float4(at.x, -at.x, at.y, -at.y) - BandStart, 0);
    float4 by = into * into * BandCurve;
    return at - float2(by.x - by.y, by.z - by.w);
}

// Its inverse, with the last frame's bands.
float2 push_out(float2 at)
{
    float4 into = max(float4(at.x, -at.x, at.y, -at.y) - PreviousStart, 0);
    float4 curve = 1 / max(16 * PreviousBeyond, 1e-9);
    float4 out_of = (1 - sqrt(max(1 - 4 * curve * into, 0))) / (2 * curve);
    float4 by = PreviousBeyond > 0 ? out_of - into : 0;
    return at + float2(by.x - by.y, by.z - by.w);
}

float closeness(float2 at)
{
    int2 texel = clamp(int2(share(at) * Render), 0, int2(Render) - 1);
    return max((Depth.Load(int3(texel, 0)) - DepthBias) / DepthSlope, 0);
}

[numthreads(8, 8, 1)]
void ClearMain(uint2 id : SV_DispatchThreadID)
{
    Splat[id] = 0;
}

[numthreads(8, 8, 1)]
void SplatMain(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= uint2(Render)))
        return;
    float2 at = screen((id + 0.5) / Render);
    float near = max((Depth.Load(int3(id, 0)) - DepthBias) / DepthSlope, FAR);
    if (near >= Attached)
    {
        InterlockedMax(Splat[id], asuint(near));
        return;
    }
    float3 h = map(ToNewest, at, near);
    if (h.z <= 1e-6)
        return;
    // Every texel the point lies between, so that a stretched surface has no cracks.
    int2 base = int2(floor(share(h.xy / h.z) * Render - 0.5));
    uint w = asuint(near / h.z);
    [unroll] for (int i = 0; i < 4; ++i)
    {
        int2 texel = base + int2(i & 1, i >> 1);
        if (all(texel >= 0) && all(texel < int2(Render)))
            InterlockedMax(Splat[texel], w);
    }
}

float splat_at(int2 texel)
{
    bool inside = all(texel >= 0) && all(texel < int2(Render));
    return inside ? asfloat(Splat[texel]) : 0;
}

// The surface a hole shows: the farther of the first two found on either side of it.
float behind(int2 id, float2 along)
{
    float one = 0, other = 0;
    [loop] for (int i = 1; i <= 28 && (one == 0 || other == 0); ++i)
    {
        int2 step = int2(round(along * (i + i * i / 8)));
        if (one == 0)
            one = splat_at(int2(id) + step);
        if (other == 0)
            other = splat_at(int2(id) - step);
    }
    return one == 0 ? other : other == 0 ? one : min(one, other);
}

// Whether the picture shows a surface so near at a place, and nothing closer beside it: the
// outline of what is closer is mixed into the pixels around it.
bool shows(float2 at, float near)
{
    if (any(abs(at) >= 1))
        return false;
    int2 middle = int2(share(at) * Render);
    float most = 0;
    [unroll] for (int i = 0; i < 9; ++i)
    {
        int2 texel = clamp(middle + int2(i % 3, i / 3) - 1, 0, int2(Render) - 1);
        most = max(most, Depth.Load(int3(texel, 0)) * (DepthSlope > 0 ? 1 : -1));
    }
    most = (most * (DepthSlope > 0 ? 1 : -1) - DepthBias) / DepthSlope;
    return most <= near * 1.15 + 1e-6;
}

// How far along the line, in render pixels, the picture shows that surface. In a hole the place
// is mirrored about where the surface comes into sight, so that a wide hole is no streak.
float2 visible(float2 at, float near, float2 along, bool hole)
{
    if (shows(at, near))
        return 0;
    float2 pixel = float2(2, -2) / Render;
    float by = 0, hidden = 0;
    bool seen = false;
    int end = hole ? 58 : 8;
    [loop] for (int i = 2; i < end && !seen; ++i)
    {
        int step = i / 2, last = step - 1;
        float side = (i & 1) != 0 ? -1 : 1;
        by = side * (step + step * step / 8);
        hidden = side * (last + last * last / 8);
        seen = shows(at + by * along * pixel, near);
    }
    if (!seen)
        return 0;
    [loop] for (int j = 0; j < 4; ++j)
    {
        float middle = 0.5 * (by + hidden);
        if (shows(at + middle * along * pixel, near))
            by = middle;
        else
            hidden = middle;
    }
    bool whole = hole && shows(at + 2 * by * along * pixel, near);
    return along * (whole ? 2 * by : by);
}

[numthreads(8, 8, 1)]
void ResolveMain(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= uint2(Render)))
        return;
    float2 at = screen((id + 0.5) / Render);
    float2 source;
    float w, near;
    float4 field = 0;
    float3 h = map(ToSource, at, 0);
    if (Parallax != 0)
    {
        w = asfloat(Splat[id]);
        float2 moved = (share(h.xy / h.z) - share(at)) * Render;
        float length_ = length(moved);
        float2 along = length_ > 0.01 ? moved / length_ : float2(1, 0);
        bool hole = w == 0;
        if (hole)
            w = max(behind(id, along), FAR);
        if (w >= Attached)
        {
            source = at;
            near = w;
            field = float4(w, 0, 0, 1);
        }
        else
        {
            h = map(ToSource, at, w);
            source = pull_in(h.xy / h.z);
            near = w / h.z;
            field.x = w;
            field.yz = visible(source, near, along, hole);
        }
    }
    else
    {
        source = pull_in(h.xy / h.z);
        near = closeness(source);
        w = near * h.z;
        field.x = w;
    }
    FieldOut[id] = field;
    DepthOut[id] = saturate(DepthBias + DepthSlope * w);
    // From where it is now to where the last frame had it rendered, to where that frame showed it.
    // What is hidden moves as the part of its surface that the picture shows in its stead.
    int2 texel = clamp(int2(share(source) * Render + field.yz), 0, int2(Render) - 1);
    float2 motion = Motion.Load(int3(texel, 0)) * MotionScale;
    if (field.w == 0)
    {
        float2 before = source + motion * float2(2, -2) / Render;
        float3 then = map(ToPrevious, source, near);
        float3 shown = map(PreviousToNewest, push_out(before), near / max(then.z, 1e-6));
        motion = (share(shown.xy / max(shown.z, 1e-6)) - share(at)) * Render;
    }
    MotionOut[id] = motion;
}

// Catmull and Rom, "A Class of Local Interpolating Splines", 1974: sixteen texels in nine
// bilinear samples, held within the four texels around the place so that no edge rings.
float4 picture(float2 uv)
{
    float2 place = uv * Output;
    float2 middle = floor(place - 0.5) + 0.5;
    float2 f = place - middle;
    float2 w0 = f * (-0.5 + f * (1 - 0.5 * f));
    float2 w1 = 1 + f * f * (1.5 * f - 2.5);
    float2 w3 = f * f * (0.5 * f - 0.5);
    float2 w2 = 1 - w0 - w1 - w3;
    float2 inner = w1 + w2;
    float2 x[3] = {(middle - 1) / Output, (middle + w2 / inner) / Output, (middle + 2) / Output};
    float2 weight[3] = {w0, inner, w3};
    float4 sum = 0;
    [unroll] for (int j = 0; j < 3; ++j)
        [unroll] for (int i = 0; i < 3; ++i)
            sum += Picture.SampleLevel(Linear, float2(x[i].x, x[j].y), 0)
                * (weight[i].x * weight[j].y);
    float2 gather = middle / Output + 0.5 / Output;
    float4 r = Picture.GatherRed(Linear, gather);
    float4 g = Picture.GatherGreen(Linear, gather);
    float4 b = Picture.GatherBlue(Linear, gather);
    float4 a = Picture.GatherAlpha(Linear, gather);
    float4 least = float4(min(min(r.x, r.y), min(r.z, r.w)), min(min(g.x, g.y), min(g.z, g.w)),
        min(min(b.x, b.y), min(b.z, b.w)), min(min(a.x, a.y), min(a.z, a.w)));
    float4 most = float4(max(max(r.x, r.y), max(r.z, r.w)), max(max(g.x, g.y), max(g.z, g.w)),
        max(max(b.x, b.y), max(b.z, b.w)), max(max(a.x, a.y), max(a.z, a.w)));
    return clamp(sum, least, most);
}

[numthreads(8, 8, 1)]
void PictureMain(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= uint2(Output)))
        return;
    float2 uv = (id + 0.5) / Output;
    float2 at = screen(uv);
    float4 field = 0;
    if (Parallax != 0)
        field = Field.Load(int3(uv * Render, 0));
    if (field.w != 0)
    {
        PictureOut[id] = Picture.Load(int3(id, 0));
        return;
    }
    float3 h = map(ToSource, at, field.x);
    PictureOut[id] = picture(share(pull_in(h.xy / h.z)) + field.yz / Render);
}
