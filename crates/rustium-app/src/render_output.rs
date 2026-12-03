//! Writing the traced image: ACES-tonemapped 8-bit PNG or raw linear EXR. The render jobs call this from their worker
//! thread, which also asks for the file name through a native dialog (see `render_job`). The browser has no render
//! jobs, so there only the interface's handling of a [`SaveOutcome`] remains.
#![cfg_attr(
    target_arch = "wasm32",
    expect(dead_code, reason = "only the desktop's render jobs write images")
)]

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use color_eyre::eyre::{Result, WrapErr};
use rustium_render::{Tonemapper, TraceImage, white_balance_gain};

/// How a Save image request ended.
#[derive(Debug)]
pub(crate) enum SaveOutcome {
    Saved(PathBuf),
    /// A queue wrote `count` files into `folder`.
    Batch {
        folder: PathBuf,
        count: usize,
    },
    /// `ffmpeg` is missing, so the video's frames are PNG files in this folder.
    Sequence(PathBuf),
    Cancelled,
    Failed(String),
}

/// Narkowicz's ACES fit, clamped to `0..=1`.
fn aces(value: f32) -> f32 {
    ((value * (2.51 * value + 0.03)) / (value * (2.43 * value + 0.59) + 0.14)).clamp(0.0, 1.0)
}

/// ACES with its toe lifted, matching `tonemap` in `present.wgsl`: near the identity for dark values (a dark Color
/// stays as dark as the Model view shows it), ACES above about 0.05.
fn tonemap(value: f32) -> f32 {
    let filmic = aces(value);
    filmic + (value - filmic) * (-value / 0.04).exp()
}

/// `0.0..=1.0` to a byte.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=1 and rounded before the cast"
)]
fn unit_to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Linear `0..=1` to the 8-bit sRGB transfer curve.
fn srgb8(linear: f32) -> u8 {
    let encoded = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    unit_to_u8(encoded)
}

/// Khronos PBR Neutral on one RGB value, matching `neutral` in `present.wgsl`.
#[expect(clippy::many_single_char_names, reason = "colour channels, named as in the shader")]
fn neutral([r, g, b]: [f32; 3]) -> [f32; 3] {
    const START: f32 = 0.8 - 0.04;
    const DESATURATION: f32 = 0.15;
    let lowest = r.min(g).min(b);
    let offset = if lowest < 0.08 {
        lowest - 6.25 * lowest * lowest
    } else {
        0.04
    };
    let shifted = [r - offset, g - offset, b - offset];
    let peak = shifted[0].max(shifted[1]).max(shifted[2]);
    if peak < START {
        return shifted;
    }
    let d = 1.0 - START;
    let new_peak = 1.0 - d * d / (peak + d - START);
    let blend = 1.0 - 1.0 / (DESATURATION * (peak - new_peak) + 1.0);
    shifted.map(|c| {
        let c = c * new_peak / peak;
        c + (new_peak - c) * blend
    })
}

/// `AgX` on one RGB value, matching `agx` in `present.wgsl`; the result is linear light like the other curves.
#[expect(clippy::many_single_char_names, reason = "colour channels, named as in the shader")]
fn agx([r, g, b]: [f32; 3]) -> [f32; 3] {
    // Columns of the matrices, as in the shader.
    const INSET: [[f32; 3]; 3] = [
        [0.842_479_06, 0.042_328_242, 0.042_375_654],
        [0.078_433_6, 0.878_468_6, 0.078_433_6],
        [0.079_223_745, 0.079_166_13, 0.879_143],
    ];
    const OUTSET: [[f32; 3]; 3] = [
        [1.196_879, -0.052_896_85, -0.052_971_636],
        [-0.098_020_88, 1.151_903_1, -0.098_043_45],
        [-0.099_029_74, -0.098_961_18, 1.151_073_7],
    ];
    const MIN_EV: f32 = -12.473_93;
    const MAX_EV: f32 = 4.026_069;
    let apply = |m: &[[f32; 3]; 3], v: [f32; 3]| -> [f32; 3] {
        [0, 1, 2].map(|row| m[0][row] * v[0] + m[1][row] * v[1] + m[2][row] * v[2])
    };
    let v = apply(&INSET, [r.max(0.0), g.max(0.0), b.max(0.0)]);
    let v = v.map(|c| {
        let x = ((c.max(1e-10).log2() - MIN_EV) / (MAX_EV - MIN_EV)).clamp(0.0, 1.0);
        let x2 = x * x;
        let x4 = x2 * x2;
        15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232
    });
    apply(&OUTSET, v).map(|c| c.max(0.0).powf(2.2))
}

/// `linear` times the exposure and the white-balance `gain` the picture was shown with.
fn balanced(linear: [f32; 3], exposure: f32, gain: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| linear[i] * exposure * gain[i])
}

/// The bloom the picture was shown with, per pixel; empty when it has none or is an AOV pass.
fn glow_of(image: &TraceImage, exposure: f32, gain: [f32; 3]) -> Vec<[f32; 3]> {
    if image.display_ready || image.bloom <= 0.0 {
        return Vec::new();
    }
    rustium_render::bloom_glow(&image.rgba, (image.width, image.height), exposure, gain, image.bloom)
}

/// `balanced` plus the bloom of pixel `index`, if the picture has one.
fn lit(linear: [f32; 3], exposure: f32, gain: [f32; 3], glow: &[[f32; 3]], index: usize) -> [f32; 3] {
    let base = balanced(linear, exposure, gain);
    glow.get(index)
        .map_or(base, |glow| [0, 1, 2].map(|i| base[i] + glow[i]))
}

/// Display colour of the linear radiance `rgb` (already multiplied by exposure).
fn grade(rgb: [f32; 3], tonemapper: Tonemapper) -> [f32; 3] {
    match tonemapper {
        Tonemapper::Aces => rgb.map(tonemap),
        Tonemapper::Neutral => neutral(rgb),
        Tonemapper::AgX => agx(rgb),
    }
}

/// Tonemaps the accumulated radiance (times `exposure`) to 8-bit sRGB: RGBA with straight alpha when `with_alpha`, else
/// RGB.
fn to_bytes(image: &TraceImage, with_alpha: bool, exposure: f32) -> Vec<u8> {
    let gain = white_balance_gain(image.white_balance_kelvin);
    let glow = glow_of(image, exposure, gain);
    let mut bytes = Vec::with_capacity(image.rgba.len());
    for (index, texel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
        let [r, g, b, a] = [texel[0], texel[1], texel[2], texel[3]];
        // The accumulator holds premultiplied radiance; PNG wants straight color.
        let unpremultiply = if with_alpha && a > 1e-4 { 1.0 / a } else { 1.0 };
        let linear = [r, g, b].map(|channel| channel * unpremultiply);
        // AOV passes are display colors already.
        let shown = if image.display_ready {
            linear
        } else {
            grade(lit(linear, exposure, gain, &glow, index), image.tonemapper)
        };
        bytes.extend(shown.map(srgb8));
        if with_alpha {
            bytes.push(unit_to_u8(a));
        }
    }
    bytes
}

/// The image as tightly packed 8-bit RGB, one frame of a video.
pub(crate) fn rgb_bytes(image: &TraceImage, exposure: f32) -> Vec<u8> {
    to_bytes(image, false, exposure)
}

/// Bits per channel of a PNG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PngDepth {
    /// Dithered, so smooth gradients (a sky, a soft shadow) do not band.
    Eight,
    Sixteen,
}

/// A triangular-distributed offset in `-1..1` for one channel of one pixel; the same pixel always gets the same one.
#[expect(
    clippy::cast_precision_loss,
    reason = "the hash is reduced to 24 bits before it becomes a float"
)]
#[expect(clippy::cast_possible_truncation, reason = "only the low 32 bits seed the dither")]
fn dither_offset(index: usize, channel: usize) -> f32 {
    let hash = |seed: u32| {
        let mut x = (index as u32).wrapping_mul(0x9e37_79b1) ^ (channel as u32).wrapping_mul(0x85eb_ca6b) ^ seed;
        x ^= x >> 16;
        x = x.wrapping_mul(0x7feb_352d);
        x ^= x >> 15;
        x = x.wrapping_mul(0x846c_a68b);
        x ^= x >> 16;
        (x >> 8) as f32 / (1u32 << 24) as f32
    };
    hash(0x1234_5678) + hash(0x9abc_def0) - 1.0
}

/// Linear `0.0..=1.0` to the sRGB transfer curve, still a float.
fn srgb_encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// The samples of a PNG, 8 bits dithered or 16 bits (big endian), as the PNG format stores them.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "values are clamped to the channel's range and rounded before the cast"
)]
fn png_bytes(image: &TraceImage, with_alpha: bool, exposure: f32, depth: PngDepth) -> Vec<u8> {
    let channels = if with_alpha { 4 } else { 3 };
    let bytes_per_sample = if depth == PngDepth::Sixteen { 2 } else { 1 };
    let gain = white_balance_gain(image.white_balance_kelvin);
    let glow = glow_of(image, exposure, gain);
    let mut bytes = Vec::with_capacity(image.rgba.len() / 4 * channels * bytes_per_sample);
    for (index, texel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
        let alpha = texel[3];
        let unpremultiply = if with_alpha && alpha > 1e-4 { 1.0 / alpha } else { 1.0 };
        let linear = [0, 1, 2].map(|channel| texel[channel] * unpremultiply);
        let shown = if image.display_ready {
            linear
        } else {
            grade(lit(linear, exposure, gain, &glow, index), image.tonemapper)
        };
        #[expect(
            clippy::needless_range_loop,
            reason = "the channel also tells the alpha from the colour"
        )]
        for channel in 0..channels {
            let encoded = if channel < 3 {
                srgb_encode(shown[channel].clamp(0.0, 1.0))
            } else {
                alpha.clamp(0.0, 1.0)
            };
            match depth {
                PngDepth::Eight => {
                    // Alpha is coverage, not a gradient on screen: no dither.
                    let offset = if channel < 3 {
                        dither_offset(index, channel) * 0.75
                    } else {
                        0.0
                    };
                    bytes.push((encoded * 255.0 + offset).round().clamp(0.0, 255.0) as u8);
                }
                PngDepth::Sixteen => {
                    bytes.extend(((encoded * 65535.0).round().clamp(0.0, 65535.0) as u16).to_be_bytes());
                }
            }
        }
    }
    bytes
}

/// Writes `image` as a PNG, with an alpha channel when `with_alpha`.
pub(crate) fn write_png(
    path: &Path,
    image: &TraceImage,
    with_alpha: bool,
    exposure: f32,
    depth: PngDepth,
) -> Result<()> {
    let file = BufWriter::new(File::create(path).wrap_err("cannot create the file")?);
    let mut encoder = png::Encoder::new(file, image.width, image.height);
    encoder.set_color(if with_alpha {
        png::ColorType::Rgba
    } else {
        png::ColorType::Rgb
    });
    encoder.set_depth(match depth {
        PngDepth::Eight => png::BitDepth::Eight,
        PngDepth::Sixteen => png::BitDepth::Sixteen,
    });
    let mut writer = encoder.write_header().wrap_err("cannot write the PNG header")?;
    writer
        .write_image_data(&png_bytes(image, with_alpha, exposure, depth))
        .wrap_err("cannot write the PNG data")?;
    writer.finish().wrap_err("cannot finish the PNG")
}

/// Writes `image` as a 32-bit float RGBA `OpenEXR` with the raw linear radiance (premultiplied alpha).
pub(crate) fn write_exr(path: &Path, image: &TraceImage) -> Result<()> {
    let width = image.width as usize;
    exr::prelude::write_rgba_file(path, width, image.height as usize, |x, y| {
        let index = (y * width + x) * 4;
        match image.rgba.get(index..index + 4) {
            Some([r, g, b, a]) => (*r, *g, *b, *a),
            _ => (0.0, 0.0, 0.0, 0.0),
        }
    })
    .wrap_err("cannot write the EXR")
}

/// One named layer of a multi-layer EXR: `RGBA` channels of an image of the same size as the others.
pub(crate) struct ExrLayer<'a> {
    pub(crate) name: &'a str,
    pub(crate) image: &'a TraceImage,
}

/// Writes a multi-layer 32-bit float `OpenEXR`: the first layer is the beauty, the others are AOVs (albedo, normal,
/// depth …). Colours are stored as they are, without exposure or tonemapping.
pub(crate) fn write_exr_layers(path: &Path, layers: &[ExrLayer<'_>]) -> Result<()> {
    use exr::prelude::{
        AnyChannel, AnyChannels, Encoding, FlatSamples, Image, ImageAttributes, IntegerBounds, Layer, LayerAttributes,
        WritableImage,
    };

    let first = layers
        .first()
        .ok_or_else(|| color_eyre::eyre::eyre!("an EXR needs at least one layer"))?;
    let size = (first.image.width as usize, first.image.height as usize);
    let mut written = Vec::with_capacity(layers.len());
    for layer in layers {
        if (layer.image.width as usize, layer.image.height as usize) != size {
            color_eyre::eyre::bail!("the EXR layers must have the same size");
        }
        let channel = |offset: usize| -> Vec<f32> {
            layer
                .image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|texel| texel[offset])
                .collect()
        };
        let channels = AnyChannels::sort(
            [("R", 0), ("G", 1), ("B", 2), ("A", 3)]
                .map(|(name, offset)| AnyChannel::new(name, FlatSamples::F32(channel(offset))))
                .into_iter()
                .collect(),
        );
        written.push(Layer::new(
            size,
            LayerAttributes::named(layer.name),
            Encoding::FAST_LOSSLESS,
            channels,
        ));
    }
    Image::from_layers(ImageAttributes::new(IntegerBounds::from_dimensions(size)), written)
        .write()
        .to_file(path)
        .wrap_err("cannot write the EXR")
}

#[cfg(test)]
mod tests {
    use rustium_render::NEUTRAL_KELVIN;

    use super::*;

    fn gradient(width: u32, height: u32) -> TraceImage {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgba.extend([x as f32 / width as f32, y as f32 / height as f32, 0.25, 1.0]);
            }
        }
        TraceImage {
            width,
            height,
            samples: 8,
            rgba,
            display_ready: false,
            tonemapper: Tonemapper::default(),
            white_balance_kelvin: NEUTRAL_KELVIN,
            bloom: 0.0,
        }
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rustium-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn a_multi_layer_exr_round_trips_every_layer() {
        let beauty = gradient(4, 3);
        let mut albedo = gradient(4, 3);
        albedo.rgba.iter_mut().for_each(|value| *value = 0.5 - *value * 0.25);
        let directory = std::env::temp_dir().join(format!("rustium-exr-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("layers.exr");
        write_exr_layers(
            &path,
            &[
                ExrLayer {
                    name: "beauty",
                    image: &beauty,
                },
                ExrLayer {
                    name: "albedo",
                    image: &albedo,
                },
            ],
        )
        .unwrap();
        let read = exr::prelude::read_all_flat_layers_from_file(&path).unwrap();
        let names: Vec<_> = read
            .layer_data
            .iter()
            .filter_map(|l| l.attributes.layer_name.as_ref().map(ToString::to_string))
            .collect();
        assert_eq!(names, vec!["beauty", "albedo"]);
        let red = |layer: &exr::prelude::Layer<exr::prelude::AnyChannels<exr::prelude::FlatSamples>>| {
            layer
                .channel_data
                .list
                .iter()
                .find(|channel| channel.name.to_string() == "R")
                .map(|channel| channel.sample_data.values_as_f32().collect::<Vec<f32>>())
                .unwrap()
        };
        let expected: Vec<f32> = albedo.rgba.as_chunks::<4>().0.iter().map(|t| t[0]).collect();
        assert_eq!(red(&read.layer_data[1]), expected);
        std::fs::remove_dir_all(directory).ok();
    }

    #[test]
    fn agx_is_monotonic_bounded_and_keeps_greys_grey() {
        let mut previous = [-1.0f32; 3];
        for step in 0..200 {
            let value = 0.0005 * 1.06f32.powi(step);
            let out = agx([value; 3]);
            for channel in 0..3 {
                assert!(
                    out[channel] >= previous[channel] - 1e-4,
                    "{value}: {out:?} after {previous:?}"
                );
                assert!((0.0..=1.05).contains(&out[channel]), "{value}: {out:?}");
            }
            previous = out;
        }
        // Mid grey lands mid-range and a huge value approaches white without hue shift.
        let grey = agx([0.18; 3]);
        assert!(grey[0] > 0.05 && grey[0] < 0.4, "{grey:?}");
        let bright = agx([1000.0; 3]);
        assert!(bright.iter().all(|c| *c > 0.9), "{bright:?}");
        assert!((bright[0] - bright[2]).abs() < 0.02, "{bright:?}");
        assert!((grey[0] - grey[2]).abs() < 0.01, "{grey:?}");
        assert!(agx([0.0; 3]).iter().all(|c| *c < 0.01));
    }

    #[test]
    fn neutral_is_monotonic_bounded_and_keeps_hue_order() {
        let mut previous = 0.0;
        for step in 0..=4000 {
            let value = step as f32 * 0.005;
            let [r, g, b] = neutral([value, value * 0.5, value * 0.25]);
            assert!(r >= previous - 1e-5, "monotonic at {value}");
            assert!(
                r <= 1.0 + 1e-4 && g <= r + 1e-5 && b <= g + 1e-5,
                "bounded and ordered at {value}"
            );
            previous = r;
        }
        let [r, g, b] = neutral([1000.0; 3]);
        assert!(r > 0.99 && (r - g).abs() < 1e-4 && (g - b).abs() < 1e-4);
        assert_eq!(neutral([0.0; 3]), [0.0; 3]);
    }

    #[test]
    fn tonemapping_is_monotonic_and_stays_in_range() {
        let mut previous = 0;
        let mut previous_linear = 0.0;
        for step in 0..=8000 {
            let linear = step as f32 * 0.0025;
            let value = srgb8(tonemap(linear));
            assert!(value >= previous);
            assert!(tonemap(linear) >= previous_linear - 1e-6, "monotonic at {linear}");
            previous = value;
            previous_linear = tonemap(linear);
        }
        assert_eq!(srgb8(tonemap(0.0)), 0);
        assert_eq!(srgb8(tonemap(1000.0)), 255);
    }

    #[test]
    fn bloom_brightens_the_pixels_around_a_highlight_in_a_saved_image() {
        let size = 64;
        let mut image = gradient(size, size);
        image
            .rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|texel| texel[..3].fill(0.02));
        let centre = (size / 2 * size + size / 2) as usize * 4;
        image.rgba[centre..centre + 3].fill(80.0);
        let plain = rgb_bytes(&image, 1.0);
        image.bloom = 0.3;
        let glowing = rgb_bytes(&image, 1.0);
        let near = ((size / 2 * size + size / 2 + 6) * 3) as usize;
        let far = 0;
        assert!(glowing[near] > plain[near], "the neighbour of the highlight glows");
        // The widest levels of the chain reach the whole picture a little, so the corner is not exactly as it was; it
        // gains clearly less than the neighbour (measured on this 64 pixel image: 7 against 17 of 255).
        assert!(
            (glowing[far] - plain[far]) * 3 / 2 < glowing[near] - plain[near],
            "the far corner gains less than the neighbour"
        );
    }

    #[test]
    fn dark_colors_keep_their_darkness_and_highlights_are_filmic() {
        // The #1A1A1A floor (linear 0.0103) lit about twice over and exposed at -1 EV is what the Model view shows:
        // sRGB 26, not the 12 or so that plain ACES gives.
        let lit_floor = srgb8(tonemap(0.0103 * 2.0 * 0.5));
        assert!((22..=30).contains(&lit_floor), "dark floor reads {lit_floor}");
        assert!(srgb8(aces(0.0103)) < 16, "plain ACES crushes it");
        for linear in [0.3, 0.8, 2.0, 6.0] {
            assert!((tonemap(linear) - aces(linear)).abs() < 1e-3, "unchanged at {linear}");
        }
    }

    #[test]
    fn png_round_trips_size_and_pixels() {
        let image = gradient(8, 4);
        let path = temp("opaque.png");
        write_png(&path, &image, false, 1.0, PngDepth::Eight).unwrap();
        let mut reader = png::Decoder::new(std::io::BufReader::new(File::open(&path).unwrap()))
            .read_info()
            .unwrap();
        let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buffer).unwrap();
        assert_eq!((info.width, info.height), (8, 4));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert_eq!(
            buffer[..info.buffer_size()],
            png_bytes(&image, false, 1.0, PngDepth::Eight)[..]
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn transparent_png_keeps_coverage_as_straight_alpha() {
        let image = TraceImage {
            width: 1,
            height: 1,
            samples: 1,
            // Half-covered pixel: premultiplied radiance 0.25 at alpha 0.5 is straight radiance 0.5.
            rgba: vec![0.25, 0.25, 0.25, 0.5],
            display_ready: false,
            tonemapper: Tonemapper::default(),
            white_balance_kelvin: NEUTRAL_KELVIN,
            bloom: 0.0,
        };
        let bytes = to_bytes(&image, true, 1.0);
        assert_eq!(bytes[0], srgb8(aces(0.5)));
        assert_eq!(bytes[3], 128);
    }

    #[test]
    fn exr_round_trips_linear_radiance() {
        let image = gradient(8, 4);
        let path = temp("linear.exr");
        write_exr(&path, &image).unwrap();
        let loaded = exr::prelude::read_first_rgba_layer_from_file(
            &path,
            |resolution, _| vec![(0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32); resolution.width() * resolution.height()],
            |pixels, position, (r, g, b, a): (f32, f32, f32, f32)| {
                pixels[position.y() * 8 + position.x()] = (r, g, b, a);
            },
        )
        .unwrap();
        let pixels = &loaded.layer_data.channel_data.pixels;
        let expected = &image.rgba;
        for (index, pixel) in pixels.iter().enumerate() {
            assert!((pixel.0 - expected[index * 4]).abs() < 1e-3, "red at {index}");
            assert!((pixel.1 - expected[index * 4 + 1]).abs() < 1e-3, "green at {index}");
            assert!((pixel.3 - 1.0).abs() < 1e-6);
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn sixteen_bit_png_keeps_more_than_eight_bits() {
        let image = gradient(64, 1);
        let path = temp("deep.png");
        write_png(&path, &image, false, 1.0, PngDepth::Sixteen).unwrap();
        let mut reader = png::Decoder::new(std::io::BufReader::new(File::open(&path).unwrap()))
            .read_info()
            .unwrap();
        let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buffer).unwrap();
        assert_eq!(info.bit_depth, png::BitDepth::Sixteen);
        let red: Vec<u16> = buffer[..info.buffer_size()]
            .as_chunks::<6>()
            .0
            .iter()
            .map(|texel| u16::from_be_bytes([texel[0], texel[1]]))
            .collect();
        // Neighbouring pixels of a smooth gradient differ by less than 8-bit steps, so some low bytes are not 0 or 255.
        assert!(red.iter().any(|value| value % 257 != 0));
        assert!(red.windows(2).all(|pair| pair[1] >= pair[0]));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn dithering_keeps_the_average_of_a_flat_area() {
        // A flat linear 0.2 has no exact 8-bit value; the dither spreads the error so the mean stays put.
        let pixels = 4096usize;
        let image = TraceImage {
            width: u32::try_from(pixels).unwrap(),
            height: 1,
            samples: 1,
            rgba: [0.2, 0.2, 0.2, 1.0].repeat(pixels),
            display_ready: true,
            tonemapper: Tonemapper::default(),
            white_balance_kelvin: NEUTRAL_KELVIN,
            bloom: 0.0,
        };
        let bytes = png_bytes(&image, false, 1.0, PngDepth::Eight);
        let mean = bytes.iter().map(|&b| f64::from(b)).sum::<f64>() / bytes.len() as f64;
        let exact = f64::from(srgb_encode(0.2)) * 255.0;
        assert!((mean - exact).abs() < 0.1, "mean {mean} against {exact}");
        assert!(
            bytes.iter().any(|&b| b != bytes[0]),
            "the dither spreads over two levels"
        );
    }
}
