//! Viewports (object type 122): drawings placed on sheet layers.
//!
//! Layout confirmed on the 45 viewports of the public corpus (VW2018 to
//! VW2026, docs/FORMAT.md section 1.8d). Offsets are given from the start of
//! the viewport name, a 64-character UTF-16LE field whose position depends on
//! the version:
//!
//! | Field | Offset |
//! |-------|--------|
//! | Name (UTF-16LE, 64 units) | `N` = 0x136 (VW2026), 0x130 (VW2025), 0x124 (revision < 0x9e0) |
//! | Drawing number (UTF-16LE) | `N` + 0x80 |
//! | View rotation, 3x3 `f64`, row-major | `N` + 0x108 |
//! | Scale denominator `f64` | `N` + 0x1AE (0x19C before revision 0x9e0) |
//! | Layer and class override counts, `u16` each | `N` + 0x220 (0x20A before 0x9e0) |
//!
//! The counts are followed by one 8-byte entry per layer and then per class:
//! `u32` name-table index, `i16` visibility (0 visible, -1 hidden, 2 grayed,
//! as `GetLVis`) and a `u16` flag. The entries end the record exactly, which
//! validates the counts.
//!
//! The box on the sheet is four `f64` at 0x68 (0x60 before 0x9e0) in the
//! order top, left, bottom, right, in paper millimetres.
//!
//! The viewport owns two groups told apart by an aux tag among their
//! children: `onna` (annotations, in paper coordinates) and `porc` (crop:
//! one shape, in design-layer coordinates).

use crate::record::RawRecord;

pub const VIEWPORT: u8 = 122;
const NEW_LAYOUT: u32 = 0x9e0;

/// Fields read from a viewport record, before resolving names.
#[derive(Debug, Clone, PartialEq)]
pub struct RawViewport {
    pub name: Option<String>,
    pub drawing_number: Option<String>,
    pub scale: Option<f64>,
    pub paper_box: Option<[f64; 4]>,
    pub view: [f64; 9],
    /// (name index, visibility) of each layer, then of each class.
    pub layers: Vec<(u32, i16)>,
    pub classes: Vec<(u32, i16)>,
}

fn f64_at(d: &[u8], k: usize) -> Option<f64> {
    d.get(k..k + 8)
        .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
}

fn u16_at(d: &[u8], k: usize) -> Option<u16> {
    d.get(k..k + 2)
        .map(|b| u16::from_le_bytes(b.try_into().unwrap()))
}

fn text_at(d: &[u8], k: usize, units: usize) -> Option<String> {
    let units = crate::utf16le_units(d.get(k..k + 2 * units)?);
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    let s = String::from_utf16(&units[..end]).ok()?;
    (!s.is_empty()).then_some(s)
}

/// 3x3 row-major matrix at `k` if its rows are unit vectors.
fn rotation_at(d: &[u8], k: usize) -> Option<[f64; 9]> {
    let mut m = [0.0; 9];
    for (i, v) in m.iter_mut().enumerate() {
        *v = f64_at(d, k + 8 * i)?;
    }
    m.chunks(3)
        .all(|r| (r.iter().map(|v| v * v).sum::<f64>() - 1.0).abs() < 1e-6)
        .then_some(m)
}

/// Decodes a viewport record.
pub fn parse(r: &RawRecord<'_>, rev: u32) -> Option<RawViewport> {
    if r.type_code != VIEWPORT {
        return None;
    }
    let d = r.data;
    let new = rev >= NEW_LAYOUT;
    let bases: &[usize] = if new { &[0x136, 0x130] } else { &[0x124] };
    // The version that saved the file moves the name; the rotation behind it
    // tells which offset is right.
    let (base, view) = bases
        .iter()
        .find_map(|&b| rotation_at(d, b + 0x108).map(|m| (b, m)))?;
    let scale =
        f64_at(d, base + if new { 0x1AE } else { 0x19C }).filter(|s| s.is_finite() && *s > 0.0);
    let box_at = if new { 0x68 } else { 0x60 };
    let paper_box = (|| {
        let [top, left, bottom, right] = [0, 8, 16, 24].map(|o| f64_at(d, box_at + o));
        let b = [left?, bottom?, right?, top?];
        (b.iter().all(|v| v.is_finite()) && b[0] <= b[2] && b[1] <= b[3]).then_some(b)
    })();
    let counts = base + if new { 0x220 } else { 0x20A };
    let (mut layers, mut classes) = (Vec::new(), Vec::new());
    if let (Some(nl), Some(nc)) = (u16_at(d, counts), u16_at(d, counts + 2)) {
        let (nl, nc) = (nl as usize, nc as usize);
        if counts + 4 + 8 * (nl + nc) == d.len() {
            for i in 0..nl + nc {
                let e = counts + 4 + 8 * i;
                let idx = u32::from_le_bytes(d[e..e + 4].try_into().unwrap());
                let vis = i16::from_le_bytes(d[e + 4..e + 6].try_into().unwrap());
                if i < nl {
                    layers.push((idx, vis))
                } else {
                    classes.push((idx, vis))
                }
            }
        }
    }
    Some(RawViewport {
        name: text_at(d, base, 64),
        drawing_number: text_at(d, base + 0x80, 32),
        scale,
        paper_box,
        view,
        layers,
        classes,
    })
}

/// FourCC of an aux record (type 76), at 0x50 (0x48 before revision 0x9e0).
pub fn aux_tag(r: &RawRecord<'_>, rev: u32) -> Option<[u8; 4]> {
    let at = if rev >= NEW_LAYOUT { 0x50 } else { 0x48 };
    (r.type_code == crate::record::AUX_DATA_TYPE)
        .then(|| r.data.get(at..at + 4)?.try_into().ok())
        .flatten()
}

/// Tag of the annotation group of a viewport.
pub const ANNOTATIONS: [u8; 4] = *b"onna";
/// Tag of the crop group of a viewport.
pub const CROP: [u8; 4] = *b"porc";

#[cfg(test)]
mod tests {
    use super::*;

    fn record(len: usize) -> Vec<u8> {
        let mut d = vec![0u8; len];
        d[..4].copy_from_slice(&(len as u32).to_le_bytes());
        d[0x19] = VIEWPORT;
        d
    }

    fn put(d: &mut [u8], k: usize, v: f64) {
        d[k..k + 8].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn reads_a_vw2026_viewport() {
        let base = 0x136;
        let counts = base + 0x220;
        let mut d = record(counts + 4 + 8 * 3);
        for (i, c) in "Rig Plan".encode_utf16().enumerate() {
            d[base + 2 * i..base + 2 * i + 2].copy_from_slice(&c.to_le_bytes());
        }
        d[base + 0x80] = b'1';
        for k in [0, 4, 8] {
            put(&mut d, base + 0x108 + 8 * k, 1.0);
        }
        put(&mut d, base + 0x1AE, 50.0);
        for (o, v) in [(0, 92.0), (8, -134.0), (16, -86.0), (24, 23.0)] {
            put(&mut d, 0x68 + o, v);
        }
        d[counts] = 1;
        d[counts + 2] = 2;
        d[counts + 4] = 7;
        d[counts + 12] = 3;
        d[counts + 20] = 4;
        d[counts + 24..counts + 26].copy_from_slice(&(-1i16).to_le_bytes());
        let data = d.clone();
        let r = RawRecord {
            offset: 0,
            len: data.len(),
            type_code: VIEWPORT,
            index: 0,
            flags: 0,
            data: &data,
        };
        let v = parse(&r, 0x9e0).unwrap();
        assert_eq!(v.name.as_deref(), Some("Rig Plan"));
        assert_eq!(v.drawing_number.as_deref(), Some("1"));
        assert_eq!(v.scale, Some(50.0));
        assert_eq!(v.paper_box, Some([-134.0, -86.0, 23.0, 92.0]));
        assert_eq!(v.layers, vec![(7, 0)]);
        assert_eq!(v.classes, vec![(3, 0), (4, -1)]);
    }
}
