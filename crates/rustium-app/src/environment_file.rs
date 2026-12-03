//! Reading an environment image (Radiance `.hdr` or `OpenEXR`) from disk.

use std::path::Path;

use color_eyre::eyre::{Result, WrapErr, eyre};
use rustium_render::Environment;

/// Loads the panorama at `path`; the format follows the extension.
pub(crate) fn load(path: &Path) -> Result<Environment> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("hdr") => {
            let bytes = std::fs::read(path).wrap_err("cannot read the file")?;
            Environment::from_radiance(&bytes).map_err(|error| eyre!("{error}"))
        }
        Some("exr") => {
            let image = exr::prelude::read_first_rgba_layer_from_file(
                path,
                |resolution, _| {
                    (
                        resolution.width(),
                        resolution.height(),
                        vec![0.0_f32; resolution.width() * resolution.height() * 3],
                    )
                },
                |(width, _, rgb), position, (r, g, b, _): (f32, f32, f32, f32)| {
                    let index = (position.y() * *width + position.x()) * 3;
                    // A negative or infinite texel (EXR allows both) would poison the sampling tables.
                    rgb[index..index + 3]
                        .copy_from_slice(&[r, g, b].map(|value| if value.is_finite() { value.max(0.0) } else { 0.0 }));
                },
            )
            .wrap_err("cannot read the EXR")?;
            let (width, height, rgb) = image.layer_data.channel_data.pixels;
            Environment::from_rgb(
                u32::try_from(width).wrap_err("the image is too wide")?,
                u32::try_from(height).wrap_err("the image is too tall")?,
                &rgb,
            )
            .map_err(|error| eyre!("{error}"))
        }
        _ => Err(eyre!("only .hdr and .exr panoramas are supported")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_extension_is_refused_with_a_message() {
        let error = load(Path::new("sky.png")).unwrap_err();
        assert!(error.to_string().contains(".hdr"));
    }

    #[test]
    fn an_exr_written_by_the_exporter_loads_back() {
        let path = std::env::temp_dir().join(format!("rustium-env-{}.exr", std::process::id()));
        exr::prelude::write_rgba_file(&path, 4, 2, |x, _| (x as f32, 0.5, 0.25, 1.0)).unwrap();
        let environment = load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((environment.width(), environment.height()), (4, 2));
    }
}
