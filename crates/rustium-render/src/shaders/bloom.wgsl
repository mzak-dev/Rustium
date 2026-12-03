// Bloom after Jimenez ("Next Generation Post Processing in Call of Duty: Advanced Warfare"): a chain of 13-tap
// downsamples (the first weighted by Karis's brightness average so one hot pixel does not flicker) and tent
// upsamples that add each level into the one above. Concatenated after fullscreen.wgsl. Keep in step with `bloom` in
// render_output.rs.
struct Present {
    frame: vec4<f32>,
    // x: image width, y: image height, z: exposure.
    image: vec4<f32>,
    letterbox: vec4<f32>,
    options: vec4<f32>,
    // rgb: per-channel gain of the white balance.
    balance: vec4<f32>,
};

// Group 0 feeds the first level from the accumulated image; group 1 feeds every other level from the one before.
@group(0) @binding(0) var<uniform> present: Present;
@group(0) @binding(1) var accumulated: texture_2d<f32>;
@group(1) @binding(0) var linear_sampler: sampler;
@group(1) @binding(1) var previous: texture_2d<f32>;

fn load_clamped(pixel: vec2<i32>) -> vec3<f32> {
    let last = vec2<i32>(present.image.xy) - vec2<i32>(1);
    return textureLoad(accumulated, clamp(pixel, vec2<i32>(0), last), 0).rgb * present.image.z * present.balance.rgb;
}

// Bilinear fetch at `position`, in texels of the accumulated image (a texel centre is at +0.5).
fn exposed(position: vec2<f32>) -> vec3<f32> {
    let shifted = position - vec2<f32>(0.5);
    let base = floor(shifted);
    let blend = shifted - base;
    let corner = vec2<i32>(base);
    let top = mix(load_clamped(corner), load_clamped(corner + vec2<i32>(1, 0)), blend.x);
    let bottom = mix(load_clamped(corner + vec2<i32>(0, 1)), load_clamped(corner + vec2<i32>(1, 1)), blend.x);
    return mix(top, bottom, blend.y);
}

fn karis(color: vec3<f32>) -> f32 {
    return 1.0 / (1.0 + dot(color, vec3<f32>(0.2126, 0.7152, 0.0722)));
}

// The five overlapping groups of the 13 taps, each averaged and weighted by `karis`.
@fragment
fn fs_first(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let centre = floor(in.clip.xy) * 2.0 + vec2<f32>(1.0);
    let a = exposed(centre + vec2<f32>(-2.0, -2.0));
    let b = exposed(centre + vec2<f32>(0.0, -2.0));
    let c = exposed(centre + vec2<f32>(2.0, -2.0));
    let d = exposed(centre + vec2<f32>(-2.0, 0.0));
    let e = exposed(centre);
    let f = exposed(centre + vec2<f32>(2.0, 0.0));
    let g = exposed(centre + vec2<f32>(-2.0, 2.0));
    let h = exposed(centre + vec2<f32>(0.0, 2.0));
    let i = exposed(centre + vec2<f32>(2.0, 2.0));
    let j = exposed(centre + vec2<f32>(-1.0, -1.0));
    let k = exposed(centre + vec2<f32>(1.0, -1.0));
    let l = exposed(centre + vec2<f32>(-1.0, 1.0));
    let m = exposed(centre + vec2<f32>(1.0, 1.0));
    let g0 = (a + b + d + e) * 0.25;
    let g1 = (b + c + e + f) * 0.25;
    let g2 = (d + e + g + h) * 0.25;
    let g3 = (e + f + h + i) * 0.25;
    let g4 = (j + k + l + m) * 0.25;
    let sum = g0 * (0.125 * karis(g0)) + g1 * (0.125 * karis(g1)) + g2 * (0.125 * karis(g2))
        + g3 * (0.125 * karis(g3)) + g4 * (0.5 * karis(g4));
    let weight = 0.125 * (karis(g0) + karis(g1) + karis(g2) + karis(g3)) + 0.5 * karis(g4);
    return vec4<f32>(sum / weight, 1.0);
}

fn tap(uv: vec2<f32>, offset: vec2<f32>, texel: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(previous, linear_sampler, uv + offset * texel, 0.0).rgb;
}

@fragment
fn fs_down(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(previous));
    let uv = in.uv;
    let a = tap(uv, vec2<f32>(-2.0, -2.0), texel);
    let b = tap(uv, vec2<f32>(0.0, -2.0), texel);
    let c = tap(uv, vec2<f32>(2.0, -2.0), texel);
    let d = tap(uv, vec2<f32>(-2.0, 0.0), texel);
    let e = tap(uv, vec2<f32>(0.0, 0.0), texel);
    let f = tap(uv, vec2<f32>(2.0, 0.0), texel);
    let g = tap(uv, vec2<f32>(-2.0, 2.0), texel);
    let h = tap(uv, vec2<f32>(0.0, 2.0), texel);
    let i = tap(uv, vec2<f32>(2.0, 2.0), texel);
    let j = tap(uv, vec2<f32>(-1.0, -1.0), texel);
    let k = tap(uv, vec2<f32>(1.0, -1.0), texel);
    let l = tap(uv, vec2<f32>(-1.0, 1.0), texel);
    let m = tap(uv, vec2<f32>(1.0, 1.0), texel);
    let color = e * 0.125 + (a + c + g + i) * 0.03125 + (b + d + f + h) * 0.0625 + (j + k + l + m) * 0.125;
    return vec4<f32>(color, 1.0);
}

// 3x3 tent, added into the level above by the pipeline's additive blend.
@fragment
fn fs_up(in: FullscreenOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(previous));
    let uv = in.uv;
    var color = tap(uv, vec2<f32>(0.0, 0.0), texel) * 4.0;
    color += (tap(uv, vec2<f32>(-1.0, 0.0), texel) + tap(uv, vec2<f32>(1.0, 0.0), texel)
        + tap(uv, vec2<f32>(0.0, -1.0), texel) + tap(uv, vec2<f32>(0.0, 1.0), texel)) * 2.0;
    color += tap(uv, vec2<f32>(-1.0, -1.0), texel) + tap(uv, vec2<f32>(1.0, -1.0), texel)
        + tap(uv, vec2<f32>(-1.0, 1.0), texel) + tap(uv, vec2<f32>(1.0, 1.0), texel);
    return vec4<f32>(color / 16.0, 0.0);
}
