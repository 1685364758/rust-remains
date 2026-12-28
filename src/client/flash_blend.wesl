import bevy_sprite_render::{
    mesh2d::vertex_output::VertexOutput,
    sprite_mesh::functions as sprite,
};
import rust_remains::client::sprite_color::{to_srgb, from_srgb, elite_color};

struct Flash {
    offset: vec3f,
    mode: u32,
}
@group(2) @binding(20) var<uniform> flash: Flash;

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4f {
    let mode = flash.mode;
    let sample = sprite::sample_sprite_texture(mesh.uv, mesh.instance_index);
    if mode == 4u {
        // The source transform precedes temporary sprite tint and opacity.
        let elite = vec4f(elite_color(sample.rgb, flash.offset), sample.a);
        let tinted = sprite::get_final_color(elite, mesh.instance_index);
        return vec4f(tinted.rgb * tinted.a, tinted.a);
    }
    let tex = sprite::get_final_color(sample, mesh.instance_index);
    let s = to_srgb(clamp(tex.rgb, vec3f(0.), vec3f(1.)));
    let a = tex.a;
    // Flash blended these colors in byte (sRGB) space. Approximate that on
    // the linear render target around a dim room tone, without sampling the
    // framebuffer or changing the order of these sprites.
    let b = vec3f(0.18);
    let one = vec3f(1.);
    let base = from_srgb(b);
    if mode == 0u {
        // Choose coverage from a white highlight, then encode each channel
        // against the same background. Roll off the opaque white core but
        // leave the lower-alpha silhouette and the authored frame timing.
        let opacity_in = a * (1. - 0.35 * a * a);
        let coverage = (from_srgb(mix(b, one, opacity_in)) - base) / (one - base);
        // Dark channels can require more coverage to represent darkening.
        let blended = from_srgb(mix(b, s, opacity_in));
        let dark = 1. - min(blended.r, min(blended.g, blended.b)) / base.r;
        let opacity = max(coverage.r, dark);
        return vec4f(max(vec3f(0.), blended - base * (1. - opacity)), opacity);
    }
    if mode == 3u {
        // Hard Light is Multiply below middle grey and Screen above it.
        // Apply only the dark channels in this pass.
        let keep = mix(one, min(one, 2. * s), a);
        return vec4f(from_srgb(b * keep) / base, 0.);
    }
    // Hard Light uses the authored alpha on the source channel. Keep the
    // attenuation separate: it belongs to the teleport departure only.
    let light = select(0.78 * s, max(vec3f(0.), 2. * s - one), mode == 2u) * a;
    return vec4f((from_srgb(b + (one - b) * light) - base) / (one - base), a);
}
