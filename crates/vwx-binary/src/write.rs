//! Writing `.vwx` files: a file is opened as its header, prefix block and
//! the list of object records, changed record by record and saved again.
//!
//! Nothing here interprets geometry: the module knows the container (header,
//! prefix, raw or Snappy body) and the record tree (docs/FORMAT.md 1.3):
//!
//! - every record names the list it belongs to with an opaque u64 at 0x26,
//!   and a record that has children carries another opaque u64 at 0x10;
//! - the tree is stored depth first: the children of a record follow it, and
//!   a list closes with an end marker (type 0, 0x58 bytes) that names the
//!   list at 0x26;
//! - the first record that names a list makes it the list of the record just
//!   before it ([`crate::document::parents`]).
//!
//! The u64 values look like memory addresses saved by Vectorworks. They are
//! only compared with each other, so a copied subtree gets fresh ones
//! (consistently: two equal values stay equal) and keeps its shape.
//!
//! Saving a file that was not changed gives the same bytes: a Snappy chunk
//! whose content did not change keeps its stored bytes.

use crate::container::{BodyEncoding, Container, ContainerError, PREFIX_OFFSET};
use crate::record::{records, RecordError, RECORD_HEADER_LEN};
use std::collections::HashMap;

/// Decoded size of the Snappy chunks Vectorworks writes.
pub const CHUNK: usize = 0x10_0000;
/// Length of an end-of-list record (0x50 up to Vectorworks 2018).
pub const END_MARKER_LEN: usize = 0x58;
pub const OLD_END_MARKER_LEN: usize = 0x50;

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error(transparent)]
    Container(#[from] ContainerError),
    #[error(transparent)]
    Record(#[from] RecordError),
}

/// An opened `.vwx` file whose records can be changed.
#[derive(Debug, Clone)]
pub struct VwxFile {
    /// Header bytes (0..0x94).
    header: Vec<u8>,
    pub prefix: Vec<u8>,
    pub encoding: BodyEncoding,
    pub format_revision: u32,
    /// The object records, in file order. Each starts with its own length.
    pub records: Vec<Vec<u8>>,
    /// Stored Snappy chunks with their decoded bytes, to keep them when they
    /// do not change.
    chunks: Vec<(Vec<u8>, Vec<u8>)>,
    /// Largest list value seen or handed out, for fresh ones.
    next_address: u64,
}

impl VwxFile {
    pub fn open(bytes: &[u8]) -> Result<Self, WriteError> {
        let c = Container::parse(bytes)?;
        let recs: Vec<Vec<u8>> = records(&c.body)?.iter().map(|r| r.data.to_vec()).collect();
        let mut chunks = Vec::new();
        if c.encoding == BodyEncoding::Snappy {
            let mut i = c.body_offset;
            let mut dec = snap::raw::Decoder::new();
            while i < bytes.len() {
                let n = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
                let z = bytes[i + 4..i + 4 + n].to_vec();
                let plain = dec.decompress_vec(&z).map_err(ContainerError::from)?;
                chunks.push((z, plain));
                i += 4 + n;
            }
        }
        let next_address = recs
            .iter()
            .flat_map(|r| [own(r), list(r)])
            .max()
            .unwrap_or(0);
        Ok(VwxFile {
            header: bytes[..PREFIX_OFFSET].to_vec(),
            prefix: c.prefix,
            encoding: c.encoding,
            format_revision: c.header.format_revision,
            records: recs,
            chunks,
            next_address,
        })
    }

    /// The decoded body.
    pub fn body(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(self.records.iter().map(Vec::len).sum());
        for r in &self.records {
            b.extend_from_slice(r);
        }
        b
    }

    /// The file bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let body = self.body();
        let mut out = self.header.clone();
        out.extend_from_slice(&self.prefix);
        match self.encoding {
            BodyEncoding::Raw => out.extend_from_slice(&body),
            BodyEncoding::Snappy => {
                let mut at = 0;
                let mut k = 0;
                let mut enc = snap::raw::Encoder::new();
                while at < body.len() {
                    // The same split as the stored file while it lasts.
                    let size = self
                        .chunks
                        .get(k)
                        .map_or(CHUNK, |(_, p)| p.len())
                        .min(body.len() - at);
                    let part = &body[at..at + size];
                    let z = match self.chunks.get(k) {
                        Some((z, p)) if p.as_slice() == part => z.clone(),
                        _ => enc.compress_vec(part).expect("snappy"),
                    };
                    out.extend_from_slice(&(z.len() as u32).to_le_bytes());
                    out.extend_from_slice(&z);
                    at += size;
                    k += 1;
                }
            }
        }
        let n = out.len() as u32;
        out[0x54..0x58].copy_from_slice(&n.to_be_bytes());
        out
    }

    /// Parent of each record (see [`crate::document::parents`]).
    pub fn parents(&self) -> Vec<Option<usize>> {
        let mut owner: HashMap<u64, Option<usize>> = HashMap::new();
        let mut out = Vec::with_capacity(self.records.len());
        let mut prev = None;
        for (i, r) in self.records.iter().enumerate() {
            out.push(*owner.entry(list(r)).or_insert(prev));
            if !is_end_marker(r) {
                prev = Some(i);
            }
        }
        out
    }

    /// End (exclusive) of the subtree that starts at record `i`: the record,
    /// its children and the end marker of its list.
    pub fn subtree_end(&self, i: usize) -> usize {
        let parents = self.parents();
        subtree_end_in(&parents, &self.records, i)
    }

    /// A fresh list value, larger than every one in the file.
    pub fn fresh_address(&mut self) -> u64 {
        self.next_address = (self.next_address | 0xF) + 0x31;
        self.next_address
    }

    /// Takes out records `range` and returns them.
    pub fn remove(&mut self, range: std::ops::Range<usize>) -> Vec<Vec<u8>> {
        self.records.drain(range).collect()
    }

    /// Inserts `subtree` (a record with its descendants, as taken out by
    /// [`Self::remove`] or copied by [`Self::copy_subtree`]) at the end of
    /// the list of `parent`, which must already have children.
    ///
    /// Returns the index of the inserted root, or `None` when `parent` has
    /// no list to add to.
    pub fn insert_into(&mut self, parent: usize, mut subtree: Vec<Vec<u8>>) -> Option<usize> {
        let parents = self.parents();
        let end = subtree_end_in(&parents, &self.records, parent);
        // The end marker of the parent's list is the last record of its subtree.
        let marker = end - 1;
        if marker <= parent || !closes_list(&self.records[marker]) {
            return None;
        }
        let l = list(&self.records[marker]);
        set_list(&mut subtree[0], l);
        let n = subtree.len();
        self.records.splice(marker..marker, subtree);
        let _ = n;
        Some(marker)
    }

    /// A copy of the subtree at `i` with fresh list values (two records that
    /// named the same value still do) and, with `fresh_uuids`, fresh object
    /// UUIDs. The root keeps its list value until inserted.
    pub fn copy_subtree(&mut self, i: usize, fresh_uuids: bool) -> Vec<Vec<u8>> {
        let end = self.subtree_end(i);
        let mut out: Vec<Vec<u8>> = self.records[i..end].to_vec();
        self.refresh(&mut out, fresh_uuids);
        out
    }

    /// Gives a detached subtree fresh list values (consistently) and, with
    /// `fresh_uuids`, fresh object UUIDs, so it can go into the file next to
    /// the one it was copied from.
    pub fn refresh(&mut self, subtree: &mut [Vec<u8>], fresh_uuids: bool) {
        let Some(root_list) = subtree.first().map(|r| list(r)) else {
            return;
        };
        let mut map: HashMap<u64, u64> = HashMap::new();
        for (k, r) in subtree.iter_mut().enumerate() {
            let o = own(r);
            if o != 0 {
                let v = *map.entry(o).or_insert_with(|| {
                    self.next_address = (self.next_address | 0xF) + 0x31;
                    self.next_address
                });
                set_own(r, v);
            }
            let l = list(r);
            if k > 0 && l != 0 && l != root_list {
                let v = *map.entry(l).or_insert_with(|| {
                    self.next_address = (self.next_address | 0xF) + 0x31;
                    self.next_address
                });
                set_list(r, v);
            }
            if fresh_uuids && uuid(r).is_some() {
                set_uuid(r, new_uuid());
            }
        }
    }

    /// The list value of the children of record `i` (from the end marker
    /// that closes them), if it has any.
    pub fn child_list(&self, i: usize) -> Option<u64> {
        let end = self.subtree_end(i);
        (end > i + 1 && closes_list(&self.records[end - 1])).then(|| list(&self.records[end - 1]))
    }

    /// Inserts `subtree` at the end of list `l` (before the end marker that
    /// closes it). Returns the index of the inserted root.
    pub fn insert_into_list(&mut self, l: u64, mut subtree: Vec<Vec<u8>>) -> Option<usize> {
        let marker = self
            .records
            .iter()
            .rposition(|r| closes_list(r) && list(r) == l)?;
        set_list(&mut subtree[0], l);
        self.records.splice(marker..marker, subtree);
        Some(marker)
    }

    /// Index of the record that carries object UUID `u`.
    pub fn find_uuid(&self, u: [u8; 16]) -> Option<usize> {
        self.records.iter().position(|r| uuid(r) == Some(u))
    }

    /// The name table (type 55 record), if the file has one.
    pub fn names(&self) -> crate::names::NameTable {
        self.records
            .iter()
            .find(|r| r[0x19] == crate::names::NAME_LIST_TYPE)
            .and_then(|r| {
                crate::names::NameTable::parse(&crate::record::RawRecord {
                    offset: 0,
                    len: r.len(),
                    type_code: r[0x19],
                    index: r[0x1A],
                    flags: r[0x1F],
                    data: r,
                })
            })
            .unwrap_or_default()
    }

    /// Index of `name` in the name table (the smallest one if repeated).
    pub fn name_index_of(&self, name: &str) -> Option<u32> {
        self.names()
            .names
            .iter()
            .find(|(_, n)| n.as_str() == name)
            .map(|(k, _)| *k)
    }
}

/// End (exclusive) of the subtree at `i`, given the parents of `records`.
fn subtree_end_in(parents: &[Option<usize>], records: &[Vec<u8>], i: usize) -> usize {
    // Records with no list value (type 128 after a rectangle in old files)
    // sit inline in the subtree that holds them, though the reader hangs
    // them elsewhere: they go with the subtree when a descendant follows.
    let mut j = i + 1;
    let mut end = j;
    while j < records.len() {
        if descends(parents, j, i) {
            j += 1;
            end = j;
        } else if list(&records[j]) == 0 && !closes_list(&records[j]) {
            j += 1;
        } else {
            break;
        }
    }
    end
}

fn descends(parents: &[Option<usize>], mut j: usize, i: usize) -> bool {
    for _ in 0..4096 {
        match parents[j] {
            Some(p) if p == i => return true,
            Some(p) => j = p,
            None => return false,
        }
    }
    false
}

/// An end-of-list record, as the reader counts it when it rebuilds the tree
/// ([`crate::document::parents`]).
pub fn is_end_marker(r: &[u8]) -> bool {
    r.len() == END_MARKER_LEN && r[0x19] == 0
}

/// A record that can close a list: an end marker, or the shorter type-0
/// record that closes lists up to Vectorworks 2018 (which some files also
/// use as an ordinary record with children).
pub fn closes_list(r: &[u8]) -> bool {
    (r.len() == END_MARKER_LEN || r.len() == OLD_END_MARKER_LEN) && r[0x19] == 0
}

/// The u64 at 0x10 (non-zero on a record that has children).
pub fn own(r: &[u8]) -> u64 {
    u64::from_le_bytes(r[0x10..0x18].try_into().unwrap())
}

pub fn set_own(r: &mut [u8], v: u64) {
    r[0x10..0x18].copy_from_slice(&v.to_le_bytes());
}

/// The u64 at 0x26 that names the list the record is in.
pub fn list(r: &[u8]) -> u64 {
    if r.len() < 0x2E {
        return 0;
    }
    u64::from_le_bytes(r[0x26..0x2E].try_into().unwrap())
}

pub fn set_list(r: &mut [u8], v: u64) {
    r[0x26..0x2E].copy_from_slice(&v.to_le_bytes());
}

pub fn type_code(r: &[u8]) -> u8 {
    r[0x19]
}

/// Name-table index at 0x1A.
pub fn name_index(r: &[u8]) -> u32 {
    u32::from_le_bytes(r[0x1A..0x1E].try_into().unwrap())
}

pub fn set_name_index(r: &mut [u8], v: u32) {
    r[0x1A..0x1E].copy_from_slice(&v.to_le_bytes());
}

/// Class index (name table) at 0x20.
pub fn class_index(r: &[u8]) -> u16 {
    u16::from_le_bytes([r[0x20], r[0x21]])
}

pub fn set_class_index(r: &mut [u8], v: u16) {
    r[0x20..0x22].copy_from_slice(&v.to_le_bytes());
}

/// The object UUID at 0x38 when it is one (version 4, RFC 4122 variant).
pub fn uuid(r: &[u8]) -> Option<[u8; 16]> {
    let b: [u8; 16] = r.get(0x38..0x48)?.try_into().ok()?;
    (b.iter().any(|&x| x != 0) && b[6] >> 4 == 4 && b[8] >> 6 == 0b10).then_some(b)
}

pub fn set_uuid(r: &mut [u8], u: [u8; 16]) {
    r[0x38..0x48].copy_from_slice(&u);
}

/// A UUID in its text form, as `document::object_uuid` gives it.
pub fn parse_uuid(s: &str) -> Option<[u8; 16]> {
    let h: String = s.chars().filter(|c| *c != '-').collect();
    if h.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (k, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&h[2 * k..2 * k + 2], 16).ok()?;
    }
    Some(out)
}

/// A random version 4 UUID.
pub fn new_uuid() -> [u8; 16] {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // splitmix64 over time and a counter: unique within a run, spread out.
    let mut x = t ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut next = || {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let mut u = [0u8; 16];
    u[..8].copy_from_slice(&next().to_le_bytes());
    u[8..].copy_from_slice(&next().to_le_bytes());
    u[6] = (u[6] & 0x0F) | 0x40;
    u[8] = (u[8] & 0x3F) | 0x80;
    u
}

/// Sets the length field of a record after its bytes changed.
pub fn fix_len(r: &mut [u8]) {
    let n = r.len() as u32;
    r[..4].copy_from_slice(&n.to_le_bytes());
}

/// Minimum record length (the common header).
pub const MIN_RECORD: usize = RECORD_HEADER_LEN;

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(type_code: u8, own: u64, list: u64, len: usize) -> Vec<u8> {
        let mut r = vec![0u8; len];
        r[..4].copy_from_slice(&(len as u32).to_le_bytes());
        r[0x19] = type_code;
        set_own(&mut r, own);
        set_list(&mut r, list);
        r
    }

    fn file(recs: Vec<Vec<u8>>) -> VwxFile {
        let body: Vec<u8> = recs.concat();
        let bytes = crate::container::tests::build_file(0x9e0, &body, true);
        VwxFile::open(&bytes).unwrap()
    }

    #[test]
    fn unchanged_file_saves_the_same_bytes() {
        let body: Vec<u8> = (0..3000)
            .flat_map(|i| rec(24, 0, 0x100 + i % 3, 0x60))
            .collect();
        for snappy in [true, false] {
            let bytes = crate::container::tests::build_file(0x9e0, &body, snappy);
            assert_eq!(VwxFile::open(&bytes).unwrap().to_bytes(), bytes);
        }
    }

    #[test]
    fn copies_and_inserts_a_subtree() {
        // layer(list A) > group(list B) > [ext, marker B] ... marker A
        let mut f = file(vec![
            rec(31, 0x10, 0x1, 0x60),
            rec(11, 0x20, 0xA, 0x60),
            rec(24, 0, 0xB, 0x80),
            rec(0, 0, 0xB, END_MARKER_LEN),
            rec(0, 0, 0xA, END_MARKER_LEN),
        ]);
        assert_eq!(f.parents(), vec![None, Some(0), Some(1), Some(1), Some(0)]);
        assert_eq!(f.subtree_end(1), 4);
        let copy = f.copy_subtree(1, true);
        assert_eq!(copy.len(), 3);
        assert_ne!(list(&copy[1]), 0xB);
        assert_eq!(list(&copy[1]), list(&copy[2]));
        let at = f.insert_into(0, copy).unwrap();
        assert_eq!(at, 4);
        let p = f.parents();
        assert_eq!(p[4], Some(0));
        assert_eq!(p[5], Some(4));
        assert_eq!(p[6], Some(4));
        assert_eq!(p[7], Some(0));
        let again = VwxFile::open(&f.to_bytes()).unwrap();
        assert_eq!(again.records, f.records);
    }
}

/// Where an object stores its local frame (see [`crate::geometry::transform`]):
/// twelve f64, the images of the x, y and z axes and of the origin.
pub fn transform_offset(type_code: u8, format_revision: u32) -> Option<usize> {
    use crate::geometry as g;
    let at = match type_code {
        g::SYMBOL_INSTANCE => 0x8A,
        g::EXTRUDE | g::SWEEP | g::CSG_SOLID => 0xC0,
        g::PLUGIN => 0xE4,
        g::SOLID => 0x88,
        _ => return None,
    };
    Some(
        at + if format_revision >= g::REVISION_2021 {
            0xC
        } else {
            0
        },
    )
}

/// Writes the local frame of an object, row-major 3x4 as the model keeps it.
/// Returns `false` when the object type has no frame.
pub fn set_transform(r: &mut [u8], format_revision: u32, m: &[[f64; 4]; 3]) -> bool {
    let Some(at) = transform_offset(r[0x19], format_revision) else {
        return false;
    };
    if r.len() < at + 96 {
        return false;
    }
    for c in 0..4 {
        for row in 0..3 {
            let o = at + 8 * (3 * c + row);
            r[o..o + 8].copy_from_slice(&m[row][c].to_le_bytes());
        }
    }
    true
}

/// Writes an f64 at `at`.
pub fn set_f64(r: &mut [u8], at: usize, v: f64) {
    r[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// Reads an f64 at `at`.
pub fn f64_at(r: &[u8], at: usize) -> f64 {
    f64::from_le_bytes(r[at..at + 8].try_into().unwrap())
}

/// Writes a straight wall (type 68) as [`crate::geometry::wall_stored`]
/// reads it: its line from `start` to `end` (plan x, y), its thickness and
/// the absolute z of its top and bottom, the same for the whole wall and for
/// each end.
pub fn set_wall(
    r: &mut [u8],
    format_revision: u32,
    start: [f64; 2],
    end: [f64; 2],
    thickness: f64,
    top: f64,
    bottom: f64,
) -> bool {
    if r[0x19] != crate::geometry::WALL {
        return false;
    }
    let (s, t, h) = if format_revision >= crate::geometry::REVISION_2021 {
        (0x9E, 0xBF, 0xC7)
    } else {
        (0x90, 0xB0, 0xB8)
    };
    if r.len() < h + 48 {
        return false;
    }
    // Stored (y, x).
    set_f64(r, s, start[1]);
    set_f64(r, s + 8, start[0]);
    set_f64(r, s + 16, end[1]);
    set_f64(r, s + 24, end[0]);
    set_f64(r, t, thickness);
    for k in 0..3 {
        set_f64(r, h + 16 * k, top);
        set_f64(r, h + 16 * k + 8, bottom);
    }
    true
}

/// Puts back what [`crate::geometry::wall_record`] read, bit for bit.
pub fn set_wall_record(r: &mut [u8], format_revision: u32, w: &vwx_model::WallRecord) -> bool {
    if r[0x19] != crate::geometry::WALL {
        return false;
    }
    let (s, t, h) = if format_revision >= crate::geometry::REVISION_2021 {
        (0x9E, 0xBF, 0xC7)
    } else {
        (0x90, 0xB0, 0xB8)
    };
    if r.len() < h + 48 {
        return false;
    }
    set_f64(r, s, w.start[0]);
    set_f64(r, s + 8, w.start[1]);
    set_f64(r, s + 16, w.end[0]);
    set_f64(r, s + 24, w.end[1]);
    set_f64(r, t, w.thickness);
    for k in 0..3 {
        set_f64(r, h + 16 * k, w.top);
        set_f64(r, h + 16 * k + 8, w.bottom);
    }
    true
}

/// Depth of an extrusion (24) or thickness and absolute base of a slab (71),
/// where [`crate::geometry::extrusion_depth`] reads them.
pub fn set_extrusion(r: &mut [u8], format_revision: u32, depth: f64, base: Option<f64>) -> bool {
    let sh = if format_revision >= crate::geometry::REVISION_2021 {
        0xC
    } else {
        0
    };
    let (d, b) = match r[0x19] {
        crate::geometry::EXTRUDE => (0xA0 + sh, None),
        crate::geometry::SLAB => (0xC0 + sh, Some(0xC8 + sh)),
        _ => return false,
    };
    if r.len() < d + 8 || b.is_some_and(|b| r.len() < b + 8) {
        return false;
    }
    set_f64(r, d, depth);
    if let (Some(b), Some(v)) = (b, base) {
        set_f64(r, b, v);
    }
    true
}

/// A polygon (type 5) through `points` (plan x, y, document units), made from
/// another polygon record: its header, the new vertices (stored y, x) and its
/// box, then whatever followed the old vertices.
///
/// Any other 2D object (a rectangle, an oval…) works as `template` too: its
/// header up to the box is kept and a closed polygon starts after it, as
/// every polygon of the samples does (the flag bytes `00 00 00 00 00 01`,
/// `00 01` before VW2021, and nothing after the vertices).
pub fn polygon_record(
    template: &[u8],
    format_revision: u32,
    points: &[[f64; 2]],
) -> Option<Vec<u8>> {
    if points.len() < 2 || points.len() > u16::MAX as usize {
        return None;
    }
    let g = crate::geometry::geometry_offset(format_revision);
    let new = format_revision >= crate::geometry::REVISION_2021;
    let (count_at, verts_at) = if new {
        (g + 0x26, g + 0x28)
    } else {
        (g + 0x22, g + 0x24)
    };
    if template.get(0x19) != Some(&crate::geometry::POLYGON) {
        let mut t = template.get(..g + 0x20)?.to_vec();
        t[0x19] = crate::geometry::POLYGON;
        t.extend_from_slice(if new { &[0, 0, 0, 0, 0, 1] } else { &[0, 1] });
        t.extend_from_slice(&0u16.to_le_bytes());
        return polygon_record(&t, format_revision, points);
    }
    let n_old = u16::from_le_bytes(template.get(count_at..count_at + 2)?.try_into().ok()?) as usize;
    let tail_at = verts_at + 16 * n_old;
    let tail = template.get(tail_at..)?;
    let mut r = template[..verts_at].to_vec();
    r[count_at..count_at + 2].copy_from_slice(&(points.len() as u16).to_le_bytes());
    let (mut xmin, mut ymin, mut xmax, mut ymax) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in points {
        // Stored (y, x).
        let (x, y) = (p[1], p[0]);
        r.extend_from_slice(&x.to_le_bytes());
        r.extend_from_slice(&y.to_le_bytes());
        xmin = xmin.min(x);
        xmax = xmax.max(x);
        ymin = ymin.min(y);
        ymax = ymax.max(y);
    }
    r.extend_from_slice(tail);
    set_f64(&mut r, g, xmax);
    set_f64(&mut r, g + 8, ymin);
    set_f64(&mut r, g + 16, xmin);
    set_f64(&mut r, g + 24, ymax);
    fix_len(&mut r);
    Some(r)
}

/// One component to write with [`set_components`]: name, function, class and
/// material (name-table indices, 0 for none) and its outer and inner offsets.
#[derive(Debug, Clone)]
pub struct ComponentOut {
    pub name: String,
    pub function: u16,
    pub class: u32,
    pub material: u32,
    pub outer: f64,
    pub inner: f64,
}

/// A component list (type 69) with `comps` instead of its own, laid out as
/// [`crate::document::wall_components`] finds the list in `r`: each new
/// component starts from one of the old ones (the last one when there are
/// more), with the name, function, class, material and offsets replaced.
pub fn set_components(r: &[u8], comps: &[ComponentOut]) -> Option<Vec<u8>> {
    let (count_at, size, k, tail) = crate::document::component_layout(r)?;
    if comps.is_empty() || comps.len() > 64 {
        return None;
    }
    let first = count_at + 2;
    let n_old = u16::from_le_bytes(r[count_at..first].try_into().ok()?) as usize;
    let mut out = r[..first].to_vec();
    out[count_at..first].copy_from_slice(&(comps.len() as u16).to_le_bytes());
    for (i, c) in comps.iter().enumerate() {
        let j = i.min(n_old - 1);
        let mut b = r[first + j * size..first + (j + 1) * size].to_vec();
        let units: Vec<u16> = c.name.encode_utf16().take(63).collect();
        b[..0x80].fill(0);
        for (u, x) in units.iter().enumerate() {
            b[2 * u..2 * u + 2].copy_from_slice(&x.to_le_bytes());
        }
        b[k - 10..k - 8].copy_from_slice(&c.function.to_le_bytes());
        b[k - 8..k - 4].copy_from_slice(&c.class.to_le_bytes());
        b[k - 4..k].copy_from_slice(&c.material.to_le_bytes());
        b[k..k + 8].copy_from_slice(&c.outer.to_le_bytes());
        b[k + 8..k + 16].copy_from_slice(&c.inner.to_le_bytes());
        out.extend_from_slice(&b);
    }
    out.extend_from_slice(&r[r.len() - tail..]);
    fix_len(&mut out);
    Some(out)
}
