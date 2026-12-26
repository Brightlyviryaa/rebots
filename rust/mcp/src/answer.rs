//! What a tool server answers, read piece by piece and no longer than it may be. Mirrors
//! `packages/adapters/src/mcp/mcp-response-limit.ts`.

use std::collections::VecDeque;
use std::io::Write;
use std::time::Duration;

use bytes::Bytes;
use flate2::write::{GzDecoder, ZlibDecoder};
use http::header::{AsHeaderName, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap};
use http::{Response, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use rakazo_core::failure::Failure;
use tokio::time::timeout;

use crate::failure::{cut_off, terminated, too_large};

/// Well above any list of tools or result that makes sense.
pub const MOST_BYTES: usize = 16 * 1024 * 1024;
pub const EVENTS: &str = "text/event-stream";
/// What is unpacked at once, so that a small piece cannot become a huge one.
const PACKED: usize = 1024;

/// How much of an answer has come, against how much may.
enum Limit {
    /// All of it together.
    Whole(usize),
    /// Each event of a stream that stays open for as long as its connection.
    Event {
        size: usize,
        previous: u8,
        line_start: bool,
    },
}

impl Limit {
    fn is_over(&mut self, piece: &[u8]) -> bool {
        match self {
            Self::Whole(size) => {
                *size += piece.len();
                *size > MOST_BYTES
            }
            Self::Event {
                size,
                previous,
                line_start,
            } => piece.iter().any(|byte| {
                // An empty line ends an event.
                if !(*byte == b'\n' && *previous == b'\r') {
                    let ends = matches!(byte, b'\r' | b'\n');
                    if ends && *line_start {
                        *size = 0;
                    }
                    *line_start = ends;
                }
                *previous = *byte;
                *size += 1;
                *size > MOST_BYTES
            }),
        }
    }
}

enum Unpack {
    Not,
    /// With what is still to come of the two bytes that start it.
    Gzip(Box<GzDecoder<Vec<u8>>>, &'static [u8]),
    Zlib(Box<ZlibDecoder<Vec<u8>>>),
}

impl Unpack {
    fn of(headers: &HeaderMap) -> Self {
        let encoding = headers.get(CONTENT_ENCODING);
        let encoding = encoding.and_then(|value| value.to_str().ok());
        match encoding.map(|value| value.trim().to_ascii_lowercase()) {
            Some(it) if it == "gzip" || it == "x-gzip" => {
                Self::Gzip(Box::new(GzDecoder::new(Vec::new())), b"\x1f\x8b")
            }
            Some(it) if it == "deflate" => Self::Zlib(Box::new(ZlibDecoder::new(Vec::new()))),
            _ => Self::Not,
        }
    }

    fn read(&mut self, packed: &[u8]) -> std::io::Result<Bytes> {
        let unpacked = match self {
            Self::Not => return Ok(Bytes::copy_from_slice(packed)),
            Self::Gzip(decoder, start) => {
                let known = start.len().min(packed.len());
                if start.get(..known) != packed.get(..known) {
                    return Err(std::io::Error::other("incorrect header check"));
                }
                *start = start.get(known..).unwrap_or_default();
                decoder.write_all(packed)?;
                decoder.flush()?;
                std::mem::take(decoder.get_mut())
            }
            Self::Zlib(decoder) => {
                decoder.write_all(packed)?;
                decoder.flush()?;
                std::mem::take(decoder.get_mut())
            }
        };
        Ok(unpacked.into())
    }
}

/// The body of an answer. Dropping it ends the connection.
pub struct Reader {
    body: Incoming,
    /// Pieces that arrived but were not unpacked.
    packed: Bytes,
    unpack: Unpack,
    limit: Limit,
    /// How long the next piece may take.
    wait: Duration,
    /// What was looked at already, and how that ended.
    front: VecDeque<Bytes>,
    end: Option<Result<(), Failure>>,
}

impl Reader {
    async fn arrive(&mut self) -> Result<Option<Bytes>, Failure> {
        loop {
            if self.packed.is_empty() {
                let late = |_| {
                    let cause = Failure::new("Body Timeout Error");
                    terminated(cause.with_code("UND_ERR_BODY_TIMEOUT"))
                };
                let frame = timeout(self.wait, self.body.frame()).await.map_err(late)?;
                let Some(frame) = frame else {
                    return Ok(None);
                };
                let frame = frame.map_err(|error| cut_off(&error))?;
                let Ok(data) = frame.into_data() else {
                    continue;
                };
                self.packed = data;
            }
            let piece = match self.unpack {
                Unpack::Not => std::mem::take(&mut self.packed),
                _ => {
                    let packed = self.packed.split_to(self.packed.len().min(PACKED));
                    let unpacked = self.unpack.read(&packed);
                    unpacked.map_err(|error| terminated(Failure::new(error.to_string())))?
                }
            };
            if self.limit.is_over(&piece) {
                return Err(too_large(MOST_BYTES));
            }
            if !piece.is_empty() {
                return Ok(Some(piece));
            }
        }
    }

    pub async fn next(&mut self) -> Result<Option<Bytes>, Failure> {
        if let Some(piece) = self.front.pop_front() {
            return Ok(Some(piece));
        }
        match self.end.clone() {
            Some(end) => end.map(|()| None),
            None => self.arrive().await,
        }
    }

    /// Reads the body if it is at most `most` bytes, and leaves it to be read again.
    pub async fn look(&mut self, most: usize) -> Option<Vec<u8>> {
        let mut seen: Vec<u8> = Vec::new();
        for piece in &self.front {
            seen.extend_from_slice(piece);
        }
        while self.end.is_none() && seen.len() <= most {
            match self.arrive().await {
                Ok(Some(piece)) => {
                    seen.extend_from_slice(&piece);
                    self.front.push_back(piece);
                }
                Ok(None) => self.end = Some(Ok(())),
                Err(failure) => self.end = Some(Err(failure)),
            }
        }
        (seen.len() <= most && matches!(self.end, Some(Ok(())))).then_some(seen)
    }

    pub async fn bytes(mut self) -> Result<Vec<u8>, Failure> {
        let mut all = Vec::new();
        while let Some(piece) = self.next().await? {
            all.extend_from_slice(&piece);
        }
        Ok(all)
    }

    pub async fn text(self) -> Result<String, Failure> {
        Ok(text_of(&self.bytes().await?))
    }
}

/// Text as `Response.text` reads it.
pub fn text_of(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Reader,
}

/// A header as `Headers.get` reads it: all its values in one text, a character a byte.
pub fn header(headers: &HeaderMap, name: impl AsHeaderName) -> Option<String> {
    let values = headers.get_all(name).iter();
    let values: Vec<String> = values
        .map(|value| value.as_bytes().iter().copied().map(char::from).collect())
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

impl Answer {
    pub fn new(answer: Response<Incoming>, wait: Duration) -> Self {
        let (parts, body) = answer.into_parts();
        Self {
            status: parts.status,
            body: Reader {
                body,
                packed: Bytes::new(),
                unpack: Unpack::of(&parts.headers),
                limit: Limit::Whole(0),
                wait,
                front: VecDeque::new(),
                end: None,
            },
            headers: parts.headers,
        }
    }

    pub fn is_ok(&self) -> bool {
        self.status.is_success()
    }

    pub fn header(&self, name: impl AsHeaderName) -> Option<String> {
        header(&self.headers, name)
    }

    /// Limits a stream of events by its events, where one was asked for.
    pub fn limited(mut self, wants_events: bool) -> Result<Self, Failure> {
        let kind = self.header(CONTENT_TYPE).unwrap_or_default();
        let kind = kind.trim_start().to_ascii_lowercase();
        if self.is_ok() && wants_events && kind.starts_with(EVENTS) {
            self.body.limit = Limit::Event {
                size: 0,
                previous: 0,
                line_start: false,
            };
            return Ok(self);
        }
        let length = self.header(CONTENT_LENGTH).and_then(|it| it.parse().ok());
        if length.is_some_and(|length: u64| length > MOST_BYTES as u64) {
            return Err(too_large(MOST_BYTES));
        }
        Ok(self)
    }

    /// The media type alone, or nothing when it cannot be told.
    pub fn media_type(&self) -> Option<String> {
        media_type(&self.header(CONTENT_TYPE)?)
    }
}

/// The media type that a `content-type` starts with. More than one is none.
pub fn media_type(value: &str) -> Option<String> {
    let (essence, rest) = value.split_once(';').unwrap_or((value, ""));
    let mut quoted = false;
    let is_many = rest.chars().any(|letter| {
        quoted ^= letter == '"';
        letter == ',' && !quoted
    });
    let essence = essence.trim().to_ascii_lowercase();
    (!essence.is_empty() && !is_many).then_some(essence)
}
