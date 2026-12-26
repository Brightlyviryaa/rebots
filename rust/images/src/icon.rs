//! A site's icon as a small PNG, whatever the site keeps it as: Android cannot read an ICO.
//! Mirrors `faviconDataUrl` in `packages/adapters/src/web/favicon.ts`.

use std::io::Cursor;

use image::imageops::{FilterType, replace, resize};
use image::{DynamicImage, ImageFormat, ImageReader, Rgba, Rgba32FImage, RgbaImage};
use rakazo_core::failure::Failure;

const SIDE: u32 = 64;
/// A larger icon is refused before its pixels are read.
const MOST_PIXELS: u64 = 1_048_576;
/// The largest picture in an ICO.
const MOST_ACROSS: u32 = 256;
const MOST_ENTRIES: usize = 32;
const ENTRY: usize = 16;
const FORMATS: [ImageFormat; 4] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
];

fn bytes<const N: usize>(from: &[u8], at: usize) -> Option<[u8; N]> {
    from.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn word(from: &[u8], at: usize) -> Option<usize> {
    bytes(from, at).map(|word| usize::from(u16::from_le_bytes(word)))
}

fn long(from: &[u8], at: usize) -> Option<u32> {
    bytes(from, at).map(u32::from_le_bytes)
}

fn size(from: &[u8], at: usize) -> Option<usize> {
    long(from, at).and_then(|size| usize::try_from(size).ok())
}

fn format(picture: &[u8]) -> Option<ImageFormat> {
    let format = image::guess_format(picture).ok()?;
    FORMATS.contains(&format).then_some(format)
}

/// A bitmap as an ICO holds one: without a file's head, its rows from the bottom up, and under
/// them a mask of one bit a pixel that hides what it is set for.
struct Bitmap<'a> {
    bytes: &'a [u8],
    head: usize,
    width: u32,
    height: u32,
    bits: usize,
    packed: bool,
    colors: usize,
}

impl<'a> Bitmap<'a> {
    fn of(bytes: &'a [u8]) -> Option<Self> {
        let head = size(bytes, 0)?;
        // The rows of the picture and of the mask are counted together.
        let rows = long(bytes, 8)?.cast_signed();
        let fits = bytes.len() >= 40 && (40..=bytes.len()).contains(&head) && rows > 0;
        fits.then_some(Self {
            bytes,
            head,
            width: u32::try_from(long(bytes, 4)?.cast_signed()).ok()?,
            height: rows.cast_unsigned() / 2,
            bits: word(bytes, 14)?,
            packed: long(bytes, 16)? != 0,
            colors: size(bytes, 32)?,
        })
    }

    fn picture(&self) -> Option<RgbaImage> {
        let bits = self.bits;
        if self.packed || ![1, 4, 8, 24, 32].contains(&bits) {
            return None;
        }
        let width = usize::try_from(self.width).ok()?;
        let height = usize::try_from(self.height).ok()?;
        let most_colors = if bits <= 8 { 1 << bits } else { 0 };
        let colors = match self.colors {
            _ if bits > 8 => 0,
            0 => most_colors,
            colors => colors,
        };
        if colors > most_colors {
            return None;
        }
        let row = (width * bits).div_ceil(32) * 4;
        let mask_row = width.div_ceil(32) * 4;
        let start = self.head + colors * 4;
        let mask = start + row * height;
        if mask > self.bytes.len() {
            return None;
        }
        let masked = mask + mask_row * height <= self.bytes.len();
        // Only 32 bits have room for how opaque a pixel is.
        if !masked && bits != 32 {
            return None;
        }
        let mut pixels = Vec::with_capacity(width * height * 4);
        let mut hidden = Vec::with_capacity(width * height);
        for row_start in (0..height).rev().map(|up| (start + up * row, up)) {
            let (row_start, up) = row_start;
            for across in 0..width {
                let [blue, green, red, opaque] = if bits >= 24 {
                    let at = row_start + across * bits / 8;
                    let [blue, green, red] = bytes(self.bytes, at)?;
                    let opaque = if bits == 32 {
                        *self.bytes.get(at + 3)?
                    } else {
                        255
                    };
                    [blue, green, red, opaque]
                } else {
                    let bit = across * bits;
                    let byte = usize::from(*self.bytes.get(row_start + bit / 8)?);
                    let color = byte >> (8 - bits - bit % 8) & (most_colors - 1);
                    if color >= colors {
                        return None;
                    }
                    let [blue, green, red] = bytes(self.bytes, self.head + color * 4)?;
                    [blue, green, red, 255]
                };
                let hides = || {
                    let byte = self.bytes.get(mask + up * mask_row + across / 8);
                    byte.is_some_and(|byte| byte >> (7 - across % 8) & 1 == 1)
                };
                hidden.push(masked && hides());
                pixels.extend([red, green, blue, opaque]);
            }
        }
        let mut picture = RgbaImage::from_raw(self.width, self.height, pixels)?;
        // Older icons of 32 bits leave out how opaque a pixel is, and rely on the mask.
        let blank = bits == 32 && picture.pixels().all(|pixel| pixel.0[3] == 0);
        if blank && !masked {
            return None;
        }
        for (pixel, hidden) in picture.pixels_mut().zip(hidden) {
            let Rgba([.., opaque]) = pixel;
            *opaque = match (hidden, blank) {
                (true, _) => 0,
                (false, true) => 255,
                (false, false) => *opaque,
            };
        }
        Some(picture)
    }
}

/// The largest picture in an ICO. Each is asked for its own size, because the list can lie.
fn largest(ico: &[u8]) -> Option<&[u8]> {
    let count = word(ico, 4)?;
    if count == 0 || count > MOST_ENTRIES || ico.len() < 6 + count * ENTRY {
        return None;
    }
    let mut largest: Option<(u32, &[u8])> = None;
    for entry in (0..count).map(|index| 6 + index * ENTRY) {
        let length = size(ico, entry + 8).filter(|length| *length >= 24)?;
        let start = size(ico, entry + 12)?;
        let picture = ico.get(start..start.checked_add(length)?)?;
        let (width, height) = if format(picture) == Some(ImageFormat::Png) {
            let side = |at| bytes(picture, at).map(u32::from_be_bytes);
            (side(16)?, side(20)?)
        } else {
            let bitmap = Bitmap::of(picture)?;
            (bitmap.width, bitmap.height)
        };
        let fits = |side| (1..=MOST_ACROSS).contains(&side);
        if !fits(width) || !fits(height) {
            return None;
        }
        if largest.is_none_or(|(area, _)| width * height > area) {
            largest = Some((width * height, picture));
        }
    }
    largest.map(|(_, picture)| picture)
}

fn decoded(picture: &[u8], format: ImageFormat) -> Result<Option<DynamicImage>, Failure> {
    let reader = || ImageReader::with_format(Cursor::new(picture), format);
    let failed = |error: image::ImageError| Failure::of(&error);
    let (width, height) = reader().into_dimensions().map_err(failed)?;
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Ok(None);
    }
    reader().decode().map(Some).map_err(failed)
}

fn read(icon: &[u8]) -> Result<Option<DynamicImage>, Failure> {
    if !icon.starts_with(&[0, 0, 1, 0]) {
        return format(icon).map_or(Ok(None), |format| decoded(icon, format));
    }
    let Some(picture) = largest(icon) else {
        return Ok(None);
    };
    if format(picture) == Some(ImageFormat::Png) {
        return decoded(picture, ImageFormat::Png);
    }
    let bitmap = Bitmap::of(picture).and_then(|bitmap| bitmap.picture());
    Ok(bitmap.map(DynamicImage::from))
}

/// A picture made to fit the square, in its middle.
fn fitted(picture: DynamicImage) -> RgbaImage {
    let (width, height) = (picture.width(), picture.height());
    let longest = width.max(height).max(1);
    let side = |side: u32| ((side * SIDE + longest / 2) / longest).max(1);
    let (across, down) = (side(width), side(height));
    let mut pixels: Rgba32FImage = picture.into_rgba32f();
    // What cannot be seen must not color what is next to it.
    for Rgba([red, green, blue, opaque]) in pixels.pixels_mut() {
        for part in [red, green, blue] {
            *part *= *opaque;
        }
    }
    let filter = if longest > SIDE {
        FilterType::Lanczos3
    } else {
        FilterType::CatmullRom
    };
    let mut small = resize(&pixels, across, down, filter);
    for Rgba([red, green, blue, opaque]) in small.pixels_mut() {
        *opaque = opaque.clamp(0.0, 1.0);
        for part in [red, green, blue] {
            let seen = if *opaque > 0.0 { *part / *opaque } else { 0.0 };
            *part = seen.clamp(0.0, 1.0);
        }
    }
    let mut square = RgbaImage::new(SIDE, SIDE);
    let start = |side: u32| i64::from((SIDE - side) / 2);
    let small = DynamicImage::from(small).into_rgba8();
    replace(&mut square, &small, start(across), start(down));
    square
}

/// The icon in `bytes` as a PNG, or nothing when it is none that people could see.
pub fn png(bytes: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
    let picture = read(bytes)?.filter(|picture| picture.width() > 1 && picture.height() > 1);
    let Some(picture) = picture else {
        return Ok(None);
    };
    let mut encoded = Cursor::new(Vec::new());
    let written = fitted(picture).write_to(&mut encoded, ImageFormat::Png);
    written.map_err(|error| Failure::of(&error))?;
    Ok(Some(encoded.into_inner()))
}
