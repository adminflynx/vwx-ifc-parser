//! Checks against the local sample corpus in `samples/private/`.
//! Skipped (passes trivially) when the folder is absent, e.g. in CI.

use std::path::PathBuf;
use vwx_binary::Header;

fn corpus() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/private");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vwx")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn every_sample_header_parses_and_size_matches() {
    let files = corpus();
    let mut checked = 0;
    for f in &files {
        let bytes = std::fs::read(f).unwrap();
        if bytes.len() < 0x98 {
            continue; // e.g. Git LFS pointer files
        }
        let h = match Header::parse(&bytes) {
            Ok(h) => h,
            // Some repositories store encrypted scripts with a .vwx extension.
            Err(vwx_binary::HeaderError::NoSignature) => {
                eprintln!("not a Vectorworks document: {}", f.display());
                continue;
            }
            Err(e) => panic!("{}: {e}", f.display()),
        };
        assert_eq!(h.declared_size as usize, bytes.len(), "{}", f.display());
        assert!(h.app_version.0 >= 13, "{}", f.display());
        checked += 1;
    }
    eprintln!("checked {checked} sample headers");
}

#[test]
fn bodies_of_vw2016_and_later_tile_into_records() {
    let mut checked = 0;
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 21 {
            continue; // VW13 (2008) uses another record layout, not handled yet
        }
        let c =
            vwx_binary::Container::parse(&bytes).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        let recs = vwx_binary::records(&c.body).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        assert!(
            recs.iter().any(|r| r.type_code == 31),
            "{}: no layer record",
            f.display()
        );
        assert!(
            recs.iter().any(|r| r.type_code == 94),
            "{}: no class record",
            f.display()
        );
        checked += 1;
    }
    eprintln!("tiled {checked} sample bodies");
}

#[test]
fn vw2018_and_later_expose_layer_and_class_names() {
    let mut checked = 0;
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue; // VW2016 name table layout not decoded yet
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        assert!(!doc.layers.is_empty(), "{}: no layers", f.display());
        assert!(
            doc.layers.iter().all(|l| !l.name.is_empty()),
            "{}: unnamed layer",
            f.display()
        );
        assert!(
            doc.classes.len() >= 2,
            "{}: expected at least None and Dimension classes",
            f.display()
        );
        checked += 1;
    }
    eprintln!("named {checked} sample documents");
}

#[test]
fn record_formats_decode_fields_and_ifc_data_is_found() {
    let mut formats = 0;
    let mut with_fields = 0;
    let mut ifc_objects = 0;
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        formats += doc.record_formats.len();
        with_fields += doc
            .record_formats
            .iter()
            .filter(|r| !r.fields.is_empty())
            .count();
        ifc_objects += doc.objects.iter().filter(|o| o.ifc.is_some()).count();
    }
    eprintln!(
        "record formats with fields: {with_fields}/{formats}; objects with IFC data: {ifc_objects}"
    );
    if formats > 0 {
        // Some plug-in parameter formats carry extra data after the fields
        // and are not decoded yet; the rest must be.
        assert!(with_fields * 10 >= formats * 8, "{with_fields}/{formats}");
        assert!(ifc_objects > 0);
    }
}

#[test]
fn simple_2d_geometry_decodes() {
    use std::collections::BTreeMap;
    // type code -> (objects, with geometry)
    let mut seen: BTreeMap<u16, (usize, usize)> = BTreeMap::new();
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        for o in doc.objects.iter().filter(|o| {
            matches!(
                o.type_code,
                2..=6 | 9 | 10 | 17 | 21 | 24 | 25 | 34 | 40 | 68 | 71 | 89
            )
        }) {
            let e = seen.entry(o.type_code).or_default();
            e.0 += 1;
            let ok = match o.geometry.first() {
                Some(vwx_model::Geometry::Mesh { faces, .. }) => !faces.is_empty(),
                g => g.is_some(),
            };
            e.1 += usize::from(ok);
        }
    }
    eprintln!("decoded geometry (type: decoded/total): {seen:?}");
    let ratio = |t: u16| seen.get(&t).map(|&(n, ok)| ok as f64 / n as f64);
    // Lines always decode. Rectangles and arcs on the section layer of a
    // VW2018 2D/3D hybrid file sit on a vertical plane not found yet.
    assert!(ratio(2).is_none_or(|r| r > 0.99), "lines: {seen:?}");
    assert!(ratio(5).is_none_or(|r| r > 0.97), "polygons: {seen:?}");
    assert!(ratio(3).is_none_or(|r| r > 0.9), "rectangles: {seen:?}");
    assert!(ratio(6).is_none_or(|r| r > 0.99), "arcs: {seen:?}");
    assert!(ratio(21).is_none_or(|r| r > 0.99), "polylines: {seen:?}");
    assert!(ratio(68).is_none_or(|r| r > 0.9), "walls: {seen:?}");
    assert!(ratio(89).is_none_or(|r| r > 0.9), "round walls: {seen:?}");
    assert!(ratio(24).is_none_or(|r| r > 0.75), "extrusions: {seen:?}");
    assert!(ratio(71).is_none_or(|r| r > 0.8), "slabs: {seen:?}");
    assert!(ratio(25).is_none_or(|r| r > 0.8), "3D polygons: {seen:?}");
    assert!(ratio(40).is_none_or(|r| r > 0.8), "meshes: {seen:?}");
    assert!(
        ratio(9).is_none_or(|r| r > 0.99) && ratio(17).is_none_or(|r| r > 0.99),
        "loci: {seen:?}"
    );
    assert!(ratio(10).is_none_or(|r| r > 0.99), "texts: {seen:?}");
    assert!(ratio(34).is_none_or(|r| r > 0.9), "sweeps: {seen:?}");
}

/// Plan box of an extrusion in its parent's frame (own transform only):
/// that is the frame of the stored bounding box.
fn extrusion_box(o: &vwx_model::Object) -> Option<[f64; 4]> {
    let vwx_model::Geometry::Extrusion { profile, depth, .. } = o.geometry.first()? else {
        return None;
    };
    let t = o.transform.unwrap_or(vwx_model::Transform::IDENTITY);
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in profile {
        for z in [0.0, *depth] {
            let w = t.apply([p[0], p[1], z]);
            b = [
                b[0].min(w[0]),
                b[1].min(w[1]),
                b[2].max(w[0]),
                b[3].max(w[1]),
            ];
        }
    }
    Some(b)
}

#[test]
fn extrusions_land_on_their_stored_bounding_box() {
    let (mut n, mut ok) = (0, 0);
    let mut bad: std::collections::BTreeMap<String, usize> = Default::default();
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        let recs = vwx_binary::record::records(&c.body).unwrap();
        let by_id: std::collections::HashMap<String, &vwx_binary::record::RawRecord<'_>> = recs
            .iter()
            .map(|r| (format!("rec{:08x}", r.offset), r))
            .chain(
                recs.iter()
                    .filter_map(|r| Some((vwx_binary::document::object_uuid(r)?, r))),
            )
            .collect();
        let g = vwx_binary::geometry::geometry_offset(h.format_revision);
        // A file first created in VW2010 (Payne) keeps stale boxes on most of
        // its converted extrusions; it is reported but not counted.
        let created = h.created_with.as_deref().and_then(|v| {
            v.trim_start_matches("VW")
                .split('.')
                .next()?
                .parse::<u32>()
                .ok()
        });
        let legacy = created.is_some_and(|v| v < 17);
        for o in doc.objects.iter().filter(|o| o.type_code == 24) {
            let Some(b) = extrusion_box(o) else { continue };
            // Stored box is (top, left, bottom, right); bbox() reads it as (y, x) pairs.
            let Some(s) = vwx_binary::geometry::bbox(by_id[&o.id], g) else {
                continue;
            };
            let plan = [s[1], s[0], s[3], s[2]];
            let tol = 1e-3 * (1.0 + plan.iter().map(|v| v.abs()).fold(0.0, f64::max));
            let fits = (0..4).all(|k| (plan[k] - b[k]).abs() <= tol);
            if !legacy {
                n += 1;
                ok += usize::from(fits);
            }
            if !fits {
                *bad.entry(f.file_name().unwrap().to_string_lossy().into_owned())
                    .or_default() += 1;
            }
        }
    }
    eprintln!("extrusions matching their stored box: {ok}/{n}; misses per file: {bad:?}");
    // Checks the (y, x) swap, the matrix layout and the depth at once.
    // Misses are mostly round profiles, approximated by 64 segments.
    assert!(n == 0 || ok * 10 >= n * 8, "{ok}/{n}");
}

#[test]
fn symbol_instances_resolve_and_carry_a_frame() {
    let (mut n, mut resolved, mut framed) = (0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        for o in doc.objects.iter().filter(|o| o.type_code == 15) {
            n += 1;
            resolved += usize::from(
                o.symbol
                    .as_ref()
                    .is_some_and(|s| doc.symbol_definitions.iter().any(|d| &d.name == s)),
            );
            framed += usize::from(o.transform.is_some());
        }
    }
    eprintln!("symbol instances: {n}, resolved {resolved}, with transform {framed}");
    assert!(
        resolved * 100 >= n * 95 && framed * 100 >= n * 95,
        "{resolved}/{framed}/{n}"
    );
}

#[test]
fn plugin_objects_get_their_name_and_parameters() {
    let (mut n, mut named) = (0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        for o in doc.objects.iter().filter(|o| o.type_code == 86) {
            n += 1;
            named += usize::from(o.plugin_name.is_some() && !o.parameters.is_empty());
        }
    }
    eprintln!("plug-in objects with name and parameters: {named}/{n}");
    assert!(named * 100 >= n * 99, "{named}/{n}");
}

#[test]
fn csg_solids_reference_their_operands() {
    use vwx_model::{BooleanOp, Geometry};
    let (mut binary, mut two_plus, mut operands_seen, mut decoded) = (0, 0, 0, 0);
    let mut ops = std::collections::BTreeMap::new();
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        for o in &doc.objects {
            let Some(Geometry::Boolean {
                operation,
                operands,
            }) = o.geometry.first()
            else {
                continue;
            };
            *ops.entry(format!("{operation:?}")).or_insert(0) += 1;
            if matches!(
                operation,
                BooleanOp::Union | BooleanOp::Intersection | BooleanOp::Difference
            ) {
                binary += 1;
                two_plus += usize::from(operands.len() >= 2);
            }
            for id in operands {
                let k = doc.object(id).expect("operand is an object");
                operands_seen += 1;
                // Plug-in objects carry no geometry of their own.
                decoded += usize::from(!k.geometry.is_empty() || k.type_code == 86);
            }
        }
    }
    eprintln!("CSG solids: {ops:?}; binary with 2+ operands {two_plus}/{binary}; operands with geometry {decoded}/{operands_seen}");
    // No corpus in CI: nothing to check.
    assert!(
        binary == 0 || two_plus * 100 >= binary * 95,
        "{two_plus}/{binary}"
    );
}

#[test]
fn layers_get_a_scale() {
    let (mut n, mut scaled, mut sheets) = (0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        for l in &doc.layers {
            n += 1;
            scaled += usize::from(l.scale.is_some());
            sheets += usize::from(l.kind == vwx_model::LayerKind::Sheet);
        }
    }
    eprintln!("layers with a scale: {scaled}/{n}; sheet layers {sheets}");
    assert!(scaled * 100 >= n * 95, "{scaled}/{n}");
    // Sheet layers exist in the corpus (16, all titled like sheets).
    assert!(n == 0 || (sheets > 0 && sheets < n / 2), "{sheets}/{n}");
}

#[test]
fn objects_are_identified_by_their_uuid() {
    let (mut n, mut with_uuid) = (0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        let ids: std::collections::HashSet<&str> =
            doc.objects.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(
            ids.len(),
            doc.objects.len(),
            "duplicate ids in {}",
            f.display()
        );
        n += doc.objects.len();
        with_uuid += doc
            .objects
            .iter()
            .filter(|o| !o.id.starts_with("rec"))
            .count();
    }
    eprintln!("objects with a UUID id: {with_uuid}/{n}");
    assert!(with_uuid * 100 >= n * 95, "{with_uuid}/{n}");
}

/// Edges of a triangle mesh used by exactly one triangle in each direction.
fn closed_fraction(m: &vwx_binary::xtmesh::Mesh) -> (usize, usize) {
    use std::collections::HashMap;
    let mut directed: HashMap<(u32, u32), i32> = HashMap::new();
    for t in &m.triangles {
        for k in 0..3 {
            *directed.entry((t[k], t[(k + 1) % 3])).or_default() += 1;
        }
    }
    let good = directed
        .iter()
        .filter(|(&(a, b), &n)| n == 1 && directed.get(&(b, a)) == Some(&1))
        .count();
    (good, directed.len())
}

#[test]
fn parasolid_bodies_parse_and_mesh() {
    let (mut blobs, mut parsed, mut meshed, mut closed) = (0, 0, 0, 0);
    let mut errors = std::collections::BTreeMap::new();
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(recs) = vwx_binary::records(&c.body) else {
            continue;
        };
        for r in recs.iter().filter(|r| r.type_code == 114) {
            let Some(xt) = vwx_binary::parasolid::find_in(r.data) else {
                continue;
            };
            blobs += 1;
            let body = match vwx_binary::parasolid::parse(xt) {
                Ok(b) => b,
                Err(e) => {
                    *errors
                        .entry(format!("{e:?}").chars().take(30).collect::<String>())
                        .or_insert(0) += 1;
                    continue;
                }
            };
            parsed += 1;
            let m =
                vwx_binary::xtmesh::tessellate(&body, &vwx_binary::xtmesh::cache_polylines(r.data));
            if m.triangles.is_empty() {
                continue;
            }
            meshed += 1;
            let (good, all) = closed_fraction(&m);
            if good == all {
                closed += 1;
            }
        }
    }
    eprintln!("XT: {parsed}/{blobs} parsed, {meshed} meshed, {closed} closed; errors {errors:?}");
    assert!(blobs == 0 || parsed == blobs, "{parsed}/{blobs}");
}

#[test]
fn csg_solids_get_their_evaluated_mesh() {
    use vwx_model::Geometry;
    let (mut csg, mut meshed, mut inside, mut differences) = (0, 0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 21 {
            continue;
        }
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        for o in doc.objects.iter().filter(|o| o.type_code == 84) {
            csg += 1;
            let Some(Geometry::Mesh { vertices, .. }) = o
                .geometry
                .iter()
                .find(|g| matches!(g, Geometry::Mesh { .. }))
            else {
                continue;
            };
            meshed += 1;
            // A difference lies within its base operand (same frame).
            let Some(Geometry::Boolean {
                operation: vwx_model::BooleanOp::Difference,
                operands,
            }) = o.geometry.first()
            else {
                continue;
            };
            let Some(base) = doc.object(&operands[0]) else {
                continue;
            };
            let Some(Geometry::Extrusion { profile, depth, .. }) = base.geometry.first() else {
                continue;
            };
            let t = base.transform.unwrap_or(vwx_model::Transform::IDENTITY);
            let pts: Vec<[f64; 3]> = profile
                .iter()
                .flat_map(|p| [0.0, *depth].map(|z| t.apply([p[0], p[1], z])))
                .collect();
            differences += 1;
            let lo = |k: usize| pts.iter().map(|p| p[k]).fold(f64::MAX, f64::min);
            let hi = |k: usize| pts.iter().map(|p| p[k]).fold(f64::MIN, f64::max);
            let fits = vertices
                .iter()
                .all(|v| (0..3).all(|k| v[k] >= lo(k) - 1.0 && v[k] <= hi(k) + 1.0));
            inside += usize::from(fits);
        }
    }
    eprintln!("CSG solids with a mesh: {meshed}/{csg}; differences within their base: {inside}/{differences}");
    assert!(csg == 0 || meshed * 100 >= csg * 90, "{meshed}/{csg}");
    assert!(
        differences == 0 || inside * 100 >= differences * 75,
        "{inside}/{differences}"
    );
}

/// Doors and windows in walls: the sides of the opening (offset ± width / 2
/// along the axis) and its head (sill + height) must be vertices of the
/// wall's evaluated body.
#[test]
fn wall_openings_match_the_wall_body() {
    use vwx_model::Geometry;
    let (mut n, mut ok, mut all, mut sized) = (0, 0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        for o in &doc.objects {
            let Some(op) = o.opening.as_ref() else {
                continue;
            };
            all += 1;
            sized += usize::from(op.width.is_some() && op.height.is_some() && op.sill.is_some());
            let (Some(w), Some(h)) = (op.width, op.height) else {
                continue;
            };
            let wall = doc.objects.iter().find(|x| x.id == op.host).unwrap();
            let Some(Geometry::Line { start, end }) = wall.geometry.first() else {
                continue;
            };
            // The body is on the wall or on its CSG child.
            let verts: Vec<[f64; 3]> = doc
                .objects
                .iter()
                .filter(|k| {
                    k.id == wall.id || (k.parent.as_ref() == Some(&wall.id) && k.opening.is_none())
                })
                .flat_map(|k| k.geometry.iter())
                .filter_map(|g| {
                    if let Geometry::Mesh { vertices, .. } = g {
                        Some(vertices.iter().copied())
                    } else {
                        None
                    }
                })
                .flatten()
                .collect();
            if verts.is_empty() {
                continue;
            }
            n += 1;
            let d = [end[0] - start[0], end[1] - start[1]];
            let len = d[0].hypot(d[1]);
            let along = |v: &[f64; 3]| ((v[0] - start[0]) * d[0] + (v[1] - start[1]) * d[1]) / len;
            let side = |x: f64| {
                verts
                    .iter()
                    .filter(|v| (along(v) - x).abs() < 2.0)
                    .map(|v| v[2])
                    .collect::<Vec<_>>()
            };
            let (a, b) = (side(op.offset - w / 2.0), side(op.offset + w / 2.0));
            let top = op.sill.unwrap_or(0.0) + h;
            ok += usize::from(!b.is_empty() && a.iter().any(|z| (z - top).abs() < 2.0));
        }
    }
    eprintln!("wall openings matching the body: {ok}/{n}; with size and sill: {sized}/{all}");
    assert!(n == 0 || ok * 10 >= n * 9, "{ok}/{n}");
    assert!(all == 0 || sized * 100 >= all * 95, "{sized}/{all}");
}

/// Wall components tile the wall: from `outer` of the first to `inner` of
/// the last is the wall's thickness, and each layer starts where the
/// previous one ends.
#[test]
fn wall_components_tile_the_wall() {
    use vwx_model::Geometry;
    let (mut n, mut ok, mut layered) = (0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        for o in doc.objects.iter().filter(|o| o.type_code == 68) {
            let Some(Geometry::Extrusion { profile, .. }) = o.geometry.get(1) else {
                continue;
            };
            let thickness = (profile[0][0] - profile[3][0]).hypot(profile[0][1] - profile[3][1]);
            if thickness <= 0.0 {
                continue;
            }
            // Walls without a component list (unstyled VW2025 walls) have none.
            let (Some(first), Some(last)) = (o.components.first(), o.components.last()) else {
                continue;
            };
            n += 1;
            let tiles = o.components.windows(2).all(|w| w[0].inner == w[1].outer);
            ok += usize::from(tiles && (first.outer - last.inner - thickness).abs() < 0.01);
            layered += usize::from(o.components.len() > 1);
        }
    }
    eprintln!("walls whose components tile them: {ok}/{n} ({layered} with several layers)");
    assert!(n == 0 || ok * 100 >= n * 95, "{ok}/{n}");
}

#[test]
fn layers_name_an_existing_story_below_them() {
    let (mut n, mut ok, mut at, mut stories) = (0, 0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        stories += doc.stories.len();
        for l in &doc.layers {
            let Some(s) = &l.story else { continue };
            n += 1;
            // A layer sits on its story or on one of the story's levels above it.
            let Some(st) = doc.stories.iter().find(|st| &st.name == s) else {
                continue;
            };
            ok += usize::from(l.elevation >= st.elevation);
            at += usize::from(l.elevation == st.elevation);
        }
    }
    eprintln!("stories: {stories}, layers on or above their story: {ok}/{n} ({at} exactly on it)");
    assert!(n == 0 || ok == n, "{ok}/{n}");
}

#[test]
fn slab_components_add_up_to_the_slab() {
    use vwx_model::Geometry;
    let (mut n, mut ok) = (0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        for o in doc.objects.iter().filter(|o| o.type_code == 71) {
            let (Some(first), Some(last)) = (o.components.first(), o.components.last()) else {
                continue;
            };
            let Some(Geometry::Extrusion { depth, .. }) = o
                .geometry
                .iter()
                .find(|g| matches!(g, Geometry::Extrusion { .. }))
            else {
                continue;
            };
            n += 1;
            let tiles = o.components.windows(2).all(|w| w[0].inner == w[1].outer);
            ok += usize::from(tiles && (first.outer - last.inner - depth).abs() < 0.01);
        }
    }
    eprintln!("slabs whose components add up to their thickness: {ok}/{n}");
    assert!(n == 0 || ok == n, "{ok}/{n}");
}

#[test]
fn display_units_and_georeference_are_read() {
    let (mut n, mut units, mut georef, mut epsg) = (0, 0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        if c.header.format_revision < 0x9c0 {
            continue;
        }
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        n += 1;
        let s = &doc.source;
        eprintln!(
            "{:?} {:?} {:?} {:?}",
            s.display_unit,
            s.display_unit_name,
            s.units_per_inch,
            s.georeference.as_ref().map(|g| (
                g.epsg,
                g.latitude,
                g.longitude,
                g.origin_x,
                g.origin_y,
                g.crs_name.clone()
            ))
        );
        let known = match s.display_unit.as_deref() {
            Some("mm") => s.units_per_inch == Some(25.4),
            Some("cm") => s.units_per_inch == Some(2.54),
            Some("m") => s.units_per_inch == Some(0.0254),
            Some("\"") | Some("'") => s.units_per_inch == Some(1.0),
            _ => false,
        };
        units += usize::from(known);
        if let Some(g) = &s.georeference {
            georef += 1;
            epsg +=
                usize::from(g.epsg.is_some() && g.wkt.as_deref().is_some_and(|w| w.ends_with(']')));
        }
    }
    eprintln!("VW2018+ files: {n}, display unit read and consistent: {units}, georeferenced: {georef} ({epsg} with EPSG and full WKT)");
    assert!(n == 0 || units == n, "{units}/{n}");
    assert_eq!(georef, epsg);
}

#[test]
fn layer_and_class_visibility_is_read() {
    let (
        mut files,
        mut with_visible,
        mut hidden_layers,
        mut hidden_classes,
        mut none_visible,
        mut none_total,
    ) = (0, 0, 0, 0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        if c.header.format_revision < 0x9c0 {
            continue;
        }
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        let design: Vec<_> = doc
            .layers
            .iter()
            .filter(|l| l.kind == vwx_model::LayerKind::Design)
            .collect();
        if design.is_empty() {
            continue;
        }
        files += 1;
        // The active layer is always visible: a design layer, or a sheet
        // layer (the Ladybug sample hides all ten design layers).
        with_visible += usize::from(doc.layers.iter().any(|l| l.visible));
        hidden_layers += doc.layers.iter().filter(|l| !l.visible).count();
        hidden_classes += doc.classes.iter().filter(|c| !c.visible).count();
        for c in doc.classes.iter().filter(|c| c.name == "None") {
            none_total += 1;
            none_visible += usize::from(c.visible);
        }
    }
    eprintln!("files {files}, with a visible layer {with_visible}; hidden layers {hidden_layers}, hidden classes {hidden_classes}; class None visible {none_visible}/{none_total}");
    assert_eq!(with_visible, files);
    assert_eq!(none_visible, none_total);
}

#[test]
fn styles_are_listed_with_their_layers() {
    use std::collections::BTreeMap;
    let mut by_kind: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        for s in &doc.styles {
            let e = by_kind.entry(format!("{:?}", s.kind)).or_default();
            e.0 += 1;
            let tiles = s.components.windows(2).all(|w| w[0].inner == w[1].outer);
            e.1 += usize::from(!s.components.is_empty() && tiles);
        }
    }
    eprintln!("styles (kind: total, with tiling layers): {by_kind:?}");
    assert!(by_kind.values().all(|&(n, ok)| ok == n), "{by_kind:?}");
}

#[test]
fn custom_property_sets_are_read() {
    let (mut files, mut sets, mut props, mut typed) = (0, 0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(doc) = vwx_binary::document::build(&c, None) else {
            continue;
        };
        if doc.custom_property_sets.is_empty() {
            continue;
        }
        files += 1;
        for s in &doc.custom_property_sets {
            sets += 1;
            for p in &s.properties {
                props += 1;
                typed += usize::from(p.data_type.starts_with("Ifc"));
            }
        }
    }
    eprintln!("files with custom psets {files}: {sets} sets, {props} properties, {typed} with an Ifc type");
    assert_eq!(typed, props);
}

#[test]
fn viewports_sit_on_sheets_with_scale_crop_and_visibility() {
    let (mut n, mut cropped, mut with_layers, mut plan_crops, mut crop_fits) = (0, 0, 0, 0, 0);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else {
            continue;
        };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        for v in &doc.viewports {
            n += 1;
            eprintln!(
                "{}: {:?} #{:?} 1:{:?} sheet {:?} box {:?} view {:?} crop {:?} annotations {} layers {:?} classes {}",
                f.file_name().unwrap().to_string_lossy(),
                v.name,
                v.drawing_number,
                v.scale,
                v.sheet_layer,
                v.paper_box,
                &v.view[..3],
                v.crop.is_some(),
                v.annotations.len(),
                v.layers.iter().map(|l| (&l.name, l.visible)).collect::<Vec<_>>(),
                v.classes.len()
            );
            // Every viewport is on a sheet layer, with a scale and a paper box.
            let sheet = doc
                .layers
                .iter()
                .find(|l| Some(&l.name) == v.sheet_layer.as_ref());
            assert_eq!(
                sheet.map(|l| l.kind),
                Some(vwx_model::LayerKind::Sheet),
                "{:?}",
                v.name
            );
            assert!(v.scale.is_some() && v.paper_box.is_some(), "{:?}", v.name);
            // Layers named by the viewport are design layers of the file.
            for l in &v.layers {
                let dl = doc.layers.iter().find(|d| d.name == l.name);
                assert_eq!(
                    dl.map(|d| d.kind),
                    Some(vwx_model::LayerKind::Design),
                    "{}",
                    l.name
                );
            }
            let crop = v.crop.as_deref().and_then(|id| doc.object(id));
            cropped += usize::from(crop.is_some_and(|o| !o.geometry.is_empty()));
            // A plan viewport's crop, in model millimetres, divided by the
            // scale spans the width of its box on the paper.
            if let (Some(vwx_model::Geometry::Polyline { points, .. }), true) = (
                crop.and_then(|o| o.geometry.first()),
                v.view == [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            ) {
                let xs = points.iter().map(|p| p[0]);
                let w = xs.clone().fold(f64::MIN, f64::max) - xs.fold(f64::MAX, f64::min);
                let b = v.paper_box.unwrap();
                eprintln!(
                    "  crop width on paper {:.2} mm, box width {:.2} mm",
                    w / v.scale.unwrap(),
                    b[2] - b[0]
                );
                plan_crops += 1;
                crop_fits += usize::from((w / v.scale.unwrap() - (b[2] - b[0])).abs() < 0.5);
                // The box also holds annotations outside the crop, never less.
                assert!(w / v.scale.unwrap() <= b[2] - b[0] + 0.5, "{:?}", v.name);
            }
            with_layers += usize::from(!v.layers.is_empty() && !v.classes.is_empty());
        }
    }
    eprintln!("viewports {n}, cropped {cropped}, with visibility lists {with_layers}, plan crops fitting the paper box {crop_fits}/{plan_crops}");
    assert!(
        n == 0 || (n >= 45 && with_layers == n && crop_fits >= 10),
        "{with_layers}/{n}, {crop_fits}/{plan_crops}"
    );
}

#[test]
fn saving_an_unchanged_file_gives_the_same_bytes() {
    use vwx_binary::write::VwxFile;
    let mut checked = 0;
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(file) = VwxFile::open(&bytes) else {
            continue;
        };
        assert!(file.to_bytes() == bytes, "{}", f.display());
        // The parents the writer computes are the reader's.
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let recs = vwx_binary::records(&c.body).unwrap();
        assert_eq!(
            file.parents(),
            vwx_binary::document::parents(&recs),
            "{}",
            f.display()
        );
        checked += 1;
    }
    eprintln!("saved {checked} files unchanged");
}

#[test]
fn object_records_name_the_objects_of_the_document() {
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(recs) = vwx_binary::records(&c.body) else {
            continue;
        };
        let doc = vwx_binary::document::build(&c, None).unwrap();
        // The document drops some objects after building (slab profiles
        // folded into their slab); every one it keeps has its record.
        let ids: std::collections::HashSet<String> = vwx_binary::document::object_records(&recs)
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        for o in &doc.objects {
            assert!(ids.contains(&o.id), "{} {}", f.display(), o.id);
        }
    }
}

#[test]
fn record_values_encode_back_to_their_bytes() {
    use vwx_binary::recordfmt::{Format, RECORD_TYPE};
    let (mut same, mut total, mut changed) = (0usize, 0usize, 0usize);
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(c) = vwx_binary::Container::parse(&bytes) else {
            continue;
        };
        let Ok(recs) = vwx_binary::records(&c.body) else {
            continue;
        };
        let formats: std::collections::HashMap<u32, Format> = recs
            .iter()
            .filter_map(Format::parse)
            .map(|f| (f.index, f))
            .collect();
        let Some(p) = formats.values().next().map(|f| f.payload) else {
            continue;
        };
        for r in recs.iter().filter(|r| r.type_code == RECORD_TYPE) {
            let Some(idx) = r
                .data
                .get(p..p + 4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            else {
                continue;
            };
            let Some(fmt) = formats.get(&idx) else {
                continue;
            };
            let Some(values) = fmt.values(r) else {
                continue;
            };
            total += 1;
            let enc = fmt.encode(r.data, &values).unwrap();
            if enc == r.data {
                same += 1;
            }
            // Rewriting every value with itself gives the same bytes; writing
            // a longer text reads back.
            if let Some((n, v)) = values
                .iter()
                .find(|(_, v)| matches!(v, vwx_model::Value::Text(_)))
            {
                let t = vwx_model::Value::Text(format!(
                    "{}x",
                    match v {
                        vwx_model::Value::Text(t) => t,
                        _ => unreachable!(),
                    }
                ));
                let enc = fmt.encode(r.data, &[(n.clone(), t.clone())]).unwrap();
                let back = vwx_binary::RawRecord { data: &enc, ..*r };
                let got = fmt.values(&back).unwrap();
                assert_eq!(got.iter().find(|(m, _)| m == n).map(|(_, v)| v), Some(&t));
                changed += 1;
            }
        }
    }
    eprintln!("record values re-encoded byte for byte: {same}/{total}; text rewrites read back: {changed}");
    assert!(same * 100 >= total * 99, "{same}/{total}");
}
