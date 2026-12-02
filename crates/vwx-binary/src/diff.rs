//! Byte-level comparison of two files.
//!
//! The main reverse-engineering technique: save the same document twice with
//! one small change (add a layer, move a point by 1 mm) and look at which bytes
//! moved. Because inserts shift everything after them, a plain offset-by-offset
//! diff is not enough, so we align the files on their common prefix and suffix
//! and report the changed middle, plus offset-aligned regions for same-size files.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Region {
    pub offset: usize,
    pub len: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Diff {
    pub len_a: usize,
    pub len_b: usize,
    /// Length of the identical prefix.
    pub common_prefix: usize,
    /// Length of the identical suffix (not overlapping the prefix).
    pub common_suffix: usize,
    /// Changed bytes in A between prefix and suffix.
    pub changed_a: Region,
    /// Changed bytes in B between prefix and suffix.
    pub changed_b: Region,
    /// When both files have the same size: every run of differing bytes,
    /// merging runs closer than `merge_gap` bytes.
    pub same_size_regions: Vec<Region>,
}

pub fn diff(a: &[u8], b: &[u8], merge_gap: usize) -> Diff {
    let common_prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let max_suffix = a.len().min(b.len()) - common_prefix;
    let common_suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suffix)
        .take_while(|(x, y)| x == y)
        .count();

    let changed_a = Region {
        offset: common_prefix,
        len: a.len() - common_prefix - common_suffix,
    };
    let changed_b = Region {
        offset: common_prefix,
        len: b.len() - common_prefix - common_suffix,
    };

    let mut same_size_regions: Vec<Region> = Vec::new();
    if a.len() == b.len() {
        for i in (0..a.len()).filter(|&i| a[i] != b[i]) {
            match same_size_regions.last_mut() {
                Some(r) if i <= r.offset + r.len + merge_gap => r.len = i + 1 - r.offset,
                _ => same_size_regions.push(Region { offset: i, len: 1 }),
            }
        }
    }

    Diff {
        len_a: a.len(),
        len_b: b.len(),
        common_prefix,
        common_suffix,
        changed_a,
        changed_b,
        same_size_regions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insertion_is_isolated() {
        let a = b"HEADER--body--TRAILER";
        let b = b"HEADER--body+NEW+--TRAILER";
        let d = diff(a, b, 0);
        assert_eq!(d.common_prefix, 12);
        assert_eq!(d.changed_a, Region { offset: 12, len: 0 });
        assert_eq!(d.changed_b, Region { offset: 12, len: 5 });
        assert!(d.same_size_regions.is_empty());
    }

    #[test]
    fn same_size_regions_merge() {
        let a = b"aaaaaaaaaa";
        let b = b"aXaXaaaaXa";
        let d = diff(a, b, 1);
        assert_eq!(
            d.same_size_regions,
            vec![Region { offset: 1, len: 3 }, Region { offset: 8, len: 1 }]
        );
    }

    #[test]
    fn identical_files() {
        let d = diff(b"same", b"same", 0);
        assert_eq!(d.common_prefix, 4);
        assert_eq!(d.changed_a.len + d.changed_b.len, 0);
    }
}
