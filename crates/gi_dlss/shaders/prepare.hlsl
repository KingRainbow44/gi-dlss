// Copies the game's FSR 2 inputs into typed textures DLSS and DLSS-G can read, decoding the motion vectors.
Texture2D<float4> GameColor : register(t0);
Texture2D<float4> GameDepth : register(t1);
Texture2D<float4> GameMotion : register(t2);
RWTexture2D<unorm float4> Color : register(u0);
RWTexture2D<float> Depth : register(u1);
RWTexture2D<float2> Motion : register(u2);

cbuffer Params : register(b0) {
    uint2 RenderSize;
    float2 MotionToPixels;
    uint ColorIsSrgb;
};

float3 LinearToSrgb(float3 c) {
    return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= RenderSize)) {
        return;
    }
    float4 color = GameColor[id.xy];
    // sRGB views decode on load and the copy is UNORM, so re-encode.
    if (ColorIsSrgb != 0) {
        color.rgb = LinearToSrgb(saturate(color.rgb));
    }
    Color[id.xy] = color;
    Depth[id.xy] = GameDepth[id.xy].r;
    // The game stores sign(d) * sqrt(|d|) * 0.5 + 127/255 with d = uv_current - uv_previous.
    float2 s = (GameMotion[id.xy].xy - 127.0 / 255.0) * 2.0;
    Motion[id.xy] = sign(s) * s * s * MotionToPixels;
}
