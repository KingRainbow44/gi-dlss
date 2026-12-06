// Texel x below 0 is a solid quad; glyphs Load the 1-bit atlas, so no sampler is bound.
Texture2D<float> Font : register(t0);

cbuffer Params : register(b0) {
    float2 inverse_size;
    float linear_target;
    float padding;
};

float4 main(float4 position : SV_Position, float2 texel : TEXCOORD0, float4 colour : COLOR0) : SV_Target {
    float coverage = texel.x < 0 ? 1 : Font.Load(int3(floor(texel), 0));
    // Colours are authored in sRGB; an sRGB or float target expects linear values.
    float3 rgb = linear_target > 0.5 ? pow(colour.rgb, 2.2) : colour.rgb;
    return float4(rgb, colour.a * coverage);
}
