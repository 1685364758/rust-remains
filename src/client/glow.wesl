import rust_remains::client::sprite_color::elite_color;

struct Aura {
    frame: vec4<f32>,
    elite_offset: vec3f,
    padding: vec2<f32>,
    death: vec2<f32>,
    sprite_tint: vec3<f32>,
    levitation: f32,
    grab_scale: vec3<f32>,
    magic_gain: f32,
    emergence: f32,
    blood_shield: f32,
    discharge: f32,
    magic_blur: u32,
    arc: vec2<f32>,
    apparition: vec4<f32>,
    magic_color: vec3<f32>,
    phase: f32,
    dissolve: vec4<f32>,
    dissolve_light: f32,
    dissolve_seed: u32,
    dissolve_size: vec2<f32>,
}

@group(2) @binding(0) var atlas: texture_2d<f32>;
@group(2) @binding(1) var bilinear: sampler;
@group(2) @binding(2) var<uniform> aura: Aura;

// Never read another animation cell or extend the outer pixels into the glow.
fn source(p: vec2<f32>) -> vec4<f32> {
    if any(p < vec2(0.0)) || any(p > vec2(1.0)) {
        return vec4(0.0);
    }
    let a = aura.frame.xy;
    let b = aura.frame.zw;
    var uv = p;
    if aura.dissolve.w != 0.0 {
        // Snapshot grid in logical pixels, independent of atlas packing and zoom.
        let cell = floor(p * aura.dissolve_size);
        uv = (cell + 0.5) / aura.dissolve_size;
        let xy = vec2<u32>(cell);
        let seed = (xy.x + 65537u * xy.y + aura.dissolve_seed) * 747796405u + 2891336453u;
        let word = ((seed >> ((seed >> 28u) + 4u)) ^ seed) * 277803737u;
        let rank = (word >> 22u) ^ word;
        if f32(rank >> 8u) >= abs(aura.dissolve.w) * 16777216.0 { return vec4(0.0); }
    }
    let pixel = clamp(mix(a, b, uv), min(a, b) + vec2(0.5), max(a, b) - vec2(0.5));
    let tex = textureSampleLevel(atlas, bilinear, pixel / vec2<f32>(textureDimensions(atlas)), 0.0);
    return tex;
}

// GlowFilter quality 3 convolves three equal boxes on each axis. Distribute
// samples over that spline instead of repeating a few hard rows of the sprite.
// This is half a centred 89-point Fibonacci lattice, with the other half mirrored.
// For i in 1..44 use signed quantiles i/89 and ((34*i+44)%89-44)/89.
// Each coordinate is sign(q)*t/1.5, where |q| = .75t-t³/3 for t <= .5,
// and .5-(1.5-t)³/6 above that. Offsets stay fixed on the sprite at any zoom.
const MAGIC_TAPS = array<vec2<f32>, 44>(
    vec2(0.00998851, 0.40585526), vec2(0.01998301, -0.22045152),
    vec2(0.02998952, 0.13214527), vec2(0.04001413, -0.63175022),
    vec2(0.05006305, -0.08042024), vec2(0.06014264, 0.28213289),
    vec2(0.07025944, -0.32348973), vec2(0.08042024, 0.05006305),
    vec2(0.09063211, 0.52105749), vec2(0.10090248, -0.16422976),
    vec2(0.11123916, 0.18623451), vec2(0.12165047, -0.46889192),
    vec2(0.13214527, -0.02998952), vec2(0.14273308, 0.35393867),
    vec2(0.15342418, -0.25659481), vec2(0.16422976, 0.10090248),
    vec2(0.17516204, 0.78464622), vec2(0.18623451, -0.11123916),
    vec2(0.19746210, 0.24429183), vec2(0.20886150, -0.37030174),
    vec2(0.22045152, 0.01998301), vec2(0.23225349, 0.44626480),
    vec2(0.24429183, -0.19746210), vec2(0.25659481, 0.15342418),
    vec2(0.26919546, -0.55204610), vec2(0.28213289, -0.06014264),
    vec2(0.29545401, 0.30921597), vec2(0.30921597, -0.29545401),
    vec2(0.32348973, 0.07025944), vec2(0.33836497, 0.58804305),
    vec2(0.35393867, -0.14273308), vec2(0.37030174, 0.20886150),
    vec2(0.38756251, -0.42534963), vec2(0.40585526, -0.00998851),
    vec2(0.42534963, 0.38756251), vec2(0.44626480, -0.23225349),
    vec2(0.46889192, 0.12165047), vec2(0.49363120, -0.68940611),
    vec2(0.52105749, -0.09063211), vec2(0.55204610, 0.26919546),
    vec2(0.58804305, -0.33836497), vec2(0.63175022, 0.04001413),
    vec2(0.68940611, 0.49363120), vec2(0.78464622, -0.17516204),
);

// Bilinear coverage against transparent texels outside this frame, even when
// another pose immediately borders it in the atlas.
fn magic_alpha(pixel: vec2<f32>, lo: vec2<f32>, hi: vec2<f32>, texel: vec2<f32>) -> f32 {
    let clipped = clamp(pixel, lo, hi);
    let edge = max(vec2(0.0), vec2(1.0) - abs(pixel - clipped));
    return edge.x * edge.y * textureSampleLevel(atlas, bilinear, clipped * texel, 0.0).a;
}

fn magic_coverage(p: vec2<f32>) -> f32 {
    let a = aura.frame.xy;
    let b = aura.frame.zw;
    let lo = min(a, b) + vec2(0.5);
    let hi = max(a, b) - vec2(0.5);
    let center = mix(a, b, p);
    let spread = (b - a) * aura.padding;
    let texel = vec2(1.0) / vec2<f32>(textureDimensions(atlas));
    var sum = magic_alpha(center, lo, hi, texel);
    for (var i = 0; i < 44; i++) {
        let delta = MAGIC_TAPS[i] * spread;
        sum += magic_alpha(center - delta, lo, hi, texel);
        sum += magic_alpha(center + delta, lo, hi, texel);
    }
    return sum / 89.0;
}

// Flash's ColorTransform multiplies each channel in sRGB, after sampling the sprite.
fn adjust(g: f32, scale: f32, offset: f32) -> f32 {
    let s = select(12.92 * g, 1.055 * pow(g, 1.0 / 2.4) - 0.055, g > 0.0031308);
    let t = min(1.0, s * scale + offset);
    return select(t / 12.92, pow((t + 0.055) / 1.055, 2.4), t > 0.04045);
}

@fragment
fn fragment(@location(2) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let p = uv * (vec2(1.0) + 2.0 * aura.padding) - aura.padding;
    let tex = source(p);
    let base = vec4f(elite_color(tex.rgb, aura.elite_offset), tex.a);
    var glow = 0.0;
    if aura.dissolve.w != 0.0 {
        // Three 3-wide box passes, convolved once on each axis.
        if base.a < 1.0 {
            let w = array<f32, 7>(1., 3., 6., 7., 6., 3., 1.);
            for (var y = 0; y < 7; y++) {
                for (var x = 0; x < 7; x++) {
                    let delta = vec2(f32(x - 3), f32(y - 3)) / aura.dissolve_size;
                    glow += w[x] * w[y] * source(p + delta).a;
                }
            }
            glow /= 729.;
        }
        let t = aura.dissolve.rgb;
        let multiply = aura.dissolve.w < 0.0;
        let scale = select(vec3(1.), t, multiply);
        let add = select(t, vec3(0.), multiply);
        let rgb = vec3(adjust(base.r, scale.r, add.r), adjust(base.g, scale.g, add.g), adjust(base.b, scale.b, add.b));
        let halo = min(2.0 * glow * aura.dissolve_light, 1.0) * (1.0 - base.a);
        return vec4((rgb * base.a + aura.magic_color * halo) * aura.sprite_tint, base.a + halo);
    }
    if aura.magic_blur != 0u && aura.blood_shield == 0.0 {
        // An opaque carried pixel needs just the tint.
        if base.a < 1.0 || aura.levitation > 0.0 {
            glow = magic_coverage(p);
        }
    } else if base.a < 1.0 || aura.phase > 0.0 || aura.death.x > 0.0 || aura.levitation > 0.0 || aura.emergence > 0.0 || aura.apparition.w < 0.0 {
        // Other effects retain their compact binomial kernel.
        // The blood shield can reuse the expanded levitation quad.
        let radius = aura.padding / select(1.0, 1.5, aura.magic_blur != 0u);
        let weights = array<f32, 5>(1.0, 4.0, 6.0, 4.0, 1.0);
        for (var y = 0; y < 5; y++) {
            for (var x = 0; x < 5; x++) {
                let delta = vec2(f32(x - 2), f32(y - 2)) * 0.5 * radius;
                glow += weights[x] * weights[y] * source(p + delta).a;
            }
        }
        glow /= 256.0;
    }
    if aura.phase > 0.0 {
        // Inner glow with knockout. The contour stays inside the moving
        // silhouette even where an animation cell borders another frame.
        let alpha = base.a * min(1.0, 2.0 * (1.0 - glow)) * aura.phase;
        return vec4(aura.magic_color * alpha, alpha);
    }
    if aura.arc.x > 0.0 {
        // flMoln.len and vismoln1.len share the yellow 5px GlowFilter.
        let halo = min(glow * 1.5, 1.0) * (1.0 - base.a);
        return vec4(base.rgb * base.a + vec3(halo, halo, 0.0), base.a + halo) * aura.arc.x;
    }
    if aura.discharge > 0.0 {
        // visualMegaDron.dis is a screen layer with a 4px gold glow.
        let halo = min(glow * 5.0, 1.0) * (1.0 - base.a);
        let gold = vec3(1.0, adjust(0.0, 1.0, 204.0 / 255.0), 0.0);
        return vec4(base.rgb * base.a + gold * halo, base.a + halo);
    }
    // UnitBossNecr.setVis hides the source under a soft black shadow.
    // Its second life instead draws the whole lit picture in screen mode.
    if aura.apparition.w < 0.0 {
        return vec4(0.0, 0.0, 0.0, glow * (-aura.apparition.w) * 0.5);
    }
    if aura.apparition.w > 0.0 {
        let violet = adjust(0.0, 1.0, 153.0 / 255.0);
        let halo = min(glow * 2.0, 1.0) * (1.0 - base.a);
        let rgb = base.rgb * aura.apparition.rgb * base.a + vec3(violet, violet, 1.0) * halo;
        return vec4(rgb, base.a + halo) * aura.apparition.w;
    }
    if aura.emergence > 0.0 {
        // Unit.step uses 0xaaddff and fades the halo as the sprite appears.
        let blue = vec3(adjust(0.0, 1.0, 170.0 / 255.0), adjust(0.0, 1.0, 221.0 / 255.0), 1.0);
        let alpha = glow * aura.emergence;
        return vec4(blue * alpha, alpha);
    }
    if aura.death.x > 0.0 {
        // UnitPlayer.dieTransform adds 2 red and 3 blue per frame in sRGB.
        // GlowFilter(0xcc00ff, alpha, 6, 6, 2, 3).
        let t = aura.death.x;
        let fade = aura.death.y;
        let violet = vec3(adjust(0.0, 1.0, 204.0 / 255.0), 0.0, 1.0);
        let opacity = base.a * fade;
        let halo = min(glow * 2.0 * t / 50.0, 1.0) * fade;
        let tinted = vec3(adjust(base.r, 1.0, 2.0 * t / 255.0), base.g,
                          adjust(base.b, 1.0, 3.0 * t / 255.0));
        let layer = halo * mix(violet, base.rgb, opacity);
        return vec4(layer + opacity * (tinted - base.rgb), halo);
    }
    if aura.blood_shield > 0.0 {
        // UnitPlayer's paired invulnerability filters use a pale red
        // interior glow and a red outer fringe.
        let inner = smoothstep(0.2, 0.75, glow);
        let alpha = min(1.0, glow + inner);
        return vec4(vec3(1.0, inner * 0.09, inner * 0.09) * alpha, alpha);
    }
    let magic = aura.magic_color;
    if aura.levitation > 0.0 {
        let alpha = min(glow * aura.levitation, 1.0);
        return vec4(magic * alpha, alpha) * aura.magic_gain;
    }
    // This overlay draws after the carried sprite. Restore the fraction of
    // its color covered by the halo so the glow appears behind even at edges.
    let layer = glow * mix(magic, base.rgb, base.a);
    let scale = aura.grab_scale;
    let lit = vec3(adjust(base.r, scale.r, 0.), adjust(base.g, scale.g, 0.), adjust(base.b, scale.b, 0.));
    let tint = base.a * aura.sprite_tint * (lit - base.rgb);
    return vec4(layer + tint, glow) * aura.magic_gain;
}
