//! Document name list (object type 55).
//!
//! Vectorworks keeps the names of classes, record formats, symbols, line
//! types, wall styles and other named resources in one table, keyed by the
//! same index that each record stores at 0x1A.
//!
//! Layout, Vectorworks 2021 and later (confirmed on VW29 and VW31 files):
//!
//! ```text
//! 0x58  u32 count
//! 0x5C  count x { u32 index, u32 byte_len, UTF-16LE name[byte_len] }
//! ```
//!
//! Vectorworks 2018 (VW23) writes the indices first and the names after:
//!
//! ```text
//! u32 count, 12 bytes, count x { u32 index, 8 bytes }, 4 bytes,
//! count x { u32 byte_len, UTF-16LE name }
//! ```

use crate::record::RawRecord;
use std::collections::BTreeMap;

pub const NAME_LIST_TYPE: u8 = 55;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameTable {
    pub names: BTreeMap<u32, String>,
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn utf16(d: &[u8]) -> Option<String> {
    if !d.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = crate::utf16le_units(d);
    String::from_utf16(&units).ok()
}

/// Interleaved layout: count, then `{index, len, name}` entries that end
/// exactly at the end of the record.
fn parse_interleaved(d: &[u8], count_at: usize) -> Option<BTreeMap<u32, String>> {
    let count = u32_at(d, count_at)? as usize;
    if count == 0 || count > d.len() / 8 {
        return None;
    }
    let mut k = count_at + 4;
    let mut names = BTreeMap::new();
    for _ in 0..count {
        let index = u32_at(d, k)?;
        let len = u32_at(d, k + 4)? as usize;
        let name = utf16(d.get(k + 8..k + 8 + len)?)?;
        names.insert(index, name);
        k += 8 + len;
    }
    (k == d.len()).then_some(names)
}

/// VW2018 layout: indices block then names block.
fn parse_split(d: &[u8], count_at: usize) -> Option<BTreeMap<u32, String>> {
    let count = u32_at(d, count_at)? as usize;
    if count == 0 || count > d.len() / 16 {
        return None;
    }
    let idx_start = count_at + 4 + 12;
    let mut k = idx_start + count * 12 + 4;
    let mut names = BTreeMap::new();
    for i in 0..count {
        let index = u32_at(d, idx_start + i * 12)?;
        let len = u32_at(d, k)? as usize;
        if len > 4096 {
            return None;
        }
        let name = utf16(d.get(k + 4..k + 4 + len)?)?;
        names.insert(index, name);
        k += 4 + len;
    }
    (k == d.len()).then_some(names)
}

impl NameTable {
    pub fn parse(rec: &RawRecord<'_>) -> Option<Self> {
        if rec.type_code != NAME_LIST_TYPE {
            return None;
        }
        let d = rec.data;
        if let Some(names) = parse_interleaved(d, 0x58) {
            return Some(NameTable { names });
        }
        // Other versions put the count elsewhere; look for a position that
        // makes either layout consume the record exactly.
        (0x20..d.len().min(0x120).saturating_sub(4))
            .find_map(|p| parse_interleaved(d, p).or_else(|| parse_split(d, p)))
            .map(|names| NameTable { names })
    }

    pub fn from_records(records: &[RawRecord<'_>]) -> Self {
        records
            .iter()
            .find_map(NameTable::parse)
            .unwrap_or_default()
    }

    pub fn get(&self, index: u32) -> Option<&str> {
        self.names
            .get(&index)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(index: u32, name: &str) -> Vec<u8> {
        let u: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut v = index.to_le_bytes().to_vec();
        v.extend((u.len() as u32).to_le_bytes());
        v.extend(u);
        v
    }

    fn record(data: &[u8]) -> RawRecord<'_> {
        RawRecord {
            offset: 0,
            len: data.len(),
            type_code: NAME_LIST_TYPE,
            index: 0,
            flags: 0,
            data,
        }
    }

    #[test]
    fn parses_interleaved_layout() {
        let mut d = vec![0u8; 0x58];
        d.extend(3u32.to_le_bytes());
        d.extend(entry(2, "None"));
        d.extend(entry(3, "Dimension"));
        d.extend(entry(19, "Wall-Exterior"));
        let t = NameTable::parse(&record(&d)).unwrap();
        assert_eq!(t.get(19), Some("Wall-Exterior"));
        assert_eq!(t.get(2), Some("None"));
        assert_eq!(t.get(7), None);
    }

    #[test]
    fn parses_split_layout() {
        // Bytes of the VW2018 sample: count 3, indices 3, 2, 4, then names.
        let mut d = vec![0u8; 0x50];
        d.extend(3u32.to_le_bytes());
        d.extend([0u8; 12]);
        for i in [3u32, 2, 4] {
            d.extend(i.to_le_bytes());
            d.extend([0u8; 8]);
        }
        d.extend([0u8; 4]);
        for n in ["Dimension", "None", "Rough"] {
            let u: Vec<u8> = n.encode_utf16().flat_map(u16::to_le_bytes).collect();
            d.extend((u.len() as u32).to_le_bytes());
            d.extend(u);
        }
        let t = NameTable::parse(&record(&d)).unwrap();
        assert_eq!(t.get(3), Some("Dimension"));
        assert_eq!(t.get(4), Some("Rough"));
    }
}
