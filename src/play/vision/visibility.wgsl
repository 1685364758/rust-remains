@group(2) @binding(0) var map: texture_2d<f32>;
@group(2) @binding(1) var bilinear: sampler;
@group(2) @binding(2) var<uniform> red: f32;

@fragment
fn fragment(@location(2) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let visible = textureSample(map, bilinear, uv).r;
    // Grafon.warShadow multiplies by a red-tinted black overlay with
    // alpha 1-visible. Its color offset only applies to the covered part.
    let srgb = vec3<f32>(mix(red, 1.0, visible), visible, visible);
    return vec4<f32>(pow(srgb, vec3<f32>(2.2)), 1.0);
}
