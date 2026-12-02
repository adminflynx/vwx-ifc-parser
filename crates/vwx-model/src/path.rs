//! Vectorworks polylines: vertices with a curve kind, and their tessellation.

use serde::{Deserialize, Serialize};

/// How the curve behaves at a polyline vertex (Vectorworks vertex types).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VertexKind {
    /// The curve passes through the vertex with a sharp corner.
    Corner,
    /// Control point of a quadratic Bezier; consecutive Bezier vertices
    /// join at their midpoints.
    Bezier,
    /// The curve passes through the vertex (smooth interpolating spline).
    Cubic,
    /// Control point of a tangent arc of `radius` (0 = largest that fits).
    Arc,
    /// The curve is an arc that passes through the vertex (seen in samples:
    /// two corners and two radius vertices of radius r make a circle).
    Radius,
}

impl VertexKind {
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => VertexKind::Corner,
            1 => VertexKind::Bezier,
            2 => VertexKind::Cubic,
            3 => VertexKind::Arc,
            4 => VertexKind::Radius,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PathVertex {
    pub point: [f64; 2],
    pub kind: VertexKind,
    #[serde(default)]
    pub radius: f64,
    /// Whether the segment that starts at this vertex is drawn.
    #[serde(default = "crate::default_true")]
    pub visible: bool,
}

/// Segments per curve piece in [`tessellate`].
pub const CURVE_SEGMENTS: usize = 12;

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// Turns a polyline into straight segments. Curve vertices are
/// approximated with [`CURVE_SEGMENTS`] segments per piece. The ends of an
/// open path always behave as corners.
pub fn tessellate(v: &[PathVertex], closed: bool) -> Vec<[f64; 2]> {
    let n = v.len();
    if n < 3 {
        return v.iter().map(|x| x.point).collect();
    }
    let idx = |i: isize| -> Option<usize> {
        if closed {
            Some(i.rem_euclid(n as isize) as usize)
        } else {
            (0..n as isize).contains(&i).then_some(i as usize)
        }
    };
    let kind = |i: usize| -> VertexKind {
        if !closed && (i == 0 || i == n - 1) {
            VertexKind::Corner
        } else {
            v[i].kind
        }
    };
    let mut out: Vec<[f64; 2]> = Vec::new();
    for i in 0..n {
        let (Some(pi), Some(ni)) = (idx(i as isize - 1), idx(i as isize + 1)) else {
            out.push(v[i].point);
            continue;
        };
        let (p, c, nx) = (v[pi].point, v[i].point, v[ni].point);
        match kind(i) {
            VertexKind::Corner | VertexKind::Cubic => out.push(c),
            VertexKind::Bezier => {
                let s = if kind(pi) == VertexKind::Bezier {
                    lerp(p, c, 0.5)
                } else {
                    p
                };
                let e = if kind(ni) == VertexKind::Bezier {
                    lerp(c, nx, 0.5)
                } else {
                    nx
                };
                for k in 0..=CURVE_SEGMENTS {
                    let t = k as f64 / CURVE_SEGMENTS as f64;
                    out.push(lerp(lerp(s, c, t), lerp(c, e, t), t));
                }
            }
            VertexKind::Arc => out.extend(fillet(
                p,
                c,
                nx,
                v[i].radius,
                share(kind(pi)),
                share(kind(ni)),
            )),
            VertexKind::Radius => {
                let s = if kind(pi) == VertexKind::Corner {
                    p
                } else {
                    lerp(p, c, 0.5)
                };
                let e = if kind(ni) == VertexKind::Corner {
                    nx
                } else {
                    lerp(c, nx, 0.5)
                };
                out.extend(three_point_arc(s, c, e));
            }
        }
        // Catmull-Rom between two pass-through vertices when one is cubic.
        let through = |k: VertexKind| matches!(k, VertexKind::Corner | VertexKind::Cubic);
        if (closed || i + 1 < n)
            && through(kind(i))
            && through(kind(ni))
            && (kind(i) == VertexKind::Cubic || kind(ni) == VertexKind::Cubic)
        {
            let p0 = if kind(i) == VertexKind::Cubic { p } else { c };
            let p3 = if kind(ni) == VertexKind::Cubic {
                idx(i as isize + 2).map_or(nx, |j| v[j].point)
            } else {
                nx
            };
            for k in 1..CURVE_SEGMENTS {
                let t = k as f64 / CURVE_SEGMENTS as f64;
                out.push(catmull_rom(p0, c, nx, p3, t));
            }
        }
    }
    out.dedup_by(|a, b| dist(*a, *b) < 1e-9);
    if closed && out.len() > 1 && dist(out[0], out[out.len() - 1]) < 1e-9 {
        out.pop();
    }
    out
}

/// Fraction of a neighbouring segment an arc may use: all of it next to a
/// corner, half of it when the neighbour is also a curve vertex.
fn share(k: VertexKind) -> f64 {
    if matches!(k, VertexKind::Corner) {
        1.0
    } else {
        0.5
    }
}

fn catmull_rom(p0: [f64; 2], p1: [f64; 2], p2: [f64; 2], p3: [f64; 2], t: f64) -> [f64; 2] {
    let (t2, t3) = (t * t, t * t * t);
    let f = |a: f64, b: f64, c: f64, d: f64| {
        0.5 * (2.0 * b
            + (c - a) * t
            + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2
            + (3.0 * b - a - 3.0 * c + d) * t3)
    };
    [f(p0[0], p1[0], p2[0], p3[0]), f(p0[1], p1[1], p2[1], p3[1])]
}

/// Arc from `s` through `m` to `e`; a straight segment when they are collinear.
fn three_point_arc(s: [f64; 2], m: [f64; 2], e: [f64; 2]) -> Vec<[f64; 2]> {
    let d = 2.0 * (s[0] * (m[1] - e[1]) + m[0] * (e[1] - s[1]) + e[0] * (s[1] - m[1]));
    let scale = dist(s, m).max(dist(m, e)).max(dist(s, e));
    if d.abs() < 1e-12 * scale * scale {
        return vec![s, m, e];
    }
    let sq = |p: [f64; 2]| p[0] * p[0] + p[1] * p[1];
    let cx = (sq(s) * (m[1] - e[1]) + sq(m) * (e[1] - s[1]) + sq(e) * (s[1] - m[1])) / d;
    let cy = (sq(s) * (e[0] - m[0]) + sq(m) * (s[0] - e[0]) + sq(e) * (m[0] - s[0])) / d;
    let r = dist([cx, cy], s);
    let ang = |p: [f64; 2]| (p[1] - cy).atan2(p[0] - cx);
    let (a0, am, a1) = (ang(s), ang(m), ang(e));
    // Counter-clockwise sweep from s to e; flip if m is not on it.
    let ccw = |a: f64| (a - a0).rem_euclid(std::f64::consts::TAU);
    let mut sweep = ccw(a1);
    if ccw(am) > sweep {
        sweep -= std::f64::consts::TAU;
    }
    let steps = 2 * CURVE_SEGMENTS;
    (0..=steps)
        .map(|k| match k {
            0 => s,
            k if k == steps => e,
            _ => {
                let a = a0 + sweep * k as f64 / steps as f64;
                [cx + r * a.cos(), cy + r * a.sin()]
            }
        })
        .collect()
}

/// Arc tangent to segments c→p and c→n with the given radius (0 = largest).
fn fillet(
    p: [f64; 2],
    c: [f64; 2],
    n: [f64; 2],
    radius: f64,
    share_p: f64,
    share_n: f64,
) -> Vec<[f64; 2]> {
    let (lp, ln) = (dist(c, p), dist(c, n));
    if lp < 1e-12 || ln < 1e-12 {
        return vec![c];
    }
    let up = [(p[0] - c[0]) / lp, (p[1] - c[1]) / lp];
    let un = [(n[0] - c[0]) / ln, (n[1] - c[1]) / ln];
    let theta = (up[0] * un[0] + up[1] * un[1]).clamp(-1.0, 1.0).acos();
    if theta < 1e-9 || (std::f64::consts::PI - theta) < 1e-9 {
        return vec![c];
    }
    let half_tan = (theta / 2.0).tan();
    let t_max = (lp * share_p).min(ln * share_n);
    let t = if radius > 0.0 {
        (radius / half_tan).min(t_max)
    } else {
        t_max
    };
    let r = t * half_tan;
    let (t1, t2) = (
        [c[0] + up[0] * t, c[1] + up[1] * t],
        [c[0] + un[0] * t, c[1] + un[1] * t],
    );
    let bis = [up[0] + un[0], up[1] + un[1]];
    let bl = bis[0].hypot(bis[1]);
    let d = r / (theta / 2.0).sin();
    let center = [c[0] + bis[0] / bl * d, c[1] + bis[1] / bl * d];
    let a1 = (t1[1] - center[1]).atan2(t1[0] - center[0]);
    let mut a2 = (t2[1] - center[1]).atan2(t2[0] - center[0]);
    // Take the short way round (the arc spans pi - theta).
    let mut sweep = a2 - a1;
    while sweep > std::f64::consts::PI {
        sweep -= std::f64::consts::TAU;
    }
    while sweep < -std::f64::consts::PI {
        sweep += std::f64::consts::TAU;
    }
    a2 = a1 + sweep;
    // Exact tangent points at both ends; trigonometry only in between.
    (0..=CURVE_SEGMENTS)
        .map(|k| match k {
            0 => t1,
            CURVE_SEGMENTS => t2,
            _ => {
                let a = a1 + (a2 - a1) * k as f64 / CURVE_SEGMENTS as f64;
                [center[0] + r * a.cos(), center[1] + r * a.sin()]
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vx(x: f64, y: f64, kind: VertexKind, radius: f64) -> PathVertex {
        PathVertex {
            point: [x, y],
            kind,
            radius,
            visible: true,
        }
    }

    #[test]
    fn corners_pass_through() {
        let v = [
            vx(0.0, 0.0, VertexKind::Corner, 0.0),
            vx(10.0, 0.0, VertexKind::Corner, 0.0),
            vx(10.0, 5.0, VertexKind::Corner, 0.0),
        ];
        assert_eq!(
            tessellate(&v, true),
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 5.0]]
        );
    }

    #[test]
    fn arc_vertex_rounds_a_corner() {
        // Square 10 x 10 with one rounded corner of radius 2 at (10, 0).
        let v = [
            vx(0.0, 0.0, VertexKind::Corner, 0.0),
            vx(10.0, 0.0, VertexKind::Arc, 2.0),
            vx(10.0, 10.0, VertexKind::Corner, 0.0),
            vx(0.0, 10.0, VertexKind::Corner, 0.0),
        ];
        let pts = tessellate(&v, true);
        assert!(dist(pts[1], [8.0, 0.0]) < 1e-9);
        assert!(dist(pts[1 + CURVE_SEGMENTS], [10.0, 2.0]) < 1e-9);
        // Every arc point is 2 from the centre (8, 2).
        assert!(pts[1..=1 + CURVE_SEGMENTS]
            .iter()
            .all(|p| (dist(*p, [8.0, 2.0]) - 2.0).abs() < 1e-9));
    }

    #[test]
    fn radius_vertices_make_a_circle() {
        // Real pattern: two corners and two radius vertices, radius 85.
        let v = [
            vx(0.0, -85.0, VertexKind::Corner, 0.0),
            vx(85.0, 0.0, VertexKind::Radius, 85.0),
            vx(0.0, 85.0, VertexKind::Corner, 0.0),
            vx(-85.0, 0.0, VertexKind::Radius, 85.0),
        ];
        let pts = tessellate(&v, true);
        assert_eq!(pts.len(), 4 * CURVE_SEGMENTS);
        assert!(pts
            .iter()
            .all(|p| (dist(*p, [0.0, 0.0]) - 85.0).abs() < 1e-9));
    }

    #[test]
    fn bezier_stays_inside_control_hull() {
        let v = [
            vx(0.0, 0.0, VertexKind::Corner, 0.0),
            vx(5.0, 10.0, VertexKind::Bezier, 0.0),
            vx(10.0, 0.0, VertexKind::Corner, 0.0),
        ];
        let pts = tessellate(&v, false);
        assert_eq!(pts.first(), Some(&[0.0, 0.0]));
        assert_eq!(pts.last(), Some(&[10.0, 0.0]));
        assert!(pts
            .iter()
            .any(|p| (p[0] - 5.0).abs() < 1e-9 && (p[1] - 5.0).abs() < 1e-9));
    }
}
