// SPDX-License-Identifier: MIT
// A small room for ray reconstruction, traced without acceleration structures: a mirror wall, a
// glass pane, thin posts, a rough metal ball, a ball and a box that move, and four ceiling lights
// that can be off. A pixel asks one of them, so a single sample is as noisy as a game's. One estimator serves the noisy frame and, over many samples, the clean picture.
cbuffer Frame : register(b0) {
    row_major float4x4 toWorld;         // View to world.
    row_major float4x4 toClip;          // World to clip, without jitter.
    row_major float4x4 toClipBefore;
    uint2 extent;
    float2 jitter;                      // Pixels.
    float2 slope;                       // Half the view's width and height at distance one.
    uint seed, samples;
    float3 ballNow; float light;
    float3 ballBefore; uint spread;     // Nonzero: samples cover the pixel.
    float3 boxNow; uint first;          // Samples accumulated before.
    float3 boxBefore; float bright;     // What all light is multiplied with.
};

RWTexture2D<float4> colour : register(u0);
RWTexture2D<float4> diffuse : register(u1);         // Without albedo; length of the ray.
RWTexture2D<float4> specular : register(u2);
RWTexture2D<float> depth : register(u3);
RWTexture2D<float2> motion : register(u4);          // Current minus previous UV.
RWTexture2D<float4> normals : register(u5);         // World; roughness.
RWTexture2D<float4> diffuseAlbedo : register(u6);
RWTexture2D<float4> specularAlbedo : register(u7);
RWTexture2D<float> specularDistance : register(u8);
RWTexture2D<float2> specularMotion : register(u9);  // Previous minus current pixels.
RWTexture2D<float> glass : register(u10);
RWTexture2D<float4> emission : register(u11);
Texture2D<float4> cleanDiffuse : register(t0);
Texture2D<float4> cleanSpecular : register(t1);

static const float PI = 3.14159265;
static const float MISS = 65504.0;
static const float NEAR = 0.05;
static const uint WALL = 0, MIRROR = 1, PANE = 2, MOVING = 3, POSTS = 4, SKY = 5;

struct Random { uint state; };
uint next(inout Random r) {
    r.state = r.state * 747796405u + 2891336453u;
    uint word = ((r.state >> ((r.state >> 28) + 4)) ^ r.state) * 277803737u;
    return (word >> 22) ^ word;
}
float unit(inout Random r) { return (next(r) >> 8) * (1.0 / 16777216.0); }
uint mix3(uint a, uint b, uint c) {
    uint h = a * 0x8da6b343u ^ b * 0xd8163841u ^ c * 0xcb1ab31fu;
    h ^= h >> 16; h *= 0x7feb352du; h ^= h >> 15; h *= 0x846ca68bu; h ^= h >> 16;
    return h;
}

struct Hit {
    float t; float3 n; float3 base; float metal; float rough; float3 light; uint kind; float3 step;
};

void plane(float3 o, float3 d, float3 n, float at, inout Hit h, float3 base, float metal, float rough, uint kind) {
    float along = dot(d, n);
    if (abs(along) < 1e-6) return;
    float t = (at - dot(o, n)) / along;
    if (t > 1e-3 && t < h.t) {
        h.t = t; h.n = along < 0 ? n : -n; h.base = base; h.metal = metal; h.rough = rough;
        h.light = 0; h.kind = kind; h.step = 0;
    }
}

void ball(float3 o, float3 d, float3 c, float r, inout Hit h, float3 base, float metal, float rough, uint kind, float3 step) {
    float3 to = o - c;
    float b = dot(to, d), q = dot(to, to) - r * r, s = b * b - q;
    if (s <= 0) return;
    s = sqrt(s);
    float t = -b - s > 1e-3 ? -b - s : -b + s;
    if (t > 1e-3 && t < h.t) {
        h.t = t; h.n = normalize(o + d * t - c); h.base = base; h.metal = metal; h.rough = rough;
        h.light = 0; h.kind = kind; h.step = step;
    }
}

void block(float3 o, float3 d, float3 c, float3 e, inout Hit h, float3 base, float rough, uint kind, float3 step) {
    float3 inv = 1 / (abs(d) < 1e-7 ? 1e-7 : d);
    float3 a = (c - e - o) * inv, b = (c + e - o) * inv;
    float3 lo = min(a, b), hi = max(a, b);
    float t0 = max(lo.x, max(lo.y, lo.z)), t1 = min(hi.x, min(hi.y, hi.z));
    if (t0 > t1 || t0 < 1e-3 || t0 >= h.t) return;
    h.t = t0;
    h.n = t0 == lo.x ? float3(-sign(d.x), 0, 0) : t0 == lo.y ? float3(0, -sign(d.y), 0) : float3(0, 0, -sign(d.z));
    h.base = base; h.metal = 0; h.rough = rough; h.light = 0; h.kind = kind; h.step = step;
}

static const float LIGHT_HEIGHT = 3.95, LIGHT_POWER = 40;
static const float2 LIGHT_SIZE = float2(0.3, 0.2);     // Half extents.
float2 lightAt(uint i) { return float2(i & 1 ? 1.9 : -1.7, i & 2 ? -4.1 : 0.6); }

Hit trace(float3 o, float3 d) {
    Hit h;
    h.t = 1e9; h.n = 0; h.base = 0; h.metal = 0; h.rough = 1; h.kind = SKY; h.step = 0;
    h.light = bright * float3(0.25, 0.32, 0.45) * (0.6 + 0.4 * d.y);
    float3 was = h.light;
    plane(o, d, float3(0, 1, 0), 0, h, 0.6, 0, 0.35, WALL);
    if (h.kind == WALL) {
        float3 p = o + d * h.t;
        bool odd = (int(floor(p.x * 1.5)) + int(floor(p.z * 1.5))) & 1;
        h.base = odd ? float3(0.65, 0.6, 0.5) : float3(0.12, 0.12, 0.14);
        if (p.z > 7) { h.t = 1e9; h.kind = SKY; h.light = was; }
    }
    float t = h.t;
    plane(o, d, float3(0, 0, 1), -6, h, 0.7, 0, 0.8, WALL);
    if (h.t < t) {
        float3 p = o + d * h.t;
        h.base = frac(p.x * 4) < 0.5 ? float3(0.75, 0.72, 0.65) : float3(0.25, 0.4, 0.5);
        t = h.t;
    }
    plane(o, d, float3(1, 0, 0), -4, h, float3(0.6, 0.15, 0.1), 0, 0.7, WALL);
    plane(o, d, float3(1, 0, 0), 4, h, 0.95, 1, 0.0, MIRROR);
    plane(o, d, float3(0, 1, 0), 4, h, 0.7, 0, 0.9, WALL);
    if (h.kind != SKY && h.kind != MIRROR && abs(h.n.y) > 0.5) {
        float3 p = o + d * h.t;
        [unroll] for (uint l = 0; l < 4; ++l)
            if (p.y > 3.5 && all(abs(p.xz - lightAt(l)) < LIGHT_SIZE)) { h.light = bright * LIGHT_POWER * light; h.base = 0.1; }
    }
    ball(o, d, float3(-1.6, 0.7, -3.6), 0.7, h, float3(1.0, 0.76, 0.33), 1, 0.3, WALL, 0);
    ball(o, d, ballNow, 0.5, h, float3(0.2, 0.55, 0.25), 0, 0.15, MOVING, ballNow - ballBefore);
    block(o, d, boxNow, float3(0.35, 0.6, 0.35), h, float3(0.75, 0.3, 0.15), 0.5, MOVING, boxNow - boxBefore);
    [loop] for (uint i = 0; i < 6; ++i)
        block(o, d, float3(0.9 + 0.16 * i, 0.7, -4.4), float3(0.02, 0.7, 0.02), h, 0.55, 0.6, POSTS, 0);
    return h;
}

// Light that arrives at a surface straight from one of the four lights and, by a constant, from
// everything the rays do not follow. Divided by pi: multiply with the albedo.
float3 arriving(float3 p, float3 n, inout Random r) {
    float3 sum = bright * 0.06;
    float2 u = float2(unit(r), unit(r)) * 2 - 1;
    float2 on = lightAt(next(r) >> 30) + u * LIGHT_SIZE;
    float3 to = float3(on.x, LIGHT_HEIGHT, on.y) - p;
    float d2 = dot(to, to), d = sqrt(d2);
    to /= d;
    float cosine = dot(n, to), away = to.y;
    if (light > 0 && cosine > 0 && away > 0) {
        Hit h = trace(p + n * 2e-3, to);
        if (h.t > d - 0.08)
            sum += bright * 4 * LIGHT_POWER * light * cosine * away * (4 * LIGHT_SIZE.x * LIGHT_SIZE.y) / (PI * d2);
    }
    return sum;
}

float3 leaving(float3 o, float3 d, Hit h, bool seesLight, inout Random r) {
    if (h.kind == SKY) return h.light;
    float3 p = o + d * h.t;
    float3 albedo = h.metal > 0 ? h.base * 0.5 : h.base;
    return (seesLight ? h.light : 0) + albedo * arriving(p, h.n, r);
}

void basis(float3 n, out float3 a, out float3 b) {
    float s = n.z >= 0 ? 1 : -1, k = -1 / (s + n.z), m = n.x * n.y * k;
    a = float3(1 + s * n.x * n.x * k, s * m, -s * n.x);
    b = float3(m, s + n.y * n.y * k, -n.y);
}

// Ray Tracing Gems, chapter 32, as both vendors' manuals give it.
float3 averaged(float3 f0, float alpha, float NoV) {
    float4 X = float4(1, NoV, NoV * NoV, NoV * NoV * NoV);
    float4 Y = float4(1, alpha, alpha * alpha, alpha * alpha * alpha);
    float2x2 M1 = float2x2(0.99044, -1.28514, 1.29678, -0.755907);
    float3x3 M2 = float3x3(1, 2.92338, 59.4188, 20.3225, -27.0302, 222.592, 121.563, 626.13, 316.627);
    float2x2 M3 = float2x2(0.0365463, 3.32707, 9.0632, -9.04756);
    float3x3 M4 = float3x3(1, 3.59685, -1.36772, 9.04401, -16.3174, 9.22949, 5.56589, 19.7886, -20.2123);
    float bias = dot(mul(M1, X.xy), Y.xy) / dot(mul(M2, X.xyw), Y.xyw);
    float scale = dot(mul(M3, X.xy), Y.xy) / dot(mul(M4, X.xzw), Y.xyw);
    bias *= saturate(f0.g * 50);
    return f0 * max(0, scale) + max(0, bias);
}

struct Surface {
    float3 diffuse, specular, diffuseAlbedo, specularAlbedo, emission, normal;
    float diffuseLength, specularLength, roughness, depth;
    float2 motion, specularMotion;
    bool glass; uint kind;
};

float2 pixelOf(float3 p, float4x4 to) {
    float4 c = mul(float4(p, 1), to);
    return (c.xy / c.w * float2(0.5, -0.5) + 0.5) * extent;
}

Surface sampleAt(float2 at, inout Random r) {
    Surface s;
    float2 ndc = at / extent * float2(2, -2) + float2(-1, 1);
    float3 eye = toWorld[3].xyz;
    float3 d = normalize(mul(float3(ndc * slope, -1), (float3x3)toWorld));
    Hit h = trace(eye, d);
    float3 p = eye + d * h.t;

    // The pane: z = -2.2, clear, with its own reflection. What lies behind keeps depth and motion.
    float pane = (-2.2 - eye.z) / d.z;
    float3 on = eye + d * pane;
    s.glass = pane > 0 && pane < h.t && on.x > -3.4 && on.x < -0.7 && on.y > 0.3 && on.y < 2.6;
    s.kind = s.glass ? PANE : h.kind;
    float3 n = h.n, from = p;
    float3 f0 = lerp(0.04, h.base, h.metal);
    float alpha = h.rough * h.rough;
    s.diffuseAlbedo = h.base * (1 - h.metal);
    s.roughness = h.rough;
    s.emission = h.kind == SKY ? h.light : h.light;
    if (s.glass) {
        n = float3(0, 0, d.z < 0 ? 1 : -1); from = on; f0 = 0.08; alpha = 0; s.roughness = 0;
    }
    float NoV = saturate(-dot(d, n));
    s.specularAlbedo = alpha == 0 ? f0 + (1 - f0) * pow(1 - NoV, 5) : averaged(f0, alpha, NoV);
    if (s.glass) { s.diffuseAlbedo *= 1 - s.specularAlbedo; s.emission *= 1 - s.specularAlbedo; }
    s.normal = n;

    s.diffuse = 0; s.specular = 0; s.diffuseLength = MISS; s.specularLength = MISS;
    s.motion = 0; s.specularMotion = 0; s.depth = 0;
    float2 here = pixelOf(eye + d * 1e4, toClip);
    if (h.kind == SKY) {
        s.motion = (here - pixelOf(eye + d * 1e4, toClipBefore)) / extent;
        s.normal = s.glass ? n : 0;
        if (!s.glass) { s.diffuseAlbedo = 0; s.specularAlbedo = 0; s.roughness = 1; return s; }
    } else {
        s.depth = NEAR / dot(p - eye, -toWorld[2].xyz);
        s.motion = (pixelOf(p, toClip) - pixelOf(p - h.step, toClipBefore)) / extent;
        // Diffuse: one light straight, and one ray.
        float3 a, b;
        basis(h.n, a, b);
        float turn = 2 * PI * unit(r), u = unit(r), out2 = sqrt(u);
        float3 w = a * (cos(turn) * out2) + b * (sin(turn) * out2) + h.n * sqrt(1 - u);
        float3 o = p + h.n * 2e-3;
        if (h.metal == 0) {
            Hit g = trace(o, w);
            s.diffuse = arriving(p, h.n, r) + leaving(o, w, g, false, r);
            s.diffuseLength = g.kind == SKY ? MISS : g.t;
        }
    }
    // Specular: one ray by the distribution of visible normals (Heitz 2018).
    float3 a, b;
    basis(n, a, b);
    float3 v = float3(dot(-d, a), dot(-d, b), dot(-d, n)), m = float3(0, 0, 1);
    if (alpha > 0) {
        float3 vh = normalize(float3(alpha * v.xy, v.z));
        float l2 = dot(vh.xy, vh.xy);
        float3 t1 = l2 > 0 ? float3(-vh.y, vh.x, 0) / sqrt(l2) : float3(1, 0, 0), t2 = cross(vh, t1);
        float rr = sqrt(unit(r)), phi = 2 * PI * unit(r), p1 = rr * cos(phi), p2 = rr * sin(phi);
        float k = 0.5 * (1 + vh.z);
        p2 = (1 - k) * sqrt(1 - p1 * p1) + k * p2;
        float3 nh = p1 * t1 + p2 * t2 + sqrt(max(0, 1 - p1 * p1 - p2 * p2)) * vh;
        m = normalize(float3(alpha * nh.xy, max(0, nh.z)));
    }
    float3 local = reflect(-v, m);
    if (local.z > 0) {
        float3 w = a * local.x + b * local.y + n * local.z;
        float3 o = from + n * 2e-3;
        Hit g = trace(o, w);
        float3 f = f0 + (1 - f0) * pow(1 - saturate(dot(v, m)), 5);
        float a2 = alpha * alpha;
        float lv = sqrt(1 + a2 * dot(v.xy, v.xy) / (v.z * v.z)), ll = sqrt(1 + a2 * dot(local.xy, local.xy) / (local.z * local.z));
        s.specular = leaving(o, w, g, true, r) * f * ((1 + lv) / (lv + ll)) / max(s.specularAlbedo, 1e-4);
        bool far = g.kind == SKY;
        s.specularLength = far ? MISS : g.t;
        // Where the mirrored point seems to be, exact for the flat mirrors.
        float reach = far ? 1e4 : g.t;
        float3 seen = from + d * reach;
        float3 step = far ? 0 : g.step;
        step -= 2 * dot(step, n) * n;
        s.specularMotion = pixelOf(seen - step, toClipBefore) - pixelOf(seen, toClip);
    }
    return s;
}

float3 composed(Surface s) {
    return s.diffuse * s.diffuseAlbedo + s.specular * s.specularAlbedo + s.emission;
}

[numthreads(8, 8, 1)] void TraceMain(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= extent)) return;
    float3 d = 0, s = 0;
    Surface kept;
    [loop] for (uint i = 0; i < samples; ++i) {
        Random r;
        r.state = mix3(id.x + (id.y << 16), seed, i);
        Surface one = sampleAt(float2(id.xy) + 0.5 - jitter, r);
        d += one.diffuse; s += one.specular;
        if (i == 0) kept = one;
    }
    kept.diffuse = d / samples; kept.specular = s / samples;
    colour[id.xy] = float4(composed(kept), 1);
    diffuse[id.xy] = float4(kept.diffuse, kept.diffuseLength);
    specular[id.xy] = float4(kept.specular, kept.specularLength);
    depth[id.xy] = kept.depth;
    motion[id.xy] = kept.motion;
    normals[id.xy] = float4(kept.normal, kept.roughness);
    diffuseAlbedo[id.xy] = float4(kept.diffuseAlbedo, 1);
    specularAlbedo[id.xy] = float4(kept.specularAlbedo, 1);
    specularDistance[id.xy] = kept.specularLength;
    specularMotion[id.xy] = kept.specularMotion;
    glass[id.xy] = kept.glass ? 1 : 0;
    emission[id.xy] = float4(kept.emission, 1);
}

// The sum of samples over the whole pixel, and what the pixel's middle shows.
[numthreads(8, 8, 1)] void ReferenceMain(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= extent)) return;
    float3 sum = 0;
    float kind = 0;
    [loop] for (uint i = 0; i < samples; ++i) {
        Random r;
        r.state = mix3(id.x + (id.y << 16), seed, first + i);
        Surface s = sampleAt(float2(id.xy) + float2(unit(r), unit(r)), r);
        sum += composed(s);
    }
    if (first == 0) {
        Random r;
        r.state = 1;
        kind = sampleAt(float2(id.xy) + 0.5, r).kind;
        colour[id.xy] = float4(sum, kind);
    } else {
        float4 before = colour[id.xy];
        colour[id.xy] = float4(before.rgb + sum, before.a);
    }
}

// The scene from denoised signals.
[numthreads(8, 8, 1)] void ComposeMain(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= extent)) return;
    colour[id.xy] = float4(cleanDiffuse[id.xy].rgb * diffuseAlbedo[id.xy].rgb
        + cleanSpecular[id.xy].rgb * specularAlbedo[id.xy].rgb + emission[id.xy].rgb, 1);
}
