// The mouse pointer as one triangle over the place where it is. After a change:
//   fxc /T vs_4_0 /E corners /O3 /Qstrip_reflect /Qstrip_debug /Fo pointer_vs.cso pointer.hlsl
//   fxc /T ps_4_0 /E colours /O3 /Qstrip_reflect /Qstrip_debug /Fo pointer_ps.cso pointer.hlsl
Texture2D<float4> shape : register(t0);

struct Corner { float4 at : SV_Position; float2 part : PART; };

Corner corners(uint i : SV_VertexID) {
    Corner c;
    c.part = float2((i << 1) & 2, i & 2);
    c.at = float4(c.part.x * 2 - 1, 1 - c.part.y * 2, 0, 1);
    return c;
}

float4 colours(Corner c) : SV_Target {
    uint w, h;
    shape.GetDimensions(w, h);
    return shape.Load(int3(c.part * float2(w, h), 0));
}
