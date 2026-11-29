
Texture2D<float4> scene : register(t0);
Texture2D<float> depth : register(t1);
Texture2D<float2> motion : register(t2);
Texture2D<float> exposureInput : register(t3);
RWTexture2D<float4> sceneOut : register(u0);
RWTexture2D<float> depthOut : register(u1);
RWTexture2D<float2> motionOut : register(u2);
RWTexture2D<float> exposureOut : register(u3);
RWTexture2D<uint> rejectedMotion : register(u4);
cbuffer Constants : register(b0) {
    uint2 extent; float2 toPixels;
    uint inputFlags; uint externalExposure; uint cameraMotionIncluded; uint rejectionReport;
    row_major float4x4 clipToPrevious;
    float2 rasterJitter; float2 motionJitterDelta;
};
bool fitsMotionTarget(float2 value) {
    return all((asuint(value) & 0x7fffffffu) <= asuint(65504.0f));
}
float2 cameraMotion(uint2 pixel, float z) {
    float2 ndc = ((float2(pixel) + 0.5 - rasterJitter) / extent - 0.5) * float2(2, -2);
    float4 previous = mul(float4(ndc, z, 1), clipToPrevious);
    if (!cameraMotionIncluded || !(previous.w > 0.0f) || !all(isfinite(previous))) return 0;
    float2 motion = (previous.xy / previous.w - ndc) * float2(0.5, -0.5) * extent + motionJitterDelta;
    return fitsMotionTarget(motion) ? motion : 0;
}
uint2 sourceTexel(uint2 pixel, uint bottomUpFlag) {
    if (inputFlags & bottomUpFlag) pixel.y = extent.y - 1 - pixel.y;
    return pixel;
}
[numthreads(8,8,1)] void main(uint3 id : SV_DispatchThreadID) {
    if (rejectionReport == 2) {
        if (all(id.xy == 0)) rejectedMotion[uint2(0,0)] = 0;
        return;
    }
    if (any(id.xy >= extent)) return;
    // Flags 64/128/256 are the independent bottom-up input facts in game_renderer.h.
    if (!(inputFlags & 1)) sceneOut[id.xy] = scene.Load(int3(sourceTexel(id.xy,64),0));
    float z = depth.Load(int3(sourceTexel(id.xy,128),0));
    depthOut[id.xy] = z;
    float2 motionPixels = motion.Load(int3(sourceTexel(id.xy,256),0)) * toPixels;
    if (!fitsMotionTarget(motionPixels)) {
        if (rejectionReport == 1) InterlockedOr(rejectedMotion[uint2(0,0)], 1u);
        motionPixels = cameraMotion(id.xy, z);
    }
    motionOut[id.xy] = motionPixels;
    if (externalExposure && all(id.xy == 0)) exposureOut[uint2(0,0)] = exposureInput.Load(int3(0,0,0));
}
