//! B-spline surfaces of Parasolid bodies (B_SURFACE 124 -> NURBS_SURF 126):
//! evaluation and point inversion, used to triangulate their faces in the
//! parameter plane.
//!
//! Control points are stored with v varying fastest (`iu * n_v + iv`);
//! rational ones carry a weight as fourth coordinate. Knots are distinct
//! values (KNOT_SET 128) with multiplicities (KNOT_MULT 127) summing to
//! `n + degree + 1`, periodic surfaces included.

use crate::parasolid::{Node, Xt, MM_PER_UNIT};

type P3 = [f64; 3];

#[derive(Debug, Clone)]
pub struct Surface {
    pub degree: [usize; 2],
    pub count: [usize; 2],
    /// Homogeneous control points (x w, y w, z w, w), in mm.
    points: Vec<[f64; 4]>,
    knots: [Vec<f64>; 2],
    /// Closed (or periodic) in u / v.
    pub closed: [bool; 2],
}

fn knot_vector(xt: &Xt, mult: Option<u16>, knots: Option<u16>) -> Option<Vec<f64>> {
    let m = xt.node(mult)?.reals("mult")?;
    let k = xt.node(knots)?.reals("knots")?;
    if m.len() != k.len() {
        return None;
    }
    Some(k.iter().zip(&m).flat_map(|(&k, &m)| std::iter::repeat_n(k, m.max(0.0) as usize)).collect())
}

impl Surface {
    /// Read the surface of a B_SURFACE node. `homogeneous`: rational
    /// vertices are stored pre-multiplied by their weight.
    pub fn from_node(xt: &Xt, s: &Node, homogeneous: bool) -> Option<Surface> {
        let n = xt.node(s.ptr("nurbs"))?;
        let degree = [n.int("u_degree")? as usize, n.int("v_degree")? as usize];
        let count = [n.int("n_u_vertices")? as usize, n.int("n_v_vertices")? as usize];
        let dim = n.int("vertex_dim")? as usize;
        let rational = n.int("rational")? != 0;
        let raw = xt.node(n.ptr("bspline_vertices"))?.reals("vertices")?;
        if !(3..=4).contains(&dim) || raw.len() != count[0] * count[1] * dim || degree.contains(&0) {
            return None;
        }
        let points = raw
            .chunks_exact(dim)
            .map(|c| {
                let w = if dim == 4 && rational { c[3] } else { 1.0 };
                let k = if homogeneous { 1.0 } else { w };
                [c[0] * k * MM_PER_UNIT, c[1] * k * MM_PER_UNIT, c[2] * k * MM_PER_UNIT, w]
            })
            .collect();
        let knots = [
            knot_vector(xt, n.ptr("u_knot_mult"), n.ptr("u_knots"))?,
            knot_vector(xt, n.ptr("v_knot_mult"), n.ptr("v_knots"))?,
        ];
        for d in 0..2 {
            if knots[d].len() != count[d] + degree[d] + 1 || count[d] <= degree[d] {
                return None;
            }
        }
        let flag = |k: &str| n.int(k).unwrap_or(0) != 0;
        let closed = [flag("u_closed") || flag("u_periodic"), flag("v_closed") || flag("v_periodic")];
        Some(Surface { degree, count, points, knots, closed })
    }

    /// Parameter range in direction `d`.
    pub fn domain(&self, d: usize) -> (f64, f64) {
        (self.knots[d][self.degree[d]], self.knots[d][self.count[d]])
    }

    /// Non-zero basis functions at `t` and the index of the first one.
    fn basis(&self, d: usize, t: f64) -> (usize, Vec<f64>) {
        let (p, n, k) = (self.degree[d], self.count[d], &self.knots[d]);
        let (lo, hi) = self.domain(d);
        let t = t.clamp(lo, hi);
        let mut span = p;
        while span + 1 < n && k[span + 1] <= t {
            span += 1;
        }
        let mut b = vec![0.0; p + 1];
        let (mut left, mut right) = (vec![0.0; p + 1], vec![0.0; p + 1]);
        b[0] = 1.0;
        for j in 1..=p {
            left[j] = t - k[span + 1 - j];
            right[j] = k[span + j] - t;
            let mut saved = 0.0;
            for r in 0..j {
                let den = right[r + 1] + left[j - r];
                let tmp = if den != 0.0 { b[r] / den } else { 0.0 };
                b[r] = saved + right[r + 1] * tmp;
                saved = left[j - r] * tmp;
            }
            b[j] = saved;
        }
        (span - p, b)
    }

    pub fn eval(&self, u: f64, v: f64) -> P3 {
        let (su, bu) = self.basis(0, u);
        let (sv, bv) = self.basis(1, v);
        let mut acc = [0.0; 4];
        for (i, wu) in bu.iter().enumerate() {
            for (j, wv) in bv.iter().enumerate() {
                let p = self.points[(su + i) * self.count[1] + sv + j];
                for k in 0..4 {
                    acc[k] += wu * wv * p[k];
                }
            }
        }
        if acc[3].abs() < 1e-300 {
            return [acc[0], acc[1], acc[2]];
        }
        [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3]]
    }

    /// Parameters of the surface point nearest `p`, and the distance to it.
    pub fn invert(&self, p: P3) -> ([f64; 2], f64) {
        self.invert_near(p, None)
    }

    /// [`Surface::invert`], trying `hint` (e.g. the previous point of a
    /// loop) before searching the whole surface.
    pub fn invert_near(&self, p: P3, hint: Option<[f64; 2]>) -> ([f64; 2], f64) {
        if let Some(h) = hint {
            let r = self.newton(p, h);
            if r.1 < 1e-4 {
                return r;
            }
        }
        let dist = |a: P3| ((a[0] - p[0]).powi(2) + (a[1] - p[1]).powi(2) + (a[2] - p[2]).powi(2)).sqrt();
        let (u0, u1) = self.domain(0);
        let (v0, v1) = self.domain(1);
        // A few samples per knot span, then refine the best starts.
        let grid = |d: usize| (4 * (self.count[d] - self.degree[d])).clamp(16, 96);
        let (nu, nv) = (grid(0), grid(1));
        let mut starts: Vec<(f64, [f64; 2])> = Vec::with_capacity((nu + 1) * (nv + 1));
        for i in 0..=nu {
            for j in 0..=nv {
                let uv = [u0 + (u1 - u0) * i as f64 / nu as f64, v0 + (v1 - v0) * j as f64 / nv as f64];
                starts.push((dist(self.eval(uv[0], uv[1])), uv));
            }
        }
        starts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best = ([u0, v0], f64::MAX);
        for &(_, uv) in starts.iter().take(4) {
            let r = self.newton(p, uv);
            if r.1 < best.1 {
                best = r;
            }
            if best.1 < 1e-4 {
                break;
            }
        }
        best
    }

    /// Damped Gauss-Newton from `uv` (finite-difference Jacobian).
    fn newton(&self, p: P3, mut uv: [f64; 2]) -> ([f64; 2], f64) {
        let dist = |a: P3| ((a[0] - p[0]).powi(2) + (a[1] - p[1]).powi(2) + (a[2] - p[2]).powi(2)).sqrt();
        let (u0, u1) = self.domain(0);
        let (v0, v1) = self.domain(1);
        let wrap = |t: f64, lo: f64, hi: f64, closed: bool| if closed { lo + (t - lo).rem_euclid(hi - lo) } else { t.clamp(lo, hi) };
        let mut err = dist(self.eval(uv[0], uv[1]));
        let h = [(u1 - u0) * 1e-7, (v1 - v0) * 1e-7];
        for _ in 0..40 {
            let s = self.eval(uv[0], uv[1]);
            let r = [s[0] - p[0], s[1] - p[1], s[2] - p[2]];
            // One-sided differences pointing into the domain.
            let hu = if uv[0] + h[0] > u1 { -h[0] } else { h[0] };
            let hv = if uv[1] + h[1] > v1 { -h[1] } else { h[1] };
            let du = self.eval(uv[0] + hu, uv[1]);
            let dv = self.eval(uv[0], uv[1] + hv);
            let ju: P3 = [(du[0] - s[0]) / hu, (du[1] - s[1]) / hu, (du[2] - s[2]) / hu];
            let jv: P3 = [(dv[0] - s[0]) / hv, (dv[1] - s[1]) / hv, (dv[2] - s[2]) / hv];
            let dot = |a: P3, b: P3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            let (a, b, c) = (dot(ju, ju), dot(ju, jv), dot(jv, jv));
            let (gu, gv) = (dot(ju, r), dot(jv, r));
            let det = a * c - b * b;
            // Fall back to gradient steps along a single direction when singular.
            let step = if det.abs() > 1e-24 * (a * c).max(1e-300) {
                [(c * gu - b * gv) / det, (a * gv - b * gu) / det]
            } else {
                [if a > 0.0 { gu / a } else { 0.0 }, if c > 0.0 { gv / c } else { 0.0 }]
            };
            let mut improved = false;
            let mut k = 1.0;
            for _ in 0..8 {
                let next = [wrap(uv[0] - k * step[0], u0, u1, self.closed[0]), wrap(uv[1] - k * step[1], v0, v1, self.closed[1])];
                let e = dist(self.eval(next[0], next[1]));
                if e < err {
                    uv = next;
                    err = e;
                    improved = true;
                    break;
                }
                k *= 0.5;
            }
            if !improved || err < 1e-7 {
                break;
            }
        }
        (uv, err)
    }

    /// Mean length per unit parameter in direction `d` (for scaling).
    pub fn speed(&self, d: usize) -> f64 {
        let (u0, u1) = self.domain(0);
        let (v0, v1) = self.domain(1);
        let at = |t: f64, a: f64| if d == 0 { self.eval(u0 + (u1 - u0) * t, v0 + (v1 - v0) * a) } else { self.eval(u0 + (u1 - u0) * a, v0 + (v1 - v0) * t) };
        let mut total = 0.0;
        for i in 0..5 {
            let a = (i as f64 + 0.5) / 5.0;
            let mut prev = at(0.0, a);
            for k in 1..=16 {
                let cur = at(k as f64 / 16.0, a);
                total += ((cur[0] - prev[0]).powi(2) + (cur[1] - prev[1]).powi(2) + (cur[2] - prev[2]).powi(2)).sqrt();
                prev = cur;
            }
        }
        let range = if d == 0 { u1 - u0 } else { v1 - v0 };
        (total / 5.0 / range.max(1e-300)).max(1e-9)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilinear_patch_evaluates_and_inverts() {
        let s = Surface {
            degree: [1, 1],
            count: [2, 2],
            points: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 10.0, 0.0, 1.0], [10.0, 0.0, 0.0, 1.0], [10.0, 10.0, 5.0, 1.0]],
            knots: [vec![0.0, 0.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
            closed: [false, false],
        };
        let p = s.eval(0.5, 0.25);
        assert!((p[0] - 5.0).abs() < 1e-12 && (p[1] - 2.5).abs() < 1e-12 && (p[2] - 0.625).abs() < 1e-12, "{p:?}");
        let (uv, err) = s.invert(p);
        assert!(err < 1e-6 && (uv[0] - 0.5).abs() < 1e-5 && (uv[1] - 0.25).abs() < 1e-5, "{uv:?} {err}");
    }

    #[test]
    fn rational_quarter_circle() {
        // Degree-2 rational arc in u (radius 10), extruded linearly in v.
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let row = |x: f64, y: f64, wt: f64| [[x * wt, y * wt, 0.0, wt], [x * wt, y * wt, 5.0 * wt, wt]];
        let mut points = Vec::new();
        for r in [row(10.0, 0.0, 1.0), row(10.0, 10.0, w), row(0.0, 10.0, 1.0)] {
            points.extend(r);
        }
        let s = Surface {
            degree: [2, 1],
            count: [3, 2],
            points,
            knots: [vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], vec![0.0, 0.0, 1.0, 1.0]],
            closed: [false, false],
        };
        for t in [0.1, 0.5, 0.9] {
            let p = s.eval(t, 0.5);
            assert!(((p[0] * p[0] + p[1] * p[1]).sqrt() - 10.0).abs() < 1e-9, "{p:?}");
            assert!((p[2] - 2.5).abs() < 1e-12);
        }
    }
}
