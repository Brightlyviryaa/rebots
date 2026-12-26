//! Makes a large picture smaller with little memory: only the rows that a new row is made of are
//! kept, where `image` keeps a copy of the picture four times as large.

use std::collections::VecDeque;
use std::f32::consts::PI;

use image::RgbImage;

const LOBES: f32 = 3.0;

fn lanczos(at: f32) -> f32 {
    if at == 0.0 {
        return 1.0;
    }
    if at.abs() >= LOBES {
        return 0.0;
    }
    let turn = at * PI;
    LOBES * turn.sin() * (turn / LOBES).sin() / (turn * turn)
}

/// The first of the old pixels in a row that a new one is made of, and how much each counts.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
#[allow(clippy::cast_sign_loss)]
fn parts(old: usize, new: usize) -> Vec<(usize, Vec<f32>)> {
    let ratio = old as f32 / new as f32;
    let each = (0..new).map(|index| {
        let center = (index as f32 + 0.5) * ratio - 0.5;
        let first = (center - LOBES * ratio).ceil().max(0.0) as usize;
        let last = ((center + LOBES * ratio).floor() as usize).min(old - 1);
        let mut counts: Vec<f32> = (first..=last)
            .map(|at| lanczos((at as f32 - center) / ratio))
            .collect();
        let whole: f32 = counts.iter().sum();
        counts.iter_mut().for_each(|count| *count /= whole);
        (first, counts)
    });
    each.collect()
}

fn across(row: &[u8], parts: &[(usize, Vec<f32>)]) -> Vec<f32> {
    let pixels = parts.iter().flat_map(|(first, counts)| {
        let mut pixel = [0.0; 3];
        let (old, _) = row.get(first * 3..).unwrap_or_default().as_chunks::<3>();
        for (old, count) in old.iter().zip(counts) {
            for (part, old) in pixel.iter_mut().zip(old) {
                *part += f32::from(*old) * count;
            }
        }
        pixel
    });
    pixels.collect()
}

/// A copy of this smaller size.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn smaller(picture: &RgbImage, width: u32, height: u32) -> RgbImage {
    let size = |side| usize::try_from(side).unwrap_or(0);
    let (old_width, old_height) = (size(picture.width()), size(picture.height()));
    let columns = parts(old_width, size(width));
    let mut old = picture.as_raw().chunks_exact(old_width * 3);
    // The rows in use, and which one comes next.
    let (mut held, mut next) = (VecDeque::new(), 0);
    let mut pixels = Vec::with_capacity(size(width) * size(height) * 3);
    for (first, counts) in parts(old_height, size(height)) {
        while next < first + counts.len() {
            let Some(row) = old.next() else { break };
            if next >= first {
                held.push_back((next, across(row, &columns)));
            }
            next += 1;
        }
        while held.front().is_some_and(|(at, _)| *at < first) {
            held.pop_front();
        }
        let mut new = vec![0.0; size(width) * 3];
        for ((_, row), count) in held.iter().zip(&counts) {
            for (part, old) in new.iter_mut().zip(row) {
                *part += old * count;
            }
        }
        pixels.extend(new.iter().map(|part: &f32| part.round() as u8));
    }
    RgbImage::from_raw(width, height, pixels).unwrap_or_default()
}
