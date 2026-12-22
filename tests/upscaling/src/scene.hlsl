// SPDX-License-Identifier: MIT
// A made scene of surfaces a ray meets exactly, so that one function gives both the frame a game
// would draw (one sample a pixel, jittered, with depth and motion) and the true picture (many
// samples a pixel). TRUTH selects the second.
cbuffer Scene : register(b0) {
    float4 right, up, forward, eye;             // eye.w: tangent of half the vertical view
    float4 oldRight, oldUp, oldForward, oldEye; // the frame before
    float2 extent, jitter;
    float now, before, light, rain;
    float lod, aspect;
    uint samples, recent;
    float stride;
    float3 unused;
};
Texture2D<float4> bricks : register(t0);
Texture2D<float4> letters : register(t1);
SamplerState wrap : register(s1);

static const float NEAR = 0.1;
static const float3 SUN = normalize(float3(0.45, 0.8, -0.4));

#define SKY 0
#define GROUND 1
#define WALL 2
#define BLOCKS 3
#define WIRES 4
#define LEAVES 5
#define MOVERS 6
#define POINTS 7
#define SHADOW 8
#define UNCOVERED 9

struct Hit {
    float t;
    float3 normal, albedo, glow;
    float3 moved;   // where the surface is now, minus where it was
    uint kind;
};

uint hash(uint x) {
    x ^= x >> 16; x *= 0x7feb352du; x ^= x >> 15; x *= 0x846ca68bu; x ^= x >> 16;
    return x;
}
float random(int2 cell, uint salt) {
    return (hash(uint(cell.x) * 73856093u ^ uint(cell.y) * 19349663u ^ salt * 83492791u) >> 8) / 16777216.0;
}

float3 ballAt(uint index, float time) {
    float side = index == 0 ? 1 : -1;
    return float3(side * (4.5 - 9.0 * frac(time * 0.55 + 0.13 + index * 0.37)), 1.0 + index * 1.2, 13.0 + index * 2);
}
float cardAt(float time) { return -7.0 + 14.0 * frac(time * 0.4 + 0.3); }
float2 swayOf(uint layer, float time) {
    return float2(sin(time * 2.1 + layer * 1.7) * 0.12, sin(time * 3.3 + layer) * 0.04);
}

float3 rayOf(float2 pixel, float3 r, float3 u, float3 f) {
    float2 ndc = pixel / extent * 2 - 1;
    return f + r * (ndc.x * eye.w * aspect) - u * (ndc.y * eye.w);
}

bool ball(float3 o, float3 d, float3 centre, float radius, out float t) {
    float3 c = o - centre;
    float a = dot(d, d), b = dot(c, d), k = dot(c, c) - radius * radius;
    float root = b * b - a * k;
    t = root > 0 ? (-b - sqrt(root)) / a : -1;
    return t > 0;
}
bool box(float3 o, float3 d, float3 low, float3 high, out float t, out float3 normal) {
    float3 a = (low - o) / d, b = (high - o) / d;
    float3 enter = min(a, b), leave = max(a, b);
    t = max(enter.x, max(enter.y, enter.z));
    normal = -sign(d) * (enter >= t.xxx);
    return t > 0 && t < min(leave.x, min(leave.y, leave.z));
}
float4 picture(Texture2D<float4> image, float2 uv, float2 uvx, float2 uvy) {
    return image.SampleGrad(wrap, uv, (uvx - uv) * lod, (uvy - uv) * lod);
}
float2 onPlane(float3 o, float3 d, float3 normal, float distance, float3 s, float3 t) {
    float3 p = o + d * ((distance - dot(normal, o)) / dot(normal, d));
    return float2(dot(p, s), dot(p, t));
}

bool moverHit(float3 o, float3 d, float time) {
    float t;
    if (ball(o, d, ballAt(0, time), 1.0, t) || ball(o, d, ballAt(1, time), 0.8, t)) return true;
    float3 p = o + d * ((11.0 - o.z) / d.z);
    return d.z > 0 && abs(p.x - cardAt(time)) < 1.2 && abs(p.y - 3.4) < 0.5;
}
bool shadowed(float3 p, float time) {
    float t;
    return ball(p, SUN, ballAt(0, time), 1.0, t) || ball(p, SUN, ballAt(1, time), 0.8, t);
}

void plane(inout Hit hit, float3 o, float3 d, float z, out float3 p, out bool open) {
    float t = (z - o.z) / d.z;
    p = o + d * t;
    open = t > 0 && t < hit.t;
}

Hit trace(float3 o, float3 d, float3 dx, float3 dy) {
    Hit hit = (Hit)0;
    hit.t = 1e9;
    hit.kind = SKY;
    float t; float3 n, p; bool open;
    // Ground.
    t = -o.y / d.y;
    if (t > 0 && t < 400) {
        float2 uv = onPlane(o, d, float3(0,1,0), 0, float3(0.25,0,0), float3(0,0,0.25));
        float2 ux = onPlane(o, dx, float3(0,1,0), 0, float3(0.25,0,0), float3(0,0,0.25));
        float2 uy = onPlane(o, dy, float3(0,1,0), 0, float3(0.25,0,0), float3(0,0,0.25));
        hit.t = t; hit.normal = float3(0,1,0); hit.kind = GROUND;
        hit.albedo = picture(bricks, uv, ux, uy).rgb * 0.8;
    }
    // The wall with writing.
    plane(hit, o, d, 40, p, open);
    if (open && abs(p.x) < 34 && p.y < 15) {
        float3 s = float3(0.085,0,0), u = float3(0,-0.085,0);
        float3 z = float3(0,0,1);
        hit.t = (40 - o.z) / d.z; hit.normal = -z; hit.kind = WALL;
        hit.albedo = picture(letters, onPlane(o, d, z, 40, s, u), onPlane(o, dx, z, 40, s, u), onPlane(o, dy, z, 40, s, u)).rgb;
    }
    // Buildings.
    static const float3 LOW[3] = { float3(-16,0,26), float3(9,0,22), float3(-3,0,33) };
    static const float3 HIGH[3] = { float3(-9,11,32), float3(15,8,30), float3(3,6,37) };
    for (uint b = 0; b < 3; b++) {
        if (box(o, d, LOW[b], HIGH[b], t, n) && t < hit.t) {
            float3 s = abs(n.x) > 0.5 ? float3(0,0,0.3) : float3(0.3,0,0);
            float3 u = abs(n.y) > 0.5 ? float3(0,0,0.3) : float3(0,-0.3,0);
            float w = dot(n, o + d * t);
            hit.t = t; hit.normal = n; hit.kind = BLOCKS;
            hit.albedo = picture(bricks, onPlane(o, d, n, w, s, u), onPlane(o, dx, n, w, s, u), onPlane(o, dy, n, w, s, u)).grb * (0.6 + 0.2 * b);
        }
    }
    // A wire fence near, one far.
    for (uint f = 0; f < 2; f++) {
        plane(hit, o, d, f ? 24.0 : 9.0, p, open);
        float2 edge = f ? float2(-8, 6) : float2(1.0, 6.5);
        if (open && p.x > edge.x && p.x < edge.y && p.y < (f ? 3.2 : 2.2)) {
            float2 q = float2(p.x + p.y, p.x - p.y) * 0.70710678 / 0.14;
            q = abs(frac(q) - 0.5) * 0.14;
            bool post = abs(frac(p.x / 2.0) - 0.5) * 2.0 < 0.03;
            if (min(q.x, q.y) < 0.0055 || post) {
                hit.t = ((f ? 24.0 : 9.0) - o.z) / d.z; hit.normal = float3(0,0,-1); hit.kind = WIRES;
                hit.albedo = 0.55; hit.glow = 0; hit.moved = 0;
            }
        }
    }
    // Cables against the sky.
    plane(hit, o, d, 23, p, open);
    if (open) {
        for (uint c = 0; c < 6; c++) {
            float y = 8.2 + c * 0.55 + 0.012 * p.x * p.x + 0.05 * c * p.x;
            float slope = 0.024 * p.x + 0.05 * c;
            if (abs(p.y - y) < (c & 1 ? 0.006 : 0.014) * sqrt(1 + slope * slope)) {
                hit.t = (23 - o.z) / d.z; hit.normal = float3(0,0.6,-0.8); hit.kind = WIRES;
                hit.albedo = 0.03; hit.glow = 0; hit.moved = 0;
            }
        }
    }
    // Leaves in three layers, each swaying as a whole.
    for (uint l = 0; l < 3; l++) {
        float z = 15.0 - l * 1.3;
        plane(hit, o, d, z, p, open);
        if (!open || p.x > -2.2 || p.x < -10 || p.y > 6.5 || p.y < 0.6) continue;
        float2 sway = swayOf(l, now);
        float2 q = (p.xy - sway) / 0.22;
        int2 cell = int2(floor(q));
        for (int i = 0; i < 9; i++) {
            int2 k = cell + int2(i % 3, i / 3) - 1;
            if (random(k, l) > 0.72) continue;
            float2 centre = k + 0.5 + (float2(random(k, l + 7), random(k, l + 13)) - 0.5) * 0.8;
            float a = random(k, l + 23) * 6.2831853, s = sin(a), c = cos(a);
            float2 e = q - centre;
            e = float2(e.x * c + e.y * s, e.y * c - e.x * s) / float2(0.52, 0.13);
            if (dot(e, e) < 1) {
                float shade = 0.4 + 0.9 * random(k, l + 31);
                hit.t = (z - o.z) / d.z; hit.kind = LEAVES; hit.glow = 0;
                hit.normal = normalize(float3(s * 0.5, 0.6, -0.7));
                hit.albedo = float3(0.10, 0.26, 0.05) * shade;
                hit.moved = float3(sway - swayOf(l, before), 0);
                break;
            }
        }
    }
    // Two balls and a sign that cross the picture.
    for (uint m = 0; m < 2; m++) {
        float3 centre = ballAt(m, now);
        float radius = m ? 0.8 : 1.0;
        if (ball(o, d, centre, radius, t) && t < hit.t) {
            hit.t = t; hit.normal = (o + d * t - centre) / radius; hit.kind = MOVERS; hit.glow = 0;
            float2 uv = hit.normal.xy * 0.6;
            float size = length(dx - d) * t / radius * 0.6 * lod;
            hit.albedo = bricks.SampleGrad(wrap, uv, float2(size, 0), float2(0, size)).brg;
            hit.moved = centre - ballAt(m, before);
        }
    }
    plane(hit, o, d, 11, p, open);
    float card = cardAt(now);
    if (open && abs(p.x - card) < 1.2 && abs(p.y - 3.4) < 0.5) {
        float3 s = float3(0.35,0,0), u = float3(0,-0.35,0), z = float3(0,0,1);
        float2 shift = float2(-card * 0.35, 0);
        hit.t = (11 - o.z) / d.z; hit.normal = -z; hit.kind = MOVERS; hit.glow = 0;
        hit.albedo = picture(letters, onPlane(o, d, z, 11, s, u) + shift, onPlane(o, dx, z, 11, s, u) + shift, onPlane(o, dy, z, 11, s, u) + shift).rgb;
        hit.moved = float3(card - cardAt(before), 0, 0);
    }
    // Small lamps far brighter than white.
    for (uint q = 0; q < 14; q++) {
        float3 centre = float3(-7.5 + q * 1.15, 4.6 + 0.5 * sin(q * 2.4), 20.5);
        if (ball(o, d, centre, 0.012 + 0.0045 * (q % 5), t) && t < hit.t) {
            hit.t = t; hit.kind = POINTS; hit.albedo = 0; hit.moved = 0; hit.normal = -d;
            hit.glow = float3(1, 0.75, 0.45) * (q & 1 ? 140 : 45);
        }
    }
    return hit;
}

float3 sky(float3 d) {
    float h = saturate(normalize(d).y);
    return lerp(float3(0.75, 0.8, 0.9), float3(0.18, 0.35, 0.8), sqrt(h)) * 1.3;
}
float3 shade(Hit hit, float3 o, float3 d) {
    if (hit.kind == SKY) return sky(d);
    float3 p = o + d * hit.t;
    float sun = max(0, dot(hit.normal, SUN));
    if ((hit.kind == GROUND || hit.kind == WALL || hit.kind == BLOCKS) && shadowed(p + hit.normal * 1e-3, now)) sun = 0;
    float3 toLamp = float3(0, 7, 16) - p;
    float lamp = light * max(0, dot(hit.normal, normalize(toLamp)) * 0.5 + 0.5) * 60 / (4 + dot(toLamp, toLamp));
    return hit.albedo * (sun * float3(1.5, 1.4, 1.2) + float3(0.22, 0.27, 0.36) + lamp * float3(1.0, 0.8, 0.55)) + hit.glow;
}
// Rain drawn over the picture: neither depth nor motion knows of it.
float4 rainAt(float2 uv) {
    float2 q = uv * float2(90 * aspect, 7) + float2(uv.y * 6, 0);
    q.y -= now * 19;
    int2 cell = int2(floor(q));
    float2 e = frac(q);
    if (random(cell, 91) > 0.35) return 0;
    float x = 0.2 + 0.6 * random(cell, 92);
    float streak = step(abs(e.x - x), 0.09) * smoothstep(0, 0.5, e.y) * step(e.y, 0.9);
    return streak * rain * float4(0.55, 0.6, 0.7, 1);
}
// Where the surface is now minus where it was, of the picture's size.
float2 motionOf(Hit hit, float3 d, float2 pixel) {
    float3 was = hit.kind == SKY ? d : eye.xyz + d * hit.t - hit.moved - oldEye.xyz;
    float3 seen = float3(dot(was, oldRight.xyz), dot(was, oldUp.xyz), dot(was, oldForward.xyz));
    float2 uv = float2(seen.x / (seen.z * eye.w * aspect), -seen.y / (seen.z * eye.w)) * 0.5 + 0.5;
    return seen.z > 0 ? pixel / extent - uv : 0;
}

#ifdef TRUTH
RWTexture2D<float4> pictureOut : register(u0);
RWTexture2D<uint> kindOut : register(u1);
RWTexture2D<float2> movedOut : register(u2);
float radical(uint bits) { return reversebits(bits) * 2.3283064365386963e-10; }

[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(extent))) return;
    float3 sum = 0;
    uint wires = 0, points = 0, leaves = 0;
    for (uint s = 0; s < samples; s++) {
        float2 pixel = id.xy + float2((s + 0.5) / samples, radical(s) + 0.5 / samples);
        float3 d = rayOf(pixel, right.xyz, up.xyz, forward.xyz);
        Hit hit = trace(eye.xyz, d, rayOf(pixel + float2(1, 0), right.xyz, up.xyz, forward.xyz), rayOf(pixel + float2(0, 1), right.xyz, up.xyz, forward.xyz));
        float4 drops = rain > 0 ? rainAt(pixel / extent) : 0;
        sum += lerp(shade(hit, eye.xyz, d), drops.rgb, drops.a * 0.5);
        wires += hit.kind == WIRES; points += hit.kind == POINTS; leaves += hit.kind == LEAVES;
    }
    float3 d = rayOf(id.xy + 0.5, right.xyz, up.xyz, forward.xyz);
    Hit hit = trace(eye.xyz, d, d, d);
    uint kind = hit.kind;
    movedOut[id.xy] = motionOf(hit, d, id.xy + 0.5);
    if (kind == GROUND || kind == WALL || kind == BLOCKS || kind == SKY) {
        // Where something left within the last frames (the camera stands still there).
        float3 p = eye.xyz + d * hit.t + hit.normal * 1e-3;
        bool dark = kind != SKY && shadowed(p, now);
        for (uint k = 1; k <= recent; k++) {
            if (moverHit(eye.xyz, d, now - k * stride)) { kind = UNCOVERED; break; }
            if (kind != SKY && kind != SHADOW && shadowed(p, now - k * stride) != dark) kind = SHADOW;
        }
    }
    if (leaves != 0) kind = LEAVES;
    if (wires != 0) kind = WIRES;
    if (points != 0) kind = POINTS;
    pictureOut[id.xy] = float4(sum / samples, 1);
    kindOut[id.xy] = kind;
}
#else
RWTexture2D<float4> colorOut : register(u0);
RWTexture2D<float> depthOut : register(u1);
RWTexture2D<float2> motionOut : register(u2);
RWTexture2D<float> reactiveOut : register(u3);

[numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= uint2(extent))) return;
    float2 pixel = id.xy + 0.5 - jitter;
    float3 d = rayOf(pixel, right.xyz, up.xyz, forward.xyz);
    Hit hit = trace(eye.xyz, d, rayOf(pixel + float2(1, 0), right.xyz, up.xyz, forward.xyz), rayOf(pixel + float2(0, 1), right.xyz, up.xyz, forward.xyz));
    float4 drops = rain > 0 ? rainAt(pixel / extent) : 0;
    colorOut[id.xy] = float4(lerp(shade(hit, eye.xyz, d), drops.rgb, drops.a * 0.5), 1);
    reactiveOut[id.xy] = drops.a * 0.9;
    // Depth is reversed with no far end; the forward direction has length 1 along the view.
    depthOut[id.xy] = hit.kind == SKY ? 0 : NEAR / hit.t;
    motionOut[id.xy] = motionOf(hit, d, pixel);
}
#endif
