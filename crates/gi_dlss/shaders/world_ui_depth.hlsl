// Point-samples the render-size scene depth into the display-size target.
Texture2D<float> SceneDepth : register(t0);

cbuffer Params : register(b0) {
    float2 RenderPerDisplay;
    // Scene depth is jittered and the names are not: unjittered x sits at x - Jitter.
    float2 Jitter;
};

float main(float4 position : SV_Position) : SV_Depth {
    return SceneDepth.Load(int3(floor(position.xy * RenderPerDisplay - Jitter), 0));
}
