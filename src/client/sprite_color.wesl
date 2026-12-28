fn to_srgb(c: vec3f) -> vec3f {
    return select(12.92 * c, 1.055 * pow(c, vec3f(1. / 2.4)) - 0.055,
                  c > vec3f(0.0031308));
}

fn from_srgb(c: vec3f) -> vec3f {
    return select(c / 12.92, pow((c + 0.055) / 1.055, vec3f(2.4)),
                  c > vec3f(0.04045));
}

// Unit.heroTransforms is applied to the source before any temporary tint.
fn elite_color(source: vec3f, offset: vec3f) -> vec3f {
    if all(offset == vec3f(0.)) {
        return source;
    }
    let rgb = to_srgb(source);
    let value = select(rgb + offset, rgb * 0.8, offset == vec3f(0.));
    return from_srgb(min(value, vec3f(1.)));
}
