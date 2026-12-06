//! UCP4, the message format UniFi Core speaks with the UOS Server Manager
//! over its supervisor WebSocket. A message is a header part and a body part.
//! Each part is eight bytes of meta (kind: 1 header, 2 body; format: 1 JSON,
//! 2 UTF-8 text, 3 binary; 1 when the data is zlib-compressed; a reserved
//! byte; the data's length as a big-endian u32) followed by its data. The
//! header is a JSON object holding the message's id, type and timestamp.
//! A message may span WebSocket frames, and a frame may end one message and
//! begin the next.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde_json::Value;

use crate::error::{Context, Error, Result};

const KIND_HEADER: u8 = 1;
const KIND_BODY: u8 = 2;
const FORMAT_JSON: u8 = 1;
const FORMAT_TEXT: u8 = 2;
const FORMAT_BINARY: u8 = 3;
const META: usize = 8;

/// A message's body.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Json(Value),
    Text(String),
    Binary(Vec<u8>),
}

/// A whole message: its header object and its body.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub header: Value,
    pub body: Body,
}

fn part(kind: u8, format: u8, data: &[u8], compress: bool) -> Result<Vec<u8>> {
    let data = if compress {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(data)
            .context(|| "compress a UCP4 part".to_string())?;
        encoder
            .finish()
            .context(|| "compress a UCP4 part".to_string())?
    } else {
        data.to_vec()
    };
    let length = u32::try_from(data.len()).context(|| "the length of a UCP4 part".to_string())?;
    let mut out = Vec::with_capacity(META + data.len());
    out.extend_from_slice(&[kind, format, u8::from(compress), 0]);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&data);
    Ok(out)
}

/// The bytes of `message`, its parts compressed when `compress`.
pub fn encode(message: &Message, compress: bool) -> Result<Vec<u8>> {
    let header =
        serde_json::to_vec(&message.header).context(|| "write a UCP4 header".to_string())?;
    let (format, body) = match &message.body {
        Body::Json(value) => (
            FORMAT_JSON,
            serde_json::to_vec(value).context(|| "write a UCP4 body".to_string())?,
        ),
        Body::Text(text) => (FORMAT_TEXT, text.as_bytes().to_vec()),
        Body::Binary(bytes) => (FORMAT_BINARY, bytes.clone()),
    };
    let mut out = part(KIND_HEADER, FORMAT_JSON, &header, compress)?;
    out.extend(part(KIND_BODY, format, &body, compress)?);
    Ok(out)
}

fn read_data(format: u8, compressed: u8, data: &[u8]) -> Result<Body> {
    let data = match compressed {
        0 => data.to_vec(),
        1 => {
            let mut out = Vec::new();
            ZlibDecoder::new(data)
                .read_to_end(&mut out)
                .context(|| "inflate a UCP4 part".to_string())?;
            out
        }
        other => {
            return Err(Error::new(format!("a UCP4 part names compression {other}")));
        }
    };
    match format {
        FORMAT_JSON => Ok(Body::Json(
            serde_json::from_slice(&data).context(|| "read a UCP4 JSON part".to_string())?,
        )),
        FORMAT_TEXT => Ok(Body::Text(
            String::from_utf8(data).context(|| "read a UCP4 text part".to_string())?,
        )),
        FORMAT_BINARY => Ok(Body::Binary(data)),
        other => Err(Error::new(format!("a UCP4 part names format {other}"))),
    }
}

/// Collects bytes as they arrive and gives back each message once whole.
#[derive(Debug, Default)]
pub struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    /// Adds `bytes` and returns every message they complete, in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Message>> {
        self.buffer.extend_from_slice(bytes);
        let mut messages = Vec::new();
        while let Some((message, used)) = Self::next(&self.buffer)? {
            messages.push(message);
            self.buffer.drain(..used);
        }
        Ok(messages)
    }

    /// The first whole message in `buffer` and the bytes it takes, or None
    /// while part of it has yet to arrive.
    fn next(buffer: &[u8]) -> Result<Option<(Message, usize)>> {
        let Some(header_meta) = buffer.get(..META) else {
            return Ok(None);
        };
        if header_meta[0] != KIND_HEADER {
            return Err(Error::new(format!(
                "a UCP4 message starts with part kind {}",
                header_meta[0]
            )));
        }
        let header_len = u32::from_be_bytes([
            header_meta[4],
            header_meta[5],
            header_meta[6],
            header_meta[7],
        ]) as usize;
        let body_at = META + header_len;
        let Some(body_meta) = buffer.get(body_at..body_at + META) else {
            return Ok(None);
        };
        if body_meta[0] != KIND_BODY {
            return Err(Error::new(format!(
                "a UCP4 header is followed by part kind {}",
                body_meta[0]
            )));
        }
        let body_len =
            u32::from_be_bytes([body_meta[4], body_meta[5], body_meta[6], body_meta[7]]) as usize;
        let end = body_at + META + body_len;
        let Some(body_data) = buffer.get(body_at + META..end) else {
            return Ok(None);
        };
        let header = match read_data(header_meta[1], header_meta[2], &buffer[META..body_at])? {
            Body::Json(value) if value.is_object() => value,
            other => {
                return Err(Error::new(format!(
                    "a UCP4 header is not a JSON object: {other:?}"
                )));
            }
        };
        let body = read_data(body_meta[1], body_meta[2], body_data)?;
        Ok(Some((Message { header, body }, end)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Message {
        Message {
            header: json!({"id": "1f0e", "type": "request", "action": "getPorts", "timestamp": 1}),
            body: Body::Json(json!({})),
        }
    }

    #[test]
    fn round_trips_plain_and_compressed_messages() {
        for compress in [false, true] {
            let bytes = encode(&sample(), compress).unwrap();
            let mut decoder = Decoder::default();
            assert_eq!(decoder.feed(&bytes).unwrap(), vec![sample()]);
        }
    }

    #[test]
    fn writes_the_meta_binme_reads() {
        let bytes = encode(
            &Message {
                header: json!({"a": 1}),
                body: Body::Text("hi".into()),
            },
            false,
        )
        .unwrap();
        assert_eq!(&bytes[..8], &[1, 1, 0, 0, 0, 0, 0, 7]);
        assert_eq!(&bytes[8..15], br#"{"a":1}"#);
        assert_eq!(&bytes[15..23], &[2, 2, 0, 0, 0, 0, 0, 2]);
        assert_eq!(&bytes[23..], b"hi");
    }

    #[test]
    fn joins_messages_split_across_frames_and_splits_joined_ones() {
        let one = encode(&sample(), false).unwrap();
        let mut two = one.clone();
        two.extend(encode(&sample(), true).unwrap());
        let mut decoder = Decoder::default();
        let mut got = Vec::new();
        for chunk in two.chunks(5) {
            got.extend(decoder.feed(chunk).unwrap());
        }
        assert_eq!(got, vec![sample(), sample()]);
        assert!(decoder.feed(&one[..3]).unwrap().is_empty());
    }

    #[test]
    fn refuses_parts_out_of_order() {
        let mut bytes = encode(&sample(), false).unwrap();
        bytes[0] = KIND_BODY;
        assert!(Decoder::default().feed(&bytes).is_err());
    }
}
