//! Turning drawings and photos into small pictures. Nothing here reads a file or a font, and a
//! photo is refused before its pixels are read when it has too many.

use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};
use jpeg_encoder::{ColorType, QuantizationTableType, SamplingFactor};
use quantizr::{Image, Options, QuantizeResult};
use rakazo_core::failure::Failure;
use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg::{self, Tree};

use crate::photo::{Photo, on_white};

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

/// How much of a picture is drawn over at once.
const DRAWN_AT_ONCE: usize = 4 * 1024 * 1024;

/// Draws an SVG the size of a picture over it, a few rows at a time.
pub fn draw_over(svg: &str, photo: &mut DynamicImage) -> Result<(), Failure> {
    let tree = Tree::from_str(svg, &usvg::Options::default());
    let tree = tree.map_err(|error| Failure::of(&error))?;
    let width = photo.width();
    let across = usize::try_from(width).unwrap_or(0).max(1);
    let (parts, pixels) = match photo {
        DynamicImage::ImageRgb8(photo) => (3, photo.as_flat_samples_mut().samples),
        DynamicImage::ImageRgba8(photo) => (4, photo.as_flat_samples_mut().samples),
        _ => return Err(Failure::new("a picture of another kind")),
    };
    let rows = (DRAWN_AT_ONCE / across).clamp(1, 256);
    let high = u32::try_from(rows).unwrap_or(1);
    let mut drawn = Pixmap::new(width, high).ok_or_else(|| Failure::new("no picture"))?;
    let mut top = 0.0;
    for band in pixels.chunks_mut(rows * across * parts) {
        drawn.fill(Color::TRANSPARENT);
        resvg::render(
            &tree,
            Transform::from_translate(0.0, top),
            &mut drawn.as_mut(),
        );
        #[allow(clippy::cast_precision_loss)]
        let next = top - rows as f32;
        top = next;
        for (under, over) in band.chunks_exact_mut(parts).zip(drawn.pixels()) {
            if over.alpha() > 0 {
                blend(under, [over.red(), over.green(), over.blue(), over.alpha()]);
            }
        }
    }
    Ok(())
}

/// Lays a pixel, whose colors are multiplied by its alpha, over one with or without alpha.
fn blend(under: &mut [u8], [red, green, blue, alpha]: [u8; 4]) {
    let (alpha, below) = (
        u32::from(alpha),
        under.get(3).map_or(255, |alpha| (*alpha).into()),
    );
    // The share of what is below that still shows, and all of what then shows, times 255.
    let shows = below * (255 - alpha);
    let all = 255 * alpha + shows;
    for (under, over) in under.iter_mut().zip([red, green, blue]) {
        let seen = u32::from(over) * 65_025 + u32::from(*under) * shows;
        *under = u8::try_from((seen + all / 2) / all).unwrap_or(255);
    }
    if let Some(under) = under.get_mut(3) {
        *under = u8::try_from((all + 127) / 255).unwrap_or(255);
    }
}

/// A photo the right way up, on white.
pub fn photo(bytes: &[u8]) -> Result<DynamicImage, Failure> {
    let photo = Photo::open(bytes)?;
    if photo.pixels() > MOST_PIXELS || photo.bytes() > MOST_PIXELS * 4 {
        return Err(Failure::new("Input image exceeds pixel limit"));
    }
    let orientation = photo.orientation;
    let mut photo = DynamicImage::from(on_white(photo.read()?));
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
