//! Marks up pictures for `parity/markup.mjs`: a line of JSON with the marks, the most bytes and the
//! picture gives a line of JSON with the drawing or the copy.

use std::io::{BufRead, stdin};

use base64::Engine;
use rakazo_core::failure::Failure;
use rakazo_core::js::BASE64;
use rakazo_images::markup::{Mark, Point, Refusal, marked, svg};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Given {
    Stroke { points: Vec<Point> },
    Box { from: Point, to: Point },
    Pin { at: Point },
}

#[derive(Deserialize)]
struct Asked {
    marks: Vec<Given>,
    width: u32,
    height: u32,
    most: usize,
    picture: Option<String>,
}

fn main() -> Result<(), Failure> {
    for line in stdin().lock().lines() {
        let line = line.map_err(|error| Failure::of(&error))?;
        let asked: Asked = serde_json::from_str(&line).map_err(|error| Failure::of(&error))?;
        let marks = asked.marks.into_iter().map(|mark| match mark {
            Given::Stroke { points } => Mark::Stroke(points),
            Given::Box { from, to } => Mark::Region(from, to),
            Given::Pin { at } => Mark::Pin(at),
        });
        let marks: Vec<Mark> = marks.collect();
        let Some(picture) = asked.picture else {
            println!("{}", json!(svg(&marks, asked.width, asked.height)));
            continue;
        };
        let picture = BASE64
            .decode(picture)
            .map_err(|error| Failure::of(&error))?;
        let answer = match marked(&picture, &marks, asked.most) {
            Ok(copy) => json!({ "kind": copy.kind, "bytes": BASE64.encode(copy.bytes) }),
            Err(Refusal::Given(words)) => json!({ "refused": words }),
            Err(Refusal::Failed(failure)) => json!({ "failed": failure.to_string() }),
        };
        println!("{answer}");
    }
    Ok(())
}
