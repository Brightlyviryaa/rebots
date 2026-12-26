//! Reads a stream of server-sent events, as `eventsource-parser` does.

use rakazo_core::failure::Failure;

use crate::answer::Reader;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub id: Option<String>,
    /// What kind of event it is, where it says so.
    pub name: Option<String>,
    pub data: String,
}

#[derive(Default)]
struct Parser {
    /// What came after the last whole line.
    line: Vec<u8>,
    started: bool,
    /// Whether the last piece ended in the first half of a line's end.
    after_return: bool,
    event: Event,
    has_data: bool,
    /// How long the server wants people to wait before they connect again.
    retry: Option<u64>,
}

impl Parser {
    /// Takes a whole line, and gives the event that an empty one ends.
    fn end_line(&mut self) -> Option<Event> {
        let line = std::mem::take(&mut self.line);
        let mut line = line.as_slice();
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.is_empty() {
            let event = std::mem::take(&mut self.event);
            return std::mem::take(&mut self.has_data).then_some(event);
        }
        let colon = line.iter().position(|byte| *byte == b':');
        let (name, value) = match colon.and_then(|at| line.split_at_checked(at)) {
            Some((name, value)) => {
                let value = value.get(1..).unwrap_or_default();
                (name, value.strip_prefix(b" ").unwrap_or(value))
            }
            None => (line, &[][..]),
        };
        let text = || String::from_utf8_lossy(value).into_owned();
        match name {
            b"data" => {
                if std::mem::replace(&mut self.has_data, true) {
                    self.event.data.push('\n');
                }
                self.event.data.push_str(&String::from_utf8_lossy(value));
            }
            b"event" => self.event.name = Some(text()).filter(|name| !name.is_empty()),
            b"id" if !value.contains(&0) => self.event.id = Some(text()),
            b"retry" if !value.is_empty() && value.iter().all(u8::is_ascii_digit) => {
                self.retry = Some(text().parse().unwrap_or(u64::MAX));
            }
            _ => {}
        }
        None
    }

    /// Reads until an event ends, and says how much of the piece that took.
    fn read(&mut self, piece: &[u8]) -> (usize, Option<Event>) {
        let mut read = 0;
        while let Some(rest) = piece.get(read..).filter(|rest| !rest.is_empty()) {
            if std::mem::take(&mut self.after_return) && rest.first() == Some(&b'\n') {
                read += 1;
                continue;
            }
            let end = rest.iter().position(|byte| matches!(byte, b'\r' | b'\n'));
            let Some((line, end)) = end.and_then(|at| rest.split_at_checked(at)) else {
                self.line.extend_from_slice(rest);
                return (piece.len(), None);
            };
            self.line.extend_from_slice(line);
            self.after_return = end.first() == Some(&b'\r');
            read += line.len() + 1;
            if let Some(event) = self.end_line() {
                return (read, Some(event));
            }
        }
        (read, None)
    }
}

/// The events of an answer, one after another.
pub struct Events {
    body: Reader,
    parser: Parser,
    piece: bytes::Bytes,
}

impl Events {
    pub fn new(body: Reader) -> Self {
        Self {
            body,
            parser: Parser::default(),
            piece: bytes::Bytes::new(),
        }
    }

    /// The next event. One that the stream ends in is none.
    pub async fn next(&mut self) -> Result<Option<Event>, Failure> {
        loop {
            let (read, event) = self.parser.read(&self.piece);
            self.piece = self.piece.split_off(read);
            if event.is_some() {
                return Ok(event);
            }
            match self.body.next().await? {
                Some(piece) => self.piece = piece,
                None => return Ok(None),
            }
        }
    }

    pub fn retry(&self) -> Option<u64> {
        self.parser.retry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str, size: usize) -> Vec<(String, String)> {
        let mut parser = Parser::default();
        let mut events = Vec::new();
        for mut piece in text.as_bytes().chunks(size) {
            while !piece.is_empty() {
                let (read, event) = parser.read(piece);
                piece = &piece[read..];
                let of = |event: Event| (event.name.unwrap_or_default(), event.data);
                events.extend(event.map(of));
            }
        }
        events
    }

    #[test]
    fn events_are_the_same_however_they_arrive() {
        let text = "\u{feff}data: é\r\ndata:2\r\n\r\nevent: a\rdata\r\r: no\nid: 1\n\nevent:b\ndata:  x\n\ndata: lost";
        let of = |name: &str, data: &str| (name.to_owned(), data.to_owned());
        let expected = [of("", "é\n2"), of("a", ""), of("b", " x")];
        for size in 1..=text.len() {
            assert_eq!(events(text, size), expected, "{size}");
        }
    }
}
