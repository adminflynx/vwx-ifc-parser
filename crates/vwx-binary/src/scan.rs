//! Discovery scans: printable strings, embedded compressed streams and
//! entropy per block. None of this assumes anything about the format; it is
//! how we find where the structure lives.

use flate2::bufread::{GzDecoder, ZlibDecoder};
use serde::Serialize;
use std::io::Read;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    Ascii,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FoundString {
    pub offset: usize,
    pub encoding: Encoding,
    pub text: String,
}

fn printable(c: u8) -> bool {
    c.is_ascii_graphic() || c == b' ' || c == b'\t'
}

/// Printable strings of at least `min_len` characters, in ASCII and both
/// UTF-16 byte orders, sorted by offset.
pub fn strings(bytes: &[u8], min_len: usize) -> Vec<FoundString> {
    let mut out = Vec::new();

    // ASCII / Latin-1 printable runs.
    let mut start = None;
    for (i, &b) in bytes.iter().chain(std::iter::once(&0)).enumerate() {
        match (printable(b), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                if i - s >= min_len {
                    out.push(FoundString {
                        offset: s,
                        encoding: Encoding::Ascii,
                        text: String::from_utf8_lossy(&bytes[s..i]).into_owned(),
                    });
                }
                start = None;
            }
            _ => {}
        }
    }

    // UTF-16: printable ASCII char paired with a zero byte.
    for (encoding, le) in [(Encoding::Utf16Le, true), (Encoding::Utf16Be, false)] {
        for parity in 0..2 {
            let mut run_start = None;
            let mut text = String::new();
            let mut i = parity;
            while i + 1 < bytes.len() + 2 {
                let unit = if i + 1 < bytes.len() {
                    let (lo, hi) = if le {
                        (bytes[i], bytes[i + 1])
                    } else {
                        (bytes[i + 1], bytes[i])
                    };
                    if hi == 0 && printable(lo) {
                        Some(lo as char)
                    } else {
                        None
                    }
                } else {
                    None
                };
                match unit {
                    Some(c) => {
                        run_start.get_or_insert(i);
                        text.push(c);
                    }
                    None => {
                        if let Some(s) = run_start.take() {
                            if text.chars().count() >= min_len {
                                out.push(FoundString {
                                    offset: s,
                                    encoding,
                                    text: std::mem::take(&mut text),
                                });
                            }
                        }
                        text.clear();
                    }
                }
                i += 2;
            }
        }
    }

    out.sort_by_key(|s| (s.offset, s.encoding as u8));
    out
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    Zlib,
    Gzip,
    /// A ZIP local file header (`PK\x03\x04`). Only located, not inflated.
    ZipEntry,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CompressedStream {
    pub offset: usize,
    pub kind: StreamKind,
    /// Bytes of input consumed (0 for ZIP entries).
    pub compressed_len: usize,
    #[serde(skip)]
    pub data: Vec<u8>,
    pub decompressed_len: usize,
}

/// Minimum inflated size to report, so random `0x78` bytes do not flood the output.
const MIN_INFLATED: usize = 16;

fn is_zlib_header(a: u8, b: u8) -> bool {
    a & 0x0F == 8
        && (a >> 4) <= 7
        && ((a as u16) << 8 | b as u16).is_multiple_of(31)
        && b & 0x20 == 0
}

/// Every place where a zlib or gzip stream inflates cleanly, plus ZIP headers.
pub fn compressed_streams(bytes: &[u8]) -> Vec<CompressedStream> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 <= bytes.len() {
        let (a, b) = (bytes[i], bytes[i + 1]);
        let found = if is_zlib_header(a, b) {
            inflate(&bytes[i..], false).map(|(data, used)| (StreamKind::Zlib, data, used))
        } else if a == 0x1F && b == 0x8B {
            inflate(&bytes[i..], true).map(|(data, used)| (StreamKind::Gzip, data, used))
        } else if bytes[i..].starts_with(b"PK\x03\x04") {
            Some((StreamKind::ZipEntry, Vec::new(), 0))
        } else {
            None
        };
        match found {
            Some((kind, data, used)) => {
                out.push(CompressedStream {
                    offset: i,
                    kind,
                    compressed_len: used,
                    decompressed_len: data.len(),
                    data,
                });
                i += used.max(1);
            }
            None => i += 1,
        }
    }
    out
}

fn inflate(input: &[u8], gzip: bool) -> Option<(Vec<u8>, usize)> {
    // `bufread` decoders consume exactly the bytes of the stream, so the
    // remaining slice tells us where it ended.
    let mut data = Vec::new();
    // Cap the output to protect against garbage that inflates for ever.
    const CAP: u64 = 512 * 1024 * 1024;
    let remaining = if gzip {
        let mut dec = GzDecoder::new(input);
        (&mut dec).take(CAP).read_to_end(&mut data).ok()?;
        dec.into_inner().len()
    } else {
        let mut dec = ZlibDecoder::new(input);
        (&mut dec).take(CAP).read_to_end(&mut data).ok()?;
        dec.into_inner().len()
    };
    if data.len() < MIN_INFLATED {
        return None;
    }
    Some((data, input.len() - remaining))
}

/// Shannon entropy in bits per byte (0.0 to 8.0).
pub fn entropy(block: &[u8]) -> f64 {
    if block.is_empty() {
        return 0.0;
    }
    let mut counts = [0usize; 256];
    for &b in block {
        counts[b as usize] += 1;
    }
    let n = block.len() as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

/// Entropy of consecutive blocks of `block_size` bytes. Compressed or
/// encrypted regions sit near 8.0; tables of numbers and text sit well below.
pub fn entropy_map(bytes: &[u8], block_size: usize) -> Vec<(usize, f64)> {
    bytes
        .chunks(block_size.max(1))
        .enumerate()
        .map(|(i, c)| (i * block_size, entropy(c)))
        .collect()
}

/// Offsets where `needle` occurs.
pub fn find_all(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return Vec::new();
    }
    haystack
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle)
        .map(|(i, _)| i)
        .collect()
}

/// Offsets where an `f64` close to `value` is stored, little or big endian.
/// Useful to locate coordinates we drew on purpose (e.g. a 1234.5 mm line).
pub fn find_f64(bytes: &[u8], value: f64, epsilon: f64) -> Vec<(usize, bool)> {
    let mut out = Vec::new();
    for i in 0..bytes.len().saturating_sub(7) {
        let raw: [u8; 8] = bytes[i..i + 8].try_into().unwrap();
        for (le, v) in [
            (true, f64::from_le_bytes(raw)),
            (false, f64::from_be_bytes(raw)),
        ] {
            if (v - value).abs() <= epsilon {
                out.push((i, le));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::ZlibEncoder, Compression};
    use std::io::Write;

    #[test]
    fn finds_ascii_and_utf16_strings() {
        let mut data = b"\x00\x01Hello world\x00\x02".to_vec();
        for c in "Muro".encode_utf16() {
            data.extend_from_slice(&c.to_le_bytes());
        }
        data.extend_from_slice(&[0xFF, 0xFF]);
        let found = strings(&data, 4);
        assert!(found
            .iter()
            .any(|s| s.text == "Hello world" && s.offset == 2 && s.encoding == Encoding::Ascii));
        assert!(found
            .iter()
            .any(|s| s.text == "Muro" && s.encoding == Encoding::Utf16Le));
    }

    #[test]
    fn finds_embedded_zlib_stream() {
        let payload = b"layer Planta baja; class Muros-Exteriores; ".repeat(20);
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&payload).unwrap();
        let z = enc.finish().unwrap();

        let mut file = vec![0u8; 100];
        file.extend_from_slice(&z);
        file.extend_from_slice(&[0u8; 50]);

        let streams = compressed_streams(&file);
        let s = streams
            .iter()
            .find(|s| s.kind == StreamKind::Zlib)
            .expect("stream found");
        assert_eq!(s.offset, 100);
        assert_eq!(s.compressed_len, z.len());
        assert_eq!(s.data, payload);
    }

    #[test]
    fn entropy_bounds() {
        assert_eq!(entropy(&[0u8; 64]), 0.0);
        let all: Vec<u8> = (0..=255).collect();
        assert!((entropy(&all) - 8.0).abs() < 1e-9);
    }

    #[test]
    fn locates_doubles() {
        let mut data = vec![0u8; 5];
        data.extend_from_slice(&1234.5f64.to_le_bytes());
        data.extend_from_slice(&1234.5f64.to_be_bytes());
        assert_eq!(find_f64(&data, 1234.5, 1e-9), vec![(5, true), (13, false)]);
        assert_eq!(find_all(b"abcabc", b"bc"), vec![1, 4]);
    }
}
