//! Turning drawings and photos into small pictures. Nothing here reads a file or a font, and a
//! photo is refused before its pixels are read when it has too many.

use std::io::Cursor;

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use jpeg_encoder::{ColorType, QuantizationTableType, SamplingFactor};
use quantizr::{Image, Options, QuantizeResult};
use rakazo_core::failure::Failure;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, Tree};

/// The most pixels a photo may have. They may take 64 MiB while it is read.
const MOST_PIXELS: u64 = 16_777_216;
const JPEG_QUALITY: u8 = 30;
const COLORS: i32 = 16;
const DITHERED: f32 = 0.0;

/// A picture that takes up a square, with straight alpha.
pub struct Square {
    pixels: RgbaImage,
}

/// An SVG drawn on nothing, so large that it covers the square.
pub fn draw(svg: &str, side: u32) -> Result<Square, Failure> {
    let tree = Tree::from_str(svg, &usvg::Options::default());
    let tree = tree.map_err(|error| Failure::of(&error))?;
    let mut drawn = Pixmap::new(side, side).ok_or_else(|| Failure::new("no picture"))?;
    let size = tree.size();
    #[allow(clippy::cast_precision_loss)]
    let wanted = side as f32;
    let scale = wanted / size.width().min(size.height());
    let left = (wanted - size.width() * scale) / 2.0;
    let top = (wanted - size.height() * scale) / 2.0;
    let place = Transform::from_row(scale, 0.0, 0.0, scale, left, top);
    resvg::render(&tree, place, &mut drawn.as_mut());
    let straight = drawn.pixels().iter().flat_map(|pixel| {
        let pixel = pixel.demultiply();
        [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
    });
    let pixels = RgbaImage::from_raw(side, side, straight.collect());
    let pixels = pixels.ok_or_else(|| Failure::new("no picture"))?;
    Ok(Square { pixels })
}

/// A photo the right way up, on white.
pub fn photo(bytes: &[u8]) -> Result<DynamicImage, Failure> {
    let failed = |error: image::ImageError| Failure::of(&error);
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format();
    let reader = reader.map_err(|error| Failure::of(&error))?;
    let mut decoder = reader.into_decoder().map_err(failed)?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MOST_PIXELS || decoder.total_bytes() > MOST_PIXELS * 4 {
        return Err(Failure::new("Input image exceeds pixel limit"));
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut photo = DynamicImage::from_decoder(decoder).map_err(failed)?;
    if photo.color().has_alpha() {
        let mut pixels = photo.into_rgba8();
        for pixel in pixels.pixels_mut() {
            let alpha = u32::from(pixel[3]);
            let on_white = |part: u8| (u32::from(part) * alpha + 255 * (255 - alpha) + 127) / 255;
            let [red, green, blue, _] = pixel.0;
            let seen = [red, green, blue, 255].map(|part| u8::try_from(on_white(part)));
            pixel.0 = seen.map(|part| part.unwrap_or(255));
        }
        photo = pixels.into();
    }
    photo.apply_orientation(orientation);
    Ok(photo)
}

impl Square {
    /// A PNG of at most sixteen colors, which keeps edges sharp in very few bytes.
    pub fn png(&self) -> Result<Vec<u8>, Failure> {
        let failed = |error: quantizr::Error| Failure::new(format!("no colors: {error:?}"));
        let (width, height) = self.pixels.dimensions();
        let across = usize::try_from(width).unwrap_or(0);
        let down = usize::try_from(height).unwrap_or(0);
        let picture = Image::new(self.pixels.as_raw(), across, down).map_err(failed)?;
        let mut options = Options::default();
        options.set_max_colors(COLORS).map_err(failed)?;
        let mut colors = QuantizeResult::quantize(&picture, &options);
        colors.set_dithering_level(DITHERED).map_err(failed)?;
        let mut indexes = vec![0; across * down];
        colors.remap_image(&picture, &mut indexes).map_err(failed)?;
        let palette = colors.get_palette();
        let known = usize::try_from(palette.count).unwrap_or(0);
        let entries = palette.entries.iter().take(known);
        let shades: Vec<u8> = entries
            .clone()
            .flat_map(|one| [one.r, one.g, one.b])
            .collect();
        let alphas: Vec<u8> = entries.map(|one| one.a).collect();
        // Two pixels share a byte.
        let rows = indexes.chunks(across.max(1)).flat_map(|row| {
            let pairs = row.chunks(2);
            pairs.map(|pair| match pair {
                [left, right] => left << 4 | right,
                [left] => left << 4,
                _ => 0,
            })
        });
        let rows: Vec<u8> = rows.collect();
        let failed = |error: png::EncodingError| Failure::of(&error);
        let mut encoded = Vec::new();
        let mut encoder = png::Encoder::new(&mut encoded, width, height);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Four);
        encoder.set_palette(shades);
        encoder.set_trns(alphas);
        encoder.set_compression(png::Compression::High);
        encoder.set_filter(png::Filter::NoFilter);
        let mut writer = encoder.write_header().map_err(failed)?;
        writer.write_image_data(&rows).map_err(failed)?;
        writer.finish().map_err(failed)?;
        Ok(encoded)
    }
}

/// The middle of a photo as a small JPEG.
pub fn jpeg(photo: &DynamicImage, side: u16) -> Result<Vec<u8>, Failure> {
    let size = u32::from(side);
    let small = photo.resize_to_fill(size, size, FilterType::Lanczos3);
    let small = small.into_rgb8();
    let encoded = [false, true].map(|progressive| {
        let mut encoded = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut encoded, JPEG_QUALITY);
        encoder.set_sampling_factor(SamplingFactor::F_2_2);
        let tables = QuantizationTableType::ImageMagick;
        encoder.set_quantization_tables(tables.clone(), tables);
        encoder.set_optimized_huffman_tables(true);
        encoder.set_progressive(progressive);
        let done = encoder.encode(small.as_raw(), side, side, ColorType::Rgb);
        done.map(|()| encoded).map_err(|error| Failure::of(&error))
    });
    let [whole, progressive] = encoded;
    let (whole, progressive) = (whole?, progressive?);
    Ok(if progressive.len() < whole.len() {
        progressive
    } else {
        whole
    })
}
