// A single triangle covers the pointer viewport. Clipping at the desktop edges
// preserves the local bitmap coordinates, including negative pointer origins.
struct VertexOutput {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

VertexOutput vertex(uint id : SV_VertexID) {
    VertexOutput v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.position = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}

Texture2D<float4> pointerImage : register(t0);
Texture2D<float4> background : register(t1);

float3 pointerColor(float3 rgb) {
#if defined(SCRGB) || defined(HDR10)
    rgb = (rgb <= 0.04045) ? rgb / 12.92 : pow((rgb + 0.055) / 1.055, 2.4);
#endif
#ifdef HDR10
    // Same BT.709 -> BT.2020 and 80-nit reference white as convert.rs.
    rgb = mul(float3x3(0.627404, 0.329283, 0.043313,
                       0.069097, 0.919540, 0.011362,
                       0.016391, 0.088013, 0.895595), rgb);
    float3 m = pow(rgb * (80.0 / 10000.0), 2610.0 / 16384.0);
    rgb = pow((0.8359375 + 18.8515625 * m) / (1 + 18.6875 * m), 78.84375);
#endif
    return rgb;
}

float4 pixel(VertexOutput input) : SV_Target {
    uint width, height;
    pointerImage.GetDimensions(width, height);
    int3 texel = int3(input.uv * float2(width, height), 0);
    float4 cursor = pointerImage.Load(texel);
    if (!any(cursor)) discard;
    float3 desktop = background.Load(texel).rgb;
    if (cursor.a == 0) {
        float white = pointerColor(1.0).r;
        uint3 base = (uint3)round(saturate(desktop / white) * 255);
        uint3 mask = (uint3)round(cursor.rgb * 255);
        return float4((base ^ mask) * (white / 255), 1);
    }
    return float4(lerp(desktop, pointerColor(cursor.rgb), cursor.a), 1);
}
