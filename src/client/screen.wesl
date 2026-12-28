import bevy_sprite_render::{
    mesh2d::vertex_output::VertexOutput,
    sprite_mesh::functions as sprite,
};
@if(TONEMAP_IN_SHADER)
import bevy_sprite_render::mesh2d::view_bindings::view;
@if(TONEMAP_IN_SHADER)
import bevy_core_pipeline::tonemapping;
@if(SRGB_OUTPUT)
import bevy_render::color_operations::linear_to_srgb;
@if(OKLAB_OUTPUT)
import bevy_render::color_operations::linear_rgb_to_oklab;

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    // Both generated canvases and source PNGs are straight alpha. Apply
    // coverage in linear space before the sprite tint, which already
    // includes the particle's lifetime fade in its RGB channels.
    let texel = sprite::sample_sprite_texture(mesh.uv, mesh.instance_index);
    let light = vec4<f32>(texel.rgb * texel.a, texel.a);
    var color = sprite::get_final_color(light, mesh.instance_index);
    @if(TONEMAP_IN_SHADER)
    color = tonemapping::tone_mapping(color, view.color_grading);
    @if(SRGB_OUTPUT)
    color = vec4(linear_to_srgb(color.rgb), color.a);
    @if(OKLAB_OUTPUT)
    color = vec4(linear_rgb_to_oklab(color.rgb), color.a);
    return color;
}
