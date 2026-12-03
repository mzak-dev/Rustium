// Tonemaps the accumulated path-traced image into the viewport, fitted into a frame rect with a letterbox around it.
// Concatenated after fullscreen.wgsl.
struct Present {
    // xy: frame origin in target pixels, zw: frame size in target pixels.
    frame: vec4<f32>,
    // x: image width, y: image height, z: exposure, w: 1 when the background is transparent.
    image: vec4<f32>,
    // rgb: linear color around the frame.
    letterbox: vec4<f32>,
    // x: 1 when the image is display-ready and skips exposure and tonemapping, y: tonemapper (0 ACES, 1 PBR Neutral, 2 AgX),
    // z: bloom share.
    options: vec4<f32>,
    // rgb: per-channel gain of the white balance.
    balance: vec4<f32>,
};

@group(0) @binding(0) var<uniform> present: Present;
@group(0) @binding(1) var accumulated: texture_2d<f32>;
// The blurred highlights, exposed but not tonemapped, at half the image's size.
@group(0) @binding(2) var bloom_blur: texture_2d<f32>;
@group(0) @binding(3) var bloom_sampler: sampler;
// Levels of the bloom chain; each carries the image's energy once, so the sum is divided by this.
const BLOOM_LEVELS: f32 = 5.0;

// Narkowicz's fit of the ACES filmic curve.
fn aces(color: vec3<f32>) -> vec3<f32> {
    return clamp((color * (2.51 * color + 0.03)) / (color * (2.43 * color + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

// ACES with its toe lifted: below about 0.05 the curve follows the identity instead of ACES's slope of 0.2, so a
// dark Color (a #1A1A1A floor) comes out about as dark as the Model view paints it, not half as bright. Above that it
// is ACES, so highlights and mid-tones are unchanged. Keep in step with `tonemap` in render_output.rs.
fn tonemap(color: vec3<f32>) -> vec3<f32> {
    let filmic = aces(color);
    return filmic + (color - filmic) * exp(-color / 0.04);
}

// Khronos PBR Neutral: base colours pass unchanged until a highlight nears white, then compress and desaturate.
// Keep in step with `neutral` in render_output.rs.
fn neutral(color: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    let lowest = min(color.r, min(color.g, color.b));
    let offset = select(0.04, lowest - 6.25 * lowest * lowest, lowest < 0.08);
    var shifted = color - offset;
    let peak = max(shifted.r, max(shifted.g, shifted.b));
    if (peak < start_compression) {
        return shifted;
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    shifted *= new_peak / peak;
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(shifted, vec3<f32>(new_peak), g);
}

// AgX (Wrensch's polynomial approximation of Sobotka's transform). The matrices are listed column by column.
// Keep in step with `agx` in render_output.rs.
fn agx(color: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var v = inset * max(color, vec3<f32>(0.0));
    v = clamp((log2(max(v, vec3<f32>(1.0e-10))) - min_ev) / (max_ev - min_ev), vec3<f32>(0.0), vec3<f32>(1.0));
    let v2 = v * v;
    let v4 = v2 * v2;
    v = 15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232;
    v = outset * v;
    return pow(max(v, vec3<f32>(0.0)), vec3<f32>(2.2));
}

fn grade(color: vec3<f32>) -> vec3<f32> {
    if (present.options.y > 1.5) {
        return agx(color);
    }
    return select(tonemap(color), neutral(color), present.options.y > 0.5);
}

// Interleaved gradient noise (Jimenez): cheap, and its error spreads evenly over neighbouring pixels.
fn gradient_noise(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
}

fn srgb_encode(linear: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055, linear * 12.92, linear <= vec3<f32>(0.0031308));
}

fn srgb_decode(encoded: vec3<f32>) -> vec3<f32> {
    return select(pow((encoded + 0.055) / 1.055, vec3<f32>(2.4)), encoded / 12.92, encoded <= vec3<f32>(0.04045));
}

// Adds a triangular-distributed offset of up to one 8-bit step in the display's encoding, so smooth gradients (the sky,
// a soft shadow) do not band. The target is an sRGB surface that encodes what is written, so the offset is added in
// sRGB and taken back to linear.
fn dither(color: vec3<f32>, pixel: vec2<f32>) -> vec3<f32> {
    let noise = gradient_noise(pixel) + gradient_noise(pixel + vec2<f32>(5.588238, 5.588238)) - 1.0;
    return srgb_decode(clamp(srgb_encode(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0))) + vec3<f32>(noise / 255.0), vec3<f32>(0.0), vec3<f32>(1.0)));
}

fn load_clamped(pixel: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(present.image.xy) - vec2<i32>(1);
    return textureLoad(accumulated, clamp(pixel, vec2<i32>(0), last), 0);
}

@fragment
fn fs_present(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let relative = (in.clip.xy - present.frame.xy) / present.frame.zw;
    if (any(relative < vec2<f32>(0.0)) || any(relative >= vec2<f32>(1.0))) {
        return vec4<f32>(present.letterbox.rgb, 1.0);
    }
    // Bilinear fetch so a downscaled preview does not shimmer.
    let position = relative * present.image.xy - vec2<f32>(0.5);
    let base = floor(position);
    let blend = position - base;
    let corner = vec2<i32>(base);
    let top = mix(load_clamped(corner), load_clamped(corner + vec2<i32>(1, 0)), blend.x);
    let bottom = mix(load_clamped(corner + vec2<i32>(0, 1)), load_clamped(corner + vec2<i32>(1, 1)), blend.x);
    let texel = mix(top, bottom, blend.y);
    let glow = textureSampleLevel(bloom_blur, bloom_sampler, relative, 0.0).rgb * (present.options.z / BLOOM_LEVELS);
    var color = select(grade(texel.rgb * present.image.z * present.balance.rgb + glow), texel.rgb, present.options.x > 0.5);
    if (present.image.w > 0.5) {
        // Premultiplied radiance over a checkerboard.
        let cell = vec2<i32>(floor(in.clip.xy / 12.0));
        let checker = select(0.10, 0.16, (cell.x + cell.y) % 2 == 0);
        color = color + vec3<f32>(checker) * (1.0 - texel.a);
    }
    return vec4<f32>(dither(color, in.clip.xy), 1.0);
}
