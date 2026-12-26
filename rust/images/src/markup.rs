//! A copy of a picture with a person's marks drawn on it. Mirrors
//! `packages/adapters/src/media/image-markup.ts`.

use std::fmt::Write as _;
use std::io::{self, Write};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, RgbImage};
use jpeg_encoder::SamplingFactor;
use rakazo_core::failure::Failure;
use rakazo_core::js::{number_text, round};
use webp::PixelLayout;

use crate::photo::{Photo, format, on_white};
use crate::raster::draw_over;
use crate::smaller::smaller;

const COLOR: &str = "#ff3b30";
const EDGE: &str = "#ffffff";
/// The most pixels a picture may have for a copy to be made of it.
const MOST_PIXELS: u64 = 100_000_000;
/// The most pixels of a copy.
const MOST_COPIED: f64 = 25_000_000.0;
const QUALITIES: [u8; 3] = [90, 80, 70];
/// Each size tried in turn, as a share of the picture's own, until the copy fits.
const SCALES: [f64; 4] = [1.0, 0.7, 0.5, 0.35];
/// The widest a JPEG can be.
const MOST_ACROSS: u32 = 65_500;
const WEBP_QUALITY: f32 = 80.0;

const UNREADABLE: &str = "This picture can't be marked up.";
const ANIMATED: &str = "An animated picture can't be marked up.";
const TOO_LARGE: &str = "This picture is too large to mark up.";

/// A place on a picture as fractions of its width and height.
pub type Point = [f64; 2];

pub enum Mark {
    Stroke(Vec<Point>),
    /// Two opposite corners of a region.
    Region(Point, Point),
    Pin(Point),
}

impl Mark {
    /// Where its number sits: at its start, its top left corner, or where it was pinned.
    fn anchor(&self) -> Point {
        match self {
            Self::Stroke(points) => points.first().copied().unwrap_or_default(),
            Self::Region([x, y], [other_x, other_y]) => [x.min(*other_x), y.min(*other_y)],
            Self::Pin(at) => *at,
        }
    }
}

/// Which of a seven-segment digit's segments light up.
const DIGITS: [&str; 10] = [
    "abcdef", "bc", "abdeg", "abcdg", "bcfg", "acdfg", "acdefg", "abc", "abcdefg", "abcdfg",
];

/// A segment's ends in a digit one unit wide and two high.
fn ends(segment: char) -> [f64; 4] {
    match segment {
        'a' => [0.0, 0.0, 1.0, 0.0],
        'b' => [1.0, 0.0, 1.0, 1.0],
        'c' => [1.0, 1.0, 1.0, 2.0],
        'd' => [0.0, 2.0, 1.0, 2.0],
        'e' => [0.0, 1.0, 0.0, 2.0],
        'f' => [0.0, 0.0, 0.0, 1.0],
        _ => [0.0, 1.0, 1.0, 1.0],
    }
}

fn short(value: f64) -> String {
    number_text(round(value * 10.0) / 10.0)
}

/// A mark's number in a filled circle, drawn with paths so that no font is needed.
fn badge(number: usize, [x, y]: Point, radius: f64) -> String {
    let digits: Vec<&str> = number
        .to_string()
        .bytes()
        .filter_map(|digit| DIGITS.get(usize::from(digit.saturating_sub(b'0'))).copied())
        .collect();
    let height = radius * 0.9;
    let width = height / 2.0;
    let gap = width * 0.6;
    let stroke = short(radius * 0.2);
    #[allow(clippy::cast_precision_loss)]
    let count = digits.len() as f64;
    let total = count * width + (count - 1.0) * gap;
    let mut lines = String::new();
    let mut place = 0.0;
    for digit in digits {
        let left = x - total / 2.0 + place * (width + gap);
        let top = y - height / 2.0;
        for segment in digit.chars() {
            let [x1, y1, x2, y2] = ends(segment);
            let [x1, x2] = [x1, x2].map(|x| short(left + x * width));
            let [y1, y2] = [y1, y2].map(|y| short(top + (y * height) / 2.0));
            let _ = write!(lines, "M{x1} {y1}L{x2} {y2}");
        }
        place += 1.0;
    }
    format!(
        r#"<circle cx="{}" cy="{}" r="{}" fill="{COLOR}" stroke="{EDGE}" stroke-width="{stroke}"/><path d="{lines}" stroke="{EDGE}" stroke-width="{stroke}" stroke-linecap="round" fill="none"/>"#,
        short(x),
        short(y),
        short(radius)
    )
}

/// The marks as an SVG the size of the picture: each line and region in red with a white edge, and
/// every mark's number.
pub fn svg(marks: &[Mark], width: u32, height: u32) -> String {
    let (across, down) = (f64::from(width), f64::from(height));
    let line = round(across.min(down) / 150.0).max(3.0);
    let radius = line * 4.0;
    let at = |[x, y]: Point| [x * across, y * down];
    let inside = |[x, y]: Point| {
        [
            x.max(radius).min(across - radius),
            y.max(radius).min(down - radius),
        ]
    };
    let (mut shapes, mut dots, mut badges) = (String::new(), String::new(), String::new());
    let mut placed: Vec<Point> = Vec::new();
    for (index, mark) in marks.iter().enumerate() {
        match mark {
            Mark::Stroke(points) => {
                let points = points.iter().map(|point| {
                    let [x, y] = at(*point);
                    format!("{},{}", short(x), short(y))
                });
                let points: Vec<_> = points.collect();
                let _ = write!(shapes, r#"<polyline points="{}"/>"#, points.join(" "));
            }
            Mark::Region(from, to) => {
                let [x, y] = at(mark.anchor());
                let [wide, high] = at([(to[0] - from[0]).abs(), (to[1] - from[1]).abs()]);
                let [x, y, wide, high] = [x, y, wide, high].map(short);
                let _ = write!(
                    shapes,
                    r#"<rect x="{x}" y="{y}" width="{wide}" height="{high}"/>"#
                );
            }
            Mark::Pin(_) => {}
        }
        let anchor = at(mark.anchor());
        // A number that would cover an earlier one steps right, then down at the edge, until it
        // does not.
        let mut center = inside(anchor);
        for _ in 0..=2 * placed.len() {
            let [x, y] = center;
            let covers = |[to_x, to_y]: &Point| (to_x - x).hypot(to_y - y) < radius * 1.6;
            if !placed.iter().any(covers) {
                break;
            }
            let right = x + radius * 1.8;
            center = inside(if right > across - radius {
                [radius, y + radius * 1.8]
            } else {
                [right, y]
            });
        }
        placed.push(center);
        if matches!(mark, Mark::Pin(_)) {
            let _ = write!(
                dots,
                r#"<circle cx="{}" cy="{}" r="{}" fill="{COLOR}" stroke="{EDGE}" stroke-width="{}"/>"#,
                short(anchor[0]),
                short(anchor[1]),
                short(line * 1.2),
                short(line * 0.5)
            );
        }
        badges += &badge(index + 1, center, radius);
    }
    let group = |color, wide: f64| {
        let wide = number_text(wide);
        format!(
            r#"<g fill="none" stroke="{color}" stroke-width="{wide}" stroke-linecap="round" stroke-linejoin="round">{shapes}</g>"#
        )
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">{}{}{dots}{badges}</svg>"#,
        group(EDGE, line * 2.0),
        group(COLOR, line)
    )
}

/// Why there is no copy.
#[derive(Debug)]
pub enum Refusal {
    /// The picture is the reason, in words for whoever tried.
    Given(&'static str),
    Failed(Failure),
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

pub struct Marked {
    pub bytes: Vec<u8>,
    pub kind: &'static str,
}

/// Bytes up to a limit, so that an encoder stops as soon as there are more.
struct Limited {
    bytes: Vec<u8>,
    most: usize,
    is_over: bool,
}

impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.is_over |= self.bytes.len() + bytes.len() > self.most;
        if self.is_over {
            return Err(io::Error::other("larger than it may be"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What an encoder wrote, or nothing when it is more than there may be.
fn fitting<E: std::error::Error + 'static>(
    most: usize,
    encode: impl FnOnce(&mut Limited) -> Result<(), E>,
) -> Result<Option<Vec<u8>>, Failure> {
    let mut limited = Limited {
        bytes: Vec::new(),
        most,
        is_over: false,
    };
    let done = encode(&mut limited);
    if limited.is_over {
        return Ok(None);
    }
    done.map_err(|error| Failure::of(&error))?;
    Ok(Some(limited.bytes))
}

fn is_animated(bytes: &[u8]) -> Result<bool, Refusal> {
    let unreadable = |_: gif::DecodingError| Refusal::Given(UNREADABLE);
    match format(bytes) {
        Some(ImageFormat::Gif) => {
            let gif = gif::DecodeOptions::new().read_info(bytes);
            let mut gif = gif.map_err(unreadable)?;
            let mut has_another = || {
                let frame = gif.next_frame_info().map_err(unreadable)?;
                Ok::<_, Refusal>(frame.is_some())
            };
            Ok(has_another()? && has_another()?)
        }
        Some(ImageFormat::WebP) => {
            let webp = WebPDecoder::new(io::Cursor::new(bytes));
            let webp = webp.map_err(|_| Refusal::Given(UNREADABLE))?;
            Ok(webp.has_animation())
        }
        _ => Ok(false),
    }
}

/// How much memory the pixels of a picture take, or why no copy can be made of it.
pub fn weight(bytes: &[u8]) -> Result<u64, Refusal> {
    if is_animated(bytes)? {
        return Err(Refusal::Given(ANIMATED));
    }
    let photo = Photo::open(bytes).map_err(|_| Refusal::Given(UNREADABLE))?;
    // Only pixels of more than eight bits a color can take more than four bytes.
    if photo.pixels() > MOST_PIXELS || photo.bytes() > MOST_PIXELS * 4 {
        return Err(Refusal::Given(UNREADABLE));
    }
    Ok(photo.bytes())
}

/// The marks over a picture that is the right way up.
fn mark(photo: &mut DynamicImage, marks: &[Mark]) -> Result<(), Failure> {
    let svg = svg(marks, photo.width(), photo.height());
    draw_over(&svg, photo)
}

/// A copy the size of the picture in the format of the picture.
fn kept(photo: &DynamicImage, format: ImageFormat, most: usize) -> Result<Option<Marked>, Failure> {
    let (width, height) = (photo.width(), photo.height());
    let has_alpha = photo.color().has_alpha();
    let pixels = photo.as_bytes();
    let (kind, bytes) = if format == ImageFormat::Png {
        let color = if has_alpha {
            ExtendedColorType::Rgba8
        } else {
            ExtendedColorType::Rgb8
        };
        let bytes = fitting(most, |to| {
            let (compression, filter) = (CompressionType::Default, FilterType::NoFilter);
            let encoder = PngEncoder::new_with_quality(to, compression, filter);
            encoder.write_image(pixels, width, height, color)
        });
        ("image/png", bytes?)
    } else {
        let layout = if has_alpha {
            PixelLayout::Rgba
        } else {
            PixelLayout::Rgb
        };
        let encoder = webp::Encoder::new(pixels, layout, width, height);
        let bytes = encoder.encode_simple(false, WEBP_QUALITY);
        let failed = |error| Failure::new(format!("WebP encoding failed: {error:?}"));
        let bytes = bytes.map_err(failed)?;
        let bytes = (bytes.len() <= most).then(|| bytes.to_vec());
        ("image/webp", bytes)
    };
    Ok(bytes.map(|bytes| Marked { bytes, kind }))
}

fn jpeg(photo: &RgbImage, quality: u8, most: usize) -> Result<Option<Vec<u8>>, Failure> {
    let side = |side| u16::try_from(side).map_err(|error| Failure::of(&error));
    let (width, height) = (side(photo.width())?, side(photo.height())?);
    fitting(most, |to| {
        let mut encoder = jpeg_encoder::Encoder::new(to, quality);
        encoder.set_sampling_factor(SamplingFactor::F_2_2);
        encoder.set_optimized_huffman_tables(true);
        encoder.encode(photo.as_raw(), width, height, jpeg_encoder::ColorType::Rgb)
    })
}

/// The picture as it is stored, and how it has to be turned.
fn read(bytes: &[u8]) -> Result<(DynamicImage, Orientation), Refusal> {
    let photo = Photo::open(bytes)?;
    let orientation = photo.orientation;
    let photo = photo.read().map_err(|_| Refusal::Given(UNREADABLE))?;
    Ok((photo, orientation))
}

/// A copy on white of this share of the picture's size, the right way up.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn copied(bytes: &[u8], scale: f64) -> Result<DynamicImage, Refusal> {
    let side = |side: u32| round(f64::from(side) * scale).max(1.0) as u32;
    let (photo, orientation) = read(bytes)?;
    let mut copy = on_white(photo);
    if scale < 1.0 {
        copy = smaller(&copy, side(copy.width()), side(copy.height()));
    }
    let mut copy = DynamicImage::from(copy);
    copy.apply_orientation(orientation);
    Ok(copy)
}

/// The picture the right way up with the marks over it, no larger than `most` bytes: in its own
/// format at its own size where it can be, else as a JPEG, and smaller if it has to be. This takes
/// a while, so keep it off the threads that answer requests.
///
/// One picture is in memory at a time: the few that need another try are read again.
pub fn marked(bytes: &[u8], marks: &[Mark], most: usize) -> Result<Marked, Refusal> {
    weight(bytes)?;
    #[allow(clippy::cast_precision_loss)]
    let pixels = Photo::open(bytes)?.pixels() as f64;
    let own = format(bytes).filter(|_| pixels <= MOST_COPIED);
    if let Some(format @ (ImageFormat::Png | ImageFormat::WebP)) = own {
        let (mut photo, orientation) = read(bytes)?;
        photo.apply_orientation(orientation);
        mark(&mut photo, marks)?;
        if let Some(kept) = kept(&photo, format, most)? {
            return Ok(kept);
        }
    }
    for scale in SCALES {
        if pixels * scale * scale > MOST_COPIED {
            continue;
        }
        let mut copy = copied(bytes, scale)?;
        if copy.width().max(copy.height()) > MOST_ACROSS {
            return Err(Refusal::Given(UNREADABLE));
        }
        mark(&mut copy, marks)?;
        let copy = copy.into_rgb8();
        for quality in QUALITIES {
            if let Some(bytes) = jpeg(&copy, quality, most)? {
                let kind = "image/jpeg";
                return Ok(Marked { bytes, kind });
            }
        }
    }
    Err(Refusal::Given(TOO_LARGE))
}
