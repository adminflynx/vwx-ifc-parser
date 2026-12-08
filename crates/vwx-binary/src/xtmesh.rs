//! Triangulation of a Parasolid body (see [`crate::parasolid`]) into a mesh in
//! Vectorworks millimetres.
//!
//! Edges are sampled once and shared by both faces, so the mesh is closed
//! where the body is. Lines and circles are sampled exactly; other curves
//! (B-curves, intersection and surface curves) take the matching wireframe
//! polyline of the solid cache. Each face is triangulated in the parameter
//! plane of its surface: plane projection, or (angle, height) unrolled for
//! cylinders, cones, spheres and tori; other surfaces are projected on the
//! plane of their outer loop.

use crate::parasolid::{types::*, Node, Xt, MM_PER_UNIT};
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

type P3 = [f64; 3];
type P2 = [f64; 2];

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: P3, b: P3) -> P3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: P3, s: f64) -> P3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(a: P3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P3) -> P3 {
    let n = norm(a);
    if n > 0.0 {
        scale(a, 1.0 / n)
    } else {
        a
    }
}
fn dist(a: P3, b: P3) -> f64 {
    norm(sub(a, b))
}

/// Largest angle step for sampling circles and arcs.
const STEP: f64 = PI / 12.0;
/// Endpoint tolerance when matching cache polylines, in mm.
const TOL: f64 = 1e-3;

/// Mesh output.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<P3>,
    pub triangles: Vec<[u32; 3]>,
    /// Triangles of each Parasolid face: (face node index, range in `triangles`).
    pub faces: Vec<(u16, std::ops::Range<usize>)>,
}

struct Builder<'a> {
    xt: &'a Xt,
    polylines: &'a [Vec<P3>],
    used: Vec<bool>,
    mesh: Mesh,
    vertex_ids: HashMap<u16, u32>,
    /// Samples of each edge in the direction of its own fin, as mesh indices.
    edge_samples: HashMap<u16, Vec<u32>>,
}

/// Triangulate every face of the transmit file. `polylines` are the cache
/// wireframe polylines (mm) used for curves without an exact sampler.
pub fn tessellate(xt: &Xt, polylines: &[Vec<P3>]) -> Mesh {
    let mut b = Builder {
        xt,
        polylines,
        used: vec![false; polylines.len()],
        mesh: Mesh::default(),
        vertex_ids: HashMap::new(),
        edge_samples: HashMap::new(),
    };
    let mut faces: Vec<&Node> = xt.of_type(FACE).collect();
    faces.sort_by_key(|f| f.index);
    for f in faces {
        b.face(f);
    }
    b.mesh
}

impl<'a> Builder<'a> {
    fn point_of_vertex(&self, v: Option<u16>) -> Option<P3> {
        let v = self.xt.node(v)?;
        let p = self.xt.node(v.ptr("point"))?.vector("pvec")?;
        Some(scale(p, MM_PER_UNIT))
    }

    fn push(&mut self, p: P3) -> u32 {
        self.mesh.vertices.push(p);
        (self.mesh.vertices.len() - 1) as u32
    }

    fn vertex_id(&mut self, v: Option<u16>) -> Option<u32> {
        let v = v?;
        if let Some(&id) = self.vertex_ids.get(&v) {
            return Some(id);
        }
        let p = self.point_of_vertex(Some(v))?;
        let id = self.push(p);
        self.vertex_ids.insert(v, id);
        Some(id)
    }

    /// Mesh indices along `fin`, from its start vertex to its end vertex
    /// (both included; for a closed edge the first and last are equal).
    fn fin_samples(&mut self, fin: &Node) -> Option<Vec<u32>> {
        let edge_ix = fin.ptr("edge")?;
        let edge = self.xt.node(Some(edge_ix))?;
        let own = edge.ptr("fin") == Some(fin.index);
        let samples = match self.edge_samples.get(&edge_ix) {
            Some(s) => s.clone(),
            None => {
                // Sample in the direction of the edge's own fin.
                let own_fin = if own {
                    fin
                } else {
                    self.xt.node(edge.ptr("fin")).unwrap_or(fin)
                };
                let s = self.sample_fin(own_fin, edge)?;
                self.edge_samples.insert(edge_ix, s.clone());
                s
            }
        };
        let flip = !own && self.xt.node(edge.ptr("fin")).is_some();
        Some(if flip {
            samples.into_iter().rev().collect()
        } else {
            samples
        })
    }

    fn sample_fin(&mut self, fin: &Node, edge: &Node) -> Option<Vec<u32>> {
        // The fin runs from the vertex of the fin before it to its own vertex.
        let end_v = fin.ptr("vertex");
        let start_v = self
            .xt
            .node(fin.ptr("backward"))
            .and_then(|b| b.ptr("vertex"))
            .or_else(|| self.xt.node(fin.ptr("other")).and_then(|o| o.ptr("vertex")));
        let start = self.point_of_vertex(start_v);
        let end = self.point_of_vertex(end_v);
        let curve = self
            .xt
            .node(edge.ptr("curve"))
            .or_else(|| self.xt.node(fin.ptr("curve")));
        let forward = !fin.reversed();
        let inner = curve
            .and_then(|c| self.sample_curve(c, start, end, forward))
            .unwrap_or_default();
        let a = match self.vertex_id(start_v) {
            Some(a) => a,
            None => {
                // Ring edge without vertices: a closed curve.
                if inner.len() < 3 {
                    return None;
                }
                let first = self.push(inner[0]);
                let mut out = vec![first];
                for &p in &inner[1..inner.len() - 1] {
                    out.push(self.push(p));
                }
                out.push(first);
                return Some(out);
            }
        };
        let z = self.vertex_id(end_v).unwrap_or(a);
        let mut out = vec![a];
        if inner.len() > 2 {
            for &p in &inner[1..inner.len() - 1] {
                out.push(self.push(p));
            }
        }
        out.push(z);
        Some(out)
    }

    /// Points along `curve` from `start` to `end` (both included), going with
    /// the curve when `forward`.
    fn sample_curve(
        &mut self,
        c: &Node,
        start: Option<P3>,
        end: Option<P3>,
        forward: bool,
    ) -> Option<Vec<P3>> {
        let forward = forward != c.reversed();
        match c.node_type {
            LINE => Some(vec![start?, end?]),
            CIRCLE | ELLIPSE => {
                let centre = scale(c.vector("centre")?, MM_PER_UNIT);
                let normal = unit(c.vector("normal")?);
                let x = unit(c.vector("x_axis")?);
                let y = cross(normal, x);
                let (ra, rb) = if c.node_type == CIRCLE {
                    let r = c.real("radius")? * MM_PER_UNIT;
                    (r, r)
                } else {
                    (
                        c.real("major_radius")? * MM_PER_UNIT,
                        c.real("minor_radius")? * MM_PER_UNIT,
                    )
                };
                let angle = |p: P3| {
                    let v = sub(p, centre);
                    (dot(v, y) / rb).atan2(dot(v, x) / ra)
                };
                let t0 = start.map(angle).unwrap_or(0.0);
                let t1 = end.map(angle).unwrap_or(t0);
                let mut sweep = if forward {
                    (t1 - t0).rem_euclid(TAU)
                } else {
                    -(t0 - t1).rem_euclid(TAU)
                };
                if sweep.abs() < 1e-9 {
                    sweep = if forward { TAU } else { -TAU };
                }
                let n = ((sweep.abs() / STEP).ceil() as usize).max(1);
                let at = |t: f64| add(centre, add(scale(x, ra * t.cos()), scale(y, rb * t.sin())));
                let mut pts: Vec<P3> = (0..=n)
                    .map(|i| at(t0 + sweep * i as f64 / n as f64))
                    .collect();
                if let Some(s) = start {
                    pts[0] = s;
                }
                if let Some(e) = end.or(start) {
                    pts[n] = e;
                }
                Some(pts)
            }
            TRIMMED_CURVE => {
                let basis = self.xt.node(c.ptr("basis_curve"))?;
                // The trim points stand in for missing vertices.
                let s = start.or_else(|| c.vector("point_1").map(|p| scale(p, MM_PER_UNIT)));
                let e = end.or_else(|| c.vector("point_2").map(|p| scale(p, MM_PER_UNIT)));
                // The basis applies its own sense on top of this one's.
                self.sample_curve(basis, s, e, forward)
            }
            _ => self.cached_polyline(start?, end?),
        }
    }

    /// The cache polyline joining `start` and `end`, oriented from `start`.
    fn cached_polyline(&mut self, start: P3, end: P3) -> Option<Vec<P3>> {
        let mut best = None;
        for (i, pl) in self.polylines.iter().enumerate() {
            let (Some(&a), Some(&z)) = (pl.first(), pl.last()) else {
                continue;
            };
            let dir = if dist(a, start) < TOL && dist(z, end) < TOL {
                true
            } else if dist(a, end) < TOL && dist(z, start) < TOL {
                false
            } else {
                continue;
            };
            best = Some((i, dir));
            if !self.used[i] {
                break;
            }
        }
        let (i, dir) = best?;
        self.used[i] = true;
        let mut pts = self.polylines[i].clone();
        if !dir {
            pts.reverse();
        }
        Some(pts)
    }

    fn face(&mut self, face: &Node) {
        // Loops as lists of mesh indices (closing point not repeated).
        let mut loops: Vec<Vec<u32>> = Vec::new();
        let mut lp = face.ptr("loop");
        let mut guard = 0;
        while let Some(l) = self.xt.node(lp) {
            guard += 1;
            if guard > 10_000 {
                break;
            }
            let mut ring = Vec::new();
            let first = l.ptr("fin");
            let mut f = first;
            let mut steps = 0;
            while let Some(fin) = self.xt.node(f) {
                if let Some(s) = self.fin_samples(fin) {
                    ring.extend_from_slice(&s[..s.len() - 1]);
                }
                f = fin.ptr("forward");
                steps += 1;
                if f == first || steps > 100_000 {
                    break;
                }
            }
            if ring.len() >= 2 {
                loops.push(ring);
            }
            lp = l.ptr("next");
        }
        if loops.is_empty() {
            return;
        }
        let surface = self.xt.node(face.ptr("surface"));
        // Face normal against the surface's own: loops run anticlockwise
        // about the face normal.
        let same_normal = face.reversed() == surface.is_some_and(|s| s.reversed());
        let tris = surface
            .and_then(|s| self.triangulate_on(s, &loops, same_normal))
            .or_else(|| self.loft(&loops))
            .unwrap_or_else(|| self.triangulate_projected(&loops));
        let start = self.mesh.triangles.len();
        self.mesh.triangles.extend(tris);
        self.mesh
            .faces
            .push((face.index, start..self.mesh.triangles.len()));
    }

    /// A tube-like face (swept or B-spline surface between two separate
    /// rings): stitch the rings by arc length.
    fn loft(&self, loops: &[Vec<u32>]) -> Option<Vec<[u32; 3]>> {
        let [a, b] = loops else { return None };
        let v = &self.mesh.vertices;
        let centroid = |r: &[u32]| {
            let s = r.iter().fold([0.0; 3], |acc, &i| add(acc, v[i as usize]));
            scale(s, 1.0 / r.len() as f64)
        };
        let (ca, cb) = (centroid(a), centroid(b));
        let size = |r: &[u32], c: P3| {
            r.iter().map(|&i| dist(v[i as usize], c)).sum::<f64>() / r.len() as f64
        };
        // Concentric rings (a flat annulus) are left to the projection.
        if dist(ca, cb) < 0.5 * (size(a, ca) + size(b, cb)) / 2.0 || a.len() < 2 || b.len() < 2 {
            return None;
        }
        let params = |r: &[u32]| {
            let mut t = vec![0.0];
            for k in 0..r.len() {
                let d = dist(v[r[k] as usize], v[r[(k + 1) % r.len()] as usize]);
                t.push(t[k] + d);
            }
            let total = t[r.len()].max(1e-12);
            t.iter().map(|x| x / total).collect::<Vec<f64>>()
        };
        // Run b the same way as a (normally its reverse), starting next to
        // a's start; keep the direction that pairs the rings most closely.
        let ta = params(a);
        let aligned = |reverse: bool| {
            let mut b: Vec<u32> = if reverse {
                b.iter().rev().copied().collect()
            } else {
                b.clone()
            };
            let near = |i: usize| dist(v[b[i] as usize], v[a[0] as usize]);
            let start = (0..b.len())
                .min_by(|&i, &k| near(i).total_cmp(&near(k)))
                .unwrap_or(0);
            b.rotate_left(start);
            let tb = params(&b);
            let cost: f64 = (0..a.len())
                .map(|i| {
                    let j = tb.partition_point(|&t| t < ta[i]).min(b.len() - 1);
                    dist(v[a[i] as usize], v[b[j] as usize])
                })
                .sum();
            (cost, b)
        };
        let (forward, backward) = (aligned(false), aligned(true));
        let b = if backward.0 <= forward.0 {
            backward.1
        } else {
            forward.1
        };
        let tb = params(&b);
        let (na, nb) = (a.len(), b.len());
        let mut tris = Vec::with_capacity(na + nb);
        let (mut i, mut j) = (0, 0);
        while i < na || j < nb {
            let advance_a = j == nb || (i < na && ta[i + 1] <= tb[j + 1]);
            if advance_a {
                tris.push([a[i], a[(i + 1) % na], b[j % nb]]);
                i += 1;
            } else {
                tris.push([a[i % na], b[(j + 1) % nb], b[j]]);
                j += 1;
            }
        }
        Some(tris)
    }

    /// Projection on the plane of the largest loop (Newell normal).
    fn triangulate_projected(&self, loops: &[Vec<u32>]) -> Vec<[u32; 3]> {
        let v = &self.mesh.vertices;
        let mut n = [0.0; 3];
        for ring in loops {
            for (i, &a) in ring.iter().enumerate() {
                let p = v[a as usize];
                let q = v[ring[(i + 1) % ring.len()] as usize];
                n[0] += (p[1] - q[1]) * (p[2] + q[2]);
                n[1] += (p[2] - q[2]) * (p[0] + q[0]);
                n[2] += (p[0] - q[0]) * (p[1] + q[1]);
            }
        }
        let n = unit(n);
        if norm(n) == 0.0 {
            return Vec::new();
        }
        let x = unit(if n[0].abs() < 0.9 {
            cross([1.0, 0.0, 0.0], n)
        } else {
            cross([0.0, 1.0, 0.0], n)
        });
        let y = cross(n, x);
        let uv = |i: u32| {
            let p = v[i as usize];
            [dot(p, x), dot(p, y)]
        };
        let rings: Vec<Vec<(P2, u32)>> = loops
            .iter()
            .map(|r| r.iter().map(|&i| (uv(i), i)).collect())
            .collect();
        triangulate_rings(rings, false)
    }

    fn triangulate_on(
        &mut self,
        s: &Node,
        loops: &[Vec<u32>],
        same_normal: bool,
    ) -> Option<Vec<[u32; 3]>> {
        let v = self.mesh.vertices.clone();
        match s.node_type {
            PLANE => {
                let o = scale(s.vector("pvec")?, MM_PER_UNIT);
                let n = unit(s.vector("normal")?);
                let x = unit(s.vector("x_axis")?);
                let y = cross(n, x);
                let rings = loops
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|&i| {
                                let d = sub(v[i as usize], o);
                                ([dot(d, x), dot(d, y)], i)
                            })
                            .collect()
                    })
                    .collect();
                Some(triangulate_rings(rings, false))
            }
            CYLINDER | CONE | SPHERE | TORUS => {
                let centre = scale(
                    s.vector(if s.node_type == CYLINDER || s.node_type == CONE {
                        "pvec"
                    } else {
                        "centre"
                    })?,
                    MM_PER_UNIT,
                );
                let axis = unit(s.vector("axis")?);
                let x = unit(s.vector("x_axis")?);
                let y = cross(axis, x);
                let (radius, minor) = match s.node_type {
                    TORUS => (s.real("major_radius")?, s.real("minor_radius")?),
                    _ => (s.real("radius")?, 0.0),
                };
                let (radius, minor) = (radius * MM_PER_UNIT, minor * MM_PER_UNIT);
                let r_u = radius.max(1e-6);
                let t = s.node_type;
                let height = move |p: P3| -> f64 {
                    let d = sub(p, centre);
                    let h = dot(d, axis);
                    match t {
                        SPHERE => (h / radius).clamp(-1.0, 1.0).asin() * radius,
                        TORUS => {
                            let rho = (dot(d, x).powi(2) + dot(d, y).powi(2)).sqrt() - radius;
                            h.atan2(rho) * minor
                        }
                        _ => h,
                    }
                };
                let angle = |p: P3| {
                    let d = sub(p, centre);
                    dot(d, y).atan2(dot(d, x))
                };
                let mut params: Vec<Vec<(f64, f64, u32)>> = loops
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|&i| (angle(v[i as usize]), height(v[i as usize]), i))
                            .collect()
                    })
                    .collect();
                // A torus is periodic both ways: the tube angle is made
                // continuous too, and becomes the unrolled direction when the
                // loops wind around the tube instead of around the axis.
                let mut swapped = false;
                let mut r_u = r_u;
                if t == TORUS && minor > 0.0 {
                    let reference = params
                        .first()
                        .and_then(|r| r.first())
                        .map_or(0.0, |p| p.1 / minor);
                    let mut tube_winds = false;
                    let mut axis_winds = false;
                    for r in &mut params {
                        let Some(&(a0, _, _)) = r.first() else {
                            continue;
                        };
                        let mut prev_phi = reference;
                        let mut prev_th = a0;
                        let mut first = true;
                        for p in r.iter_mut() {
                            let mut d = p.1 / minor - prev_phi;
                            d -= TAU * (d / TAU).round();
                            prev_phi = if first { reference + d } else { prev_phi + d };
                            let mut e = p.0 - prev_th;
                            e -= TAU * (e / TAU).round();
                            prev_th += e;
                            first = false;
                            *p = (prev_th, prev_phi, p.2);
                        }
                        // The angles run on along the loop, so a loop that
                        // winds ends about a turn from where it started.
                        let (a, z) = (r[0], r[r.len() - 1]);
                        tube_winds |= (z.1 - a.1).abs() > PI;
                        axis_winds |= (z.0 - a.0).abs() > PI;
                    }
                    if tube_winds && !axis_winds {
                        swapped = true;
                        for r in &mut params {
                            for p in r.iter_mut() {
                                *p = (p.1, p.0 * radius, p.2);
                            }
                        }
                        r_u = minor;
                    } else {
                        for r in &mut params {
                            for p in r.iter_mut() {
                                p.1 *= minor;
                            }
                        }
                    }
                }
                let (mut open, mut rings) = unroll(&params, r_u);
                let period = TAU * r_u;
                match rings.len() {
                    0 => {}
                    2 => open.push(join_two(rings, period)?),
                    1 => {
                        // A cap closing at a pole (cone apex, sphere pole).
                        let (w, ring) = rings.remove(0);
                        let (pole, pole_h) = match t {
                            CONE => {
                                let sin = s.real("sin_half_angle")?;
                                let cos = s.real("cos_half_angle")?;
                                if sin.abs() < 1e-12 {
                                    return None;
                                }
                                let h = -radius * cos / sin;
                                (add(centre, scale(axis, h)), h)
                            }
                            SPHERE => {
                                let up = (w > 0) == same_normal;
                                let h = if up { radius } else { -radius };
                                (
                                    add(centre, scale(axis, h)),
                                    height(add(centre, scale(axis, h))),
                                )
                            }
                            _ => return None,
                        };
                        let pole_id = self.push(pole);
                        open.push(join_pole(ring, w, pole_id, pole_h, period));
                    }
                    _ => return None,
                }
                let tris = triangulate_rings_uv(open, true);
                // Point at unrolled (angle * r_u, height).
                let ring = move |th: f64| add(scale(x, th.cos()), scale(y, th.sin()));
                let eval = move |q: P2| -> P3 {
                    let th = q[0] / r_u;
                    match t {
                        CYLINDER => add(add(centre, scale(ring(th), radius)), scale(axis, q[1])),
                        SPHERE => {
                            let lat = q[1] / radius;
                            add(
                                centre,
                                add(
                                    scale(ring(th), radius * lat.cos()),
                                    scale(axis, radius * lat.sin()),
                                ),
                            )
                        }
                        _ => {
                            let (th, phi) = if swapped {
                                (q[1] / radius, q[0] / minor)
                            } else {
                                (th, q[1] / minor)
                            };
                            add(
                                centre,
                                add(
                                    scale(ring(th), radius + minor * phi.cos()),
                                    scale(axis, minor * phi.sin()),
                                ),
                            )
                        }
                    }
                };
                if t == CONE {
                    return Some(tris.into_iter().map(|tr| tr.map(|p| p.1)).collect());
                }
                Some(self.refine(tris, &eval))
            }
            B_SURFACE | SWEPT_SURF | OFFSET_SURF => self.triangulate_bspline(s, loops),
            _ => None,
        }
    }

    /// B-spline face: invert every loop point onto the surface and
    /// triangulate in its parameter plane (unrolled when closed).
    fn triangulate_bspline(&mut self, s: &Node, loops: &[Vec<u32>]) -> Option<Vec<[u32; 3]>> {
        let v = &self.mesh.vertices.clone();
        let candidates: Vec<crate::nurbs::Surface> = match s.node_type {
            SWEPT_SURF => {
                // Sweep range: the extent of the face along the sweep, padded.
                let dir = unit(s.vector("sweep")?);
                let along = loops.iter().flatten().map(|&i| dot(v[i as usize], dir));
                let (lo, hi) = along.fold((f64::MAX, f64::MIN), |(a, b), t| (a.min(t), b.max(t)));
                swept_surfaces(self.xt, s, lo, hi)?
            }
            OFFSET_SURF => offset_surfaces(self.xt, s)?,
            _ => [true, false]
                .into_iter()
                .filter_map(|h| crate::nurbs::Surface::from_node(self.xt, s, h))
                .collect(),
        };
        let surface = candidates
            .into_iter()
            .map(|surf| {
                let worst = loops
                    .iter()
                    .flatten()
                    .step_by(7)
                    .map(|&i| surf.invert(v[i as usize]).1)
                    .fold(0.0, f64::max);
                (worst, surf)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?
            .1;
        let uv: Vec<Vec<([f64; 2], f64, u32)>> = loops
            .iter()
            .map(|r| {
                let mut prev = None;
                r.iter()
                    .map(|&i| {
                        let (uv, e) = surface.invert_near(v[i as usize], prev);
                        prev = Some(uv);
                        (uv, e, i)
                    })
                    .collect()
            })
            .collect();
        // Every loop point must lie on the surface.
        let size = loops
            .iter()
            .flatten()
            .map(|&i| norm(sub(v[i as usize], v[loops[0][0] as usize])))
            .fold(0.0, f64::max);
        if uv.iter().flatten().any(|p| p.1 > 0.5 + 1e-3 * size) {
            return None;
        }
        // The curved (or closed) direction becomes the first coordinate.
        let first = if surface.closed[1] && !surface.closed[0]
            || (!surface.closed[0] && surface.degree[1] > surface.degree[0])
        {
            1
        } else {
            0
        };
        let other = 1 - first;
        let (su, sv) = (surface.speed(first), surface.speed(other));
        if surface.closed[first] {
            let (lo, hi) = surface.domain(first);
            let period = hi - lo;
            let r_u = su * period / TAU;
            let params: Vec<Vec<(f64, f64, u32)>> = uv
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|(p, _, i)| ((p[first] - lo) / period * TAU, p[other] * sv, *i))
                        .collect()
                })
                .collect();
            let (mut open, rings) = unroll(&params, r_u);
            match rings.len() {
                0 => {}
                2 => open.push(join_two(rings, TAU * r_u)?),
                _ => return None,
            }
            let tris = triangulate_rings_uv(open, true);
            let eval = |q: P2| {
                let mut p = [0.0; 2];
                p[first] = lo + (q[0] / r_u).rem_euclid(TAU) / TAU * period;
                p[other] = q[1] / sv;
                surface.eval(p[0], p[1])
            };
            return Some(self.refine(tris, &eval));
        }
        let rings = uv
            .iter()
            .map(|r| {
                r.iter()
                    .map(|(p, _, i)| ([p[first] * su, p[other] * sv], *i))
                    .collect()
            })
            .collect();
        let tris = triangulate_rings_uv(rings, true);
        let eval = |q: P2| {
            let mut p = [0.0; 2];
            p[first] = q[0] / su;
            p[other] = q[1] / sv;
            surface.eval(p[0], p[1])
        };
        Some(self.refine(tris, &eval))
    }
}

impl Builder<'_> {
    /// Split interior edges (and fully bounded triangles) whose midpoint
    /// strays from the surface, adding surface points. Boundary edges are
    /// never split, so the faces still share their edges exactly.
    fn refine(&mut self, tris: Vec<[(P2, u32); 3]>, eval: &dyn Fn(P2) -> P3) -> Vec<[u32; 3]> {
        // Local vertices: one per (mesh vertex, 2D position); seam copies stay apart.
        let mut uv: Vec<P2> = Vec::new();
        let mut gid: Vec<u32> = Vec::new();
        let mut index: HashMap<(u32, i64, i64), usize> = HashMap::new();
        let mut local = |p: (P2, u32)| {
            let key = (
                p.1,
                (p.0[0] * 1e4).round() as i64,
                (p.0[1] * 1e4).round() as i64,
            );
            *index.entry(key).or_insert_with(|| {
                uv.push(p.0);
                gid.push(p.1);
                uv.len() - 1
            })
        };
        let mut t: Vec<[usize; 3]> = tris.into_iter().map(|tr| tr.map(&mut local)).collect();
        let budget = t.len() * 6 + 400;
        let pos = |gid: &[u32], k: usize, v: &[P3]| v[gid[k] as usize];
        let tol = |len: f64| 0.05 + 0.01 * len;
        for _round in 0..10 {
            let mut edges: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
            for (ti, tr) in t.iter().enumerate() {
                for k in 0..3 {
                    let (a, b) = (tr[k], tr[(k + 1) % 3]);
                    edges.entry((a.min(b), a.max(b))).or_default().push(ti);
                }
            }
            let mut cand: Vec<(f64, (usize, usize))> = Vec::new();
            for (&(a, b), ts) in &edges {
                if ts.len() != 2 {
                    continue;
                }
                let (pa, pb) = (
                    pos(&gid, a, &self.mesh.vertices),
                    pos(&gid, b, &self.mesh.vertices),
                );
                let mid = eval([(uv[a][0] + uv[b][0]) / 2.0, (uv[a][1] + uv[b][1]) / 2.0]);
                let dev = dist(mid, scale(add(pa, pb), 0.5));
                if dev > tol(dist(pa, pb)) {
                    cand.push((dev, (a, b)));
                }
            }
            // Triangles bounded only by face edges get a centre point.
            let mut centres = Vec::new();
            for (ti, tr) in t.iter().enumerate() {
                let all_boundary = (0..3).all(|k| {
                    let (a, b) = (tr[k], tr[(k + 1) % 3]);
                    edges[&(a.min(b), a.max(b))].len() < 2
                });
                if !all_boundary {
                    continue;
                }
                let c2 = [
                    (uv[tr[0]][0] + uv[tr[1]][0] + uv[tr[2]][0]) / 3.0,
                    (uv[tr[0]][1] + uv[tr[1]][1] + uv[tr[2]][1]) / 3.0,
                ];
                let p: Vec<P3> = tr
                    .iter()
                    .map(|&k| pos(&gid, k, &self.mesh.vertices))
                    .collect();
                let flat = scale(add(add(p[0], p[1]), p[2]), 1.0 / 3.0);
                let size = dist(p[0], p[1]).max(dist(p[1], p[2])).max(dist(p[2], p[0]));
                let c3 = eval(c2);
                if dist(c3, flat) > tol(size) {
                    centres.push((ti, c2, c3));
                }
            }
            if (cand.is_empty() && centres.is_empty()) || t.len() > budget {
                break;
            }
            // By deviation, then by edge: `edges` is a HashMap whose order
            // changes from one process to the next, and the same file has to
            // give the same mesh.
            cand.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)));
            let mut touched = vec![false; t.len()];
            let mut extra: Vec<[usize; 3]> = Vec::new();
            for (ti, c2, c3) in centres {
                touched[ti] = true;
                let m = uv.len();
                uv.push(c2);
                gid.push(self.push(c3));
                let [a, b, c] = t[ti];
                t[ti] = [a, b, m];
                extra.push([b, c, m]);
                extra.push([c, a, m]);
            }
            for (_, (a, b)) in cand {
                let ts = &edges[&(a, b)];
                if ts.iter().any(|&k| touched[k]) {
                    continue;
                }
                let mid2 = [(uv[a][0] + uv[b][0]) / 2.0, (uv[a][1] + uv[b][1]) / 2.0];
                let m = uv.len();
                uv.push(mid2);
                gid.push(self.push(eval(mid2)));
                for &k in ts {
                    touched[k] = true;
                    // Rotate so the split edge comes first: [x, y, z] with {x, y} = {a, b}.
                    let tr = t[k];
                    let r = (0..3).find(|&r| {
                        let (x, y) = (tr[r], tr[(r + 1) % 3]);
                        (x == a && y == b) || (x == b && y == a)
                    });
                    let Some(r) = r else { continue };
                    let (x, y, z) = (tr[r], tr[(r + 1) % 3], tr[(r + 2) % 3]);
                    t[k] = [x, m, z];
                    extra.push([m, y, z]);
                }
            }
            t.extend(extra);
        }
        t.into_iter()
            .map(|tr| tr.map(|k| gid[k]))
            .filter(|tr| tr[0] != tr[1] && tr[1] != tr[2] && tr[0] != tr[2])
            .collect()
    }
}

/// Unroll loops around a periodic direction: `(angle, height, vertex)` per
/// point becomes `([angle * r_u, height], vertex)` with the angle continuous
/// along each loop. Loops that wind around (rings) are returned apart with
/// their winding.
#[allow(clippy::type_complexity)]
fn unroll(
    loops: &[Vec<(f64, f64, u32)>],
    r_u: f64,
) -> (Vec<Vec<(P2, u32)>>, Vec<(i32, Vec<(P2, u32)>)>) {
    let mut open = Vec::new();
    let mut rings = Vec::new();
    for r in loops {
        let Some(&(first, _, _)) = r.first() else {
            continue;
        };
        let mut pts = Vec::with_capacity(r.len());
        let mut prev = first;
        for &(a, h, i) in r {
            let mut d = a - prev;
            d -= TAU * (d / TAU).round();
            prev += d;
            pts.push(([prev * r_u, h], i));
        }
        let mut close = first - prev;
        close -= TAU * (close / TAU).round();
        match ((prev + close - first) / TAU).round() as i32 {
            0 => open.push(pts),
            w => rings.push((w, pts)),
        }
    }
    (open, rings)
}

/// Two rings of opposite winding joined into one polygon.
fn join_two(mut rings: Vec<(i32, Vec<(P2, u32)>)>, period: f64) -> Option<Vec<(P2, u32)>> {
    let (mut a, mut b) = (rings.remove(0), rings.remove(0));
    if a.0 < 0 {
        std::mem::swap(&mut a, &mut b);
    }
    (a.0 == 1 && b.0 == -1).then(|| join_rings(a.1, b.1, period))
}

/// One polygon from two rings around a periodic direction: `a` going +u over
/// one period, `b` going -u. They are cut along a seam and joined.
fn join_rings(a: Vec<(P2, u32)>, b: Vec<(P2, u32)>, period: f64) -> Vec<(P2, u32)> {
    let mut out = a.clone();
    let a0 = a[0];
    out.push(([a0.0[0] + period, a0.0[1]], a0.1));
    // Start b at the point nearest the seam, shifted to just past it.
    let target = a0.0[0] + period;
    let j = (0..b.len())
        .min_by(|&i, &k| {
            let di = (b[i].0[0] - target)
                .rem_euclid(period)
                .min((target - b[i].0[0]).rem_euclid(period));
            let dk = (b[k].0[0] - target)
                .rem_euclid(period)
                .min((target - b[k].0[0]).rem_euclid(period));
            di.total_cmp(&dk)
        })
        .unwrap_or(0);
    let shift = period * ((target - b[j].0[0]) / period).round();
    let mut ring: Vec<(P2, u32)> = (0..b.len()).map(|k| b[(j + k) % b.len()]).collect();
    // Re-unroll from the start point so the ring is continuous.
    let base = ring[0].0[0];
    let mut prev = base;
    for p in ring.iter_mut() {
        let mut d = p.0[0] - prev;
        // b points are already continuous except at the original wrap.
        if d.abs() > period / 2.0 {
            d -= period * (d / period).round();
        }
        prev += d;
        p.0[0] = prev;
    }
    for p in &ring {
        out.push(([p.0[0] + shift, p.0[1]], p.1));
    }
    let first = ring[0];
    out.push(([first.0[0] + shift - period, first.0[1]], first.1));
    out
}

/// One polygon from a ring around a periodic direction and a pole.
fn join_pole(ring: Vec<(P2, u32)>, w: i32, pole: u32, pole_h: f64, period: f64) -> Vec<(P2, u32)> {
    let mut out = ring.clone();
    let r0 = ring[0];
    let end = r0.0[0] + period * w as f64;
    out.push(([end, r0.0[1]], r0.1));
    out.push(([end, pole_h], pole));
    out.push(([r0.0[0], pole_h], pole));
    out
}

fn area(r: &[(P2, u32)]) -> f64 {
    let mut a = 0.0;
    for i in 0..r.len() {
        let p = r[i].0;
        let q = r[(i + 1) % r.len()].0;
        a += p[0] * q[1] - q[0] * p[1];
    }
    a / 2.0
}

/// Triangulate an outer ring with holes (the largest ring is the outer one).
/// Triangles follow the winding of the outer ring as given.
fn triangulate_rings(rings: Vec<Vec<(P2, u32)>>, narrow: bool) -> Vec<[u32; 3]> {
    triangulate_rings_uv(rings, narrow)
        .into_iter()
        .map(|t| t.map(|p| p.1))
        .collect()
}

/// Like [`triangulate_rings`], keeping the 2D position of every corner.
fn triangulate_rings_uv(mut rings: Vec<Vec<(P2, u32)>>, narrow: bool) -> Vec<[(P2, u32); 3]> {
    rings.retain(|r| r.len() >= 3);
    if rings.is_empty() {
        return Vec::new();
    }
    let outer_ix = (0..rings.len())
        .max_by(|&a, &b| area(&rings[a]).abs().total_cmp(&area(&rings[b]).abs()))
        .unwrap();
    let mut outer = rings.swap_remove(outer_ix);
    let ccw = area(&outer) > 0.0;
    if !ccw {
        outer.reverse();
    }
    for h in &mut rings {
        if area(h) > 0.0 {
            h.reverse();
        }
    }
    // Bridge holes, rightmost first.
    rings.sort_by(|a, b| max_x(b).total_cmp(&max_x(a)));
    for h in rings {
        outer = bridge(outer, &h);
    }
    let mut tris = ear_clip(outer, narrow);
    if !ccw {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    tris
}

fn max_x(r: &[(P2, u32)]) -> f64 {
    r.iter().map(|p| p.0[0]).fold(f64::MIN, f64::max)
}

fn segments_cross(a: P2, b: P2, c: P2, d: P2) -> bool {
    let o = |p: P2, q: P2, r: P2| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let (d1, d2, d3, d4) = (o(c, d, a), o(c, d, b), o(a, b, c), o(a, b, d));
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

/// Splice `hole` into `outer` through the shortest visible bridge.
fn bridge(outer: Vec<(P2, u32)>, hole: &[(P2, u32)]) -> Vec<(P2, u32)> {
    let hi = (0..hole.len())
        .max_by(|&a, &b| hole[a].0[0].total_cmp(&hole[b].0[0]))
        .unwrap();
    let m = hole[hi].0;
    let blocked = |p: P2| {
        let edges = outer
            .iter()
            .zip(outer.iter().cycle().skip(1))
            .chain(hole.iter().zip(hole.iter().cycle().skip(1)));
        edges
            .take(outer.len() + hole.len())
            .any(|(a, b)| segments_cross(m, p, a.0, b.0))
    };
    let mut order: Vec<usize> = (0..outer.len()).collect();
    let d2 = |p: P2| (p[0] - m[0]).powi(2) + (p[1] - m[1]).powi(2);
    order.sort_by(|&a, &b| d2(outer[a].0).total_cmp(&d2(outer[b].0)));
    let oi = order
        .iter()
        .copied()
        .find(|&i| !blocked(outer[i].0))
        .unwrap_or(order[0]);
    let mut out = Vec::with_capacity(outer.len() + hole.len() + 2);
    out.extend_from_slice(&outer[..=oi]);
    for k in 0..=hole.len() {
        out.push(hole[(hi + k) % hole.len()]);
    }
    out.push(outer[oi]);
    out.extend_from_slice(&outer[oi + 1..]);
    out
}

/// Ear clipping of a counter-clockwise polygon. On unrolled surfaces
/// (`narrow`) the ear spanning the least u is cut first, so triangles stay
/// within a few sampling steps of angle and follow the surface.
fn ear_clip(mut poly: Vec<(P2, u32)>, narrow: bool) -> Vec<[(P2, u32); 3]> {
    let mut tris = Vec::new();
    let cross2 =
        |a: P2, b: P2, c: P2| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let inside = |p: P2, a: P2, b: P2, c: P2| {
        cross2(a, b, p) >= 0.0 && cross2(b, c, p) >= 0.0 && cross2(c, a, p) >= 0.0
    };
    let mut order: Vec<(f64, usize)> = Vec::new();
    while poly.len() > 3 {
        let n = poly.len();
        let corner = |i: usize| (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
        order.clear();
        for i in 0..n {
            let (a, b, c) = corner(i);
            if cross2(a.0, b.0, c.0) <= 0.0 {
                continue;
            }
            let score = if narrow {
                a.0[0].max(b.0[0]).max(c.0[0]) - a.0[0].min(b.0[0]).min(c.0[0])
            } else {
                i as f64
            };
            order.push((score, i));
        }
        order.sort_by(|x, y| x.0.total_cmp(&y.0));
        let is_ear = |i: usize| {
            let (a, b, c) = corner(i);
            !poly.iter().any(|p| {
                p.1 != a.1
                    && p.1 != b.1
                    && p.1 != c.1
                    && p.0 != a.0
                    && p.0 != b.0
                    && p.0 != c.0
                    && inside(p.0, a.0, b.0, c.0)
            })
        };
        // No valid ear (bad input): cut the flattest corner anyway.
        let i = order
            .iter()
            .map(|&(_, i)| i)
            .find(|&i| is_ear(i))
            .or(order.first().map(|o| o.1))
            .unwrap_or(0);
        let (a, b, c) = corner(i);
        if a.1 != b.1 && b.1 != c.1 && a.1 != c.1 {
            tris.push([a, b, c]);
        }
        poly.remove(i);
    }
    if poly.len() == 3 && poly[0].1 != poly[1].1 && poly[1].1 != poly[2].1 && poly[0].1 != poly[2].1
    {
        tris.push([poly[0], poly[1], poly[2]]);
    }
    tris
}

/// Sections of a solid cache record (type 114): a directory of 14
/// `{u16 tag, u32 offset}` entries (0xFFFF = free) relative to itself, after
/// a `{u16, u32 total}` header; the data starts 0x5A after the directory. Tag 0 = vertices, 13/14 = wireframe
/// polylines, 19 (16 in older files) = the Parasolid XT stream.
pub fn cache_sections(record: &[u8]) -> Option<HashMap<u16, &[u8]>> {
    let base = cache_directory(record)?;
    let rd = |o: usize| -> Option<(u16, usize)> {
        let b = record.get(o..o + 6)?;
        Some((
            u16::from_le_bytes([b[0], b[1]]),
            u32::from_le_bytes([b[2], b[3], b[4], b[5]]) as usize,
        ))
    };
    let total = rd(base.checked_sub(6)?)?.1;
    let mut entries: Vec<(u16, usize)> = (0..14)
        .filter_map(|i| rd(base + 6 * i))
        .filter(|e| e.0 != 0xffff && e.1 >= 0x5a)
        .collect();
    entries.sort_by_key(|e| e.1);
    let mut out = HashMap::new();
    for (k, &(tag, off)) in entries.iter().enumerate() {
        let stop = entries.get(k + 1).map_or(total, |e| e.1);
        if let Some(s) = record.get(base + off..base + stop) {
            out.insert(tag, s);
        }
    }
    Some(out)
}

/// Offset of the section directory of a solid cache record: its first entry
/// is the section at 0x5A.
pub fn cache_directory(record: &[u8]) -> Option<usize> {
    let end = record.len().min(0x80);
    (0x30..end.saturating_sub(6))
        .find(|&k| record[k + 1] == 0 && record[k + 2..k + 6] == [0x5a, 0, 0, 0])
}

/// Wireframe polylines of a solid cache record, in mm.
pub fn cache_polylines(record: &[u8]) -> Vec<Vec<P3>> {
    let Some(sec) = cache_sections(record) else {
        return Vec::new();
    };
    let Some(vs) = sec.get(&0) else {
        return Vec::new();
    };
    let verts: Vec<P3> = vs
        .as_chunks::<24>()
        .0
        .iter()
        .map(|c| {
            let f = |i: usize| f64::from_le_bytes(c[i..i + 8].try_into().unwrap());
            [f(0), f(8), f(16)]
        })
        .collect();
    let mut out = Vec::new();
    for tag in [13u16, 14] {
        let Some(pl) = sec.get(&tag) else { continue };
        for e in pl.as_chunks::<6>().0 {
            let n = u16::from_le_bytes([e[0], e[1]]) as usize;
            let s = u32::from_le_bytes([e[2], e[3], e[4], e[5]]) as usize;
            if let Some(p) = verts.get(s..s + n) {
                out.push(p.to_vec());
            }
        }
    }
    out
}

/// Mesh of a solid cache record (type 114), in the document frame (mm).
pub fn solid_cache_mesh(record: &[u8]) -> Option<Mesh> {
    let xt = crate::parasolid::parse(crate::parasolid::find_in(record)?).ok()?;
    let mesh = tessellate(&xt, &cache_polylines(record));
    (!mesh.triangles.is_empty()).then_some(mesh)
}

/// Swept surface (67) covering points whose position along the sweep is
/// between `lo` and `hi`: one candidate per reading of rational weights.
fn swept_surfaces(xt: &Xt, s: &Node, lo: f64, hi: f64) -> Option<Vec<crate::nurbs::Surface>> {
    let dir = unit(s.vector("sweep")?);
    let section = xt.node(s.ptr("section"))?;
    Some(
        [true, false]
            .into_iter()
            .filter_map(|h| crate::nurbs::Curve::from_node(xt, section, h))
            .map(|c| {
                // p = C(u) + t dir, and the curve's own extent along dir
                // bounds C(u) . dir (convex hull of its control points).
                let along = c
                    .points
                    .iter()
                    .map(|p| dot([p[0] / p[3], p[1] / p[3], p[2] / p[3]], dir));
                let (cmin, cmax) =
                    along.fold((f64::MAX, f64::MIN), |(a, b), t| (a.min(t), b.max(t)));
                crate::nurbs::Surface::swept(c, dir, lo - cmax - 1.0, hi - cmin + 1.0)
            })
            .collect(),
    )
}

/// Offset of a B-spline surface (60), both signs of the offset (the normal's
/// orientation is not known), each reading of rational weights.
fn offset_surfaces(xt: &Xt, s: &Node) -> Option<Vec<crate::nurbs::Surface>> {
    let base = xt.node(s.ptr("surface"))?;
    if base.node_type != B_SURFACE {
        return None;
    }
    let d = s.real("offset")? * MM_PER_UNIT;
    let mut out = Vec::new();
    for h in [true, false] {
        if let Some(f) = crate::nurbs::Surface::from_node(xt, base, h) {
            for sign in [1.0, -1.0] {
                let mut f = f.clone();
                f.offset = sign * d;
                out.push(f);
            }
        }
    }
    Some(out)
}

/// Distance from `p` to the surface of a face, for checking meshes (`None`
/// for surfaces without a distance function).
pub fn surface_distance(xt: &Xt, face: u16, p: P3) -> Option<f64> {
    let s = xt.node(xt.node(Some(face))?.ptr("surface"))?;
    let at = |k: &str| s.vector(k).map(|v| scale(v, MM_PER_UNIT));
    let r = |k: &str| s.real(k).map(|v| v * MM_PER_UNIT);
    Some(match s.node_type {
        PLANE => dot(sub(p, at("pvec")?), unit(s.vector("normal")?)).abs(),
        CYLINDER => {
            let d = sub(p, at("pvec")?);
            let a = unit(s.vector("axis")?);
            (norm(sub(d, scale(a, dot(d, a)))) - r("radius")?).abs()
        }
        SPHERE => (norm(sub(p, at("centre")?)) - r("radius")?).abs(),
        TORUS => {
            let d = sub(p, at("centre")?);
            let a = unit(s.vector("axis")?);
            let h = dot(d, a);
            let rho = norm(sub(d, scale(a, h))) - r("major_radius")?;
            ((rho * rho + h * h).sqrt() - r("minor_radius")?).abs()
        }
        OFFSET_SURF => offset_surfaces(xt, s)?
            .iter()
            .map(|f| f.invert(p).1)
            .fold(f64::MAX, f64::min),
        SWEPT_SURF => {
            let t = dot(p, unit(s.vector("sweep")?));
            swept_surfaces(xt, s, t, t)?
                .iter()
                .map(|f| f.invert(p).1)
                .fold(f64::MAX, f64::min)
        }
        B_SURFACE => [true, false]
            .into_iter()
            .filter_map(|h| crate::nurbs::Surface::from_node(xt, s, h))
            .map(|f| f.invert(p).1)
            .fold(f64::MAX, f64::min),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(pts: &[P2], first: u32) -> Vec<(P2, u32)> {
        pts.iter()
            .enumerate()
            .map(|(i, &p)| (p, first + i as u32))
            .collect()
    }

    #[test]
    fn refinement_keeps_face_edges_and_follows_the_surface() {
        // Half a cylinder (radius 10, height 20) given by its four corners only.
        let xt = Xt::default();
        let mut b = Builder {
            xt: &xt,
            polylines: &[],
            used: Vec::new(),
            mesh: Mesh::default(),
            vertex_ids: HashMap::new(),
            edge_samples: HashMap::new(),
        };
        let r = 10.0;
        let eval = move |q: P2| [r * (q[0] / r).cos(), r * (q[0] / r).sin(), q[1]];
        let corners: Vec<P2> = vec![[0.0, 0.0], [PI * r, 0.0], [PI * r, 20.0], [0.0, 20.0]];
        let ring: Vec<(P2, u32)> = corners.iter().map(|&q| (q, b.push(eval(q)))).collect();
        let tris = b.refine(triangulate_rings_uv(vec![ring], true), &eval);
        assert!(tris.len() > 2, "{tris:?}");
        for p in &b.mesh.vertices {
            assert!(((p[0] * p[0] + p[1] * p[1]).sqrt() - r).abs() < 1e-9);
        }
        // The four face edges are still single edges between the corners.
        for k in 0..4u32 {
            let (a, c) = (k, (k + 1) % 4);
            let n = tris
                .iter()
                .filter(|t| (0..3).any(|i| t[i] == a && t[(i + 1) % 3] == c))
                .count();
            assert_eq!(n, 1, "edge {a}-{c} in {tris:?}");
        }
    }

    #[test]
    fn square_with_hole_covers_its_area() {
        let outer = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], 0);
        let hole = ring(&[[4.0, 4.0], [4.0, 6.0], [6.0, 6.0], [6.0, 4.0]], 4);
        let pts: Vec<P2> = outer.iter().chain(hole.iter()).map(|p| p.0).collect();
        let tris = triangulate_rings(vec![outer, hole], false);
        let area: f64 = tris
            .iter()
            .map(|t| {
                let (a, b, c) = (pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
            })
            .sum();
        assert!((area - 96.0).abs() < 1e-9, "{area}");
        assert_eq!(tris.len(), 8);
    }

    #[test]
    fn clockwise_outer_keeps_its_winding() {
        let outer = ring(&[[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]], 0);
        let tris = triangulate_rings(vec![outer], false);
        assert_eq!(tris.len(), 2);
        let pts = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        for t in tris {
            let (a, b, c): (P2, P2, P2) =
                (pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]);
            assert!((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) < 0.0);
        }
    }

    #[test]
    fn tube_between_two_rings() {
        // Two circles of 4 points, unrolled with period 4.
        let a = ring(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0]], 0);
        let b = ring(&[[0.0, 1.0], [-1.0, 1.0], [-2.0, 1.0], [-3.0, 1.0]], 4);
        let poly = join_rings(a, b, 4.0);
        let tris = triangulate_rings(vec![poly], true);
        assert_eq!(tris.len(), 8);
        // A strip: every triangle spans one step of the ring, joining both rings.
        for t in &tris {
            assert!(
                t.iter().any(|&i| i < 4) && t.iter().any(|&i| i >= 4),
                "{tris:?}"
            );
        }
    }
}
