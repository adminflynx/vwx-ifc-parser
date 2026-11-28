//! File header.
//!
//! Confirmed facts (public source: PRONOM fmt/1141, observation based):
//! * The ASCII text `VectorWorks <version>` starts at byte offset 14.
//!
//! The 14 bytes before it are not yet understood; we keep them raw.

use serde::Serialize;

/// Offset of the `VectorWorks` signature text.
pub const SIGNATURE_OFFSET: usize = 14;
pub const SIGNATURE: &[u8] = b"VectorWorks";
/// Older MiniCAD files are recognised but not supported.
pub const MINICAD_SIGNATURE: &[u8] = b"MiniCAD";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Header {
    /// Product name found at the signature offset ("VectorWorks" or "MiniCAD").
    pub product: String,
    /// Full printable text after the product name, e.g. "11" or "2025".
    pub version_text: String,
    /// Leading number of `version_text`, when it has one.
    pub version: Option<u32>,
    /// Raw bytes before the signature, still to be decoded.
    pub prefix: Vec<u8>,
    /// Offset of the first byte after the version text.
    pub end_offset: usize,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HeaderError {
    #[error("file is too short ({0} bytes) to hold a Vectorworks header")]
    TooShort(usize),
    #[error("no Vectorworks signature at offset {SIGNATURE_OFFSET}")]
    NoSignature,
}

impl Header {
    pub fn parse(bytes: &[u8]) -> Result<Self, HeaderError> {
        if bytes.len() < SIGNATURE_OFFSET + MINICAD_SIGNATURE.len() {
            return Err(HeaderError::TooShort(bytes.len()));
        }
        let at = &bytes[SIGNATURE_OFFSET..];
        let product: &[u8] = if at.starts_with(SIGNATURE) {
            SIGNATURE
        } else if at.starts_with(MINICAD_SIGNATURE) {
            MINICAD_SIGNATURE
        } else {
            return Err(HeaderError::NoSignature);
        };

        let rest = &at[product.len()..];
        let text_len = rest
            .iter()
            .take(64)
            .take_while(|b| b.is_ascii_graphic() || **b == b' ')
            .count();
        let version_text = String::from_utf8_lossy(&rest[..text_len]).trim().to_string();
        let version = version_text
            .split(|c: char| !c.is_ascii_digit())
            .find(|s| !s.is_empty())
            .and_then(|s| s.parse().ok());

        Ok(Header {
            product: String::from_utf8_lossy(product).into_owned(),
            version_text,
            version,
            prefix: bytes[..SIGNATURE_OFFSET].to_vec(),
            end_offset: SIGNATURE_OFFSET + product.len() + text_len,
        })
    }

    /// Quick check used to tell `.vwx` files apart from anything else.
    pub fn looks_like_vectorworks(bytes: &[u8]) -> bool {
        Self::parse(bytes).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(text: &[u8]) -> Vec<u8> {
        let mut v = vec![0xAAu8; SIGNATURE_OFFSET];
        v.extend_from_slice(text);
        v.extend_from_slice(&[0, 1, 2, 3]);
        v
    }

    #[test]
    fn reads_pronom_signature() {
        let h = Header::parse(&fake(b"VectorWorks 11")).unwrap();
        assert_eq!(h.product, "VectorWorks");
        assert_eq!(h.version_text, "11");
        assert_eq!(h.version, Some(11));
        assert_eq!(h.prefix, vec![0xAA; 14]);
        assert_eq!(h.end_offset, 14 + 14);
    }

    #[test]
    fn reads_year_versions() {
        assert_eq!(Header::parse(&fake(b"VectorWorks 2025")).unwrap().version, Some(2025));
    }

    #[test]
    fn rejects_other_files() {
        assert_eq!(Header::parse(b"short"), Err(HeaderError::TooShort(5)));
        assert_eq!(Header::parse(&fake(b"NotVectorWorksAtAll")), Err(HeaderError::NoSignature));
    }
}
