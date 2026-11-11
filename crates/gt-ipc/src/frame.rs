//! Length-prefixed framing: 4-byte little-endian length, then UTF-8 JSON.

use std::io::{self, Read, Write};

use serde::{de::DeserializeOwned, Serialize};
use thiserror::Error;

/// Largest payload accepted or produced, in bytes (1 MiB).
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

/// Why a frame could not be read or written.
#[derive(Debug, Error)]
pub enum FrameError {
    /// The peer closed the stream cleanly between frames.
    #[error("connection closed")]
    Closed,
    /// The stream ended part-way through a length prefix or payload.
    #[error("truncated frame: expected {expected} bytes, got {got}")]
    Truncated {
        /// Bytes the frame part should have had.
        expected: usize,
        /// Bytes that arrived before the stream ended.
        got: usize,
    },
    /// The declared or produced payload exceeds [`MAX_FRAME_LEN`].
    #[error("frame of {len} bytes exceeds the {max} byte limit")]
    Oversize {
        /// Payload length in bytes.
        len: usize,
        /// The limit.
        max: usize,
    },
    /// The payload is not valid UTF-8.
    #[error("frame payload is not valid UTF-8")]
    InvalidUtf8,
    /// The payload is not valid JSON, or not the expected shape.
    #[error("invalid JSON: {0}")]
    InvalidJson(#[source] serde_json::Error),
    /// The underlying stream failed.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Fills `buf`, returning how many bytes arrived before end of stream.
fn read_full<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match reader.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// Reads one frame and returns its payload as text.
///
/// The length is checked against the cap before any payload memory is
/// allocated, so a hostile prefix cannot force a large allocation.
pub fn read_frame<R: Read>(reader: &mut R) -> Result<String, FrameError> {
    let mut prefix = [0u8; 4];
    match read_full(reader, &mut prefix)? {
        0 => return Err(FrameError::Closed),
        4 => {}
        got => return Err(FrameError::Truncated { expected: 4, got }),
    }
    let len = u32::from_le_bytes(prefix) as usize;
    if len > MAX_FRAME_LEN {
        return Err(FrameError::Oversize { len, max: MAX_FRAME_LEN });
    }
    let mut payload = vec![0u8; len];
    let got = read_full(reader, &mut payload)?;
    if got != len {
        return Err(FrameError::Truncated { expected: len, got });
    }
    String::from_utf8(payload).map_err(|_| FrameError::InvalidUtf8)
}

/// Writes one frame. Prefix and payload go out in a single `write_all` so a
/// message-mode pipe never sees them as two messages.
pub fn write_frame<W: Write>(writer: &mut W, payload: &str) -> Result<(), FrameError> {
    let len = payload.len();
    if len > MAX_FRAME_LEN {
        return Err(FrameError::Oversize { len, max: MAX_FRAME_LEN });
    }
    let mut buf = Vec::with_capacity(4 + len);
    buf.extend_from_slice(&(len as u32).to_le_bytes());
    buf.extend_from_slice(payload.as_bytes());
    writer.write_all(&buf)?;
    writer.flush()?;
    Ok(())
}

/// Reads one frame and parses it as `T`.
pub fn read_message<R: Read, T: DeserializeOwned>(reader: &mut R) -> Result<T, FrameError> {
    let text = read_frame(reader)?;
    serde_json::from_str(&text).map_err(FrameError::InvalidJson)
}

/// Serialises `message` as JSON and writes it as one frame.
pub fn write_message<W: Write, T: Serialize>(
    writer: &mut W,
    message: &T,
) -> Result<(), FrameError> {
    let text = serde_json::to_string(message).map_err(FrameError::InvalidJson)?;
    write_frame(writer, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn round_trips_two_frames() {
        let mut buf = Vec::new();
        write_frame(&mut buf, "{\"a\":1}").unwrap();
        write_frame(&mut buf, "\"h\u{e9}\"").unwrap();
        assert_eq!(&buf[..4], &[7, 0, 0, 0]);
        let mut cur = Cursor::new(buf);
        assert_eq!(read_frame(&mut cur).unwrap(), "{\"a\":1}");
        assert_eq!(read_frame(&mut cur).unwrap(), "\"h\u{e9}\"");
        assert!(matches!(read_frame(&mut cur), Err(FrameError::Closed)));
    }

    #[test]
    fn truncated_prefix_and_payload() {
        let mut cur = Cursor::new(vec![5u8, 0]);
        assert!(matches!(
            read_frame(&mut cur),
            Err(FrameError::Truncated { expected: 4, got: 2 })
        ));
        let mut cur = Cursor::new(vec![5u8, 0, 0, 0, b'a', b'b']);
        assert!(matches!(
            read_frame(&mut cur),
            Err(FrameError::Truncated { expected: 5, got: 2 })
        ));
    }

    #[test]
    fn oversize_rejected_both_ways() {
        let prefix = ((MAX_FRAME_LEN + 1) as u32).to_le_bytes();
        let mut cur = Cursor::new(prefix.to_vec());
        assert!(matches!(read_frame(&mut cur), Err(FrameError::Oversize { .. })));
        let big = " ".repeat(MAX_FRAME_LEN + 1);
        let mut out = Vec::new();
        assert!(matches!(write_frame(&mut out, &big), Err(FrameError::Oversize { .. })));
        assert!(out.is_empty());
        let exact = " ".repeat(MAX_FRAME_LEN);
        write_frame(&mut out, &exact).unwrap();
        assert_eq!(read_frame(&mut Cursor::new(out)).unwrap().len(), MAX_FRAME_LEN);
    }

    #[test]
    fn invalid_utf8_and_json() {
        let mut cur = Cursor::new(vec![2u8, 0, 0, 0, 0xff, 0xfe]);
        assert!(matches!(read_frame(&mut cur), Err(FrameError::InvalidUtf8)));
        let mut buf = Vec::new();
        write_frame(&mut buf, "{not json").unwrap();
        let r: Result<serde_json::Value, _> = read_message(&mut Cursor::new(buf));
        assert!(matches!(r, Err(FrameError::InvalidJson(_))));
    }

    #[test]
    fn typed_message_round_trip() {
        let mut buf = Vec::new();
        write_message(&mut buf, &vec![1u32, 2, 3]).unwrap();
        let back: Vec<u32> = read_message(&mut Cursor::new(buf)).unwrap();
        assert_eq!(back, vec![1, 2, 3]);
    }
}
