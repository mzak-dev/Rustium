//! An equirectangular HDR image that lights the scene and shows as the background, with the tables the path tracer
//! samples it by (see `sample_environment` in `shaders/pathtracer.wgsl`).

use crate::error::Error;

/// Largest side accepted, so a huge panorama cannot exhaust the GPU.
const MAX_SIDE: u32 = 8192;

/// A latitude-longitude panorama in linear radiance.
#[derive(Debug, Clone, PartialEq)]
pub struct Environment {
    width: u32,
    height: u32,
    /// `width * height * 4` floats, RGBA, top row first (the zenith).
    rgba: Vec<f32>,
}

impl Environment {
    /// Builds an environment from linear `rgb` triples, `width * height * 3` floats, top row first.
    ///
    /// # Errors
    ///
    /// [`Error::Environment`] when the size is zero or too large, the data does not match it, or a value is negative or
    /// not finite.
    pub fn from_rgb(width: u32, height: u32, rgb: &[f32]) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(Error::Environment(format!("{width}x{height} is not a usable size")));
        }
        if rgb.len() != width as usize * height as usize * 3 {
            return Err(Error::Environment("the pixel data does not match the size".to_owned()));
        }
        if rgb.iter().any(|value| !value.is_finite() || *value < 0.0) {
            return Err(Error::Environment(
                "the image holds negative or non-finite values".to_owned(),
            ));
        }
        let rgba = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|texel| [texel[0], texel[1], texel[2], 1.0])
            .collect();
        Ok(Self { width, height, rgba })
    }

    /// Decodes a Radiance `.hdr` file (RGBE, flat or run-length encoded).
    ///
    /// # Errors
    ///
    /// [`Error::Environment`] when the bytes are not a Radiance picture this decoder reads.
    pub fn from_radiance(bytes: &[u8]) -> Result<Self, Error> {
        let bad = |what: &str| Error::Environment(format!("Radiance file: {what}"));
        let mut position = 0;
        let line = |position: &mut usize| -> Option<&[u8]> {
            let rest = bytes.get(*position..)?;
            let end = rest.iter().position(|byte| *byte == b'\n')?;
            *position += end + 1;
            Some(&rest[..end])
        };
        let first = line(&mut position).ok_or_else(|| bad("empty"))?;
        if !first.starts_with(b"#?") {
            return Err(bad("missing the #? signature"));
        }
        loop {
            let header = line(&mut position).ok_or_else(|| bad("the header does not end"))?;
            if header.is_empty() {
                break;
            }
            if header.starts_with(b"FORMAT=") && header != b"FORMAT=32-bit_rle_rgbe" {
                return Err(bad("only 32-bit_rle_rgbe is supported"));
            }
        }
        let size = line(&mut position).ok_or_else(|| bad("no size line"))?;
        let size = std::str::from_utf8(size).map_err(|_| bad("unreadable size line"))?;
        let parts: Vec<&str> = size.split_whitespace().collect();
        let (height, width) = match parts.as_slice() {
            ["-Y", height, "+X", width] => (height.parse::<u32>(), width.parse::<u32>()),
            _ => return Err(bad("only top-down, left-to-right pictures (-Y h +X w) are supported")),
        };
        let (height, width) = (
            height.map_err(|_| bad("unreadable height"))?,
            width.map_err(|_| bad("unreadable width"))?,
        );
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(bad("unusable size"));
        }
        let (w, h) = (width as usize, height as usize);
        let data = &bytes[position..];
        let mut rgbe = vec![0_u8; w * h * 4];
        let mut at = 0;
        for row in 0..h {
            let out = &mut rgbe[row * w * 4..(row + 1) * w * 4];
            let rle = (8..32768).contains(&w)
                && data.get(at..at + 4).is_some_and(|head| {
                    head[0] == 2 && head[1] == 2 && (usize::from(head[2]) << 8 | usize::from(head[3])) == w
                });
            if rle {
                at += 4;
                for channel in 0..4 {
                    let mut x = 0;
                    while x < w {
                        let count = *data.get(at).ok_or_else(|| bad("truncated"))?;
                        at += 1;
                        if count > 128 {
                            let run = usize::from(count - 128);
                            let value = *data.get(at).ok_or_else(|| bad("truncated"))?;
                            at += 1;
                            if x + run > w {
                                return Err(bad("a run crosses the row"));
                            }
                            for _ in 0..run {
                                out[x * 4 + channel] = value;
                                x += 1;
                            }
                        } else {
                            let run = usize::from(count);
                            if run == 0 || x + run > w {
                                return Err(bad("a literal run crosses the row"));
                            }
                            let literal = data.get(at..at + run).ok_or_else(|| bad("truncated"))?;
                            at += run;
                            for value in literal {
                                out[x * 4 + channel] = *value;
                                x += 1;
                            }
                        }
                    }
                }
            } else {
                let flat = data.get(at..at + w * 4).ok_or_else(|| bad("truncated"))?;
                out.copy_from_slice(flat);
                at += w * 4;
            }
        }
        let rgb: Vec<f32> = rgbe
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|texel| {
                if texel[3] == 0 {
                    [0.0; 3]
                } else {
                    let scale = f32::powi(2.0, i32::from(texel[3]) - 136);
                    [0, 1, 2].map(|i| f32::from(texel[i]) * scale)
                }
            })
            .collect();
        Self::from_rgb(width, height, &rgb)
    }

    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    pub(crate) fn rgba(&self) -> &[f32] {
        &self.rgba
    }

    fn luminance(&self, x: usize, y: usize) -> f32 {
        let texel = &self.rgba[(y * self.width as usize + x) * 4..];
        0.2126 * texel[0] + 0.7152 * texel[1] + 0.0722 * texel[2]
    }

    /// The tables importance sampling walks: `height + 1` cumulative row weights (luminance times the row's solid
    /// angle), then for every row `width + 1` cumulative texel luminances. The last row weight is the total.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the tables are f32 on the GPU; the sums run in f64"
    )]
    pub(crate) fn cdf(&self) -> Vec<f32> {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut table = vec![0.0; h + 1 + h * (w + 1)];
        let mut total = 0.0_f64;
        for y in 0..h {
            let sin_theta = (std::f32::consts::PI * (y as f32 + 0.5) / h as f32).sin();
            let row = h + 1 + y * (w + 1);
            let mut sum = 0.0_f64;
            for x in 0..w {
                sum += f64::from(self.luminance(x, y));
                table[row + x + 1] = sum as f32;
            }
            total += sum * f64::from(sin_theta);
            table[y + 1] = total as f32;
        }
        table
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_data_that_does_not_fit_or_is_not_radiance() {
        assert!(Environment::from_rgb(2, 2, &[0.0; 11]).is_err());
        assert!(Environment::from_rgb(0, 2, &[]).is_err());
        assert!(Environment::from_rgb(1, 1, &[f32::NAN, 0.0, 0.0]).is_err());
        assert!(Environment::from_rgb(1, 1, &[-1.0, 0.0, 0.0]).is_err());
        assert!(Environment::from_radiance(b"not a picture").is_err());
    }

    #[test]
    fn decodes_a_flat_radiance_picture() {
        let mut file = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 2\n".to_vec();
        // 128 * 2^(129 - 136) = 1.0 ; 64 gives 0.5.
        file.extend([128, 64, 0, 129, 0, 0, 0, 0]);
        let env = Environment::from_radiance(&file).unwrap();
        assert_eq!((env.width(), env.height()), (2, 1));
        let rgba = env.rgba();
        assert!((rgba[0] - 1.0).abs() < 1e-6 && (rgba[1] - 0.5).abs() < 1e-6 && rgba[2] == 0.0);
        assert_eq!(&rgba[4..7], &[0.0, 0.0, 0.0], "an exponent of 0 is black");
    }

    #[test]
    fn decodes_a_run_length_encoded_row() {
        // Width 8 is the shortest the new RLE scheme applies to: each channel as one run of 8.
        let mut file = b"#?RGBE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 8\n".to_vec();
        file.extend([2, 2, 0, 8]);
        for value in [128_u8, 64, 32, 129] {
            file.extend([128 + 8, value]);
        }
        let env = Environment::from_radiance(&file).unwrap();
        assert_eq!(env.width(), 8);
        for texel in env.rgba().as_chunks::<4>().0 {
            assert!((texel[0] - 1.0).abs() < 1e-6 && (texel[1] - 0.5).abs() < 1e-6 && (texel[2] - 0.25).abs() < 1e-6);
        }
    }

    #[test]
    fn the_tables_are_cumulative_and_end_in_the_total() {
        let env = Environment::from_rgb(4, 2, &[1.0; 24]).unwrap();
        let table = env.cdf();
        assert_eq!(table.len(), 3 + 2 * 5);
        assert!(table[..3].windows(2).all(|pair| pair[0] <= pair[1]));
        // Four texels of luminance one per row, weighted by the rows' sines.
        let row = 3;
        assert!((table[row + 4] - 4.0).abs() < 1e-5);
        let expected = 4.0 * ((std::f32::consts::PI * 0.25).sin() + (std::f32::consts::PI * 0.75).sin());
        assert!((table[2] - expected).abs() < 1e-4, "{} {expected}", table[2]);
    }
}
