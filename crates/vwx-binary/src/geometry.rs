//! 2D geometry of simple objects.
//!
//! After the attribute block (pen/fill, 16 bytes) and 8 more bytes, drawable
//! records store their 2D extent and then the type-specific data. Offsets,
//! with `G` = 0x68 for format revision 0x9d4 (Vectorworks 2019) and later and
//! 0x60 for 2018 (0x9c0), also when a newer version exported to the 2018 format:
//!
//! | Offset | Content |
//! |--------|---------|
//! | G      | 4 x f64. Lines: x1, y1, x2, y2. Other objects: bounding box as x max, y min, x min, y max |
//! | G+0x26 | Polygon (type 5): u16 vertex count (G+0x22 in VW2018) |
//! | G+0x28 | Polygon: count x (f64 x, f64 y) (G+0x24 in VW2018) |
//! | G+0x24 | Rectangle (type 3): corner x, y; direction x, y (G+0x34); side along the direction (G+0x44); side along the perpendicular (y, -x) (G+0x4C). All 4 bytes earlier in VW2018 |
//!
//! Coordinates are millimetres in the document's internal units.

use crate::record::RawRecord;
use vwx_model::Geometry;

pub const LINE: u8 = 2;
pub const RECTANGLE: u8 = 3;
pub const POLYGON: u8 = 5;

fn f64_at(d: &[u8], o: usize) -> Option<f64> {
    let v = f64::from_le_bytes(d.get(o..o + 8)?.try_into().ok()?);
    v.is_finite().then_some(v)
}

/// First file format revision with the VW2019 layout (header u32 at 0x00).
/// Files exported to an older format keep the old layout even when a newer
/// Vectorworks saved them, so the layout follows the revision, not the app.
pub const REVISION_2019: u32 = 0x9d4;

fn is_2019(format_revision: u32) -> bool {
    format_revision >= REVISION_2019
}

/// Offset of the geometry block for a file with this format revision.
pub fn geometry_offset(format_revision: u32) -> usize {
    if is_2019(format_revision) {
        0x68
    } else {
        0x60
    }
}

/// Bounding box of a non-line object: (x min, y min, x max, y max).
pub fn bbox(rec: &RawRecord<'_>, g: usize) -> Option<[f64; 4]> {
    let d = rec.data;
    let (xmax, ymin, xmin, ymax) = (f64_at(d, g)?, f64_at(d, g + 8)?, f64_at(d, g + 16)?, f64_at(d, g + 24)?);
    (xmin <= xmax && ymin <= ymax).then_some([xmin, ymin, xmax, ymax])
}

fn inside(b: &[f64; 4], x: f64, y: f64) -> bool {
    let tol = 1e-6 * (1.0 + b.iter().map(|v| v.abs()).fold(0.0, f64::max));
    x >= b[0] - tol && x <= b[2] + tol && y >= b[1] - tol && y <= b[3] + tol
}

/// Rectangle stored as corner `P` (k), direction `u` (k+0x10), side `a`
/// along `u` (k+0x20) and side `b` along `(u.y, -u.x)` (k+0x28). The
/// direction is not always unit length (VW2026 writes (0, 90) for a
/// vertical side), so it is normalised. Accepted only when the four
/// corners span the bounding box exactly.
fn rectangle_at(d: &[u8], b: &[f64; 4], k: usize) -> Option<Geometry> {
    let (px, py) = (f64_at(d, k)?, f64_at(d, k + 8)?);
    let (vx, vy) = (f64_at(d, k + 0x10)?, f64_at(d, k + 0x18)?);
    let (sa, sb) = (f64_at(d, k + 0x20)?, f64_at(d, k + 0x28)?);
    let n = vx.hypot(vy);
    if n < 1e-12 {
        return None;
    }
    let (ux, uy) = (vx / n, vy / n);
    let (wx, wy) = (uy, -ux);
    let pts = [
        [px, py],
        [px + sa * ux, py + sa * uy],
        [px + sa * ux + sb * wx, py + sa * uy + sb * wy],
        [px + sb * wx, py + sb * wy],
    ];
    let lo = |i: usize| pts.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
    let hi = |i: usize| pts.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
    let tol = 1e-6 * (1.0 + b.iter().map(|v| v.abs()).fold(0.0, f64::max));
    let fits = [(lo(0), b[0]), (lo(1), b[1]), (hi(0), b[2]), (hi(1), b[3])].iter().all(|(x, y)| (x - y).abs() <= tol);
    (fits && sa.abs() > 0.0 && sb.abs() > 0.0)
        .then(|| Geometry::Polyline { points: pts.iter().map(|p| [p[0], p[1], 0.0]).collect(), closed: true })
}

/// Decodes the geometry of lines, rectangles and polygons. Returns `None`
/// for other types or when the data does not pass the consistency checks
/// (points inside the bounding box, sizes matching).
pub fn decode(rec: &RawRecord<'_>, format_revision: u32) -> Option<Geometry> {
    let g = geometry_offset(format_revision);
    let d = rec.data;
    match rec.type_code {
        LINE => {
            let (x1, y1, x2, y2) = (f64_at(d, g)?, f64_at(d, g + 8)?, f64_at(d, g + 16)?, f64_at(d, g + 24)?);
            Some(Geometry::Line { start: [x1, y1, 0.0], end: [x2, y2, 0.0] })
        }
        RECTANGLE => {
            let b = bbox(rec, g)?;
            // Corner, direction of the first side, then the two signed side
            // lengths. VW2019+ stores them 4 bytes later than VW2018.
            rectangle_at(d, &b, if is_2019(format_revision) { g + 0x24 } else { g + 0x20 })
        }
        POLYGON => {
            let b = bbox(rec, g)?;
            let (count_at, verts_at) = if is_2019(format_revision) { (g + 0x26, g + 0x28) } else { (g + 0x22, g + 0x24) };
            let n = u16::from_le_bytes(d.get(count_at..count_at + 2)?.try_into().ok()?) as usize;
            if n < 2 || verts_at + n * 16 > d.len() {
                return None;
            }
            let pts: Option<Vec<[f64; 3]>> = (0..n)
                .map(|i| {
                    let (x, y) = (f64_at(d, verts_at + 16 * i)?, f64_at(d, verts_at + 16 * i + 8)?);
                    inside(&b, x, y).then_some([x, y, 0.0])
                })
                .collect();
            Some(Geometry::Polyline { points: pts?, closed: true })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(type_code: u8, g: usize, doubles: &[(usize, f64)], extra: &[(usize, &[u8])]) -> Vec<u8> {
        let mut d = vec![0u8; 0x140];
        d[0x19] = type_code;
        for &(o, v) in doubles {
            d[g + o..g + o + 8].copy_from_slice(&v.to_le_bytes());
        }
        for &(o, b) in extra {
            d[g + o..g + o + b.len()].copy_from_slice(b);
        }
        d
    }

    fn raw(d: &[u8]) -> RawRecord<'_> {
        RawRecord { offset: 0, len: d.len(), type_code: d[0x19], index: 0, flags: 0, data: d }
    }

    #[test]
    fn decodes_rectangles_from_real_values() {
        // VW2026 sample: corner (50, -455), direction (0, 90), sides 35 and -100.
        let d = rec(RECTANGLE, 0x68, &[(0, 50.0), (8, -455.0), (16, -50.0), (24, -420.0), (0x24, 50.0), (0x2C, -455.0), (0x34, 0.0), (0x3C, 90.0), (0x44, 35.0), (0x4C, -100.0)], &[]);
        let Some(Geometry::Polyline { points, closed }) = decode(&raw(&d), 0x9e0) else { panic!() };
        assert!(closed);
        assert_eq!(points[1], [50.0, -420.0, 0.0]);
        assert_eq!(points[2], [-50.0, -420.0, 0.0]);

        // VW2018 sample: corner (57.15, -457.2), direction (1, 0), sides 914.4 and -44.45.
        let d = rec(RECTANGLE, 0x60, &[(0, 971.55), (8, -457.2), (16, 57.15), (24, -412.75), (0x20, 57.15), (0x28, -457.2), (0x30, 1.0), (0x38, 0.0), (0x40, 914.4), (0x48, -44.45)], &[]);
        let Some(Geometry::Polyline { points, .. }) = decode(&raw(&d), 0x9c0) else { panic!() };
        assert!((points[2][0] - 971.55).abs() < 1e-9 && (points[2][1] + 412.75).abs() < 1e-9);

        // Rotated 45 degrees: a 1 x 1 square from the origin.
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let d = rec(RECTANGLE, 0x68, &[(0, h), (8, 0.0), (16, -h), (24, 2.0 * h), (0x24, 0.0), (0x2C, 0.0), (0x34, h), (0x3C, h), (0x44, 1.0), (0x4C, -1.0)], &[]);
        let Some(Geometry::Polyline { points, .. }) = decode(&raw(&d), 0x9e0) else { panic!() };
        assert!((points[2][1] - 2.0 * h).abs() < 1e-12);

        // Corners that do not match the bounding box are rejected.
        let mut bad = d.clone();
        bad[0x68 + 0x44..0x68 + 0x4C].copy_from_slice(&5.0f64.to_le_bytes());
        assert!(decode(&raw(&bad), 0x9e0).is_none());
    }

    #[test]
    fn decodes_polygon_and_rejects_points_outside_bbox() {
        let pts = [(0.0, 0.0), (286.0, 0.0), (286.0, 38.0), (0.0, 38.0)];
        let mut doubles = vec![(0, 286.0), (8, 0.0), (16, 0.0), (24, 38.0)];
        for (i, (x, y)) in pts.iter().enumerate() {
            doubles.push((0x28 + 16 * i, *x));
            doubles.push((0x30 + 16 * i, *y));
        }
        let d = rec(POLYGON, 0x68, &doubles, &[(0x26, &4u16.to_le_bytes())]);
        let Some(Geometry::Polyline { points, .. }) = decode(&raw(&d), 0x9e0) else { panic!() };
        assert_eq!(points.len(), 4);
        assert_eq!(points[2], [286.0, 38.0, 0.0]);

        let mut bad = d.clone();
        bad[0x68 + 0x28..0x68 + 0x30].copy_from_slice(&999.0f64.to_le_bytes());
        assert!(decode(&raw(&bad), 0x9e0).is_none());
    }
}
