//! 2D geometry of simple objects.
//!
//! After the attribute block (pen/fill, 16 bytes) and 8 more bytes, drawable
//! records store their 2D extent and then the type-specific data. Offsets,
//! with `G` = 0x68 for format revision 0x9e0 (Vectorworks 2021) and later and
//! 0x60 before (VW2018 0x9c0, VW2019 0x9d4), also when a newer version exported to an older format:
//!
//! | Offset | Content |
//! |--------|---------|
//! | G      | 4 x f64. Lines: x1, y1, x2, y2. Other objects: bounding box as x max, y min, x min, y max |
//! | G+0x24 | Oval (type 4): same frame as rectangles, ellipse inscribed in it |
//! | G+0x28 | Arc (type 6): end x, y; start x, y (G+0x38); centre x, y (G+0x48); start angle and sweep in degrees (G+0x58, G+0x60). 4 bytes earlier in VW2018 |
//! | G+0x26 | Polyline (type 21): u16 vertex count, 36-byte vertices from G+0x28 (G+0x22 and G+0x24 in VW2018) |
//! | G+0x26 | Polygon (type 5): u16 vertex count (G+0x22 in VW2018) |
//! | G+0x28 | Polygon: count x (f64 x, f64 y) (G+0x24 in VW2018) |
//! | G+0x24 | Rectangle (type 3): corner x, y; direction x, y (G+0x34); side along the direction (G+0x44); side along the perpendicular (y, -x) (G+0x4C). All 4 bytes earlier in VW2018 |
//!
//! Coordinates are millimetres. **2D points are stored as (y, x)** and
//! bounding boxes as (top, left, bottom, right), the QuickDraw `Point` and
//! `Rect` order inherited from MiniCAD, and arc angles are measured
//! clockwise from north. The table above names the stored slots in that
//! "stored frame" (first value called x). [`decode`] and [`decode_all`]
//! convert to plan coordinates (x east, y north, angles counter-clockwise
//! from east); `decode_stored` keeps the stored frame. 3D matrices
//! ([`transform`]) are stored as plain (x, y, z).
//!
//! Evidence: plug-in objects store a 3D translation whose x and y are the
//! centre of the stored bounding box read as (top, left, bottom, right),
//! and extrusion profiles only fit their bounding box after the swap.

use crate::record::RawRecord;
use vwx_model::{Geometry, PathVertex, TextHorizontal, TextVertical, Transform, VertexKind};

pub const LINE: u8 = 2;
pub const RECTANGLE: u8 = 3;
pub const OVAL: u8 = 4;
pub const POLYGON: u8 = 5;
pub const ARC: u8 = 6;
pub const LOCUS_3D: u8 = 9;
pub const TEXT: u8 = 10;
pub const LOCUS_2D: u8 = 17;
pub const POLYLINE: u8 = 21;
pub const POLYGON_3D: u8 = 25;
pub const MESH: u8 = 40;
pub const MESH_FACE: u8 = 41;
pub const WALL: u8 = 68;
pub const ROUND_WALL: u8 = 89;
pub const SYMBOL_INSTANCE: u8 = 15;
pub const EXTRUDE: u8 = 24;
pub const SWEEP: u8 = 34;
pub const CSG_SOLID: u8 = 84;
pub const SOLID: u8 = 95;
pub const SLAB: u8 = 71;
pub const PLUGIN: u8 = 86;
/// Bytes per polyline vertex.
const PATH_VERTEX_SIZE: usize = 36;

fn f64_at(d: &[u8], o: usize) -> Option<f64> {
    let v = f64::from_le_bytes(d.get(o..o + 8)?.try_into().ok()?);
    v.is_finite().then_some(v)
}

/// First file format revision with the newer record layout (header u32 at
/// 0x00): 0x9e0, written by VW2021 and later. VW2019 (0x9d4) still uses the
/// VW2018 layout: in the one VW2019 sample every line, rectangle, arc,
/// polygon, polyline, text, locus and extrusion decodes with the VW2018
/// offsets and none with the newer ones. Files exported to an older format
/// keep the old layout even when a newer Vectorworks saved them, so the
/// layout follows the revision, not the app.
pub const REVISION_2021: u32 = 0x9e0;

fn is_2021(format_revision: u32) -> bool {
    format_revision >= REVISION_2021
}

/// Offset of the geometry block for a file with this format revision.
pub fn geometry_offset(format_revision: u32) -> usize {
    if is_2021(format_revision) {
        0x68
    } else {
        0x60
    }
}

/// Bounding box of a non-line object: (x min, y min, x max, y max).
pub fn bbox(rec: &RawRecord<'_>, g: usize) -> Option<[f64; 4]> {
    let d = rec.data;
    let (xmax, ymin, xmin, ymax) = (
        f64_at(d, g)?,
        f64_at(d, g + 8)?,
        f64_at(d, g + 16)?,
        f64_at(d, g + 24)?,
    );
    (xmin <= xmax && ymin <= ymax).then_some([xmin, ymin, xmax, ymax])
}

fn inside(b: &[f64; 4], x: f64, y: f64) -> bool {
    let tol = 1e-6 * (1.0 + b.iter().map(|v| v.abs()).fold(0.0, f64::max));
    x >= b[0] - tol && x <= b[2] + tol && y >= b[1] - tol && y <= b[3] + tol
}

fn tolerance(b: &[f64; 4]) -> f64 {
    1e-6 * (1.0 + b.iter().map(|v| v.abs()).fold(0.0, f64::max))
}

/// Box of rectangles and ovals: corner `p` (k), direction `u` (k+0x10),
/// signed side `a` along `u` (k+0x20) and signed side `b` along
/// `w = (u.y, -u.x)` (k+0x28). The direction is not always unit length
/// (VW2026 writes (0, 90) for a vertical side), so it is normalised.
struct Frame {
    p: [f64; 2],
    u: [f64; 2],
    w: [f64; 2],
    a: f64,
    b: f64,
}

impl Frame {
    fn read(d: &[u8], k: usize) -> Option<Self> {
        let (vx, vy) = (f64_at(d, k + 0x10)?, f64_at(d, k + 0x18)?);
        let n = vx.hypot(vy);
        let (a, b) = (f64_at(d, k + 0x20)?, f64_at(d, k + 0x28)?);
        if n < 1e-12 || a == 0.0 || b == 0.0 {
            return None;
        }
        let u = [vx / n, vy / n];
        Some(Frame {
            p: [f64_at(d, k)?, f64_at(d, k + 8)?],
            u,
            w: [u[1], -u[0]],
            a,
            b,
        })
    }

    /// Point at (s, t) in frame units: p + s*a*u + t*b*w.
    fn at(&self, s: f64, t: f64) -> [f64; 2] {
        let (sa, tb) = (s * self.a, t * self.b);
        [
            self.p[0] + sa * self.u[0] + tb * self.w[0],
            self.p[1] + sa * self.u[1] + tb * self.w[1],
        ]
    }

    fn corners(&self) -> [[f64; 2]; 4] {
        [
            self.at(0.0, 0.0),
            self.at(1.0, 0.0),
            self.at(1.0, 1.0),
            self.at(0.0, 1.0),
        ]
    }
}

fn spans(pts: &[[f64; 2]], b: &[f64; 4]) -> bool {
    let lo = |i: usize| pts.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
    let hi = |i: usize| pts.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
    let tol = tolerance(b);
    [(lo(0), b[0]), (lo(1), b[1]), (hi(0), b[2]), (hi(1), b[3])]
        .iter()
        .all(|(x, y)| (x - y).abs() <= tol)
}

fn closed(pts: impl IntoIterator<Item = [f64; 2]>) -> Geometry {
    Geometry::Polyline {
        points: pts.into_iter().map(|p| [p[0], p[1], 0.0]).collect(),
        closed: true,
    }
}

/// Accepted only when the four corners span the bounding box exactly.
/// Without a box (`None`) the check is skipped.
fn rectangle_at(d: &[u8], b: Option<&[f64; 4]>, k: usize) -> Option<Geometry> {
    let f = Frame::read(d, k)?;
    let c = f.corners();
    b.is_none_or(|b| spans(&c, b)).then(|| closed(c))
}

/// Segments used to approximate an ellipse.
const ELLIPSE_SEGMENTS: usize = 64;

/// Ovals use the rectangle frame; the ellipse is inscribed in it. A circle
/// becomes an [`Geometry::Arc`] of 360 degrees, an ellipse a closed polyline.
fn oval_at(d: &[u8], b: Option<&[f64; 4]>, k: usize) -> Option<Geometry> {
    let f = Frame::read(d, k)?;
    let (ra, rb) = (f.a.abs() / 2.0, f.b.abs() / 2.0);
    let c = f.at(0.5, 0.5);
    let hx = (ra * f.u[0]).hypot(rb * f.w[0]);
    let hy = (ra * f.u[1]).hypot(rb * f.w[1]);
    if b.is_some_and(|b| !spans(&[[c[0] - hx, c[1] - hy], [c[0] + hx, c[1] + hy]], b)) {
        return None;
    }
    let tol = b.map_or(1e-6 * (1.0 + ra.max(rb)), tolerance);
    if (ra - rb).abs() <= tol {
        return Some(Geometry::Arc {
            center: [c[0], c[1], 0.0],
            radius: ra,
            start_deg: 0.0,
            sweep_deg: 360.0,
        });
    }
    Some(closed((0..ELLIPSE_SEGMENTS).map(|i| {
        let t = std::f64::consts::TAU * i as f64 / ELLIPSE_SEGMENTS as f64;
        f.at(0.5 + 0.5 * t.cos(), 0.5 + 0.5 * t.sin())
    })))
}

/// Arcs and circles: end point (k), start point (k+0x10), centre (k+0x20),
/// start angle and sweep in degrees (k+0x30, k+0x38), counter-clockwise.
/// Both points must lie on the circle and inside the bounding box.
fn arc_at(d: &[u8], b: Option<&[f64; 4]>, k: usize) -> Option<Geometry> {
    let pt = |o: usize| Some([f64_at(d, k + o)?, f64_at(d, k + o + 8)?]);
    let (end, start, c) = (pt(0)?, pt(0x10)?, pt(0x20)?);
    let (start_deg, sweep_deg) = (f64_at(d, k + 0x30)?, f64_at(d, k + 0x38)?);
    let r = (start[0] - c[0]).hypot(start[1] - c[1]);
    let tol = b.map_or(1e-6 * (1.0 + c[0].abs().max(c[1].abs()) + r), tolerance);
    let on_circle = ((end[0] - c[0]).hypot(end[1] - c[1]) - r).abs() <= tol;
    let a = start_deg.to_radians();
    let start_ok = (c[0] + r * a.cos() - start[0]).abs() <= tol
        && (c[1] + r * a.sin() - start[1]).abs() <= tol;
    let fits = b.is_none_or(|b| inside(b, start[0], start[1]) && inside(b, end[0], end[1]));
    (r > 0.0 && on_circle && start_ok && fits && sweep_deg.abs() <= 360.0 + 1e-9).then_some(
        Geometry::Arc {
            center: [c[0], c[1], 0.0],
            radius: r,
            start_deg,
            sweep_deg,
        },
    )
}

/// Rotation of the 3D view a layer was saved in: 9 f64 (row-major) at 0x15C
/// of the layer record (0x168 from format revision 0x9e0). Identity for
/// layers saved in plan (`None` is returned for those).
pub fn layer_view(rec: &RawRecord<'_>, format_revision: u32) -> Option<[f64; 9]> {
    let at = if is_2021(format_revision) {
        0x168
    } else {
        0x15C
    };
    let m: [f64; 9] = std::array::from_fn(|i| f64_at(rec.data, at + 8 * i).unwrap_or(f64::NAN));
    let row = |i: usize| [m[3 * i], m[3 * i + 1], m[3 * i + 2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let orthonormal = (0..3).all(|i| (dot(row(i), row(i)) - 1.0).abs() < 1e-6)
        && dot(row(0), row(1)).abs() < 1e-6
        && dot(row(0), row(2)).abs() < 1e-6;
    let identity = (0..9).all(|i| (m[i] - if i % 4 == 0 { 1.0 } else { 0.0 }).abs() < 1e-12);
    (orthonormal && !identity).then_some(m)
}

/// Rectangles, ovals, polygons and arcs on a layer saved in a 3D view.
///
/// Their geometry is in the layer plane as usual, but the stored bounding
/// box is the box of the object seen in the layer's view: its points
/// `(x, y, 0)` (the vertices of rectangles and polygons, the corners of the
/// plan box of arcs) taken through the transposed view matrix (`view` from
/// [`layer_view`]), whose first two coordinates span the stored box in plan
/// order. A circle of radius 25.4 in an isometric view has a box of
/// 71.84 × 41.48, the view of its 50.8 square. The outline is read without
/// the box check and accepted when its view box matches.
pub fn decode_in_view(
    rec: &RawRecord<'_>,
    format_revision: u32,
    view: &[f64; 9],
) -> Option<Geometry> {
    let g = geometry_offset(format_revision);
    let b = bbox(rec, g)?;
    let d = rec.data;
    let k = if is_2021(format_revision) {
        g + 0x24
    } else {
        g + 0x20
    };
    let stored = match rec.type_code {
        RECTANGLE => rectangle_at(d, None, k)?,
        OVAL => oval_at(d, None, k)?,
        ARC => arc_at(
            d,
            None,
            if is_2021(format_revision) {
                g + 0x28
            } else {
                g + 0x24
            },
        )?,
        POLYGON => polygon_at(d, format_revision, None)?,
        _ => return None,
    };
    let plan = to_plan(stored);
    let pts: Vec<[f64; 2]> = match &plan {
        Geometry::Polyline { points, .. } => points.iter().map(|p| [p[0], p[1]]).collect(),
        Geometry::Arc {
            center,
            radius,
            start_deg,
            sweep_deg,
        } => {
            // Ends plus every quadrant point the arc passes.
            let (a0, a1) = if *sweep_deg >= 0.0 {
                (*start_deg, start_deg + sweep_deg)
            } else {
                (start_deg + sweep_deg, *start_deg)
            };
            let first = (a0 / 90.0).ceil() as i64;
            let quadrants = (first..).map(|q| q as f64 * 90.0).take_while(|a| *a <= a1);
            [a0, a1]
                .into_iter()
                .chain(quadrants)
                .map(|a| {
                    [
                        center[0] + radius * a.to_radians().cos(),
                        center[1] + radius * a.to_radians().sin(),
                    ]
                })
                .collect()
        }
        _ => return None,
    };
    let lo = |p: &[[f64; 2]], i: usize| p.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
    let hi = |p: &[[f64; 2]], i: usize| p.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max);
    // Outlines are seen point by point; arcs by the corners of their box.
    let corners = match &plan {
        Geometry::Arc { .. } => vec![
            [lo(&pts, 0), lo(&pts, 1)],
            [hi(&pts, 0), lo(&pts, 1)],
            [hi(&pts, 0), hi(&pts, 1)],
            [lo(&pts, 0), hi(&pts, 1)],
        ],
        _ => pts,
    };
    let seen: Vec<[f64; 2]> = corners
        .iter()
        .map(|p| {
            [
                view[0] * p[0] + view[3] * p[1],
                view[1] * p[0] + view[4] * p[1],
            ]
        })
        .collect();
    // Plan box: stored (top, left, bottom, right) read as (x max, y min, x min, y max).
    let plan_box = [b[1], b[0], b[3], b[2]];
    let tol = tolerance(&plan_box);
    let fits = [
        (lo(&seen, 0), plan_box[0]),
        (lo(&seen, 1), plan_box[1]),
        (hi(&seen, 0), plan_box[2]),
        (hi(&seen, 1), plan_box[3]),
    ]
    .iter()
    .all(|(x, y)| (x - y).abs() <= tol);
    fits.then_some(plan)
}

/// Polygon vertices (stored frame), each inside the box when one is given.
fn polygon_at(d: &[u8], format_revision: u32, b: Option<&[f64; 4]>) -> Option<Geometry> {
    let g = geometry_offset(format_revision);
    let (count_at, verts_at) = if is_2021(format_revision) {
        (g + 0x26, g + 0x28)
    } else {
        (g + 0x22, g + 0x24)
    };
    let n = u16::from_le_bytes(d.get(count_at..count_at + 2)?.try_into().ok()?) as usize;
    if n < 2 || verts_at + n * 16 > d.len() {
        return None;
    }
    let pts = (0..n)
        .map(|i| {
            let (x, y) = (
                f64_at(d, verts_at + 16 * i)?,
                f64_at(d, verts_at + 16 * i + 8)?,
            );
            (b.is_none_or(|b| inside(b, x, y)) && x.abs() < 1e9 && y.abs() < 1e9)
                .then_some([x, y, 0.0])
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Geometry::Polyline {
        points: pts,
        closed: true,
    })
}

/// All geometry of a record in plan coordinates: [`decode`] for simple
/// objects; walls give their axis as a line and their body as an extrusion.
pub fn decode_all(rec: &RawRecord<'_>, format_revision: u32) -> Vec<Geometry> {
    if rec.type_code == WALL {
        return wall_stored(rec, format_revision)
            .map(|g| g.map(to_plan).to_vec())
            .unwrap_or_default();
    }
    if rec.type_code == ROUND_WALL {
        return round_wall_stored(rec, format_revision)
            .map(|g| g.map(to_plan).to_vec())
            .unwrap_or_default();
    }
    decode(rec, format_revision).into_iter().collect()
}

/// The numbers a straight wall stores, as stored (see [`wall_stored`]).
pub fn wall_record(rec: &RawRecord<'_>, format_revision: u32) -> Option<vwx_model::WallRecord> {
    if rec.type_code != WALL {
        return None;
    }
    let (s, t, h) = if is_2021(format_revision) {
        (0x9E, 0xBF, 0xC7)
    } else {
        (0x90, 0xB0, 0xB8)
    };
    let d = rec.data;
    Some(vwx_model::WallRecord {
        start: [f64_at(d, s)?, f64_at(d, s + 8)?],
        end: [f64_at(d, s + 16)?, f64_at(d, s + 24)?],
        thickness: f64_at(d, t)?,
        top: f64_at(d, h)?,
        bottom: f64_at(d, h + 8)?,
    })
}

/// Absolute z of a wall's base (see [`wall_stored`]).
pub fn wall_bottom(rec: &RawRecord<'_>, format_revision: u32) -> Option<f64> {
    match rec.type_code {
        WALL => f64_at(rec.data, if is_2021(format_revision) { 0xCF } else { 0xC0 }),
        ROUND_WALL => f64_at(rec.data, if is_2021(format_revision) { 0xF2 } else { 0xE4 }),
        _ => None,
    }
}

/// Closed outline of a 2D record used as a profile (extrusions, slabs), in
/// plan coordinates. Profiles live in their owner's local frame while their
/// stored box often does not, so rectangles, ovals and polygons are read
/// without the box check when [`decode`] rejects them.
pub fn profile(rec: &RawRecord<'_>, format_revision: u32) -> Option<Geometry> {
    if let Some(g) = decode(rec, format_revision) {
        return Some(g);
    }
    let d = rec.data;
    let g = geometry_offset(format_revision);
    let k = if is_2021(format_revision) {
        g + 0x24
    } else {
        g + 0x20
    };
    let stored = match rec.type_code {
        RECTANGLE => rectangle_at(d, None, k),
        OVAL => oval_at(d, None, k),
        POLYGON => polygon_at(d, format_revision, None)
            .filter(|g| matches!(g, Geometry::Polyline { points, .. } if points.len() >= 3)),
        _ => None,
    }?;
    Some(to_plan(stored))
}

/// Geometry of lines, rectangles, ovals, polygons, arcs and polylines in
/// plan coordinates (see the module docs).
pub fn decode(rec: &RawRecord<'_>, format_revision: u32) -> Option<Geometry> {
    match rec.type_code {
        POLYGON_3D => return polygon_3d(rec, format_revision),
        TEXT => return text(rec, format_revision),
        LOCUS_3D => {
            // Plain (x, y, z), ending the record.
            let d = rec.data;
            let at = d.len().checked_sub(24)?;
            return Some(Geometry::Point {
                position: [f64_at(d, at)?, f64_at(d, at + 8)?, f64_at(d, at + 16)?],
            });
        }
        LOCUS_2D => {
            // Stored (y, x) at the geometry offset, ending the record.
            let (d, g) = (rec.data, geometry_offset(format_revision));
            (d.len() == g + 16).then_some(())?;
            return Some(Geometry::Point {
                position: [f64_at(d, g + 8)?, f64_at(d, g)?, 0.0],
            });
        }
        MESH => return mesh_vertices(rec, format_revision),
        _ => {}
    }
    decode_stored(rec, format_revision).map(to_plan)
}

/// Text (type 10), VW2021+ offsets (VW2018: 0xC less): u16 character count
/// at 0xA6, anchor (stored y, x) at 0xA8, direction (stored y, x) at 0xB8,
/// vertical and horizontal alignment bytes at 0xE8 and 0xE9, f64 font size in
/// points at 0x108 (VW2018: u16 at 0xFC). The UTF-16 text ends the record;
/// `\r` separates lines.
fn text(rec: &RawRecord<'_>, format_revision: u32) -> Option<Geometry> {
    let d = rec.data;
    let new = is_2021(format_revision);
    let at = |o: usize| if new { o } else { o - 0xC };
    let n = u16::from_le_bytes(d.get(at(0xA6)..at(0xA6) + 2)?.try_into().ok()?) as usize;
    let start = d.len().checked_sub(2 * n)?;
    if n == 0 || start < at(0xF0) {
        return None;
    }
    let text = String::from_utf16(&crate::utf16le_units(&d[start..])).ok()?;
    if !text
        .chars()
        .all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'))
    {
        return None;
    }
    let (py, px) = (f64_at(d, at(0xA8))?, f64_at(d, at(0xB0))?);
    let (dy, dx) = (f64_at(d, at(0xB8))?, f64_at(d, at(0xC0))?);
    let size = if new {
        f64_at(d, 0x108)
    } else {
        d.get(0xFC..0xFE)
            .map(|b| u16::from_le_bytes([b[0], b[1]]) as f64)
    };
    let vertical = match d[at(0xE8)] {
        1 => Some(TextVertical::Top),
        2 => Some(TextVertical::TopBaseline),
        3 => Some(TextVertical::Center),
        4 => Some(TextVertical::BottomBaseline),
        5 => Some(TextVertical::Bottom),
        _ => None,
    };
    let horizontal = match d[at(0xE9)] {
        1 => Some(TextHorizontal::Left),
        2 => Some(TextHorizontal::Center),
        3 => Some(TextHorizontal::Right),
        _ => None,
    };
    Some(Geometry::Text {
        text: text.replace("\r\n", "\n").replace('\r', "\n"),
        position: [px, py, 0.0],
        angle_deg: if dx == 0.0 && dy == 0.0 {
            0.0
        } else {
            dy.atan2(dx).to_degrees()
        },
        size_pt: size.filter(|s| *s > 0.0 && *s < 10_000.0),
        horizontal,
        vertical,
    })
}

/// Mesh (type 40) vertices: u32 count at 0xD0 (0xC4 in VW2018), then
/// 28-byte vertices (f64 x, y, z and 4 bytes) that end the record. The faces
/// are child records of type 41, see [`mesh_face`].
fn mesh_vertices(rec: &RawRecord<'_>, format_revision: u32) -> Option<Geometry> {
    let d = rec.data;
    let at = if is_2021(format_revision) { 0xD0 } else { 0xC4 };
    let n = u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?) as usize;
    if at + 4 + 28 * n != d.len() {
        return None;
    }
    let vertices = (0..n)
        .map(|i| {
            let k = at + 4 + 28 * i;
            Some([f64_at(d, k)?, f64_at(d, k + 8)?, f64_at(d, k + 16)?])
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Geometry::Mesh {
        vertices,
        faces: Vec::new(),
    })
}

/// Mesh face (type 41): N one-based u32 vertex indices that end the record.
/// N is the u16 just before them (VW2021+) or at 0x82 (VW2018). Returned
/// zero-based.
pub fn mesh_face(rec: &RawRecord<'_>, format_revision: u32) -> Option<Vec<u32>> {
    if rec.type_code != MESH_FACE {
        return None;
    }
    let d = rec.data;
    let fits = |n: usize| {
        let Some(start) = d.len().checked_sub(4 * n) else {
            return false;
        };
        let at = if is_2021(format_revision) {
            start.wrapping_sub(2)
        } else {
            0x82
        };
        d.get(at..at + 2)
            .is_some_and(|b| u16::from_le_bytes([b[0], b[1]]) as usize == n)
    };
    let n = (3..=d.len().saturating_sub(0x80) / 4).find(|&n| fits(n))?;
    let start = d.len() - 4 * n;
    (0..n)
        .map(|i| {
            u32::from_le_bytes(d[start + 4 * i..start + 4 * i + 4].try_into().unwrap())
                .checked_sub(1)
        })
        .collect()
}

/// 3D polygon (type 25): its vertices, plain (x, y, z) triples like all 3D
/// data, are the last 24 x N bytes of the record. N is the u16 just before
/// them (VW2021+) or at 0x82 (VW2018). 40 of 42 VW2022 samples fit their
/// stored plan box exactly; the rest sit in a parent frame.
fn polygon_3d(rec: &RawRecord<'_>, format_revision: u32) -> Option<Geometry> {
    let d = rec.data;
    let count = |n: usize| -> bool {
        let Some(start) = d.len().checked_sub(24 * n) else {
            return false;
        };
        if is_2021(format_revision) {
            start >= 2
                && d.get(start - 2..start)
                    .is_some_and(|b| u16::from_le_bytes([b[0], b[1]]) as usize == n)
        } else {
            d.get(0x82..0x84)
                .is_some_and(|b| u16::from_le_bytes([b[0], b[1]]) as usize == n)
        }
    };
    let max = d.len().saturating_sub(0x90) / 24;
    let n = (3..=max).find(|&n| count(n))?;
    let start = d.len() - 24 * n;
    let points = (0..n)
        .map(|i| {
            Some([
                f64_at(d, start + 24 * i)?,
                f64_at(d, start + 24 * i + 8)?,
                f64_at(d, start + 24 * i + 16)?,
            ])
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Geometry::Polyline {
        points,
        closed: true,
    })
}

fn swap(p: [f64; 3]) -> [f64; 3] {
    [p[1], p[0], p[2]]
}

/// Stored frame (y, x) to plan coordinates. Swapping the axes is a mirror,
/// so it also turns clockwise-from-north angles into counter-clockwise-
/// from-east ones: a -> 90 - a, sweep -> -sweep.
pub fn to_plan(g: Geometry) -> Geometry {
    let ccw = |pts: Vec<[f64; 2]>| {
        let area: f64 = (0..pts.len())
            .map(|i| {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum();
        if area < 0.0 {
            pts.into_iter().rev().collect()
        } else {
            pts
        }
    };
    match g {
        Geometry::Line { start, end } => Geometry::Line {
            start: swap(start),
            end: swap(end),
        },
        Geometry::Polyline { points, closed } => Geometry::Polyline {
            points: points.into_iter().map(swap).collect(),
            closed,
        },
        Geometry::Path {
            vertices,
            closed,
            points,
        } => Geometry::Path {
            vertices: vertices
                .into_iter()
                .map(|v| PathVertex {
                    point: [v.point[1], v.point[0]],
                    ..v
                })
                .collect(),
            closed,
            points: points.into_iter().map(swap).collect(),
        },
        Geometry::Arc {
            center,
            radius,
            start_deg,
            sweep_deg,
        } => {
            let (start_deg, sweep_deg) = if sweep_deg.abs() >= 360.0 - 1e-9 {
                (0.0, 360.0)
            } else {
                ((90.0 - start_deg).rem_euclid(360.0), -sweep_deg)
            };
            Geometry::Arc {
                center: swap(center),
                radius,
                start_deg,
                sweep_deg,
            }
        }
        Geometry::Extrusion {
            profile,
            holes,
            depth,
        } => Geometry::Extrusion {
            profile: ccw(profile.into_iter().map(|p| [p[1], p[0]]).collect()),
            holes: holes
                .into_iter()
                .map(|h| h.into_iter().map(|p| [p[1], p[0]]).collect())
                .collect(),
            depth,
        },
        Geometry::Mesh { vertices, faces } => Geometry::Mesh {
            vertices: vertices.into_iter().map(swap).collect(),
            faces,
        },
        g @ (Geometry::Boolean { .. }
        | Geometry::Point { .. }
        | Geometry::Text { .. }
        | Geometry::Revolution { .. }) => g,
    }
}

/// Orientation of objects that carry a local frame: four (x, y, z) triples,
/// the images of the local x, y and z axes and the origin, relative to the
/// parent. VW2018 offsets: symbol instance (15) 0x8A, extrusion (24),
/// sweep (34) and CSG solid (84) 0xC0, plug-in object (86) 0xE4, solid (95)
/// 0x88; VW2021+ adds 0xC. Rejected unless the 3x3 part is orthonormal.
pub fn transform(rec: &RawRecord<'_>, format_revision: u32) -> Option<Transform> {
    let new = is_2021(format_revision);
    let at = match rec.type_code {
        SYMBOL_INSTANCE => 0x8A,
        EXTRUDE | SWEEP | CSG_SOLID => 0xC0,
        PLUGIN => 0xE4,
        SOLID => 0x88,
        _ => return None,
    } + if new { 0xC } else { 0 };
    let v: Vec<f64> = (0..12)
        .map(|i| f64_at(rec.data, at + 8 * i))
        .collect::<Option<_>>()?;
    let axis = |i: usize| [v[3 * i], v[3 * i + 1], v[3 * i + 2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    for i in 0..3 {
        for j in 0..3 {
            if (dot(axis(i), axis(j)) - if i == j { 1.0 } else { 0.0 }).abs() > 1e-6 {
                return None;
            }
        }
    }
    let m = |r: usize| [v[r], v[3 + r], v[6 + r], v[9 + r]];
    Some(Transform {
        matrix: [m(0), m(1), m(2)],
    })
}

/// Depth and base height of bodies made by extruding their first child
/// object (a closed 2D shape), in the object's local frame:
/// - extrusion (24): depth at 0xAC (0xA0 in VW2018), base 0;
/// - slab / column / roof face (71): thickness at 0xCC (0xC0) and the
///   absolute z of its bottom at 0xD4 (0xC8): first-floor slabs 500 thick
///   sit at 3050 under a layer at 3550.
pub fn extrusion_depth(rec: &RawRecord<'_>, format_revision: u32) -> Option<(f64, f64)> {
    let sh = if is_2021(format_revision) { 0xC } else { 0 };
    let (depth, base) = match rec.type_code {
        EXTRUDE => (f64_at(rec.data, 0xA0 + sh)?, 0.0),
        SLAB => (f64_at(rec.data, 0xC0 + sh)?, f64_at(rec.data, 0xC8 + sh)?),
        _ => return None,
    };
    (depth >= 0.0 && base.abs() < 1e7).then_some((depth, base))
}

/// Sweep (type 34) parameters, counted from the end of the record in every
/// layout: start angle at len-36, segment angle (display only) at len-28,
/// pitch at len-20 and sweep angle at len-12, all f64, then 4 bytes.
/// Returns (start, angle, pitch).
pub fn sweep_params(rec: &RawRecord<'_>) -> Option<(f64, f64, f64)> {
    if rec.type_code != SWEEP {
        return None;
    }
    let d = rec.data;
    let end = d.len();
    let at = |back: usize| end.checked_sub(back).and_then(|o| f64_at(d, o));
    let (start, segment, pitch, angle) = (at(36)?, at(28)?, at(20)?, at(12)?);
    (segment > 0.0 && segment <= 360.0 && angle.abs() <= 360.0 * 64.0 && angle != 0.0)
        .then_some((start, angle, pitch))
}

/// Operation code of a CSG solid (type 84), one byte at 0x171 (0x17D in
/// VW2021+), right after the matrix block: 1 union, 2 intersection,
/// 3 difference, 26 a solid without history (Parasolid body only, in a
/// type-114 child), 16/17/19 one-operand features.
pub fn csg_operation(rec: &RawRecord<'_>, format_revision: u32) -> Option<u8> {
    if rec.type_code != CSG_SOLID {
        return None;
    }
    let at = if is_2021(format_revision) {
        0x17D
    } else {
        0x171
    };
    rec.data.get(at).copied()
}

/// CSG operation code of a solid without history.
pub const CSG_GENERIC: u8 = 26;

/// Straight wall (type 68). VW2021+: start (stored y, x) at 0x9E, end at
/// 0xAE, one byte, thickness at 0xBF, then three (top, bottom) pairs of
/// absolute heights from 0xC7 (overall, start, end; equal in almost all
/// samples). VW2018: start at 0x90, end at 0xA0, thickness 0xB0, heights
/// from 0xB8. First-floor walls in a sample read top 6550, bottom 3550 under
/// a layer at 3550. The bounding box of walls is often stale, so it is not
/// used to check them. The body assumes the wall is centred on its axis and
/// starts at z = 0; [`wall_bottom`] gives the absolute base.
pub fn wall_stored(rec: &RawRecord<'_>, format_revision: u32) -> Option<[Geometry; 2]> {
    let d = rec.data;
    let (s, t, h) = if is_2021(format_revision) {
        (0x9E, 0xBF, 0xC7)
    } else {
        (0x90, 0xB0, 0xB8)
    };
    let (sx, sy, ex, ey) = (
        f64_at(d, s)?,
        f64_at(d, s + 8)?,
        f64_at(d, s + 16)?,
        f64_at(d, s + 24)?,
    );
    let thickness = f64_at(d, t)?;
    let height = f64_at(d, h)? - f64_at(d, h + 8)?;
    let len = (ex - sx).hypot(ey - sy);
    if len <= 0.0 || thickness <= 0.0 || height < 0.0 {
        return None;
    }
    let (nx, ny) = (
        -(ey - sy) / len * thickness / 2.0,
        (ex - sx) / len * thickness / 2.0,
    );
    Some([
        Geometry::Line {
            start: [sx, sy, 0.0],
            end: [ex, ey, 0.0],
        },
        Geometry::Extrusion {
            profile: vec![
                [sx + nx, sy + ny],
                [ex + nx, ey + ny],
                [ex - nx, ey - ny],
                [sx - nx, sy - ny],
            ],
            holes: Vec::new(),
            depth: height,
        },
    ])
}

/// Round wall (type 89). VW2018: start (stored y, x) at 0x90, end at 0xA0,
/// centre at 0xB0, then the arc as start angle at 0xC0 and sweep at 0xC8 in
/// the stored frame (from the end point round to the start point), thickness at 0xD4, then three (top, bottom)
/// pairs from 0xDC like straight walls. VW2021+ is assumed 0xE later, as for
/// straight walls (no sample); the record is only accepted when start and
/// end lie at the same distance from the centre and the sweep matches them.
/// Gives the axis as an arc and the body as an annular sector extruded from
/// z = 0; [`wall_bottom`] gives the absolute base.
pub fn round_wall_stored(rec: &RawRecord<'_>, format_revision: u32) -> Option<[Geometry; 2]> {
    let d = rec.data;
    let o = if is_2021(format_revision) { 0xE } else { 0 };
    let pt = |at: usize| Some([f64_at(d, at + o)?, f64_at(d, at + o + 8)?]);
    let (s, e, c) = (pt(0x90)?, pt(0xA0)?, pt(0xB0)?);
    let (start, sweep) = (f64_at(d, 0xC0 + o)?, f64_at(d, 0xC8 + o)?);
    let thickness = f64_at(d, 0xD4 + o)?;
    let height = f64_at(d, 0xDC + o)? - f64_at(d, 0xE4 + o)?;
    let r = (s[0] - c[0]).hypot(s[1] - c[1]);
    let tol = 1e-6 * r.max(1.0) + 1e-3;
    let at = |a: f64, p: [f64; 2]| {
        (c[0] + r * a.cos() - p[0]).abs() <= tol && (c[1] + r * a.sin() - p[1]).abs() <= tol
    };
    // The arc runs counter-clockwise in the stored frame from the end point
    // to the start point.
    let a0 = start.to_radians();
    let end_ok = at(a0, e) && at(a0 + sweep.to_radians(), s);
    let sane = r.is_finite() && r > 0.0 && sweep.abs() > 0.0 && sweep.abs() <= 360.0;
    if !sane
        || !end_ok
        || !(thickness > 0.0 && thickness < 2.0 * r)
        || height.is_nan()
        || height < 0.0
    {
        return None;
    }
    let n = ((sweep.abs() / 5.0).ceil() as usize).clamp(2, 72);
    let ring = |radius: f64| -> Vec<[f64; 2]> {
        (0..=n)
            .map(|i| {
                let a = a0 + sweep.to_radians() * i as f64 / n as f64;
                [c[0] + radius * a.cos(), c[1] + radius * a.sin()]
            })
            .collect()
    };
    let mut profile = ring(r + thickness / 2.0);
    profile.extend(ring(r - thickness / 2.0).into_iter().rev());
    Some([
        Geometry::Arc {
            center: [c[0], c[1], 0.0],
            radius: r,
            start_deg: start,
            sweep_deg: sweep,
        },
        Geometry::Extrusion {
            profile,
            holes: Vec::new(),
            depth: height,
        },
    ])
}

/// Decodes the geometry of lines, rectangles, ovals, polygons, arcs and
/// polylines in the stored (y, x) frame. Returns `None` for other types or
/// when the data does not pass the consistency checks (points inside the
/// bounding box, sizes matching).
pub fn decode_stored(rec: &RawRecord<'_>, format_revision: u32) -> Option<Geometry> {
    let g = geometry_offset(format_revision);
    let d = rec.data;
    match rec.type_code {
        LINE => {
            let (x1, y1, x2, y2) = (
                f64_at(d, g)?,
                f64_at(d, g + 8)?,
                f64_at(d, g + 16)?,
                f64_at(d, g + 24)?,
            );
            Some(Geometry::Line {
                start: [x1, y1, 0.0],
                end: [x2, y2, 0.0],
            })
        }
        RECTANGLE => {
            let b = bbox(rec, g)?;
            // Corner, direction of the first side, then the two signed side
            // lengths. VW2021+ stores them 4 bytes later than VW2018.
            rectangle_at(
                d,
                Some(&b),
                if is_2021(format_revision) {
                    g + 0x24
                } else {
                    g + 0x20
                },
            )
        }
        OVAL => oval_at(
            d,
            Some(&bbox(rec, g)?),
            if is_2021(format_revision) {
                g + 0x24
            } else {
                g + 0x20
            },
        ),
        ARC => arc_at(
            d,
            Some(&bbox(rec, g)?),
            if is_2021(format_revision) {
                g + 0x28
            } else {
                g + 0x24
            },
        ),
        POLYGON => polygon_at(d, format_revision, Some(&bbox(rec, g)?)),
        POLYLINE => {
            let (count_at, verts_at) = if is_2021(format_revision) {
                (g + 0x26, g + 0x28)
            } else {
                (g + 0x22, g + 0x24)
            };
            polyline_at(d, count_at, verts_at)
        }
        _ => None,
    }
}

/// Polyline (type 21): u16 vertex count, then 36-byte vertices that end the
/// record exactly: f64 x, f64 y, u8 flags (0x80: the segment from this
/// vertex is drawn), u8 vertex kind, 2 bytes, f64 arc radius, 8 bytes.
/// The path is taken as closed when its last vertex starts a drawn segment.
fn polyline_at(d: &[u8], count_at: usize, verts_at: usize) -> Option<Geometry> {
    let n = u16::from_le_bytes(d.get(count_at..count_at + 2)?.try_into().ok()?) as usize;
    if n < 2 || verts_at + n * PATH_VERTEX_SIZE != d.len() {
        return None;
    }
    let mut flags_last = 0;
    let vertices: Vec<PathVertex> = (0..n)
        .map(|i| {
            let k = verts_at + i * PATH_VERTEX_SIZE;
            flags_last = d[k + 16];
            Some(PathVertex {
                point: [f64_at(d, k)?, f64_at(d, k + 8)?],
                kind: VertexKind::from_code(d[k + 17])?,
                radius: f64_at(d, k + 20)?,
                visible: d[k + 16] & 0x80 != 0,
            })
        })
        .collect::<Option<_>>()?;
    let closed = flags_last & 0x80 != 0;
    if vertices.iter().all(|v| v.kind == VertexKind::Corner) {
        return Some(Geometry::Polyline {
            points: vertices
                .iter()
                .map(|v| [v.point[0], v.point[1], 0.0])
                .collect(),
            closed,
        });
    }
    let points = vwx_model::tessellate(&vertices, closed)
        .into_iter()
        .map(|p| [p[0], p[1], 0.0])
        .collect();
    Some(Geometry::Path {
        vertices,
        closed,
        points,
    })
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

    fn decode_all_stored(r: &RawRecord<'_>, rev: u32) -> Vec<Geometry> {
        wall_stored(r, rev).map(Vec::from).unwrap_or_default()
    }

    #[test]
    fn objects_on_a_layer_in_a_3d_view_have_a_view_box() {
        // Isometric view of a VW2018 layer (rows as stored).
        let view = [
            0.5f64.sqrt(),
            -(1.0f64 / 6.0).sqrt(),
            (1.0f64 / 3.0).sqrt(),
            0.5f64.sqrt(),
            (1.0f64 / 6.0).sqrt(),
            -(1.0f64 / 3.0).sqrt(),
            0.0,
            (2.0f64 / 3.0).sqrt(),
            (1.0f64 / 3.0).sqrt(),
        ];
        let mut layer = vec![0u8; 0x200];
        layer[0x19] = 31;
        for (i, v) in view.iter().enumerate() {
            layer[0x15C + 8 * i..0x164 + 8 * i].copy_from_slice(&v.to_le_bytes());
        }
        assert_eq!(layer_view(&raw(&layer), 0x9c0), Some(view));
        assert_eq!(layer_view(&raw(&layer), 0x9e0), None);
        // A circle of radius 25.4 at stored (9283.272, -17302.517): its plan
        // square seen in the view spans 71.84 x 41.48 (the stored box in Payne).
        let (cy, cx, r) = (-17302.517, 9283.272, 25.4);
        let seen = |x: f64, y: f64| [view[0] * x + view[3] * y, view[1] * x + view[4] * y];
        let corners = [
            seen(cx - r, cy - r),
            seen(cx + r, cy - r),
            seen(cx + r, cy + r),
            seen(cx - r, cy + r),
        ];
        let lo = |i: usize| corners.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
        let hi = |i: usize| {
            corners
                .iter()
                .map(|p| p[i])
                .fold(f64::NEG_INFINITY, f64::max)
        };
        assert!((hi(0) - lo(0) - 71.842).abs() < 1e-3 && (hi(1) - lo(1) - 41.478).abs() < 1e-3);
        // Stored box (x max, y min, x min, y max) with stored x = plan y.
        let d = rec(
            ARC,
            0x60,
            &[
                (0, hi(1)),
                (8, lo(0)),
                (16, lo(1)),
                (24, hi(0)),
                (0x24, cy),
                (0x2C, cx + r),
                (0x34, cy),
                (0x3C, cx + r),
                (0x44, cy),
                (0x4C, cx),
                (0x54, 90.0),
                (0x5C, 360.0),
            ],
            &[],
        );
        assert!(decode(&raw(&d), 0x9c0).is_none());
        let Some(Geometry::Arc {
            center,
            radius,
            sweep_deg,
            ..
        }) = decode_in_view(&raw(&d), 0x9c0, &view)
        else {
            panic!()
        };
        assert!(
            (center[0] - cx).abs() < 1e-9
                && (center[1] - cy).abs() < 1e-9
                && (radius - r).abs() < 1e-9
                && sweep_deg == 360.0
        );
        let other = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0];
        assert!(decode_in_view(&raw(&d), 0x9c0, &other).is_none());
    }

    #[test]
    fn plan_frame_swaps_axes_and_angles() {
        // VW2026 arc: stored centre (49.92, 0), 0 deg + 101.582 deg.
        let g = to_plan(Geometry::Arc {
            center: [49.92, 0.0, 0.0],
            radius: 25.08,
            start_deg: 0.0,
            sweep_deg: 101.582,
        });
        let Geometry::Arc {
            center,
            start_deg,
            sweep_deg,
            ..
        } = g
        else {
            panic!()
        };
        assert_eq!(center, [0.0, 49.92, 0.0]);
        assert_eq!((start_deg, sweep_deg), (90.0, -101.582));
        let g = to_plan(Geometry::Line {
            start: [1.0, 2.0, 0.0],
            end: [3.0, 4.0, 0.0],
        });
        assert_eq!(
            g,
            Geometry::Line {
                start: [2.0, 1.0, 0.0],
                end: [4.0, 3.0, 0.0]
            }
        );
        // Profiles come out counter-clockwise.
        let Geometry::Extrusion { profile, .. } = to_plan(Geometry::Extrusion {
            profile: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            holes: vec![],
            depth: 1.0,
        }) else {
            panic!()
        };
        let area: f64 = (0..4)
            .map(|i| {
                profile[i][0] * profile[(i + 1) % 4][1] - profile[(i + 1) % 4][0] * profile[i][1]
            })
            .sum();
        assert!(area > 0.0);
    }

    #[test]
    fn reads_plugin_transform() {
        // VW2026 plug-in object: rotated 180 degrees, origin (-2803.677, 17, -66.175).
        let mut d = vec![0u8; 0x1b1];
        d[0x19] = PLUGIN;
        for (i, v) in [
            -1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0, -2803.677, 17.0, -66.175,
        ]
        .into_iter()
        .enumerate()
        {
            d[0xF0 + 8 * i..0xF8 + 8 * i].copy_from_slice(&f64::to_le_bytes(v));
        }
        let t = transform(&raw(&d), 0x9e0).unwrap();
        assert_eq!(t.apply([1.0, 2.0, 3.0]), [-2804.677, 15.0, -63.175]);
        d[0xF0..0xF8].copy_from_slice(&f64::to_le_bytes(2.0));
        assert!(transform(&raw(&d), 0x9e0).is_none());
    }

    fn raw(d: &[u8]) -> RawRecord<'_> {
        RawRecord {
            offset: 0,
            len: d.len(),
            type_code: d[0x19],
            index: 0,
            flags: 0,
            data: d,
        }
    }

    #[test]
    fn decodes_rectangles_from_real_values() {
        // VW2026 sample: corner (50, -455), direction (0, 90), sides 35 and -100.
        let d = rec(
            RECTANGLE,
            0x68,
            &[
                (0, 50.0),
                (8, -455.0),
                (16, -50.0),
                (24, -420.0),
                (0x24, 50.0),
                (0x2C, -455.0),
                (0x34, 0.0),
                (0x3C, 90.0),
                (0x44, 35.0),
                (0x4C, -100.0),
            ],
            &[],
        );
        let Some(Geometry::Polyline { points, closed }) = decode_stored(&raw(&d), 0x9e0) else {
            panic!()
        };
        assert!(closed);
        assert_eq!(points[1], [50.0, -420.0, 0.0]);
        assert_eq!(points[2], [-50.0, -420.0, 0.0]);

        // VW2018 sample: corner (57.15, -457.2), direction (1, 0), sides 914.4 and -44.45.
        let d = rec(
            RECTANGLE,
            0x60,
            &[
                (0, 971.55),
                (8, -457.2),
                (16, 57.15),
                (24, -412.75),
                (0x20, 57.15),
                (0x28, -457.2),
                (0x30, 1.0),
                (0x38, 0.0),
                (0x40, 914.4),
                (0x48, -44.45),
            ],
            &[],
        );
        let Some(Geometry::Polyline { points, .. }) = decode_stored(&raw(&d), 0x9c0) else {
            panic!()
        };
        assert!((points[2][0] - 971.55).abs() < 1e-9 && (points[2][1] + 412.75).abs() < 1e-9);

        // Rotated 45 degrees: a 1 x 1 square from the origin.
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let d = rec(
            RECTANGLE,
            0x68,
            &[
                (0, h),
                (8, 0.0),
                (16, -h),
                (24, 2.0 * h),
                (0x24, 0.0),
                (0x2C, 0.0),
                (0x34, h),
                (0x3C, h),
                (0x44, 1.0),
                (0x4C, -1.0),
            ],
            &[],
        );
        let Some(Geometry::Polyline { points, .. }) = decode_stored(&raw(&d), 0x9e0) else {
            panic!()
        };
        assert!((points[2][1] - 2.0 * h).abs() < 1e-12);

        // Corners that do not match the bounding box are rejected.
        let mut bad = d.clone();
        bad[0x68 + 0x44..0x68 + 0x4C].copy_from_slice(&5.0f64.to_le_bytes());
        assert!(decode_stored(&raw(&bad), 0x9e0).is_none());
        // ...but read as a profile, where the box is in another frame.
        let Some(Geometry::Polyline { points, .. }) = profile(&raw(&bad), 0x9e0) else {
            panic!()
        };
        assert_eq!(points.len(), 4);
    }

    #[test]
    fn decodes_text_and_loci() {
        // VW2026 sample "Title": anchor (stored y, x) (0, 19.05), bottom-left, 17 pt.
        let mut d = vec![0u8; 0x164];
        d[0x19] = TEXT;
        d[0xA6] = 5;
        for (o, v) in [
            (0xA8, 0.0),
            (0xB0, 19.05),
            (0xB8, 0.0),
            (0xC0, 1.0),
            (0x108, 17.0),
        ] {
            d[o..o + 8].copy_from_slice(&f64::to_le_bytes(v));
        }
        d[0xE8] = 5;
        d[0xE9] = 1;
        d.extend("Title".encode_utf16().flat_map(u16::to_le_bytes));
        let Some(Geometry::Text {
            text,
            position,
            angle_deg,
            size_pt,
            horizontal,
            vertical,
        }) = decode(&raw(&d), 0x9e0)
        else {
            panic!()
        };
        assert_eq!(
            (text.as_str(), position, angle_deg, size_pt),
            ("Title", [19.05, 0.0, 0.0], 0.0, Some(17.0))
        );
        assert_eq!(
            (horizontal, vertical),
            (Some(TextHorizontal::Left), Some(TextVertical::Bottom))
        );

        // 2D locus: stored (y, x) ending the record; 3D locus: plain (x, y, z).
        let mut d = vec![0u8; 0x68];
        d[0x19] = LOCUS_2D;
        d.extend(f64::to_le_bytes(-2250.0));
        d.extend(f64::to_le_bytes(3750.0));
        assert_eq!(
            decode(&raw(&d), 0x9e0),
            Some(Geometry::Point {
                position: [3750.0, -2250.0, 0.0]
            })
        );
        d[0x19] = LOCUS_3D;
        d.extend(f64::to_le_bytes(5.0));
        assert_eq!(
            decode(&raw(&d), 0x9e0),
            Some(Geometry::Point {
                position: [-2250.0, 3750.0, 5.0]
            })
        );
    }

    #[test]
    fn reads_sweep_parameters_from_the_end() {
        // VW2026 sweep: 0 deg start, 15 deg segments, no pitch, 360 deg.
        let mut d = vec![0u8; 356];
        d[0x19] = SWEEP;
        for (o, v) in [(0x140, 0.0), (0x148, 15.0), (0x150, 0.0), (0x158, 360.0)] {
            d[o..o + 8].copy_from_slice(&f64::to_le_bytes(v));
        }
        assert_eq!(sweep_params(&raw(&d)), Some((0.0, 360.0, 0.0)));
        d[0x148..0x150].copy_from_slice(&f64::to_le_bytes(0.0));
        assert_eq!(sweep_params(&raw(&d)), None);
    }

    #[test]
    fn reads_csg_operation() {
        // VW2018 (374 bytes) and VW2021+ (386 bytes) CSG solids: subtraction.
        let mut d = vec![0u8; 374];
        d[0x19] = CSG_SOLID;
        d[0x171] = 3;
        assert_eq!(csg_operation(&raw(&d), 0x9c0), Some(3));
        let mut d = vec![0u8; 386];
        d[0x19] = CSG_SOLID;
        d[0x17D] = 1;
        assert_eq!(csg_operation(&raw(&d), 0x9e0), Some(1));
        d[0x19] = EXTRUDE;
        assert_eq!(csg_operation(&raw(&d), 0x9e0), None);
    }

    #[test]
    fn decodes_arcs_and_ovals_from_real_values() {
        // VW2026 arc: end (44.885, 24.569), start (75, 0), centre (49.92, 0), 0 deg + 101.582 deg.
        let e = [
            49.92 + 25.08 * 101.582f64.to_radians().cos(),
            25.08 * 101.582f64.to_radians().sin(),
        ];
        let d = rec(
            ARC,
            0x68,
            &[
                (0, 75.0),
                (8, 0.0),
                (16, e[0]),
                (24, 25.08),
                (0x28, e[0]),
                (0x30, e[1]),
                (0x38, 75.0),
                (0x40, 0.0),
                (0x48, 49.92),
                (0x50, 0.0),
                (0x58, 0.0),
                (0x60, 101.582),
            ],
            &[],
        );
        let Some(Geometry::Arc {
            center,
            radius,
            start_deg,
            sweep_deg,
        }) = decode_stored(&raw(&d), 0x9e0)
        else {
            panic!()
        };
        assert_eq!(center, [49.92, 0.0, 0.0]);
        assert!((radius - 25.08).abs() < 1e-9);
        assert_eq!((start_deg, sweep_deg), (0.0, 101.582));

        // VW2018 quarter circle: centre (57.15, -457.2), radius 914.4.
        let d = rec(
            ARC,
            0x60,
            &[
                (0, 971.55),
                (8, -457.2),
                (16, 57.15),
                (24, 457.2),
                (0x24, 57.15),
                (0x2C, 457.2),
                (0x34, 971.55),
                (0x3C, -457.2),
                (0x44, 57.15),
                (0x4C, -457.2),
                (0x54, 0.0),
                (0x5C, 90.0),
            ],
            &[],
        );
        let Some(Geometry::Arc { radius, .. }) = decode_stored(&raw(&d), 0x9c0) else {
            panic!()
        };
        assert!((radius - 914.4).abs() < 1e-9);

        // Circle drawn as an oval: corner (-76.2, -76.2), direction (0, 1), sides 152.4 and 152.4.
        let d = rec(
            OVAL,
            0x68,
            &[
                (0, 76.2),
                (8, -76.2),
                (16, -76.2),
                (24, 76.2),
                (0x24, -76.2),
                (0x2C, -76.2),
                (0x34, 0.0),
                (0x3C, 1.0),
                (0x44, 152.4),
                (0x4C, 152.4),
            ],
            &[],
        );
        let Some(Geometry::Arc {
            center,
            radius,
            sweep_deg,
            ..
        }) = decode_stored(&raw(&d), 0x9e0)
        else {
            panic!()
        };
        assert!(
            center[0].abs() < 1e-9
                && center[1].abs() < 1e-9
                && (radius - 76.2).abs() < 1e-9
                && sweep_deg == 360.0
        );

        // Ellipse 200 x 100 centred on the origin becomes a closed polyline.
        let d = rec(
            OVAL,
            0x68,
            &[
                (0, 100.0),
                (8, -50.0),
                (16, -100.0),
                (24, 50.0),
                (0x24, -100.0),
                (0x2C, -50.0),
                (0x34, 0.0),
                (0x3C, 1.0),
                (0x44, 100.0),
                (0x4C, 200.0),
            ],
            &[],
        );
        let Some(Geometry::Polyline { points, closed }) = decode_stored(&raw(&d), 0x9e0) else {
            panic!()
        };
        assert!(closed && points.len() == ELLIPSE_SEGMENTS);
        assert!(points
            .iter()
            .all(|p| (p[0] / 100.0).powi(2) + (p[1] / 50.0).powi(2) - 1.0 < 1e-9));
    }

    #[test]
    fn decodes_walls_from_real_values() {
        // VW2026 sample: (352.115, -4575) to (5550, -4575), 150 thick, 2650 high.
        let mut d = vec![0u8; 0x8d1];
        d[0x19] = WALL;
        for (o, v) in [
            (0x9E, 352.115),
            (0xA6, -4575.0),
            (0xAE, 5550.0),
            (0xB6, -4575.0),
            (0xBF, 150.0),
            (0xC7, 2650.0),
        ] {
            d[o..o + 8].copy_from_slice(&f64::to_le_bytes(v));
        }
        let g = decode_all_stored(&raw(&d), 0x9e0);
        assert_eq!(
            g[0],
            Geometry::Line {
                start: [352.115, -4575.0, 0.0],
                end: [5550.0, -4575.0, 0.0]
            }
        );
        let Geometry::Extrusion { profile, depth, .. } = &g[1] else {
            panic!()
        };
        assert_eq!(*depth, 2650.0);
        assert_eq!(profile[0], [352.115, -4500.0]);
        assert_eq!(profile[2], [5550.0, -4650.0]);

        // VW2018 sample: (-381, -10668) to (8458.2, -10668), 295.275 thick, 14630.4 high.
        let mut d = vec![0u8; 0x14a];
        d[0x19] = WALL;
        for (o, v) in [
            (0x90, -381.0),
            (0x98, -10668.0),
            (0xA0, 8458.2),
            (0xA8, -10668.0),
            (0xB0, 295.275),
            (0xB8, 14630.4),
        ] {
            d[o..o + 8].copy_from_slice(&f64::to_le_bytes(v));
        }
        let g = decode_all_stored(&raw(&d), 0x9c0);
        assert!(matches!(&g[1], Geometry::Extrusion { depth, .. } if *depth == 14630.4));
    }

    #[test]
    fn wall_height_is_top_minus_bottom() {
        // First-floor wall in a VW2026 sample: top 6550, bottom 3550.
        let mut d = vec![0u8; 0x8d1];
        d[0x19] = WALL;
        for (o, v) in [
            (0xAE, 1000.0),
            (0xBF, 150.0),
            (0xC7, 6550.0),
            (0xCF, 3550.0),
        ] {
            d[o..o + 8].copy_from_slice(&f64::to_le_bytes(v));
        }
        let g = decode_all(&raw(&d), 0x9e0);
        assert!(matches!(&g[1], Geometry::Extrusion { depth, .. } if *depth == 3000.0));
        assert_eq!(wall_bottom(&raw(&d), 0x9e0), Some(3550.0));
    }

    #[test]
    fn round_wall_is_an_arc_and_an_annular_sector() {
        // VW2018 sample: radius 29482.8, 16.09 deg, 295.275 thick, -914.4 to 13716.
        let mut d = vec![0u8; 0x150];
        d[0x19] = ROUND_WALL;
        let v: [f64; 8] = [
            -8786.247862283384,
            9912.604361157464,
            -900.9341811365721,
            7486.353997727678,
            -13428.784615384606,
            -19202.399999999972,
            64.85437679744231,
            16.085788467010648,
        ];
        for (i, v) in v.into_iter().enumerate() {
            d[0x90 + 8 * i..0x98 + 8 * i].copy_from_slice(&v.to_le_bytes());
        }
        for (o, v) in [(0xD4, 295.275), (0xDC, 13716.0), (0xE4, -914.4)] {
            d[o..o + 8].copy_from_slice(&f64::to_le_bytes(v));
        }
        let g = decode_all(&raw(&d), 0x9c0);
        let Geometry::Arc {
            radius,
            start_deg,
            sweep_deg,
            ..
        } = g[0]
        else {
            panic!("{g:?}")
        };
        assert!(
            (radius - 29482.82).abs() < 0.01
                && (start_deg - 25.1456).abs() < 1e-3
                && (sweep_deg + 16.0858).abs() < 1e-3
        );
        assert!(matches!(&g[1], Geometry::Extrusion { depth, .. } if *depth == 14630.4));
        assert_eq!(wall_bottom(&raw(&d), 0x9c0), Some(-914.4));
        // A sweep that does not reach the start point is rejected.
        d[0xC8..0xD0].copy_from_slice(&20.0f64.to_le_bytes());
        assert!(decode_all(&raw(&d), 0x9c0).is_empty());
    }

    #[test]
    fn decodes_mesh_vertices_and_faces() {
        let mut d = vec![0u8; 0xd0];
        d[0x19] = MESH;
        d.extend(2u32.to_le_bytes());
        for v in [[0.0, 0.0, 0.0], [1.0, 2.0, 3.0]] {
            for c in v {
                d.extend(f64::to_le_bytes(c));
            }
            d.extend([0u8; 4]);
        }
        let Some(Geometry::Mesh { vertices, .. }) = decode(&raw(&d), 0x9e0) else {
            panic!()
        };
        assert_eq!(vertices[1], [1.0, 2.0, 3.0]);

        // VW2026 face record: u16 count, then one-based u32 indices at the end.
        let mut f = vec![0u8; 0xcc];
        f[0x19] = MESH_FACE;
        f.extend(3u16.to_le_bytes());
        for i in [1u32, 2, 3] {
            f.extend(i.to_le_bytes());
        }
        assert_eq!(mesh_face(&raw(&f), 0x9e0), Some(vec![0, 1, 2]));
    }

    #[test]
    fn decodes_polygon_3d() {
        // VW2022 layout: u16 count just before the (x, y, z) vertices at the end.
        let mut d = vec![0u8; 0xd2];
        d[0x19] = POLYGON_3D;
        d[0xd0..0xd2].copy_from_slice(&3u16.to_le_bytes());
        for v in [0.0, 0.0, 0.0, 1000.0, 0.0, 0.0, 1000.0, 0.0, 2500.0] {
            d.extend(f64::to_le_bytes(v));
        }
        let Some(Geometry::Polyline { points, closed }) = decode(&raw(&d), 0x9e0) else {
            panic!()
        };
        assert!(closed);
        assert_eq!(points[2], [1000.0, 0.0, 2500.0]);
    }

    #[test]
    fn decodes_polyline_with_arc_vertex() {
        // Record from a VW2026 sample, 4 corners; the second segment hidden.
        let mut d = vec![0u8; 0x68 + 0x28];
        d[0x19] = POLYLINE;
        d[0x68 + 0x26..0x68 + 0x28].copy_from_slice(&4u16.to_le_bytes());
        for (x, y, flags, kind, r) in [
            (-19.0, 0.0, 0x80u8, 0u8, 0.0),
            (-19.0, 2438.4, 0, 0, 0.0),
            (19.0, 2438.4, 0x80, 3, 25.4),
            (19.0, 0.0, 0x80, 0, 0.0),
        ] {
            let mut v = vec![0u8; PATH_VERTEX_SIZE];
            v[0..8].copy_from_slice(&f64::to_le_bytes(x));
            v[8..16].copy_from_slice(&f64::to_le_bytes(y));
            v[16] = flags;
            v[17] = kind;
            v[20..28].copy_from_slice(&f64::to_le_bytes(r));
            d.extend(v);
        }
        let Some(Geometry::Path {
            vertices,
            closed,
            points,
        }) = decode_stored(&raw(&d), 0x9e0)
        else {
            panic!()
        };
        assert!(closed);
        assert_eq!(vertices[2].kind, VertexKind::Arc);
        assert!(!vertices[1].visible);
        assert_eq!(points.len(), 3 + vwx_model::CURVE_SEGMENTS + 1);

        d[0x68 + 0x28 + 2 * PATH_VERTEX_SIZE + 17] = 0;
        assert!(matches!(
            decode_stored(&raw(&d), 0x9e0),
            Some(Geometry::Polyline { closed: true, .. })
        ));
        d.push(0);
        assert!(decode_stored(&raw(&d), 0x9e0).is_none());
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
        let Some(Geometry::Polyline { points, .. }) = decode_stored(&raw(&d), 0x9e0) else {
            panic!()
        };
        assert_eq!(points.len(), 4);
        assert_eq!(points[2], [286.0, 38.0, 0.0]);

        let mut bad = d.clone();
        bad[0x68 + 0x28..0x68 + 0x30].copy_from_slice(&999.0f64.to_le_bytes());
        assert!(decode_stored(&raw(&bad), 0x9e0).is_none());
    }
}
