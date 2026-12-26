//! Reading a photo that somebody sent: its size before its pixels, and its colors as a screen
//! shows them.

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
use rakazo_core::failure::Failure;

const FORMATS: [ImageFormat; 4] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
];

/// What a picture of a kind that people send is, by its first bytes.
pub fn format(picture: &[u8]) -> Option<ImageFormat> {
    let format = image::guess_format(picture).ok()?;
    FORMATS.contains(&format).then_some(format)
}

/// A photo whose pixels are not read yet.
pub struct Photo<'a> {
    decoder: Box<dyn ImageDecoder + 'a>,
    /// How it has to be turned to be the right way up.
    pub orientation: Orientation,
}

impl<'a> Photo<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, Failure> {
        let format = format(bytes).ok_or_else(|| Failure::new("not a picture"))?;
        let decoder = ImageReader::with_format(Cursor::new(bytes), format).into_decoder();
        let mut decoder = decoder.map_err(|error| Failure::of(&error))?;
        let details = decoder.exif_metadata().ok().flatten().unwrap_or_default();
        // Some programs put before them what comes before them in a JPEG.
        let details = details.strip_prefix(b"Exif\0\0").unwrap_or(&details);
        let orientation = Orientation::from_exif_chunk(details);
        Ok(Self {
            decoder: Box::new(decoder),
            orientation: orientation.unwrap_or(Orientation::NoTransforms),
        })
    }

    pub fn pixels(&self) -> u64 {
        let (width, height) = self.decoder.dimensions();
        u64::from(width) * u64::from(height)
    }

    /// How much memory the pixels take once they are read.
    pub fn bytes(&self) -> u64 {
        self.decoder.total_bytes()
    }

    /// The pixels as they are stored, eight bits a color, with or without alpha.
    pub fn read(mut self) -> Result<DynamicImage, Failure> {
        let profile = self.decoder.icc_profile().ok().flatten();
        let photo = DynamicImage::from_decoder(self.decoder);
        let photo = photo.map_err(|error| Failure::of(&error))?;
        let mut photo = if photo.color().has_alpha() {
            photo.into_rgba8().into()
        } else {
            DynamicImage::from(photo.into_rgb8())
        };
        if let Some(profile) = profile {
            show(&mut photo, &profile);
        }
        Ok(photo)
    }
}

/// Turns the colors of a camera or screen, as phones store them, into those everything shows. A
/// profile that cannot be read leaves them as they are.
fn show(photo: &mut DynamicImage, profile: &[u8]) {
    let (layout, parts) = match photo {
        DynamicImage::ImageRgb8(_) => (Layout::Rgb, 3),
        DynamicImage::ImageRgba8(_) => (Layout::Rgba, 4),
        _ => return,
    };
    let Ok(profile) = ColorProfile::new_from_slice(profile) else {
        return;
    };
    if profile.color_space != DataColorSpace::Rgb {
        return;
    }
    let everywhere = ColorProfile::new_srgb();
    let options = TransformOptions::default();
    let Ok(shown) = profile.create_transform_8bit(layout, &everywhere, layout, options) else {
        return;
    };
    let across = usize::try_from(photo.width()).unwrap_or(0) * parts;
    let pixels = match photo {
        DynamicImage::ImageRgb8(photo) => photo.as_flat_samples_mut().samples,
        DynamicImage::ImageRgba8(photo) => photo.as_flat_samples_mut().samples,
        _ => return,
    };
    for row in pixels.chunks_exact_mut(across.max(1)) {
        let stored = row.to_vec();
        if shown.transform(&stored, row).is_err() {
            row.copy_from_slice(&stored);
        }
    }
}

/// A photo without alpha, on white.
pub fn on_white(photo: DynamicImage) -> RgbImage {
    let photo = match photo {
        DynamicImage::ImageRgba8(photo) => photo,
        photo => return photo.into_rgb8(),
    };
    let (width, height) = photo.dimensions();
    // In the memory it has, as there may be much of it.
    let mut pixels = photo.into_raw();
    let mut kept = 0;
    for at in (0..pixels.len()).step_by(4) {
        let Some(&[red, green, blue, alpha]) = pixels.get(at..at + 4) else {
            break;
        };
        let alpha = u32::from(alpha);
        for part in [red, green, blue] {
            let seen = (u32::from(part) * alpha + 255 * (255 - alpha) + 127) / 255;
            if let Some(pixel) = pixels.get_mut(kept) {
                *pixel = u8::try_from(seen).unwrap_or(255);
            }
            kept += 1;
        }
    }
    pixels.truncate(kept);
    RgbImage::from_raw(width, height, pixels).unwrap_or_default()
}
