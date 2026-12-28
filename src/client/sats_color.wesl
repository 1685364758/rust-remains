fn sats_hard_light(base: vec3f, uv: vec2f) -> vec3f {
    // pfeUI.swf shape 4519: 100x100, gradient radius 70.7. The first
    // stop covers most of the screen; only the outer region gains color.
    let r = length(uv - 0.5) * (100. / 70.7);
    let edge = saturate((r - 153. / 255.) / (1. - 153. / 255.));
    let tint = vec3f(102. * (1. - edge), 255., 153.) / 255.;
    let alpha = mix(18., 74., edge) / 255.;
    let rgb = select(2. * base * tint, 1. - 2. * (1. - base) * (1. - tint),
                     tint >= vec3f(0.5));
    return mix(base, rgb, alpha);
}
