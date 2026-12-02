//! Object records of the decoded body.
//!
//! The body is a flat sequence of records that tiles it exactly. Common
//! record header (little-endian), confirmed on Vectorworks 2016 to 2026 files:
//!
//! | Offset | Type | Meaning |
//! |--------|------|---------|
//! | 0x00   | u32  | Record length in bytes, including this field |
//! | 0x04   | u32  | Always 0 |
//! | 0x08   | u32  | 0x05792CA4 in 72 % of records, else 0 (meaning unknown) |
//! | 0x0C   | u32  | Always 0 |
//! | 0x10   | u64  | Saved address, non-zero when the record owns a child list (99.7 %) |
//! | 0x19   | u8   | Object type, same numbering as VectorScript `GetTypeN` (3 rectangle, 31 layer, 47 record format, 48 record, 94 class...) |
//! | 0x1A   | u32  | Name-table index (index within the type for classes, record formats) |
//! | 0x1F   | u8   | Flags (0x40, 0x41, 0x48, 0xC0 seen) |
//! | 0x20   | u16  | Class index (name table) on drawable objects |
//! | 0x26   | u64  | Reference to the container list (saved memory address) |
//! | 0x2F   | u8   | Low nibble 1 on graphic objects, layers and classes, 2 on data records |
//!
//! See docs/FORMAT.md section 1.3 for the remaining bytes up to 0x38.
//!
//! Type 76 records carry a FourCC tag at 0x50 (plug-in / auxiliary user data,
//! e.g. `TDMD`, `NCLS`). Records with type 0 and length 0x58 look like list
//! terminators.

use serde::Serialize;

pub const RECORD_HEADER_LEN: usize = 0x20;
/// Object type of auxiliary data blocks tagged with a FourCC.
pub const AUX_DATA_TYPE: u8 = 76;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct RawRecord<'a> {
    pub offset: usize,
    pub len: usize,
    pub type_code: u8,
    pub index: u8,
    pub flags: u8,
    #[serde(skip)]
    pub data: &'a [u8],
}

impl<'a> RawRecord<'a> {
    /// FourCC of an auxiliary data record (bytes as stored, e.g. "TDMD").
    pub fn fourcc(&self) -> Option<[u8; 4]> {
        (self.type_code == AUX_DATA_TYPE && self.data.len() >= 0x54)
            .then(|| self.data[0x50..0x54].try_into().unwrap())
    }

    /// Printable UTF-16LE strings in the record, at least `min_len` chars long.
    pub fn utf16_strings(&self, min_len: usize) -> Vec<String> {
        let mut out = Vec::new();
        for parity in 0..2 {
            let mut cur = Vec::new();
            for u in crate::utf16le_units(&self.data[parity..]) {
                if u >= 0x20 && u != 0xFFFF && !(0xD800..0xE000).contains(&u) {
                    cur.push(u);
                } else {
                    if cur.len() >= min_len {
                        out.push(String::from_utf16_lossy(&cur));
                    }
                    cur.clear();
                }
            }
            if cur.len() >= min_len {
                out.push(String::from_utf16_lossy(&cur));
            }
        }
        out
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("record at {offset:#x} has invalid length {len:#x} (body is {body_len:#x} bytes)")]
pub struct RecordError {
    pub offset: usize,
    pub len: usize,
    pub body_len: usize,
}

/// Splits a decoded body into records. Fails if they do not tile it exactly.
pub fn records(body: &[u8]) -> Result<Vec<RawRecord<'_>>, RecordError> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let len = body
            .get(i..i + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
            .unwrap_or(0);
        if len < RECORD_HEADER_LEN || i + len > body.len() {
            return Err(RecordError {
                offset: i,
                len,
                body_len: body.len(),
            });
        }
        let data = &body[i..i + len];
        out.push(RawRecord {
            offset: i,
            len,
            type_code: data[0x19],
            index: data[0x1A],
            flags: data[0x1F],
            data,
        });
        i += len;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(len: usize, type_code: u8, index: u8) -> Vec<u8> {
        let mut r = vec![0u8; len];
        r[..4].copy_from_slice(&(len as u32).to_le_bytes());
        r[8..12].copy_from_slice(&0x0579_2CA4u32.to_le_bytes());
        r[0x19] = type_code;
        r[0x1A] = index;
        r[0x1F] = 0x40;
        r
    }

    #[test]
    fn tiles_body() {
        let mut body = rec(0x68, 76, 0);
        body[0x50..0x54].copy_from_slice(b"NCLS");
        body.extend(rec(0xbc, 94, 2));
        let mut layer = rec(0x40, 31, 1);
        layer[0x22..0x2C].copy_from_slice(
            &"Capa1"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        body.extend(layer);

        let r = records(&body).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].fourcc(), Some(*b"NCLS"));
        assert_eq!((r[1].type_code, r[1].index, r[1].offset), (94, 2, 0x68));
        assert!(r[2].utf16_strings(4).contains(&"Capa1".to_string()));
    }

    #[test]
    fn reports_broken_length() {
        let mut body = rec(0x40, 3, 0);
        body.extend_from_slice(&[0xFF; 8]);
        assert_eq!(records(&body).unwrap_err().offset, 0x40);
    }
}
