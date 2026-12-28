struct Layer {
    bounds: vec4f,
    pose: vec4f,
    rect: vec4f,
    offset: vec3f,
}
@group(0) @binding(0) var a: texture_2d<f32>;
@group(0) @binding(1) var b: texture_2d<f32>;
@group(0) @binding(2) var c: texture_2d<f32>;
@group(0) @binding(3) var d: texture_2d<f32>;
@group(0) @binding(4) var e: texture_2d<f32>;
@group(0) @binding(5) var<uniform> layers: array<Layer,5>;
@group(0) @binding(6) var canvas: texture_storage_2d<rgba8unorm,write>;
@group(0) @binding(7) var bilinear: sampler;

fn to_srgb(lin:vec3f)->vec3f {
    return select(lin*12.92,1.055*pow(lin,vec3f(1./2.4))-0.055,lin>vec3f(0.0031308));
}

fn over(base:vec4f, tex:texture_2d<f32>, layer:Layer, point:vec2f)->vec4f {
    if layer.pose.z==0. {return base;}
    let p=point-layer.bounds.xy;
    let uv=vec2f(dot(p,layer.pose.xy),dot(p,vec2f(layer.pose.y,-layer.pose.x)))/layer.bounds.zw+0.5;
    if any(uv<vec2f(0.)) || any(uv>=vec2f(1.)){return base;}
    let lo=layer.rect.xy;
    let hi=layer.rect.zw;
    let pixel=clamp(mix(lo,hi,uv),min(lo,hi)+0.5,max(lo,hi)-0.5);
    let source=textureSampleLevel(tex,bilinear,pixel/vec2f(textureDimensions(tex)),0.);
    let alpha=source.a*layer.pose.z;
    var color=source.rgb;
    if any(layer.offset!=vec3f(0.)) {
        let raw=to_srgb(color);
        let v=min(select(raw+layer.offset,raw*0.8,layer.offset==vec3f(0.)),vec3f(1.));
        color=select(v/12.92,pow((v+0.055)/1.055,vec3f(2.4)),v>vec3f(0.04045));
    }
    let rgb=color*alpha;
    if layer.pose.w==1. {return vec4f(base.rgb*(rgb+1.-alpha),base.a);}
    if layer.pose.w==2. {return vec4f(rgb+base.rgb*(1.-rgb),alpha+base.a*(1.-alpha));}
    return vec4f(rgb,alpha)+base*(1.-alpha);
}

@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id:vec3u){
    let size=textureDimensions(canvas);
    if any(id.xy>=size){return;}
    let p=(vec2f(id.xy)+0.5-vec2f(size)*0.5)*vec2f(1.,-1.);
    var color=over(vec4f(0.),a,layers[0],p);
    color=over(color,b,layers[1],p);
    color=over(color,c,layers[2],p);
    color=over(color,d,layers[3],p);
    color=over(color,e,layers[4],p);
    let lin=color.rgb/max(color.a,0.00001);
    let srgb=to_srgb(lin);
    textureStore(canvas,id.xy,vec4f(srgb,color.a));
}
