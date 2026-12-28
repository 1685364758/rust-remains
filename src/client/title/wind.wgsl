// Both transparent layers share the ten travelling waves from Displ.anim.
struct Wind {
    waves: array<vec4<f32>, 10>,
    shift: vec4<f32>,
}
@group(1) @binding(0) var art: texture_2d<f32>;
@group(1) @binding(1) var art_sampler: sampler;
@group(1) @binding(2) var<uniform> wind: Wind;

@fragment
fn fragment(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let extent = vec2(240.,300.);
    let p = uv * extent - vec2(164.,159.95);
    var value = 127.0;
    for (var i=0; i<10; i++) {
        let w=wind.waves[i];
        let delta=(p-w.xy)/vec2(w.z,3.) - vec2(23.,0.);
        let r=length(delta)/62.4;
        let a=saturate((r-3./255.)/(162./255.));
        let b=saturate((r-165./255.)/(90./255.));
        let opacity=mix(mix(1.,92./255.,a),0.,b);
        value=mix(value,mix(219.*a,126.,b),w.w*opacity);
    }
    let strength = smoothstep(0.0, 0.45, 1.0 - uv.x);
    return textureSample(art, art_sampler, uv + (value-128.)/256.*strength*wind.shift.xy/extent);
}
