//! File header (first 0x98 bytes).
//!
//! Layout confirmed on 67 public files saved by Vectorworks 13 (2008) to 31
//! (2026), see `docs/FORMAT.md`. The header is **big-endian**; the body that
//! follows is little-endian (the format revision is repeated there as LE).
//!
//! | Offset | Type        | Meaning |
//! |--------|-------------|---------|
//! | 0x00   | u32 BE      | File format revision (0x858 VW13, 0x8a8 VW21, 0x9c0 VW23/2018, 0x9d4 VW24, 0x9e0 VW26+) |
//! | 0x04   | u32 BE      | Always 0 |
//! | 0x08   | u32 BE      | Always 0x94: offset of the LE copy of the revision |
//! | 0x0C   | u16 BE      | Length N of the identification block (32 in all samples) |
//! | 0x0E   | N bytes     | NUL separated: "VW<created> VW<saved>", licence/serial code |
//! | 0x36   | u16 BE      | Internal file version (0x92 VW13 ... 0xe4 VW31) |
//! | 0x3A   | C string    | "VectorWorks" |
//! | 0x46   | 3 x u8      | Saving application version: major, minor, patch |
//! | 0x50   | u32 BE      | Build number (same as the "BUILD: n" text at 0x62) |
//! | 0x54   | u32 BE      | Total file size in bytes |
//! | 0x58   | u32 BE      | Unknown |
//! | 0x5C   | u32 BE      | Unknown |
//! | 0x62   | C string    | "BUILD: n" (VW13 and later) |
//! | 0x8C   | u32 BE      | Unknown small count |
//! | 0x94   | u32 LE      | Same value as 0x00 |

use serde::Serialize;

pub const SIGNATURE_OFFSET: usize = 0x0E;
/// Size of the header; the little-endian body starts here.
pub const HEADER_LEN: usize = 0x98;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Header {
    pub format_revision: u32,
    /// Raw identification text, e.g. "VW24.0.0 VW29.0.2" (or "VectorWorks 195"
    /// in files exported to an older format).
    pub version_text: String,
    /// Version that first created the document, when present ("24.0.0").
    pub created_with: Option<String>,
    /// Version that saved the document, from the text ("29.0.2").
    pub saved_with: Option<String>,
    /// Licence code of the installation that saved the file.
    pub licence_code: Option<String>,
    pub internal_version: u16,
    /// Saving application version (major, minor, patch). Major 31 = Vectorworks 2026.
    pub app_version: (u8, u8, u8),
    pub build: u32,
    pub declared_size: u32,
    pub unknown_58: u32,
    pub unknown_5c: u32,
    pub unknown_8c: u32,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HeaderError {
    #[error("file is too short ({0} bytes) to hold a Vectorworks header")]
    TooShort(usize),
    #[error("no Vectorworks signature: expected \"VW\" or \"VectorWorks\" at offset 0x0E and \"VectorWorks\" at 0x3A")]
    NoSignature,
    #[error("revision at 0x94 ({le:#x}) does not match revision at 0x00 ({be:#x})")]
    RevisionMismatch { be: u32, le: u32 },
}

fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}

fn cstr(b: &[u8]) -> &[u8] {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    &b[..end]
}

impl Header {
    pub fn parse(bytes: &[u8]) -> Result<Self, HeaderError> {
        if bytes.len() < HEADER_LEN {
            return Err(HeaderError::TooShort(bytes.len()));
        }
        let id_ok = bytes[SIGNATURE_OFFSET..].starts_with(b"VW")
            || bytes[SIGNATURE_OFFSET..].starts_with(b"VectorWorks");
        if !id_ok || !bytes[0x3A..].starts_with(b"VectorWorks\0") {
            return Err(HeaderError::NoSignature);
        }

        let format_revision = be32(bytes, 0);
        let le = u32::from_le_bytes(bytes[0x94..0x98].try_into().unwrap());
        if le != format_revision {
            return Err(HeaderError::RevisionMismatch {
                be: format_revision,
                le,
            });
        }

        let id_len = u16::from_be_bytes([bytes[0x0C], bytes[0x0D]]) as usize;
        let id_end = (SIGNATURE_OFFSET + id_len).min(0x36);
        let mut parts = bytes[SIGNATURE_OFFSET..id_end]
            .split(|&c| c == 0)
            .filter(|p| !p.is_empty());
        let version_text = String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
        let licence_code = parts
            .next()
            .map(|p| String::from_utf8_lossy(p).into_owned());

        let mut versions = version_text
            .split(' ')
            .filter_map(|w| w.strip_prefix("VW").map(str::to_string));
        let (created_with, saved_with) = (versions.next(), versions.next());

        let _build_text = cstr(&bytes[0x62..0x8C]);

        Ok(Header {
            format_revision,
            version_text,
            created_with,
            saved_with,
            licence_code,
            internal_version: u16::from_be_bytes([bytes[0x36], bytes[0x37]]),
            app_version: (bytes[0x46], bytes[0x47], bytes[0x48]),
            build: be32(bytes, 0x50),
            declared_size: be32(bytes, 0x54),
            unknown_58: be32(bytes, 0x58),
            unknown_5c: be32(bytes, 0x5C),
            unknown_8c: be32(bytes, 0x8C),
        })
    }

    pub fn looks_like_vectorworks(bytes: &[u8]) -> bool {
        Self::parse(bytes).is_ok()
    }

    /// Marketing year for the saving version (major 13 = 2008, 31 = 2026).
    pub fn app_year(&self) -> Option<u16> {
        let major = self.app_version.0 as u16;
        (major >= 13).then(|| major + 1995)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Header bytes copied from a VW 2024 (29.0.2) public sample, licence code replaced.
    fn sample() -> Vec<u8> {
        let hex = "000009e0000000000000009400205657\
                   32342e302e30205657 32392e302e3200\
                   58585858 58582d 585858585858 0000 03\
                   00000000000000dc01005665 63746f72\
                   576f726b73001d000220030001020000\
                   000b38fe0000a44b00000e8600004490\
                   00004255494c443a2037333534383600\
                   00000000000000000000000000000000\
                   00000000000000000000000000000030\
                   00010000e0090000";
        let clean: String = hex.chars().filter(|c| !c.is_whitespace()).collect();
        (0..clean.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&clean[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn parses_real_header() {
        let b = sample();
        assert_eq!(b.len(), HEADER_LEN);
        let h = Header::parse(&b).unwrap();
        assert_eq!(h.format_revision, 0x9e0);
        assert_eq!(h.version_text, "VW24.0.0 VW29.0.2");
        assert_eq!(h.created_with.as_deref(), Some("24.0.0"));
        assert_eq!(h.saved_with.as_deref(), Some("29.0.2"));
        assert_eq!(h.licence_code.as_deref(), Some("XXXXXX-XXXXXX"));
        assert_eq!(h.internal_version, 0xdc);
        assert_eq!(h.app_version, (29, 0, 2));
        assert_eq!(h.app_year(), Some(2024));
        assert_eq!(h.build, 735486);
        assert_eq!(h.declared_size, 42059);
    }

    #[test]
    fn rejects_other_files() {
        assert_eq!(Header::parse(b"short"), Err(HeaderError::TooShort(5)));
        let mut b = sample();
        b[0x3A] = b'X';
        assert_eq!(Header::parse(&b), Err(HeaderError::NoSignature));
        let mut b = sample();
        b[0x94] = 0;
        assert!(matches!(
            Header::parse(&b),
            Err(HeaderError::RevisionMismatch { .. })
        ));
    }
}
