import rust_remains::client::sats_color::sats_hard_light;
import rust_remains::client::sprite_color::{to_srgb, from_srgb, elite_color};

struct Target {
    frame: vec4f,
    size: vec4f,
    tint: vec4f,
    elite_offset: vec3f,
    viewport: vec4f,
}
@group(1) @binding(0) var art: texture_2d<f32>;
@group(1) @binding(1) var art_sampler: sampler;
@group(1) @binding(2) var<uniform> info: Target;

fn sample_frame(p:vec2f) -> vec4f {
    let a=info.frame.xy;
    let b=info.frame.zw;
    let pixel=mix(a,b,p/info.size.xy);
    let cell=clamp(pixel,min(a,b)+0.5,max(a,b)-0.5);
    let edge=max(vec2f(0.),1.-abs(cell-pixel));
    let tex=textureSampleLevel(art,art_sampler,cell/vec2f(textureDimensions(art)),0.);
    return vec4f(tex.rgb,tex.a*info.tint.a*edge.x*edge.y);
}

@fragment
fn fragment(@location(0) uv:vec2f, @builtin(position) pixel:vec4f)->@location(0) vec4f {
    let p=uv*(info.size.xy+4.)-2.;
    var color=sample_frame(p);
    // Sats.drawUnit adds 100 in the green sRGB byte channel.
    let tinted = elite_color(color.rgb, info.elite_offset) * info.tint.rgb;
    color = vec4f(to_srgb(saturate(tinted)), color.a);
    color.g = min(1., color.g + 100./255.);
    if info.size.z>0. && color.a<1. {
        var sum=0.;
        for(var y=-1;y<=1;y++){
            for(var x=-1;x<=1;x++){
                sum+=sample_frame(p+vec2f(f32(x),f32(y))).a;
            }
        }
        let halo=min(1.,sum*4./9.)*(1.-color.a);
        let alpha=color.a+halo;
        color = vec4f((color.rgb*color.a+vec3f(halo,0.,0.))/max(alpha,0.00001),alpha);
    }
    // The sharp candidate is drawn over the radius; apply the same flash
    // tint as the backdrop without taking another sample of the scene.
    return vec4f(from_srgb(sats_hard_light(color.rgb, pixel.xy / info.viewport.xy)), color.a);
}
