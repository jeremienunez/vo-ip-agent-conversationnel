//! Finds the messages in a TCP stream, where nothing separates them but the
//! length they announce.

use crate::message::headers::{full_name, CONTENT_LENGTH};

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 64 * 1024;

/// What comes next in the stream.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Frame {
    Message(Vec<u8>),
    /// Double line break sent to check that the connection is alive (RFC 5626
    /// §3.5.1). A single one is expected in return.
    Ping,
}

/// The stream cannot be followed any more: the connection must be closed.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct BrokenStream(pub &'static str);

/// Accumulates the bytes received until they make a message.
#[derive(Debug, Default)]
pub(super) struct Framer {
    buffer: Vec<u8>,
}

impl Framer {
    pub fn push(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
    }

    /// Take the next complete message, if any.
    pub fn next(&mut self) -> Result<Option<Frame>, BrokenStream> {
        if self.buffer.starts_with(b"\r\n\r\n") {
            self.buffer.drain(..4);
            return Ok(Some(Frame::Ping));
        }
        // A single line break is the answer to our own pings, or the start of
        // one of theirs.
        if self.buffer.starts_with(b"\r\n") && !matches!(self.buffer.get(2), None | Some(b'\r')) {
            self.buffer.drain(..2);
        }
        let Some(end) = self
            .buffer
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        else {
            if self.buffer.len() > MAX_HEAD {
                return Err(BrokenStream("the headers are too long"));
            }
            return Ok(None);
        };
        if end > MAX_HEAD {
            return Err(BrokenStream("the headers are too long"));
        }
        let body = content_length(&self.buffer[..end])?;
        if body > MAX_BODY {
            return Err(BrokenStream("the body is too long"));
        }
        let length = end + 4 + body;
        if self.buffer.len() < length {
            return Ok(None);
        }
        let rest = self.buffer.split_off(length);
        let message = std::mem::replace(&mut self.buffer, rest);
        Ok(Some(Frame::Message(message)))
    }
}

/// Without this header, the end of the message cannot be found.
fn content_length(head: &[u8]) -> Result<usize, BrokenStream> {
    let head = String::from_utf8_lossy(head);
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| full_name(name.trim()).eq_ignore_ascii_case(CONTENT_LENGTH))
        .and_then(|(_, value)| value.trim().parse().ok())
        .ok_or(BrokenStream("Content-Length is missing"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &[u8] = b"OPTIONS sip:a SIP/2.0\r\nContent-Length: 3\r\n\r\nabc";
    const SECOND: &[u8] = b"BYE sip:a SIP/2.0\r\nl: 0\r\n\r\n";

    fn all(framer: &mut Framer) -> Vec<Frame> {
        std::iter::from_fn(|| framer.next().unwrap()).collect()
    }

    #[test]
    fn messages_are_found_however_the_stream_is_cut() {
        let stream = [FIRST, b"\r\n\r\n", SECOND, b"\r\n", FIRST].concat();
        let expected = [
            Frame::Message(FIRST.to_vec()),
            Frame::Ping,
            Frame::Message(SECOND.to_vec()),
            Frame::Message(FIRST.to_vec()),
        ];
        for size in [1, 2, 3, 7, stream.len()] {
            let mut framer = Framer::default();
            let mut frames = Vec::new();
            for chunk in stream.chunks(size) {
                framer.push(chunk);
                frames.extend(all(&mut framer));
            }
            assert_eq!(frames, expected, "cut every {size} bytes");
        }
    }

    #[test]
    fn a_stream_that_cannot_be_followed_is_refused() {
        for stream in [
            b"OPTIONS sip:a SIP/2.0\r\n\r\n".to_vec(),
            b"OPTIONS sip:a SIP/2.0\r\nContent-Length: 9999999\r\n\r\n".to_vec(),
            vec![b'x'; MAX_HEAD + 1],
        ] {
            let mut framer = Framer::default();
            framer.push(&stream);
            assert!(framer.next().is_err());
        }
    }
}
