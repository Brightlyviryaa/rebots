//! Splits an exec's output into stdout and stderr. Without a terminal each piece is an 8-byte
//! header (type, three zero bytes, big-endian length) and its payload. Anything else is raw
//! terminal output, all of it stdout.

use bytes::{Buf, Bytes, BytesMut};
use rakazo_core::failure::Failure;

const HEADER: usize = 8;
/// Docker sends at most 32 KiB in one piece.
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Stdout,
    Stderr,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Chunk {
    pub source: Source,
    pub text: String,
}

/// A frame's source and payload length, when `bytes` start with a header.
fn header(bytes: &[u8]) -> Option<(Source, usize)> {
    let [kind @ 0..=2, 0, 0, 0, a, b, c, d, ..] = *bytes else {
        return None;
    };
    let source = if kind == 2 {
        Source::Stderr
    } else {
        Source::Stdout
    };
    let length = usize::try_from(u32::from_be_bytes([a, b, c, d])).ok()?;
    Some((source, length))
}

/// Large output is common, so text that is valid already is not copied.
fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// Splits a whole output, taking it as raw when any part of it is no frame.
pub fn demux(output: Bytes) -> (String, String) {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut rest = output.clone();
    while !rest.is_empty() {
        let frame = header(&rest).filter(|(_, length)| rest.len() - HEADER >= *length);
        let Some((source, length)) = frame else {
            return (text(output.into()), String::new());
        };
        rest.advance(HEADER);
        let payload = rest.split_to(length);
        match source {
            Source::Stdout => stdout.extend_from_slice(&payload),
            Source::Stderr => stderr.extend_from_slice(&payload),
        }
    }
    drop((rest, output));
    (text(stdout), text(stderr))
}

/// Text from bytes that arrive in pieces cut anywhere, also inside a character.
#[derive(Default)]
struct Decoder(Vec<u8>);

impl Decoder {
    fn write(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let complete = self.0.len() - unfinished(&self.0);
        let held = self.0.split_off(complete);
        let text = String::from_utf8_lossy(&self.0).into_owned();
        self.0 = held;
        text
    }

    fn end(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.0)).into_owned()
    }
}

/// How many bytes at the end are the start of a character that has not fully arrived.
fn unfinished(bytes: &[u8]) -> usize {
    (1..=3)
        .find(|length| {
            let start = bytes.len().checked_sub(*length);
            let tail = start.and_then(|start| bytes.get(start..));
            tail.is_some_and(|tail| {
                std::str::from_utf8(tail)
                    .is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none())
            })
        })
        .unwrap_or(0)
}

enum Mode {
    Pending,
    Raw,
    Framed,
    /// What followed the last frame is no frame: nothing after it can be read.
    Broken,
}

/// Splits an output while it arrives.
pub struct Demuxer {
    mode: Mode,
    waiting: BytesMut,
    stdout: Decoder,
    stderr: Decoder,
}

impl Default for Demuxer {
    fn default() -> Self {
        Self {
            mode: Mode::Pending,
            waiting: BytesMut::new(),
            stdout: Decoder::default(),
            stderr: Decoder::default(),
        }
    }
}

impl Demuxer {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Chunk>, Failure> {
        self.waiting.extend_from_slice(bytes);
        self.take(false)
    }

    pub fn finish(&mut self) -> Result<Vec<Chunk>, Failure> {
        let mut chunks = self.take(true)?;
        for (source, decoder) in [
            (Source::Stdout, &mut self.stdout),
            (Source::Stderr, &mut self.stderr),
        ] {
            let text = decoder.end();
            chunks.push(Chunk { source, text });
        }
        Ok(chunks)
    }

    fn raw(&mut self) -> Vec<Chunk> {
        let text = self.stdout.write(&self.waiting);
        self.waiting.clear();
        vec![Chunk {
            source: Source::Stdout,
            text,
        }]
    }

    fn take(&mut self, last: bool) -> Result<Vec<Chunk>, Failure> {
        if self.waiting.is_empty() {
            return Ok(Vec::new());
        }
        match self.mode {
            Mode::Raw => return Ok(self.raw()),
            Mode::Broken => {
                self.waiting.clear();
                return Ok(Vec::new());
            }
            Mode::Pending | Mode::Framed => {}
        }
        let mut chunks = Vec::new();
        while let Some((source, length)) = header(&self.waiting) {
            if length > MAX_FRAME_BYTES {
                return Err(Failure::new("Docker sent an oversized piece of output"));
            }
            if self.waiting.len() < HEADER + length {
                break;
            }
            self.mode = Mode::Framed;
            self.waiting.advance(HEADER);
            let payload = self.waiting.split_to(length);
            let decoder = match source {
                Source::Stdout => &mut self.stdout,
                Source::Stderr => &mut self.stderr,
            };
            let text = decoder.write(&payload);
            chunks.push(Chunk { source, text });
        }
        let framed = self.waiting.len() < HEADER || header(&self.waiting).is_some();
        if !self.waiting.is_empty() && (last || !framed) {
            if matches!(self.mode, Mode::Pending) {
                self.mode = Mode::Raw;
                return Ok(self.raw());
            }
            self.mode = Mode::Broken;
            self.waiting.clear();
        }
        Ok(chunks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
        let length = u32::try_from(payload.len()).unwrap().to_be_bytes();
        [&[kind, 0, 0, 0], &length[..], payload].concat()
    }

    fn streamed(pieces: &[&[u8]]) -> (String, String) {
        let mut demuxer = Demuxer::default();
        let mut chunks = Vec::new();
        for piece in pieces {
            chunks.extend(demuxer.push(piece).unwrap());
        }
        chunks.extend(demuxer.finish().unwrap());
        let of = |source| {
            let own = chunks.iter().filter(|chunk| chunk.source == source);
            own.map(|chunk| chunk.text.as_str()).collect::<String>()
        };
        (of(Source::Stdout), of(Source::Stderr))
    }

    #[test]
    fn splits_output_cut_anywhere() {
        let smile = "a😀é".as_bytes();
        let output = [
            frame(1, &smile[..3]),
            frame(2, b"why"),
            frame(1, &smile[3..]),
        ]
        .concat();
        let expected = ("a😀é".to_owned(), "why".to_owned());
        assert_eq!(demux(Bytes::from(output.clone())), expected);
        for cut in 0..output.len() {
            let (before, after) = output.split_at(cut);
            assert_eq!(streamed(&[before, after]), expected, "{cut}");
        }
        let bytes: Vec<&[u8]> = output.chunks(1).collect();
        assert_eq!(streamed(&bytes), expected);
    }

    #[test]
    fn takes_terminal_output_as_stdout() {
        for raw in [
            &b"hi"[..],
            b"plain terminal text",
            b"\x01\0\0\0\0\0\0\x09short",
        ] {
            let text = String::from_utf8_lossy(raw).into_owned();
            assert_eq!(streamed(&[raw]), (text.clone(), String::new()));
            assert_eq!(demux(Bytes::copy_from_slice(raw)), (text, String::new()));
        }
        assert_eq!(streamed(&[b"\xf0\x9f"]).0, "\u{fffd}");
    }
}
