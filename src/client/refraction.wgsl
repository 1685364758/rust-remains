struct Lens {
    center: vec2<f32>,
    height: f32,
    radius: f32,
    inverse: vec4<f32>,
    uv_rect: vec4<f32>,
}

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var mask: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> lens: Lens;

fn silhouette(uv: vec2<f32>) -> f32 {
    if any(uv < vec2(0.0)) || any(uv > vec2(1.0)) {
        return 0.0;
    }
    // Keep the bilinear footprint inside the current pose on a creature atlas.
    let inset = 0.5 / vec2<f32>(textureDimensions(mask));
    let span = lens.uv_rect.zw;
    let point = lens.uv_rect.xy + clamp(uv * span, inset, span - inset);
    return textureSampleLevel(mask, linear_sampler, point, 0.0).a;
}

fn slope(uv: vec2<f32>, axis: vec2<f32>) -> f32 {
    return silhouette(uv + axis) - silhouette(uv - axis);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let delta = position.xy - lens.center;
    let uv = mat2x2<f32>(lens.inverse.xy, lens.inverse.zw) * delta + vec2(0.5);
    let coverage = silhouette(uv);
    if coverage < 0.004 {
        discard;
    }

    // Short axial samples follow the silhouette. Wider diagonals round the interior.
    let x = lens.inverse.xy * lens.height;
    let y = lens.inverse.zw * lens.height;
    let near = vec2(slope(uv, x * 0.038), slope(uv, y * 0.038));
    let d1 = slope(uv, (x + y) * 0.078);
    let d2 = slope(uv, (x - y) * 0.078);
    let far = vec2(d1 + d2, d1 - d2) * 0.7071;
    let normal = near * 0.64 + far * 0.53 - delta * (1.3 / lens.height);
    let offset = normal / max(1.0, length(normal)) * lens.radius * coverage;
    let screen_uv = (position.xy + offset) / vec2<f32>(textureDimensions(scene));
    return textureSampleLevel(scene, linear_sampler, screen_uv, 0.0);
}
