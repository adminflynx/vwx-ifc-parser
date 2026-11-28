//! Checks against the local sample corpus in `samples/private/`.
//! Skipped (passes trivially) when the folder is absent, e.g. in CI.

use std::path::PathBuf;
use vwx_binary::Header;

fn corpus() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/private");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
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
        let Ok(h) = Header::parse(&bytes) else { continue };
        if h.app_version.0 < 21 {
            continue; // VW13 (2008) uses another record layout, not handled yet
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        let recs = vwx_binary::records(&c.body).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        assert!(recs.iter().any(|r| r.type_code == 31), "{}: no layer record", f.display());
        assert!(recs.iter().any(|r| r.type_code == 94), "{}: no class record", f.display());
        checked += 1;
    }
    eprintln!("tiled {checked} sample bodies");
}

#[test]
fn vw2018_and_later_expose_layer_and_class_names() {
    let mut checked = 0;
    for f in corpus() {
        let bytes = std::fs::read(&f).unwrap();
        let Ok(h) = Header::parse(&bytes) else { continue };
        if h.app_version.0 < 23 {
            continue; // VW2016 name table layout not decoded yet
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        assert!(!doc.layers.is_empty(), "{}: no layers", f.display());
        assert!(doc.layers.iter().all(|l| !l.name.is_empty()), "{}: unnamed layer", f.display());
        assert!(doc.classes.len() >= 2, "{}: expected at least None and Dimension classes", f.display());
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
        let Ok(h) = Header::parse(&bytes) else { continue };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        formats += doc.record_formats.len();
        with_fields += doc.record_formats.iter().filter(|r| !r.fields.is_empty()).count();
        ifc_objects += doc.objects.iter().filter(|o| o.ifc.is_some()).count();
    }
    eprintln!("record formats with fields: {with_fields}/{formats}; objects with IFC data: {ifc_objects}");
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
        let Ok(h) = Header::parse(&bytes) else { continue };
        if h.app_version.0 < 23 {
            continue;
        }
        let c = vwx_binary::Container::parse(&bytes).unwrap();
        let doc = vwx_binary::document::build(&c, None).unwrap();
        for o in doc.objects.iter().filter(|o| matches!(o.type_code, 2..=6 | 21 | 68)) {
            let e = seen.entry(o.type_code).or_default();
            e.0 += 1;
            e.1 += usize::from(!o.geometry.is_empty());
        }
    }
    eprintln!("decoded geometry (type: decoded/total): {seen:?}");
    let ratio = |t: u16| seen.get(&t).map(|&(n, ok)| ok as f64 / n as f64);
    // Lines always decode. Rectangles and polygons on a 3D working plane
    // (2D/3D hybrid files) use another layout and are still skipped.
    assert!(ratio(2).is_none_or(|r| r > 0.99), "lines: {seen:?}");
    assert!(ratio(5).is_none_or(|r| r > 0.8), "polygons: {seen:?}");
    assert!(ratio(3).is_none_or(|r| r > 0.5), "rectangles: {seen:?}");
    assert!(ratio(6).is_none_or(|r| r > 0.9), "arcs: {seen:?}");
    assert!(ratio(21).is_none_or(|r| r > 0.95), "polylines: {seen:?}");
    assert!(ratio(68).is_none_or(|r| r > 0.9), "walls: {seen:?}");
}
