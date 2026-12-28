// Character portraits use their source placement's glow. Run only on
// canvas creation. The whole image uses straight color, including its edges.
struct Filter {
    color: vec4<f32>,
    width: f32,
    strength: f32,
}
@group(0) @binding(0) var body: texture_2d<f32>;
@group(0) @binding(1) var dest: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<uniform> filter_data: Filter;

@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) at: vec3<u32>) {
    let dims = textureDimensions(body);
    if any(at.xy >= dims) { return; }
    let p = vec2<i32>(at.xy);
    let base = textureLoad(body,p,0);
    if base.a >= 1.0 {
        textureStore(dest,p,base);
        return;
    }
    let half_width = i32(floor(filter_data.width * 0.5));
    let span = f32(half_width * 2 + 1);
    let low = max(p - vec2(half_width),vec2(0));
    let high = min(p + vec2(half_width),vec2<i32>(dims) - vec2(1));
    var coverage = 0.0;
    for (var y = low.y; y <= high.y; y++) {
        for (var x = low.x; x <= high.x; x++) {
            coverage += textureLoad(body,vec2(x,y),0).a;
        }
    }
    let border = min(coverage * filter_data.strength / (span * span), 1.0)
        * filter_data.color.a * (1.0 - base.a);
    let a = base.a + border;
    let rgb = base.rgb * base.a + filter_data.color.rgb * border;
    textureStore(dest,p,vec4(rgb / max(a, 1e-6), a));
}
