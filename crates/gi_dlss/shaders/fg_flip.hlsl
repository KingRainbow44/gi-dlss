// Unity renders depth and motion bottom-up; DLSS-G wants them upright like the colour.
Texture2D<float> SourceDepth : register(t0);
Texture2D<float2> SourceMotion : register(t1);
RWTexture2D<float> Depth : register(u0);
RWTexture2D<float2> Motion : register(u1);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint2 size;
    SourceDepth.GetDimensions(size.x, size.y);
    if (any(id.xy >= size)) {
        return;
    }
    uint2 target = uint2(id.x, size.y - 1 - id.y);
    Depth[target] = SourceDepth[id.xy];
    // Pixel motion is prev - cur with y down, so a mirrored row also mirrors its sign.
    float2 motion = SourceMotion[id.xy];
    Motion[target] = float2(motion.x, -motion.y);
}
