#include <metal_stdlib>
using namespace metal;

// Mirrors `Instance` in the interface crate.
struct Shape {
    float4 rect;
    float4 clip;
    float4 uv;
    float4 color;
    float4 shape;
};

struct Pixel {
    float4 at [[position]];
    float2 uv;
    uint id [[flat]];
};

vertex Pixel vertex_main(uint v [[vertex_id]], uint i [[instance_id]],
                         constant Shape* shapes [[buffer(0)]], constant float2& size [[buffer(1)]]) {
    constant Shape& s = shapes[i];
    float2 corner = float2(v & 1, v >> 1);
    float2 lo = max(s.rect.xy, s.clip.xy);
    float2 hi = max(min(s.rect.xy + s.rect.zw, s.clip.zw), lo);
    float2 p = mix(lo, hi, corner);
    float2 t = (p - s.rect.xy) / max(s.rect.zw, float2(0.0001));
    Pixel out;
    out.at = float4(p.x / size.x * 2.0 - 1.0, 1.0 - p.y / size.y * 2.0, 0.0, 1.0);
    out.uv = mix(s.uv.xy, s.uv.zw, t);
    out.id = i;
    return out;
}

// Distance to a rectangle with round corners, negative inside.
static float box(float2 p, float4 rect, float radius, uint corners) {
    float2 half_size = rect.zw * 0.5;
    float2 q = p - rect.xy - half_size;
    uint bit = (q.x > 0.0 ? 1u : 0u) + (q.y > 0.0 ? 2u : 0u);
    float r = (corners == 0u || (corners >> bit & 1u) != 0u) ? min(radius, min(half_size.x, half_size.y)) : 0.0;
    float2 d = abs(q) - half_size + r;
    return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - r;
}

static float gauss_edge(float x, float sigma) {
    float t = x / (sigma * 1.41421356);
    float a = abs(t);
    float e = 1.0 + (0.278393 + (0.230389 + 0.078108 * a * a) * a) * a;
    e *= e;
    float erf = sign(t) * (1.0 - 1.0 / (e * e));
    return 0.5 + 0.5 * erf;
}

fragment float4 fragment_main(Pixel in [[stage_in]], constant Shape* shapes [[buffer(0)]],
                              texture2d<float> mask [[texture(0)]], texture2d<float> colors [[texture(1)]]) {
    constexpr sampler near(filter::nearest);
    constexpr sampler smooth(filter::linear);
    constant Shape& s = shapes[in.id];
    float4 c = s.color;
    float2 p = in.at.xy;
    float a = 1.0;
    int kind = int(s.shape.z);
    if (kind == 1) {
        a = mask.sample(near, in.uv).r;
    } else if (kind == 2) {
        // Colors are already multiplied with alpha.
        // Nothing of the neighbors in the atlas may come in at the edges.
        float2 half_pixel = 0.5 / float2(colors.get_width(), colors.get_height());
        float4 t = colors.sample(smooth, clamp(in.uv, s.uv.xy + half_pixel, s.uv.zw - half_pixel));
        return float4(t.rgb * c.rgb, t.a) * c.a;
    } else if (kind == 0) {
        if (s.shape.x > 0.0 || s.shape.y > 0.0) {
            float d = box(p, s.rect, s.shape.x, uint(s.shape.w));
            a = saturate(0.5 - d);
            if (s.shape.y > 0.0) {
                a *= saturate(0.5 + d + s.shape.y);
            }
        }
    } else if (kind == 3) {
        // The rectangle is larger than what casts the shadow.
        float blur = max(s.shape.x, 1.0);
        float sigma = blur * 0.45;
        float2 lo = s.rect.xy + blur, hi = s.rect.xy + s.rect.zw - blur;
        float2 e = float2(gauss_edge(p.x - lo.x, sigma) - gauss_edge(p.x - hi.x, sigma),
                          gauss_edge(p.y - lo.y, sigma) - gauss_edge(p.y - hi.y, sigma));
        a = saturate(e.x) * saturate(e.y);
    } else if (kind == 4) {
        float width = s.shape.y, amplitude = (s.rect.w - width) * 0.5;
        float k = 6.2831853 / (s.rect.w * 2.0);
        float x = (p.x - s.rect.x) * k;
        float y = p.y - s.rect.y - s.rect.w * 0.5;
        float d = abs(y - sin(x) * amplitude) / sqrt(1.0 + pow(cos(x) * amplitude * k, 2.0));
        a = saturate(width * 0.5 + 0.5 - d);
    } else if (kind == 5) {
        float2 ab = s.uv.zw - s.uv.xy, ap = p - s.uv.xy;
        float t = saturate(dot(ap, ab) / max(dot(ab, ab), 0.0001));
        a = saturate(s.shape.y * 0.5 + 0.5 - length(ap - ab * t));
    } else if (kind == 6) {
        float step = max(s.rect.w, 1.0) * 2.0;
        a = fmod(p.x - s.rect.x, step) < step * 0.5 ? 1.0 : 0.0;
    }
    return float4(c.rgb, 1.0) * (c.a * a);
}
