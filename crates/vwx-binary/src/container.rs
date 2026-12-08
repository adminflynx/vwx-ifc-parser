//! File container: header, document prefix block and object body.
//!
//! ```text
//! 0x00            header (big-endian, see `header.rs`)
//! 0x94            prefix block, `format_revision` bytes long, little-endian
//!                 (starts with the revision again; holds document settings:
//!                 units, preferences, preview data)
//! 0x94 + rev      body
//! ```
//!
//! The body is either stored as is (files saved by Vectorworks 2016 to 2019 in
//! our samples) or as a sequence of raw Snappy chunks, each preceded by its
//! compressed length as u32 LE and usually inflating to 1 MiB (Vectorworks
//! 2021 and later). Either way the decoded body
//! is a flat sequence of length-prefixed object records (`record.rs`).

use crate::header::{Header, HeaderError};
use serde::Serialize;

pub const PREFIX_OFFSET: usize = 0x94;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BodyEncoding {
    Raw,
    Snappy,
}

#[derive(Debug, Clone, Serialize)]
pub struct Container {
    pub header: Header,
    /// Offset of the body in the file.
    pub body_offset: usize,
    pub encoding: BodyEncoding,
    /// Compressed size including chunk headers, for Snappy bodies.
    pub compressed_len: Option<usize>,
    /// Number of Snappy chunks (1 for raw bodies).
    pub chunk_count: usize,
    #[serde(skip)]
    pub prefix: Vec<u8>,
    #[serde(skip)]
    pub body: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum ContainerError {
    #[error(transparent)]
    Header(#[from] HeaderError),
    #[error("declared file size {declared} does not match actual size {actual}")]
    SizeMismatch { declared: u32, actual: usize },
    #[error("prefix block of {0} bytes runs past the end of the file")]
    PrefixTooLong(u32),
    #[error("snappy body could not be decoded: {0}")]
    Snappy(#[from] snap::Error),
}

impl Container {
    pub fn parse(bytes: &[u8]) -> Result<Self, ContainerError> {
        let header = Header::parse(bytes)?;
        if header.declared_size as usize != bytes.len() {
            return Err(ContainerError::SizeMismatch {
                declared: header.declared_size,
                actual: bytes.len(),
            });
        }
        let body_offset = PREFIX_OFFSET + header.format_revision as usize;
        if body_offset > bytes.len() {
            return Err(ContainerError::PrefixTooLong(header.format_revision));
        }
        let prefix = bytes[PREFIX_OFFSET..body_offset].to_vec();
        let rest = &bytes[body_offset..];

        // Snappy body: chunks of [u32 LE compressed length][raw snappy stream]
        // that exactly fill the rest of the file. Chunks usually inflate to
        // 1 MiB each; one holding a large item can be bigger.
        if let Some(chunks) = snappy_chunks(rest) {
            let mut body = Vec::new();
            let mut dec = snap::raw::Decoder::new();
            for c in &chunks {
                body.extend_from_slice(&dec.decompress_vec(c)?);
            }
            return Ok(Container {
                header,
                body_offset,
                encoding: BodyEncoding::Snappy,
                compressed_len: Some(rest.len()),
                chunk_count: chunks.len(),
                prefix,
                body,
            });
        }
        Ok(Container {
            header,
            body_offset,
            encoding: BodyEncoding::Raw,
            compressed_len: None,
            chunk_count: 1,
            prefix,
            body: rest.to_vec(),
        })
    }
}

/// Splits `rest` into Snappy chunks if it is made exactly of
/// `[u32 LE length][length bytes]` items whose streams declare a plausible size.
/// Sanity limit for one chunk. Most chunks inflate to exactly 1 MiB, but a
/// chunk holding one large item (an embedded image, say) can be bigger.
const MAX_CHUNK: usize = 256 << 20;

fn snappy_chunks(rest: &[u8]) -> Option<Vec<&[u8]>> {
    let mut chunks = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let n = u32::from_le_bytes(rest.get(i..i + 4)?.try_into().ok()?) as usize;
        let chunk = rest.get(i + 4..i + 4 + n)?;
        let size = snap::raw::decompress_len(chunk).ok()?;
        if n == 0 || size == 0 || size > MAX_CHUNK {
            return None;
        }
        chunks.push(chunk);
        i += 4 + n;
    }
    (!chunks.is_empty()).then_some(chunks)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a minimal file: real header layout, `rev`-byte prefix, given body bytes.
    pub(crate) fn build_file(rev: u32, body_bytes: &[u8], snappy: bool) -> Vec<u8> {
        let mut f = vec![0u8; PREFIX_OFFSET];
        f[0..4].copy_from_slice(&rev.to_be_bytes());
        f[8..12].copy_from_slice(&0x94u32.to_be_bytes());
        f[0x0C..0x0E].copy_from_slice(&32u16.to_be_bytes());
        f[0x0E..0x1F].copy_from_slice(b"VW24.0.0 VW29.0.2");
        f[0x3A..0x46].copy_from_slice(b"VectorWorks\0");
        f[0x46] = 29;
        f.extend_from_slice(&rev.to_le_bytes());
        f.resize(PREFIX_OFFSET + rev as usize, 0);
        if snappy {
            for part in body_bytes.chunks(0x10_0000) {
                let z = snap::raw::Encoder::new().compress_vec(part).unwrap();
                f.extend_from_slice(&(z.len() as u32).to_le_bytes());
                f.extend_from_slice(&z);
            }
        } else {
            f.extend_from_slice(body_bytes);
        }
        let n = f.len() as u32;
        f[0x54..0x58].copy_from_slice(&n.to_be_bytes());
        f
    }

    #[test]
    fn decodes_snappy_and_raw_bodies() {
        let body = b"record data record data record data".repeat(10);
        for snappy in [true, false] {
            let file = build_file(0x9e0, &body, snappy);
            let c = Container::parse(&file).unwrap();
            assert_eq!(c.body, body);
            assert_eq!(c.body_offset, 0x94 + 0x9e0);
            assert_eq!(
                c.encoding,
                if snappy {
                    BodyEncoding::Snappy
                } else {
                    BodyEncoding::Raw
                }
            );
        }
    }

    #[test]
    fn decodes_multi_chunk_body() {
        let body: Vec<u8> = (0..0x25_0000u32).map(|i| (i % 251) as u8).collect();
        let c = Container::parse(&build_file(0x9e0, &body, true)).unwrap();
        assert_eq!(c.chunk_count, 3);
        assert_eq!(c.body, body);
    }

    #[test]
    fn rejects_truncated_file() {
        let mut file = build_file(0x9e0, b"abc", false);
        file.pop();
        assert!(matches!(
            Container::parse(&file),
            Err(ContainerError::SizeMismatch { .. })
        ));
    }
}
