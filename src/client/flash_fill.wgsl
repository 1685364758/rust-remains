// Flash composites UI gradients in display space. Approximate that over
// a dark backdrop without brightening the translucent outer bands.
@group(1) @binding(0) var art: texture_2d<f32>;
@group(1) @binding(1) var art_sampler: sampler;
@group(1) @binding(2) var<uniform> opacity: f32;

@fragment
fn fragment(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let sample = textureSample(art, art_sampler, uv);
    let a = saturate(sample.a * opacity);
    let linear = select(pow((a + 0.055) / 1.055, 2.4), a / 12.92, a <= 0.04045);
    return vec4(sample.rgb, linear);
}
