// Pixel-space quads from the CPU, mapped to clip space with y down.
cbuffer Params : register(b0) {
    float2 inverse_size;
    float linear_target;
    float padding;
};

struct Output {
    float4 position : SV_Position;
    float2 texel : TEXCOORD0;
    float4 colour : COLOR0;
};

Output main(float2 position : POSITION, float2 texel : TEXCOORD0, float4 colour : COLOR0) {
    Output output;
    output.position = float4(position * inverse_size * float2(2, -2) + float2(-1, 1), 0, 1);
    output.texel = texel;
    output.colour = colour;
    return output;
}
