// Stand.clearFilter knocks out the source. Use only the alpha of the
// displayed item or garment to trace its outline.
@group(1) @binding(0) var art: texture_2d<f32>;
@group(1) @binding(1) var art_sampler: sampler;
@group(1) @binding(2) var<uniform> widths: vec4<f32>;

fn coverage(uv: vec2<f32>, offset: vec2<f32>) -> f32 {
    let dx = vec2<f32>(offset.x, 0.0);
    let dy = vec2<f32>(0.0, offset.y);
    return 0.25 * (
        textureSample(art, art_sampler, uv + dx).a +
        textureSample(art, art_sampler, uv - dx).a +
        textureSample(art, art_sampler, uv + dy).a +
        textureSample(art, art_sampler, uv - dy).a
    );
}

@fragment
fn fragment(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let outside = 1.0 - textureSample(art, art_sampler, uv).a;
    var alpha = coverage(uv, widths.xy);
    // Stand.showWeapon adds a wider glow. Clothing and artifacts only
    // have the narrow outline.
    if widths.z > 0.0 {
        alpha += coverage(uv, widths.zw) * 0.25;
    }
    return vec4<f32>(0.0, 1.0, 0.31855, min(alpha, 1.0) * outside);
}
