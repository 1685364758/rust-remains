import rust_remains::client::sats_color::sats_hard_light;
import rust_remains::client::sprite_color::{to_srgb, from_srgb};

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
struct ColorTransform {
    rows: array<vec4<f32>, 3>,
    ring: vec4f,
    enabled: u32,
    blur: f32,
};
@group(0) @binding(2) var<uniform> color_transform: ColorTransform;

fn scene_srgb(uv: vec2<f32>) -> vec3<f32> {
    return to_srgb(saturate(textureSampleLevel(scene, linear_sampler, uv, 0.).rgb));
}

fn circle_alpha(pixel: vec2f, shape: vec4f) -> f32 {
    if shape.z <= 0. {
        return 0.;
    }
    let radius = length(pixel - shape.xy) / shape.z;
    // pfeUI.swf shape 4325: three alpha stops, with the filled path
    // ending just before the gradient's final stop. AA at the actual rim.
    let stop = radius * (255. / 128.8375);
    let opacity = select(mix(3., 77., saturate((stop - 161.) / 68.)),
                         mix(77., 0., saturate((stop - 229.) / 26.)), stop > 229.);
    return (opacity / 255.) * saturate((127. - radius) * shape.z + 0.5);
}

@fragment
fn fragment(@location(0) uv: vec2f, @builtin(position) pixel: vec4f) -> @location(0) vec4f {
    if color_transform.enabled != 0u {
        let original = textureSampleLevel(scene, linear_sampler, uv, 0.0);
        let color = vec4<f32>(to_srgb(saturate(original.rgb)), 1.0);
        let rgb = vec3<f32>(
            dot(color_transform.rows[0], color),
            dot(color_transform.rows[1], color),
            dot(color_transform.rows[2], color)
        );
        return vec4<f32>(from_srgb(saturate(rgb)), original.a);
    }
    // Approximate the single BlurFilter(3,3,1) on Grafon's room snapshot.
    // The taps are one source-room pixel apart; sharp annotations are not
    // blurred and the radial overlay is a separate effect, like in Flash.
    let d = color_transform.blur / vec2<f32>(textureDimensions(scene));
    let original = textureSampleLevel(scene, linear_sampler, uv, 0.);
    var base = vec3f(0.);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            base += scene_srgb(uv + vec2f(f32(x), f32(y)) * d);
        }
    }
    // Normal Flash blending against the real backdrop, before the tint.
    let with_ring = mix(base / 9., vec3f(0., 1., 153. / 255.),
                        circle_alpha(pixel.xy, color_transform.ring));
    return vec4f(from_srgb(sats_hard_light(with_ring, uv)), original.a);
}
