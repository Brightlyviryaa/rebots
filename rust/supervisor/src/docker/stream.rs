//! Streamed answers: raw bytes, lines of JSON, and an exec's taken-over connection.

use std::time::Duration;

use bytes::{Bytes, BytesMut};
use hyper::body::Incoming;
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use rakazo_core::body::OwnedTask;
use rakazo_core::failure::Failure;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};

use super::next_piece;

const READ_BYTES: usize = 64 * 1024;
/// Longer than any line Docker sends.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

async fn within<T>(
    limit: Option<Duration>,
    wait: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    match limit {
        None => wait.await,
        Some(limit) => match tokio::time::timeout(limit, wait).await {
            Ok(done) => done,
            Err(_) => Err(Failure::new("socket hang up").with_code("ECONNRESET")),
        },
    }
}

/// A body read piece by piece, together with the connection it arrives on.
pub struct Frames {
    body: Incoming,
    _connection: OwnedTask,
    silence: Option<Duration>,
}

impl Frames {
    pub(super) fn reading(
        body: Incoming,
        connection: OwnedTask,
        silence: Option<Duration>,
    ) -> Self {
        Self {
            body,
            _connection: connection,
            silence,
        }
    }

    pub async fn next(&mut self) -> Result<Option<Bytes>, Failure> {
        within(self.silence, async {
            next_piece(&mut self.body).await.transpose()
        })
        .await
    }
}

/// An answer's lines. One longer than any Docker sends is skipped, so an answer without line
/// breaks costs neither time nor memory.
pub struct Lines {
    frames: Frames,
    waiting: BytesMut,
    /// How much of `waiting` is known to hold no line break.
    searched: usize,
    skipping: bool,
    ended: bool,
}

impl Lines {
    pub(super) fn new(frames: Frames) -> Self {
        Self {
            frames,
            waiting: BytesMut::new(),
            searched: 0,
            skipping: false,
            ended: false,
        }
    }

    fn ready(&mut self) -> Option<Bytes> {
        loop {
            let unsearched = self.waiting.get(self.searched..).unwrap_or_default();
            let Some(at) = unsearched.iter().position(|byte| *byte == b'\n') else {
                self.searched = self.waiting.len();
                if self.waiting.len() > MAX_LINE_BYTES {
                    self.skipping = true;
                    self.waiting.clear();
                    self.searched = 0;
                }
                return None;
            };
            let line = self.waiting.split_to(self.searched + at + 1).freeze();
            self.searched = 0;
            if !std::mem::take(&mut self.skipping) {
                return Some(line);
            }
        }
    }

    /// The next line, or nothing at the end. Waits at most `idle` for each piece Docker sends;
    /// `None` within the result says that it ran out.
    pub async fn next(&mut self, idle: Option<Duration>) -> Result<Option<Option<Bytes>>, Failure> {
        loop {
            if let Some(line) = self.ready() {
                return Ok(Some(Some(line)));
            }
            if self.ended {
                let last = std::mem::take(&mut self.waiting).freeze();
                self.searched = 0;
                let kept = !last.is_empty() && !std::mem::take(&mut self.skipping);
                return Ok(kept.then_some(Some(last)));
            }
            let piece = match idle {
                None => self.frames.next().await?,
                Some(limit) => match tokio::time::timeout(limit, self.frames.next()).await {
                    Ok(piece) => piece?,
                    Err(_) => return Ok(Some(None)),
                },
            };
            match piece {
                Some(piece) => self.waiting.extend_from_slice(&piece),
                None => self.ended = true,
            }
        }
    }
}

type Socket = TokioIo<Upgraded>;

enum Output {
    Socket(ReadHalf<Socket>),
    Body(Frames),
}

/// An exec's stdin and output. Dropping it closes the connection, which ends the exec's stdin.
pub struct Attached {
    output: Output,
    input: Option<WriteHalf<Socket>>,
    silence: Option<Duration>,
}

impl Attached {
    pub(super) fn taken(socket: Socket, silence: Option<Duration>) -> Self {
        let (output, input) = tokio::io::split(socket);
        Self {
            output: Output::Socket(output),
            input: Some(input),
            silence,
        }
    }

    pub(super) fn reading(frames: Frames) -> Self {
        Self {
            output: Output::Body(frames),
            input: None,
            silence: None,
        }
    }

    /// Gives `text` to the exec and then, when `close` says so, ends its input. Never completes, and
    /// keeps the input open while it is held: run it beside `next`, which tells how the exec went.
    pub fn feed(&mut self, bytes: Bytes, close: bool) -> impl Future<Output = ()> + use<> {
        let input = self.input.take();
        async move {
            if let Some(mut input) = input {
                // An exec that ended without reading everything still has its output to tell.
                if input.write_all(&bytes).await.is_ok() {
                    let _ = input.flush().await;
                }
                drop(bytes);
                if close {
                    let _ = input.shutdown().await;
                }
                std::future::pending::<()>().await;
                drop(input);
            }
            std::future::pending().await
        }
    }

    pub async fn next(&mut self) -> Result<Option<Bytes>, Failure> {
        let socket = match &mut self.output {
            Output::Body(frames) => return frames.next().await,
            Output::Socket(socket) => socket,
        };
        within(self.silence, async {
            let mut buffer = BytesMut::with_capacity(READ_BYTES);
            let read = socket.read_buf(&mut buffer).await?;
            Ok((read > 0).then(|| buffer.freeze()))
        })
        .await
    }
}
