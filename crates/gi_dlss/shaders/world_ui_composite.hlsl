// Premultiplied world UI layer; the blend state does C + D * (1 - A).
Texture2D<float4> Layer : register(t0);

float4 main(float4 position : SV_Position) : SV_Target {
    return Layer.Load(int3(position.xy, 0));
}
