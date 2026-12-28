import bevy_sprite_render::{
    mesh2d::vertex_output::VertexOutput,
    sprite_mesh::bindings::{material, texture, texture_sampler},
    sprite_mesh::functions as sprite,
};
@if(TONEMAP_IN_SHADER)
import bevy_sprite_render::mesh2d::view_bindings::view;
@if(TONEMAP_IN_SHADER)
import bevy_core_pipeline::tonemapping;
import bevy_render::color_operations::{linear_to_srgb, srgb_to_linear};
@if(OKLAB_OUTPUT)
import bevy_render::color_operations::linear_rgb_to_oklab;

@group(constants::MATERIAL_BIND_GROUP) @binding(20) var<uniform> frost: u32;

// Vello writes straight alpha. Weight samples by coverage to keep transparent
// texels from darkening the edge, then return to Bevy's straight-alpha blend.
fn covered(color: vec4<f32>) -> vec4<f32> {
    return vec4(color.rgb * color.a, color.a);
}

// Bilinear taps approximate the 3 px camouflage filter. The four samples
// straddle the center, including when the horizontal dash is also active.
fn body(uv: vec2<f32>, blur: vec2<f32>) -> vec4<f32> {
    if blur.y <= 0.0 {
        return covered(textureSampleLevel(texture, texture_sampler, uv, 0.0));
    }
    let across = vec2(blur.x, -blur.y);
    return 0.25 * (
        covered(textureSampleLevel(texture, texture_sampler, uv + blur, 0.0))
        + covered(textureSampleLevel(texture, texture_sampler, uv - blur, 0.0))
        + covered(textureSampleLevel(texture, texture_sampler, uv + across, 0.0))
        + covered(textureSampleLevel(texture, texture_sampler, uv - across, 0.0))
    );
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let uv = sprite::get_final_uv(mesh.uv, mesh.instance_index);
    // Resolve padding in texels. Equal margins on both axes are camouflage,
    // any additional horizontal padding belongs to the dash.
    let size = vec2<f32>(textureDimensions(texture));
    let pad = max(-material.uv_transform[2].xy * size, vec2(0.0));
    let radius = (pad.x - pad.y) / size.x;
    let pixel = fwidth(uv.x);
    var texel: vec4<f32>;
    if pad.x > 0.0 {
        let blur = (pad.y * 0.5) / size;
        let step_uv = max(pixel, 1.0 / size.x);
        let count = select(1, max(2, i32(ceil(radius / step_uv))), pad.x - pad.y >= 0.5);
        let stride = vec2(radius / f32(count), 0.0);
        // Quadratic B-spline = three box filters convolved in one pass.
        var sum = 0.75 * body(uv, blur);
        var weight = 0.75;
        for (var i = 1; i < count; i++) {
            let x = 1.5 * f32(i) / f32(count);
            let tail = 1.5 - x;
            let w = select(0.5 * tail * tail, 0.75 - x * x, x < 0.5);
            let delta = stride * f32(i);
            sum += w * (body(uv - delta, blur) + body(uv + delta, blur));
            weight += 2.0 * w;
        }
        texel = vec4(sum.rgb / max(sum.a, 1e-7), sum.a / weight);
    } else {
        texel = textureSampleLevel(texture, texture_sampler, uv, 0.0);
    }
    if frost != 0u {
        // Effect.visEff applies its color transform in sRGB. Keep coverage
        // intact, then let the room tint and camouflage opacity apply.
        let icy = linear_to_srgb(texel.rgb) * vec3(0.7, 0.7, 1.0)
            + vec3(100.0, 100.0, 130.0) / 255.0;
        texel = vec4(srgb_to_linear(min(icy, vec3(1.0))), texel.a);
    }
    var color = sprite::get_final_color(texel, mesh.instance_index);
    @if(TONEMAP_IN_SHADER)
    color = tonemapping::tone_mapping(color, view.color_grading);
    @if(SRGB_OUTPUT)
    color = vec4(linear_to_srgb(color.rgb), color.a);
    @if(OKLAB_OUTPUT)
    color = vec4(linear_rgb_to_oklab(color.rgb), color.a);
    return color;
}
