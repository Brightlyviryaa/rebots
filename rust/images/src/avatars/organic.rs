//! The body that a bot gets from its id. Mirrors `packages/core/src/avatars/avatar-shape.ts`.

use std::f64::consts::PI;
use std::fmt::Write;

use rakazo_core::js::{number_text, round};

type Point = (f64, f64);

const CLOUD: [Point; 22] = [
    (-43.0, 22.0),
    (-51.0, 16.0),
    (-53.0, 6.0),
    (-49.0, -4.0),
    (-40.0, -12.0),
    (-30.0, -13.0),
    (-27.0, -24.0),
    (-18.0, -34.0),
    (-6.0, -36.0),
    (4.0, -32.0),
    (12.0, -42.0),
    (25.0, -45.0),
    (37.0, -38.0),
    (43.0, -27.0),
    (42.0, -17.0),
    (51.0, -11.0),
    (56.0, 0.0),
    (54.0, 12.0),
    (46.0, 20.0),
    (30.0, 24.0),
    (0.0, 25.0),
    (-29.0, 25.0),
];
const DROP: [Point; 14] = [
    (0.0, -52.0),
    (12.0, -35.0),
    (28.0, -17.0),
    (39.0, 2.0),
    (42.0, 21.0),
    (34.0, 38.0),
    (19.0, 49.0),
    (0.0, 52.0),
    (-19.0, 49.0),
    (-34.0, 38.0),
    (-42.0, 21.0),
    (-39.0, 2.0),
    (-28.0, -17.0),
    (-12.0, -35.0),
];
const PEBBLE: [Point; 13] = [
    (-42.0, -23.0),
    (-27.0, -40.0),
    (-7.0, -46.0),
    (14.0, -40.0),
    (33.0, -27.0),
    (46.0, -8.0),
    (46.0, 14.0),
    (35.0, 34.0),
    (14.0, 46.0),
    (-8.0, 46.0),
    (-29.0, 38.0),
    (-43.0, 21.0),
    (-48.0, 0.0),
];
const HEART: [Point; 14] = [
    (0.0, 48.0),
    (-14.0, 36.0),
    (-32.0, 20.0),
    (-45.0, 0.0),
    (-43.0, -20.0),
    (-29.0, -36.0),
    (-10.0, -39.0),
    (0.0, -27.0),
    (10.0, -39.0),
    (29.0, -36.0),
    (43.0, -20.0),
    (45.0, 0.0),
    (32.0, 20.0),
    (14.0, 36.0),
];
const BELL: [Point; 14] = [
    (-48.0, 35.0),
    (-38.0, 22.0),
    (-34.0, -8.0),
    (-27.0, -31.0),
    (-12.0, -44.0),
    (0.0, -48.0),
    (12.0, -44.0),
    (27.0, -31.0),
    (34.0, -8.0),
    (38.0, 22.0),
    (48.0, 35.0),
    (26.0, 42.0),
    (0.0, 44.0),
    (-26.0, 42.0),
];
const ROUND: [Point; 12] = [
    (-45.0, -19.0),
    (-28.0, -38.0),
    (-4.0, -46.0),
    (22.0, -41.0),
    (42.0, -25.0),
    (49.0, -2.0),
    (42.0, 23.0),
    (22.0, 42.0),
    (-4.0, 47.0),
    (-29.0, 38.0),
    (-46.0, 18.0),
    (-50.0, 0.0),
];
const CAP: [Point; 14] = [
    (-50.0, 0.0),
    (-45.0, -20.0),
    (-30.0, -38.0),
    (0.0, -48.0),
    (30.0, -38.0),
    (45.0, -20.0),
    (50.0, 0.0),
    (35.0, 10.0),
    (18.0, 12.0),
    (16.0, 38.0),
    (0.0, 46.0),
    (-16.0, 38.0),
    (-18.0, 12.0),
    (-35.0, 10.0),
];

/// Points around a circle, each placed by its angle.
fn around(count: u32, place: impl Fn(f64) -> Point) -> Vec<Point> {
    let points = (0..count).map(|index| place(f64::from(index) / f64::from(count) * PI * 2.0));
    points.collect()
}

fn waves(count: u32, waves: f64, radius: f64, height: f64) -> Vec<Point> {
    around(count, |angle| {
        let radius = radius + (angle * waves).cos() * height;
        (angle.cos() * radius, angle.sin() * radius)
    })
}

fn template(family: u32) -> Vec<Point> {
    match family {
        0 => CLOUD.to_vec(),
        1 => DROP.to_vec(),
        2 => PEBBLE.to_vec(),
        3 => waves(40, 5.0, 44.0, 5.0),
        4 => waves(36, 6.0, 43.0, 7.0),
        5 => around(32, |angle| {
            let squared = |part: f64| {
                let side = if part == 0.0 { 0.0 } else { part.signum() };
                side * part.abs().sqrt()
            };
            (squared(angle.cos()) * 46.0, squared(angle.sin()) * 43.0)
        }),
        6 => HEART.to_vec(),
        7 => BELL.to_vec(),
        8 => ROUND.to_vec(),
        _ => CAP.to_vec(),
    }
}

/// Each corner cut into two that are closer to a curve.
fn smoothed(points: &[Point]) -> Vec<Point> {
    let next = points.iter().cycle().skip(1);
    let cut = points.iter().zip(next).flat_map(|(point, next)| {
        let part =
            |near: f64, far: f64| (point.0 * near + next.0 * far, point.1 * near + next.1 * far);
        [part(0.75, 0.25), part(0.25, 0.75)]
    });
    cut.collect()
}

/// The outline of a body as an SVG path.
pub(super) fn path(seed: u32) -> String {
    let phase = f64::from(seed % 360) * PI / 180.0;
    let family = seed % 10;
    let wide = 1.0 + phase.sin() * 0.035;
    let high = 1.0 + phase.cos() * 0.025;
    let shear = (phase * 1.7).sin() * 0.025;
    let points = template(family).into_iter();
    let points = points.map(|(x, y)| (x * wide + y * shear, y * high));
    let mut points = smoothed(&points.collect::<Vec<_>>());
    if !(3..=5).contains(&family) {
        points = smoothed(&points);
    }
    let text = |value: f64| number_text(round(value * 100.0) / 100.0);
    let mut path = String::new();
    // The last point comes before the first, and the first two after the last.
    let around = points.iter().cycle().skip(points.len().saturating_sub(1));
    let around: Vec<Point> = around.take(points.len() + 3).copied().collect();
    if let Some((x, y)) = points.first() {
        let _ = write!(path, "M{} {}", text(*x), text(*y));
    }
    for part in around.windows(4) {
        let [before, current, next, after] = part else {
            continue;
        };
        // How the curve leaves the current point and reaches the next, along one axis.
        let near = |current: f64, next: f64, before: f64| text(current + (next - before) / 6.0);
        let far = |current: f64, next: f64, after: f64| text(next - (after - current) / 6.0);
        let _ = write!(
            path,
            "C{} {} {} {} {} {}",
            near(current.0, next.0, before.0),
            near(current.1, next.1, before.1),
            far(current.0, next.0, after.0),
            far(current.1, next.1, after.1),
            text(next.0),
            text(next.1),
        );
    }
    path + "Z"
}
