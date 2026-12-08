//! Writing a solid cache (type 114) from a triangle mesh: a Parasolid XT
//! body with one planar face per triangle, its edges as lines, and the
//! wireframe sections the cache keeps next to it (see [`crate::xtmesh`]).
//!
//! The nodes use the base schema of the transmit file (`SCH_…_13006`), the
//! one the schema edits of newer files are relative to.

use crate::parasolid::MM_PER_UNIT;
use std::collections::HashMap;

type P3 = [f64; 3];

/// Null real of a transmit file (an unset tolerance).
const NULL_REAL: f64 = -31415800000000.0;
const NULL: u16 = 1;
const PLUS: u8 = b'+';
const MINUS: u8 = b'-';

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: P3, b: P3) -> P3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(a: P3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
fn unit(a: P3) -> P3 {
    let n = norm(a);
    [a[0] / n, a[1] / n, a[2] / n]
}

/// Big-endian node writer.
#[derive(Default)]
struct Out {
    b: Vec<u8>,
    seen: std::collections::HashSet<u16>,
}

impl Out {
    fn start(&mut self, t: u16, index: u16) {
        self.b.extend(t.to_be_bytes());
        if self.seen.insert(t) {
            self.b.push(0xff); // base schema
        }
        self.b.extend(index.to_be_bytes());
    }
    fn d(&mut self, v: u32) {
        self.b.extend(v.to_be_bytes());
    }
    fn p(&mut self, v: u16) {
        self.b.extend(v.to_be_bytes());
    }
    fn f(&mut self, v: f64) {
        self.b.extend(v.to_be_bytes());
    }
    fn v(&mut self, v: P3) {
        for x in v {
            self.f(x);
        }
    }
    fn c(&mut self, v: u8) {
        self.b.push(v);
    }
    fn n(&mut self, v: u16) {
        self.b.extend(v.to_be_bytes());
    }
}

/// The topology of the body, as node indices.
struct Fin {
    face: usize,
    from: usize,
    to: usize,
    edge: usize,
    plus: bool,
}

/// A Parasolid transmit file for `triangles` over `vertices` (mm, in the
/// frame the cache is read in), with `banner` = the bytes before the first
/// node of another transmit file (`PS`, modeller, schema key, 6 bytes).
/// `None` without triangles or past the 65 535 nodes a transmit file can
/// index.
pub fn transmit_file(banner: &[u8], vertices: &[P3], triangles: &[[u32; 3]]) -> Option<Vec<u8>> {
    // Weld coincident vertices and drop degenerate triangles.
    let mut weld: HashMap<[i64; 3], usize> = HashMap::new();
    let mut points: Vec<P3> = Vec::new();
    let mut map = Vec::with_capacity(vertices.len());
    for p in vertices {
        let k = [
            (p[0] * 1e4).round() as i64,
            (p[1] * 1e4).round() as i64,
            (p[2] * 1e4).round() as i64,
        ];
        let id = *weld.entry(k).or_insert_with(|| {
            points.push(*p);
            points.len() - 1
        });
        map.push(id);
    }
    let mut faces: Vec<([usize; 3], P3)> = Vec::new();
    for t in triangles {
        let [a, b, c] = t.map(|i| map.get(i as usize).copied());
        let (Some(a), Some(b), Some(c)) = (a, b, c) else {
            continue;
        };
        if a == b || b == c || a == c {
            continue;
        }
        let n = cross(sub(points[b], points[a]), sub(points[c], points[a]));
        if norm(n) < 1e-9 {
            continue;
        }
        faces.push(([a, b, c], unit(n)));
    }
    if faces.is_empty() {
        return None;
    }
    // Fins and edges: a fin from `a` to `b` pairs with one from `b` to `a`.
    let mut fins: Vec<Fin> = Vec::new();
    let mut open: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut edges: Vec<(usize, Option<usize>)> = Vec::new(); // (+ fin, - fin)
    for (fi, (t, _)) in faces.iter().enumerate() {
        for k in 0..3 {
            let (from, to) = (t[k], t[(k + 1) % 3]);
            let id = fins.len();
            let partner = open.get_mut(&(to, from)).and_then(|v| v.pop());
            let (edge, plus) = match partner {
                Some(p) => {
                    let e = fins[p].edge;
                    edges[e].1 = Some(id);
                    (e, false)
                }
                None => {
                    edges.push((id, None));
                    open.entry((from, to)).or_default().push(id);
                    (edges.len() - 1, true)
                }
            };
            fins.push(Fin {
                face: fi,
                from,
                to,
                edge,
                plus,
            });
        }
    }
    let manifold = edges.iter().all(|e| e.1.is_some());
    // Vertices actually used.
    let mut used: Vec<Option<usize>> = vec![None; points.len()];
    let mut vlist: Vec<usize> = Vec::new();
    for f in &fins {
        for v in [f.from, f.to] {
            if used[v].is_none() {
                used[v] = Some(vlist.len());
                vlist.push(v);
            }
        }
    }

    // Node indices.
    let body: u16 = 2;
    let (void_region, solid_region, void_shell, solid_shell) = (3u16, 4u16, 5u16, 6u16);
    let mut next = 7usize;
    let mut alloc = |n: usize| {
        let s = next;
        next += n;
        s
    };
    let face0 = alloc(faces.len() * 3); // face, loop, plane
    let fin0 = alloc(fins.len());
    let edge0 = alloc(edges.len() * 2); // edge, line
    let vert0 = alloc(vlist.len() * 2); // vertex, point
    if next > 0xffff {
        return None;
    }
    let face_ix = |i: usize| (face0 + 3 * i) as u16;
    let loop_ix = |i: usize| (face0 + 3 * i + 1) as u16;
    let plane_ix = |i: usize| (face0 + 3 * i + 2) as u16;
    let fin_ix = |i: usize| (fin0 + i) as u16;
    let edge_ix = |i: usize| (edge0 + 2 * i) as u16;
    let line_ix = |i: usize| (edge0 + 2 * i + 1) as u16;
    let vertex_ix = |i: usize| (vert0 + 2 * used[i].unwrap()) as u16;
    let point_ix = |i: usize| (vert0 + 2 * used[i].unwrap() + 1) as u16;
    let chain = |i: usize, n: usize, f: &dyn Fn(usize) -> u16| -> (u16, u16) {
        (
            if i + 1 < n { f(i + 1) } else { NULL },
            if i > 0 { f(i - 1) } else { NULL },
        )
    };
    // Fins ending at each vertex, chained.
    let mut at_vertex: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, f) in fins.iter().enumerate() {
        at_vertex.entry(f.to).or_default().push(i);
    }
    let mut next_at_vx = vec![NULL; fins.len()];
    for list in at_vertex.values() {
        for w in list.windows(2) {
            next_at_vx[w[0]] = fin_ix(w[1]);
        }
    }

    let mut o = Out::default();
    o.b.extend_from_slice(banner);
    let mut node_id = 0u32;
    let mut nid = || {
        node_id += 1;
        node_id
    };
    let highest = (next - 2) as u32;

    // BODY
    o.start(12, body);
    o.d(highest);
    o.p(NULL); // attributes_groups
    o.p(NULL); // attribute_chains
    o.p(NULL); // surface
    o.p(NULL); // curve
    o.p(NULL); // point
    o.p(NULL); // child
    o.f(1000.0000000000001); // res_size
    o.f(1e-8); // res_linear
    o.p(NULL); // ref_instance
    o.p(NULL); // next
    o.p(NULL); // previous
    o.c(1); // state
    o.n(0); // deleted
    o.c(if manifold { 1 } else { 3 }); // body_type: solid / sheet
    o.c(1); // nom_geom_state
    o.p(solid_shell);
    o.p(plane_ix(0)); // boundary_surface
    o.p(line_ix(0)); // boundary_curve
    o.p(point_ix(vlist[0])); // boundary_point
    o.p(void_region);
    o.p(edge_ix(0));
    o.p(vertex_ix(vlist[0]));
    // REGIONs: the void outside and the solid inside.
    for (ix, next, prev, shell, kind) in [
        (void_region, solid_region, NULL, void_shell, b'V'),
        (solid_region, NULL, void_region, solid_shell, b'S'),
    ] {
        o.start(19, ix);
        o.d(nid());
        o.p(NULL);
        o.p(body);
        o.p(next);
        o.p(prev);
        o.p(shell);
        o.c(kind);
    }
    // SHELLs
    for (ix, b, face, region, front) in [
        (void_shell, NULL, NULL, void_region, face_ix(0)),
        (solid_shell, body, face_ix(0), solid_region, NULL),
    ] {
        o.start(13, ix);
        o.d(nid());
        o.p(NULL);
        o.p(b);
        o.p(NULL); // next
        o.p(face);
        o.p(NULL); // edge
        o.p(NULL); // vertex
        o.p(region);
        o.p(front);
    }
    let n_faces = faces.len();
    for (i, (t, normal)) in faces.iter().enumerate() {
        let (nx, pv) = chain(i, n_faces, &face_ix);
        o.start(14, face_ix(i));
        o.d(nid());
        o.p(NULL);
        o.f(NULL_REAL);
        o.p(nx);
        o.p(pv);
        o.p(loop_ix(i));
        o.p(solid_shell);
        o.p(plane_ix(i));
        o.c(PLUS);
        o.p(NULL);
        o.p(NULL);
        o.p(nx); // next_front
        o.p(pv); // previous_front
        o.p(void_shell);
        // LOOP
        o.start(15, loop_ix(i));
        o.d(nid());
        o.p(NULL);
        o.p(fin_ix(3 * i));
        o.p(face_ix(i));
        o.p(NULL);
        // PLANE
        let (sn, sp) = chain(i, n_faces, &plane_ix);
        o.start(50, plane_ix(i));
        o.d(nid());
        o.p(NULL);
        o.p(face_ix(i)); // owner
        o.p(sn);
        o.p(sp);
        o.p(NULL); // geometric_owner
        o.c(PLUS);
        let a = points[t[0]];
        o.v(a.map(|x| x / MM_PER_UNIT));
        o.v(*normal);
        o.v(unit(sub(points[t[1]], a)));
    }
    for (i, f) in fins.iter().enumerate() {
        let k = i % 3;
        let base = i - k;
        let (fw, bw) = (base + (k + 1) % 3, base + (k + 2) % 3);
        let (pf, mf) = edges[f.edge];
        let other = if f.plus { mf } else { Some(pf) };
        o.start(17, fin_ix(i));
        o.p(NULL);
        o.p(loop_ix(f.face));
        o.p(fin_ix(fw));
        o.p(fin_ix(bw));
        o.p(vertex_ix(f.to));
        o.p(other.map_or(NULL, fin_ix));
        o.p(edge_ix(f.edge));
        o.p(NULL); // curve
        o.p(next_at_vx[i]);
        o.c(if f.plus { PLUS } else { MINUS });
    }
    let n_edges = edges.len();
    for (i, &(pf, _)) in edges.iter().enumerate() {
        let (en, ep) = chain(i, n_edges, &edge_ix);
        o.start(16, edge_ix(i));
        o.d(nid());
        o.p(NULL);
        o.f(NULL_REAL);
        o.p(fin_ix(pf));
        o.p(ep);
        o.p(en);
        o.p(line_ix(i));
        o.p(NULL);
        o.p(NULL);
        o.p(body);
        let (cn, cp) = chain(i, n_edges, &line_ix);
        let (a, b) = (points[fins[pf].from], points[fins[pf].to]);
        o.start(30, line_ix(i));
        o.d(nid());
        o.p(NULL);
        o.p(edge_ix(i));
        o.p(cn);
        o.p(cp);
        o.p(NULL);
        o.c(PLUS);
        o.v(a.map(|x| x / MM_PER_UNIT));
        o.v(unit(sub(b, a)));
    }
    let n_vertices = vlist.len();
    for (i, &v) in vlist.iter().enumerate() {
        let (vn, vp) = chain(i, n_vertices, &|k| vertex_ix(vlist[k]));
        o.start(18, vertex_ix(v));
        o.d(nid());
        o.p(NULL);
        o.p(fin_ix(at_vertex[&v][0]));
        o.p(vp);
        o.p(vn);
        o.p(point_ix(v));
        o.f(NULL_REAL);
        o.p(body);
        let (pn, pp) = chain(i, n_vertices, &|k| point_ix(vlist[k]));
        o.start(29, point_ix(v));
        o.d(nid());
        o.p(NULL);
        o.p(vertex_ix(v));
        o.p(pn);
        o.p(pp);
        o.v(points[v].map(|x| x / MM_PER_UNIT));
    }
    o.p(1); // end
    Some(o.b)
}

/// Bytes before the first node of a transmit file.
fn banner(xt: &[u8]) -> Option<&[u8]> {
    let mut o = 2usize;
    for _ in 0..2 {
        let n = u32::from_be_bytes(xt.get(o..o + 4)?.try_into().ok()?) as usize;
        o += 4 + n;
    }
    xt.get(..o + 6)
}

/// A solid cache record holding the mesh (`vertices` in mm, in the frame the
/// cache is read in: see [`crate::document`]), built over `template`, another
/// solid cache record whose header, banner and tail it keeps.
pub fn solid_cache_record(
    template: &[u8],
    vertices: &[P3],
    triangles: &[[u32; 3]],
) -> Option<Vec<u8>> {
    let base = crate::xtmesh::cache_directory(template)?;
    // The section that holds the transmit file (19, or 16 in older files).
    let xt_tag = crate::xtmesh::cache_sections(template)?
        .into_iter()
        .find(|(_, s)| s.starts_with(b"PS"))?
        .0;
    let total = u32::from_le_bytes(template.get(base - 4..base)?.try_into().ok()?) as usize;
    let tail = template.get(base + total..)?;
    let xt = crate::parasolid::find_in(template)?;
    let stream = transmit_file(banner(xt)?, vertices, triangles)?;
    // The wireframe: every edge as a two-point polyline.
    let parsed = crate::parasolid::parse(&stream).ok()?;
    let mut wire: Vec<u8> = Vec::new();
    let mut lines: Vec<u8> = Vec::new();
    let mut edges: Vec<_> = parsed.of_type(crate::parasolid::types::EDGE).collect();
    edges.sort_by_key(|e| e.index);
    let point = |v: Option<u16>| -> Option<P3> {
        let v = parsed.node(v)?;
        Some(
            parsed
                .node(v.ptr("point"))?
                .vector("pvec")?
                .map(|x| x * MM_PER_UNIT),
        )
    };
    for e in edges {
        let Some(f) = parsed.node(e.ptr("fin")) else {
            continue;
        };
        let a = parsed.node(f.ptr("backward")).and_then(|b| b.ptr("vertex"));
        let (Some(a), Some(b)) = (point(a), point(f.ptr("vertex"))) else {
            continue;
        };
        let start = (wire.len() / 24) as u32;
        for p in [a, b] {
            for x in p {
                wire.extend(x.to_le_bytes());
            }
        }
        lines.extend(2u16.to_le_bytes());
        lines.extend(start.to_le_bytes());
    }
    let mut out = template[..base].to_vec();
    let sections: [(u16, &[u8]); 3] = [(0, &wire), (13, &lines), (xt_tag, &stream)];
    let mut off = 0x5ausize;
    let mut dir = Vec::new();
    for (tag, s) in &sections {
        dir.extend(tag.to_le_bytes());
        dir.extend((off as u32).to_le_bytes());
        off += s.len();
    }
    for _ in sections.len()..14 {
        dir.extend(0xffffu16.to_le_bytes());
        dir.extend((off as u32).to_le_bytes());
    }
    out[base - 4..base].copy_from_slice(&(off as u32).to_le_bytes());
    out.extend(dir);
    out.resize(base + 0x5a, 0);
    for (_, s) in &sections {
        out.extend_from_slice(s);
    }
    out.extend_from_slice(tail);
    crate::write::fix_len(&mut out);
    Some(out)
}

/// A solid cache record with an empty body, for a file of `format_revision`
/// that has none to copy: the header as Vectorworks 2018 (0x9C0) and 2021+
/// (0x9E0) write it, and the banner of a transmit file of Vectorworks 2018.
pub fn empty_solid_cache(format_revision: u32) -> Vec<u8> {
    let mut r = vec![0u8; 0x38];
    r[0x19] = 114;
    r[0x1F] = 0x40;
    r[0x2F] = 0x12;
    let tail = if format_revision >= 0x9e0 {
        r.extend([0; 24]);
        r.extend([1, 0x0d, 0, 0, 0, 0, 0, 0, 0, 0]);
        6
    } else if format_revision >= 0x9c0 {
        r.extend([0; 16]);
        7
    } else {
        6
    };
    let mut xt = b"PS".to_vec();
    for s in [
        b": TRANSMIT FILE created by modeller version 1901279".as_slice(),
        b"SCH_1901279_19008_13006",
    ] {
        xt.extend((s.len() as u32).to_be_bytes());
        xt.extend(s);
    }
    xt.extend([0, 0xba, 0, 0, 0, 0]);
    xt.extend(1u16.to_be_bytes());
    let total = 0x5a + xt.len();
    r.extend(4u16.to_le_bytes());
    r.extend((total as u32).to_le_bytes());
    r.extend(19u16.to_le_bytes());
    r.extend(0x5au32.to_le_bytes());
    for _ in 1..14 {
        r.extend(0xffffu16.to_le_bytes());
        r.extend((total as u32).to_le_bytes());
    }
    r.resize(r.len() + 6, 0);
    r.extend(xt);
    r.resize(r.len() + tail, 0);
    crate::write::fix_len(&mut r);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> (Vec<P3>, Vec<[u32; 3]>) {
        let v: Vec<P3> = (0..8)
            .map(|i| {
                [
                    (i & 1) as f64 * 1000.0,
                    ((i >> 1) & 1) as f64 * 2000.0,
                    ((i >> 2) & 1) as f64 * 3000.0,
                ]
            })
            .collect();
        let quads = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let t = quads
            .iter()
            .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
            .collect();
        (v, t)
    }

    fn volume(m: &crate::xtmesh::Mesh) -> f64 {
        m.triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| m.vertices[i as usize]);
                let x = cross(a, b);
                (x[0] * c[0] + x[1] * c[1] + x[2] * c[2]) / 6.0
            })
            .sum()
    }

    #[test]
    fn a_cube_reads_back() {
        let (v, t) = cube();
        let mut banner = b"PS".to_vec();
        for s in [b"modeller".as_slice(), b"SCH_1_1_13006"] {
            banner.extend((s.len() as u32).to_be_bytes());
            banner.extend(s);
        }
        banner.extend([0; 6]);
        let xt = transmit_file(&banner, &v, &t).unwrap();
        let parsed = crate::parasolid::parse(&xt).unwrap();
        let mesh = crate::xtmesh::tessellate(&parsed, &[]);
        assert_eq!(mesh.triangles.len(), 12);
        assert!((volume(&mesh) - 6.0e9).abs() < 1.0, "{}", volume(&mesh));
        let body = parsed.of_type(12).next().unwrap();
        assert_eq!(body.byte("body_type"), Some(1));
    }

    #[test]
    fn an_empty_cache_takes_a_body() {
        let (v, t) = cube();
        for rev in [0x9c0, 0x9e0] {
            let r = solid_cache_record(&empty_solid_cache(rev), &v, &t).unwrap();
            let mesh = crate::xtmesh::solid_cache_mesh(&r).unwrap();
            assert_eq!(mesh.triangles.len(), 12);
            assert!((volume(&mesh) - 6.0e9).abs() < 1.0);
        }
    }
}
