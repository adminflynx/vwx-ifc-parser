//! Builds a [`vwx_model::Document`] from the decoded records.
//!
//! What is filled today: source info, layers (with names), classes, record
//! formats with their fields, and one [`vwx_model::Object`] per drawable or
//! BIM record with its type, name, layer, class, parent, attached records,
//! IFC data and geometry (2D objects, polylines and straight walls).

use crate::container::Container;
use crate::names::NameTable;
use crate::record::{records, RawRecord, RecordError};
use crate::recordfmt::{pset_properties, Format};
use std::collections::BTreeMap;
use vwx_model::{
    Class, Document, Geometry, IfcData, Layer, LayerKind, Object, ObjectType, PropertySet, Record,
    RecordFormat, SourceInfo, Story, SymbolDefinition, Value, SCHEMA_VERSION,
};

/// Adds a decoded record to an object. Data Manager records become IFC data:
/// `NNA_Pset_*` (and other `NNA_*` records with `prmN_*` fields) are property
/// sets, `NNA_Ifc<Entity>` / `NNA_TIfc<Entity>` give the IFC entity.
fn attach_record(
    obj: &mut Object,
    format: &str,
    plugin_parameters: bool,
    values: Vec<(String, Value)>,
) {
    if let Some(rest) = format.strip_prefix("NNA_") {
        let entity = rest
            .strip_prefix('T')
            .filter(|e| e.starts_with("Ifc"))
            .or(rest.strip_prefix("Ifc").map(|_| rest));
        let has_params = values.iter().any(|(n, _)| n.starts_with("prm"));
        if let Some(entity) = entity.filter(|e| e.starts_with("Ifc")) {
            let ifc = obj.ifc.get_or_insert_with(|| IfcData {
                entity: entity.to_string(),
                predefined_type: None,
                global_id: None,
                property_sets: Vec::new(),
            });
            if let Some((_, Value::Text(guid))) = values.iter().find(|(n, _)| n == "IFC_UUID") {
                if !guid.is_empty() {
                    ifc.global_id = Some(guid.clone());
                }
            }
            if has_params {
                let props = pset_properties(&values);
                if !props.is_empty() {
                    ifc.property_sets.push(PropertySet {
                        name: format!("{entity} attributes"),
                        properties: props.into_iter().collect(),
                    });
                }
            }
            return;
        }
        if has_params {
            let ifc = obj.ifc.get_or_insert_with(|| IfcData {
                entity: String::new(),
                predefined_type: None,
                global_id: None,
                property_sets: Vec::new(),
            });
            ifc.property_sets.push(PropertySet {
                name: rest.to_string(),
                properties: pset_properties(&values).into_iter().collect(),
            });
            return;
        }
    }
    // A plug-in object's parameter record is named after the plug-in
    // ("Slab", "Door", "Lighting Pipe", ...).
    if plugin_parameters && obj.plugin_name.is_none() {
        obj.plugin_name = Some(format.to_string());
        obj.parameters = values.into_iter().collect();
        return;
    }
    obj.records.push(Record {
        format: format.to_string(),
        values: values.into_iter().collect(),
    });
}

/// Layer elevation, default wall height and scale.
///
/// After the layer's box (ending at 0x1FC, 0x1F0 in VW2018/2019) comes a
/// block whose length depends on the saving version: 18 bytes up to VW2024,
/// 36 in VW2025, 34 in VW2026. It ends at a field `X` (f64, often 1000)
/// followed by u16 1; the scale is the f64 at X + 0x6C. Elevation and
/// default wall height are the f64 at X - 0x10 and X - 8 (0x20E and 0x216 in
/// VW2026), confirmed on a VW2026 file whose first-floor layers sit at 3550.
/// VW2025 keeps them at those same absolute offsets, X - 0x12 and X - 0xA,
/// confirmed on a VW2025 show file (stage 400, first floor 3550 with its
/// walls based at 3550, rig 4400). Blocks up to VW2024 hold zeros at X - 0x10
/// in every sample (none has raised layers), read the same way. The layer kind is
/// the u16 at X + 0x2E: 1 design, 2 sheet (all versions; sheet layers are the
/// numbered ones).
fn layer_levels(r: &RawRecord<'_>) -> (f64, f64, Option<f64>, LayerKind) {
    let d = r.data;
    let f = |o: usize| {
        d.get(o..o + 8)
            .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
            .filter(|v| *v == 0.0 || (v.is_normal() && v.abs() < 1e7))
    };
    let one = |o: usize| d.get(o..o + 2) == Some(&[1, 0][..]);
    let Some(x) = [0x1FC + 34, 0x1FC + 36, 0x1FC + 18, 0x1F0 + 18]
        .into_iter()
        .find(|&x| one(x + 8) && f(x + 0x6C).is_some_and(|s| s > 0.0))
    else {
        return (0.0, 0.0, None, LayerKind::Design);
    };
    let scale = f(x + 0x6C);
    let kind = if d.get(x + 0x2E..x + 0x30) == Some(&[2, 0][..]) {
        LayerKind::Sheet
    } else {
        LayerKind::Design
    };
    // VW2025's 36-byte block has the two values 2 bytes earlier relative
    // to X (both versions keep them at 0x20E and 0x216).
    let (e, w) = if x == 0x1FC + 36 {
        (x - 0x12, x - 0x0A)
    } else {
        (x - 0x10, x - 8)
    };
    (
        f(e).unwrap_or(0.0),
        f(w).filter(|v| *v >= 0.0).unwrap_or(0.0),
        scale,
        kind,
    )
}

/// Visibility of a layer (31) or class (94), i16 as VectorScript's
/// `GetLVis`/`GetCVis`: 0 visible, -1 hidden, 2 grayed. Layers keep it at
/// 0xD8 (0xCC before revision 0x9e0), classes at 0xB6 (0xAE). Hidden in the
/// corpus: "Sketch-*", "NonPlot", "非出力" (non-output) classes, scan and
/// annotation layers, and all but two step layers of a tutorial file.
fn visibility(r: &RawRecord<'_>, rev: u32) -> Option<i16> {
    let new = rev >= crate::geometry::REVISION_2021;
    let at = match r.type_code {
        31 if new => 0xD8,
        31 => 0xCC,
        94 if new => 0xB6,
        94 => 0xAE,
        _ => return None,
    };
    if rev < 0x9c0 {
        return None;
    }
    let v = i16::from_le_bytes(r.data.get(at..at + 2)?.try_into().unwrap());
    matches!(v, 0 | -1 | 2).then_some(v)
}

/// Object UUID: 16 bytes at 0x38 of every object record, unique in a file
/// and kept across saves (52706 of 54219 objects match between the VW2018
/// and VW2022 saves of one document). Formatted in stored byte order, which
/// gives RFC 4122 version 4 UUIDs.
pub fn object_uuid(r: &RawRecord<'_>) -> Option<String> {
    let b = r.data.get(0x38..0x48)?;
    if b.iter().all(|&x| x == 0) || b[6] >> 4 != 4 || b[8] >> 6 != 0b10 {
        return None;
    }
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    ))
}

/// Symbol instances (type 15) name their definition by its name-table
/// index, u32 at 0x8E (0x82 in VW2018).
fn symbol_ref(r: &RawRecord<'_>, rev: u32) -> Option<u32> {
    if r.type_code != crate::geometry::SYMBOL_INSTANCE {
        return None;
    }
    let at = if rev >= crate::geometry::REVISION_2021 {
        0x8E
    } else {
        0x82
    };
    r.data
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

/// Record type that owns the list of plug-in parameter formats.
const PLUGIN_FORMAT_LIST: u8 = 57;

/// End-of-list marker records: type 0, length 0x58.
fn is_end_marker(r: &RawRecord<'_>) -> bool {
    r.type_code == 0 && r.len == 0x58
}

/// Owner (container) reference stored by every record at 0x26.
pub fn owner_ref(r: &RawRecord<'_>) -> u64 {
    r.data
        .get(0x26..0x2E)
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .unwrap_or(0)
}

/// Name index stored at 0x1A.
pub fn name_index(r: &RawRecord<'_>) -> u32 {
    u32::from_le_bytes(r.data[0x1A..0x1E].try_into().unwrap())
}

/// Class index of a drawable object, u16 at 0x20 (an index into the name table).
pub fn class_index(r: &RawRecord<'_>) -> u32 {
    u16::from_le_bytes([r.data[0x20], r.data[0x21]]) as u32
}

/// Some records (layers) carry their own name at the end:
/// `u32 byte_len, UTF-16LE name, zero padding`.
pub fn trailing_name(r: &RawRecord<'_>) -> Option<String> {
    let d = r.data;
    let mut end = d.len();
    while end > 0 && d[end - 1] == 0 {
        end -= 1;
    }
    // Account for a final NUL byte of the last UTF-16 unit.
    let end = end + (end % 2);
    let mut best = None;
    for start in (RECORD_NAME_MIN..end.saturating_sub(4)).rev().take(1024) {
        let len = u32::from_le_bytes(d[start..start + 4].try_into().unwrap()) as usize;
        if len == 0 || !len.is_multiple_of(2) || start + 4 + len != end {
            continue;
        }
        let units: Vec<u16> = crate::utf16le_units(&d[start + 4..end]);
        if let Ok(s) = String::from_utf16(&units) {
            if s.chars().all(|c| !c.is_control()) {
                best = Some(s);
                break;
            }
        }
    }
    best
}

const RECORD_NAME_MIN: usize = 0x30;

/// Parent of each record (index into `recs`), rebuilt from owner references.
///
/// Every record names its container list at 0x26. The first time a list
/// value appears, the list belongs to the record just before it in the
/// stream; later records with the same value are siblings in that list.
pub fn parents(recs: &[RawRecord<'_>]) -> Vec<Option<usize>> {
    let mut list_owner: BTreeMap<u64, Option<usize>> = BTreeMap::new();
    let mut out = Vec::with_capacity(recs.len());
    let mut prev: Option<usize> = None;
    for (i, r) in recs.iter().enumerate() {
        let o = owner_ref(r);
        let parent = *list_owner.entry(o).or_insert(prev);
        out.push(parent);
        if !is_end_marker(r) {
            prev = Some(i);
        }
    }
    out
}

/// Record index of every object [`build`] makes, with its id, in the order
/// of `Document::objects`. Lets a writer find the record of an object.
pub fn object_records(recs: &[RawRecord<'_>]) -> Vec<(usize, String)> {
    let mut used = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (i, r) in recs.iter().enumerate() {
        if is_end_marker(r)
            || r.type_code == crate::viewport::VIEWPORT
            || r.type_code == SOLID_CACHE
            || r.type_code == crate::geometry::MESH_FACE
        {
            continue;
        }
        let t = ObjectType::from_code(r.type_code as u16);
        if matches!(
            t,
            ObjectType::Layer
                | ObjectType::SymbolDefinition
                | ObjectType::ClassDefinition
                | ObjectType::RecordFormat
                | ObjectType::Record
        ) || !is_model_object(t)
        {
            continue;
        }
        let id = match object_uuid(r) {
            Some(u) if used.insert(u.clone()) => u,
            _ => format!("rec{:08x}", r.offset),
        };
        out.push((i, id));
    }
    out
}

pub fn build(container: &Container, file_name: Option<String>) -> Result<Document, RecordError> {
    let recs = records(&container.body)?;
    let names = NameTable::from_records(&recs);
    let h = &container.header;
    let units = crate::settings::units(&container.prefix, h.format_revision);

    let mut doc = Document {
        schema_version: SCHEMA_VERSION,
        source: SourceInfo {
            file_name,
            vectorworks_version: Some(format!(
                "{}.{}.{}",
                h.app_version.0, h.app_version.1, h.app_version.2
            )),
            display_unit: units.as_ref().map(|u| u.mark.clone()),
            display_unit_name: units.as_ref().map(|u| u.name.clone()),
            units_per_inch: units.as_ref().map(|u| u.per_inch),
            producer: Some(concat!("vwx-binary ", env!("CARGO_PKG_VERSION")).to_string()),
            georeference: crate::settings::georeference(&recs),
        },
        stories: Vec::new(),
        layers: Vec::new(),
        classes: Vec::new(),
        record_formats: Vec::new(),
        symbol_definitions: Vec::new(),
        materials: Vec::new(),
        styles: Vec::new(),
        custom_property_sets: crate::settings::custom_property_sets(&recs),
        objects: Vec::new(),
        viewports: Vec::new(),
    };

    let name_of = |r: &RawRecord<'_>| {
        names
            .get(name_index(r))
            .map(str::to_string)
            .or_else(|| trailing_name(r))
    };

    // Record formats first: records can appear before their format.
    let formats: BTreeMap<u32, Format> = recs
        .iter()
        .filter_map(Format::parse)
        .map(|f| (f.index, f))
        .collect();
    let format_payload = formats.values().next().map(|f| f.payload);

    let parent = parents(&recs);
    // Plug-in parameter formats (and those of tools and shaders) are kept in
    // the list owned by a type-57 record; ordinary and Data Manager formats
    // live elsewhere.
    let plugin_formats: std::collections::BTreeSet<u32> = recs
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            r.type_code == crate::recordfmt::RECORD_FORMAT_TYPE
                && parent[*i].is_some_and(|p| recs[p].type_code == PLUGIN_FORMAT_LIST)
        })
        .map(|(_, r)| name_index(r))
        .collect();
    // Index of the Object created for each record, and layer name per record.
    let mut object_of: Vec<Option<usize>> = vec![None; recs.len()];
    let mut id_of: Vec<Option<String>> = vec![None; recs.len()];
    let mut used_ids = std::collections::HashSet::new();
    let mut layer_of: Vec<Option<String>> = vec![None; recs.len()];
    // 3D view each layer was saved in (see geometry::decode_in_view).
    let mut views: BTreeMap<String, [f64; 9]> = BTreeMap::new();
    // Symbol definition (index into doc.symbol_definitions) containing each record.
    let mut symdef_of: Vec<Option<usize>> = vec![None; recs.len()];
    let mut bodies: Vec<(String, crate::xtmesh::Mesh)> = Vec::new();
    let mut layer_names: BTreeMap<u32, String> = BTreeMap::new();
    let mut viewports: Vec<(usize, crate::viewport::RawViewport)> = Vec::new();
    let model_ancestor = |i: usize, object_of: &Vec<Option<usize>>| {
        let mut cur = parent[i];
        while let Some(p) = cur {
            if object_of[p].is_some() {
                return object_of[p];
            }
            cur = parent[p];
        }
        None
    };
    for (i, r) in recs.iter().enumerate() {
        if is_end_marker(r) {
            continue;
        }
        layer_of[i] = parent[i].and_then(|p| layer_of[p].clone());
        symdef_of[i] = parent[i].and_then(|p| symdef_of[p]);
        match ObjectType::from_code(r.type_code as u16) {
            ObjectType::Layer => {
                let name = name_of(r).unwrap_or_else(|| format!("Layer {}", name_index(r)));
                layer_of[i] = Some(name.clone());
                layer_names.insert(name_index(r), name.clone());
                if let Some(v) = crate::geometry::layer_view(r, h.format_revision) {
                    views.insert(name.clone(), v);
                }
                let (elevation, wall_height, scale, kind) = layer_levels(r);
                doc.layers.push(Layer {
                    name,
                    kind,
                    story: layer_story(r, &names),
                    elevation,
                    wall_height,
                    scale,
                    visible: visibility(r, h.format_revision) != Some(-1),
                    grayed: visibility(r, h.format_revision) == Some(2),
                });
            }
            ObjectType::SymbolDefinition => {
                symdef_of[i] = Some(doc.symbol_definitions.len());
                doc.symbol_definitions.push(SymbolDefinition {
                    name: name_of(r).unwrap_or_else(|| format!("Symbol {}", name_index(r))),
                    children: Vec::new(),
                });
            }
            ObjectType::ClassDefinition => {
                if let Some(name) = names.get(name_index(r)) {
                    let v = visibility(r, h.format_revision);
                    doc.classes.push(Class {
                        name: name.to_string(),
                        visible: v != Some(-1),
                        grayed: v == Some(2),
                    });
                }
            }
            ObjectType::RecordFormat => {
                if let Some(name) = names.get(name_index(r)) {
                    let fields = formats
                        .get(&name_index(r))
                        .map(Format::field_defs)
                        .unwrap_or_default();
                    doc.record_formats.push(RecordFormat {
                        name: name.to_string(),
                        fields,
                        is_plugin_parameters: plugin_formats.contains(&name_index(r)),
                    });
                }
            }
            ObjectType::Record => {
                // A record belongs to its closest model-object ancestor.
                let Some(oi) = model_ancestor(i, &object_of) else {
                    continue;
                };
                let (Some(p), Some(obj)) = (format_payload, doc.objects.get_mut(oi)) else {
                    continue;
                };
                let Some(idx) = r
                    .data
                    .get(p..p + 4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                else {
                    continue;
                };
                let (Some(fmt), Some(fmt_name)) = (formats.get(&idx), names.get(idx)) else {
                    continue;
                };
                let Some(values) = fmt.values(r) else {
                    continue;
                };
                attach_record(obj, fmt_name, plugin_formats.contains(&idx), values);
            }
            _ if r.type_code == crate::viewport::VIEWPORT => {
                if let Some(v) = crate::viewport::parse(r, h.format_revision) {
                    viewports.push((i, v));
                }
            }
            _ if r.type_code == SOLID_CACHE => {
                // Evaluated body (Parasolid) of the closest model object.
                let Some(oi) = model_ancestor(i, &object_of) else {
                    continue;
                };
                if let Some(mesh) = crate::xtmesh::solid_cache_mesh(r.data) {
                    bodies.push((doc.objects[oi].id.clone(), mesh));
                }
            }
            _ if r.type_code == crate::geometry::MESH_FACE => {
                let (Some(oi), Some(face)) = (
                    model_ancestor(i, &object_of),
                    crate::geometry::mesh_face(r, h.format_revision),
                ) else {
                    continue;
                };
                if let Some(Geometry::Mesh { vertices, faces }) =
                    doc.objects[oi].geometry.first_mut()
                {
                    if face.iter().all(|&k| (k as usize) < vertices.len()) {
                        faces.push(face);
                    }
                }
            }
            t if is_model_object(t) => {
                let parent_obj = model_ancestor(i, &object_of).map(|p| doc.objects[p].id.clone());
                let id = match object_uuid(r) {
                    Some(u) if used_ids.insert(u.clone()) => u,
                    _ => format!("rec{:08x}", r.offset),
                };
                if let (None, Some(sd)) = (&parent_obj, symdef_of[i]) {
                    doc.symbol_definitions[sd].children.push(id.clone());
                }
                object_of[i] = Some(doc.objects.len());
                id_of[i] = Some(id.clone());
                doc.objects.push(Object {
                    id,
                    type_code: r.type_code as u16,
                    name: names.get(name_index(r)).map(str::to_string),
                    layer: layer_of[i].clone(),
                    class: names.get(class_index(r)).map(str::to_string),
                    parent: parent_obj,
                    plugin_name: None,
                    parameters: Default::default(),
                    records: Vec::new(),
                    ifc: None,
                    symbol: symbol_ref(r, h.format_revision)
                        .and_then(|k| names.get(k))
                        .map(str::to_string),
                    transform: crate::geometry::transform(r, h.format_revision),
                    geometry: {
                        let g = crate::geometry::decode_all(r, h.format_revision);
                        match layer_of[i].as_ref().and_then(|l| views.get(l)) {
                            Some(v) if g.is_empty() => {
                                crate::geometry::decode_in_view(r, h.format_revision, v)
                                    .into_iter()
                                    .collect()
                            }
                            _ => g,
                        }
                    },
                    opening: None,
                    components: Vec::new(),
                    style: None,
                    wall_record: None,
                    slab_base: None,
                });
            }
            _ => {}
        }
    }
    doc.viewports = build_viewports(
        &recs,
        &parent,
        &id_of,
        &layer_of,
        &layer_names,
        &names,
        viewports,
        h.format_revision,
    );
    // place_walls and attach_components first: build_extrusions removes objects, which shifts the
    // indices in object_of.
    place_walls(&mut doc, &recs, &object_of, h.format_revision);
    attach_components(
        &mut doc,
        &recs,
        &parent,
        &object_of,
        &names,
        h.format_revision,
    );
    build_extrusions(&mut doc, &recs, &object_of, h.format_revision);
    build_booleans(&mut doc, &recs, &id_of, h.format_revision);
    attach_bodies(&mut doc, bodies);
    find_openings(&mut doc);
    doc.stories = stories(&recs, &names);
    Ok(doc)
}

/// Aux record (type 76) FourCC of a building story, stored reversed.
const STORY_FOURCC: &[u8; 4] = b"YRTS";

/// Building stories: aux records `STRY`, children of an `STRL` list.
///
/// The story name is the name-table entry at 0x1A. At 0x64 comes a u32 byte
/// length `L` of a UTF-16LE block starting with the BOM `ff fe` at 0x68 that
/// holds the level suffix (NUL-terminated). Then u32 8 at 0x68 + L and the
/// story elevation, f64 at 0x6C + L. Sorted bottom to top.
pub fn stories(recs: &[RawRecord<'_>], names: &NameTable) -> Vec<Story> {
    let mut out: Vec<Story> = recs.iter().filter_map(|r| story(r, names)).collect();
    out.sort_by(|a, b| a.elevation.total_cmp(&b.elevation));
    out
}

fn story(r: &RawRecord<'_>, names: &NameTable) -> Option<Story> {
    if r.type_code != 76 || r.data.get(0x50..0x54) != Some(&STORY_FOURCC[..]) {
        return None;
    }
    let (elevation, suffix) = story_level(r.data)?;
    Some(Story {
        name: names.get(name_index(r))?.to_string(),
        elevation,
        suffix,
    })
}

/// Elevation and level suffix of a `STRY` record.
fn story_level(d: &[u8]) -> Option<(f64, Option<String>)> {
    let l = u32::from_le_bytes(d.get(0x64..0x68)?.try_into().unwrap()) as usize;
    let text = d.get(0x68..0x68 + l)?;
    let units: Vec<u16> =
        crate::utf16le_units(text.strip_prefix(&[0xff, 0xfe][..]).unwrap_or(text));
    let suffix = String::from_utf16_lossy(
        &units
            .into_iter()
            .take_while(|&u| u != 0)
            .collect::<Vec<_>>(),
    );
    let elevation = f64::from_le_bytes(d.get(0x6C + l..0x74 + l)?.try_into().unwrap());
    elevation
        .is_finite()
        .then_some((elevation, (!suffix.is_empty()).then_some(suffix)))
}

/// Story of a layer: the story's name-table index, u32 at 0xF4 of the layer
/// record (0 when the layer has no story). Only an index that names a story
/// record counts, so files without stories get none.
fn layer_story(r: &RawRecord<'_>, names: &NameTable) -> Option<String> {
    let k = u32::from_le_bytes(r.data.get(0xF4..0xF8)?.try_into().unwrap());
    (k != 0).then(|| names.get(k)).flatten().map(str::to_string)
}

/// Doors, windows and symbols whose parent is a wall become openings in it.
/// Inserts sit on the wall axis in the wall's plan frame: the offset is the
/// projection of the insert's origin on the axis, which is the centre of the
/// opening. Size is the plug-in's rough opening ([`rough_opening`], else
/// `Width` and `Height`); a window's `Elevation` is its head or its sill
/// depending on `ElevationSetAt`.
fn find_openings(doc: &mut Document) {
    use crate::geometry::{ROUND_WALL, WALL};
    let axes: BTreeMap<String, Geometry> = doc
        .objects
        .iter()
        .filter(|o| o.type_code == WALL as u16 || o.type_code == ROUND_WALL as u16)
        .filter_map(|o| Some((o.id.clone(), o.geometry.first()?.clone())))
        .collect();
    // Body vertices of each wall: its own meshes and those of its children
    // that are not inserts (the CSG solid that carries the cut body).
    let insert =
        |o: &Object| o.type_code == 86 || o.type_code == crate::geometry::SYMBOL_INSTANCE as u16;
    let mut bodies: BTreeMap<String, Vec<[f64; 3]>> = BTreeMap::new();
    for o in &doc.objects {
        let host = if axes.contains_key(&o.id) {
            Some(&o.id)
        } else {
            o.parent
                .as_ref()
                .filter(|p| axes.contains_key(*p) && !insert(o))
        };
        if let Some(h) = host {
            let v = bodies.entry(h.clone()).or_default();
            for g in &o.geometry {
                if let Geometry::Mesh { vertices, .. } = g {
                    v.extend_from_slice(vertices);
                }
            }
        }
    }
    for o in doc.objects.iter_mut() {
        let (Some(host), Some(t)) = (o.parent.as_ref(), o.transform.as_ref()) else {
            continue;
        };
        let Some(axis) = axes.get(host) else { continue };
        if !(o.type_code == 86 || o.type_code == crate::geometry::SYMBOL_INSTANCE as u16) {
            continue;
        }
        let Some(offset) = along_axis(axis, [t.matrix[0][3], t.matrix[1][3]]) else {
            continue;
        };
        let real = |k: &str| match o.parameters.get(k) {
            Some(Value::Real(v)) => Some(*v),
            Some(Value::Int(v)) => Some(*v as f64),
            _ => None,
        };
        let (width, height) = rough_opening(
            real("RoughOpeningArea"),
            real("RoughOpeningPerimater"),
            real("Width"),
        )
        .map_or((real("Width"), real("Height")), |(w, h)| (Some(w), Some(h)));
        let sill = match o.plugin_name.as_deref() {
            Some("Door") => Some(0.0),
            Some("Window") => real("Elevation").map(|e| {
                let head = matches!(o.parameters.get("ElevationSetAt"), Some(Value::Text(t)) if t.contains("Head"));
                if head { e - height.unwrap_or(0.0) } else { e }
            }),
            _ => None,
        };
        let mut opening = vwx_model::Opening {
            host: host.clone(),
            offset,
            width,
            height,
            sill,
        };
        if opening.width.is_none() {
            if let (Geometry::Line { start, end }, Some(body)) = (axis, bodies.get(host)) {
                if let Some(cut) = hole_in_body(body, *start, *end, offset) {
                    opening = vwx_model::Opening {
                        host: host.clone(),
                        ..cut
                    };
                }
            }
        }
        o.opening = Some(opening);
    }
}

/// Opening of an insert without size parameters (symbols, wall features),
/// read from the wall's evaluated body: the closest vertex planes along the
/// axis on each side of the insert are the jambs, and the heights shared by
/// both jambs other than the wall's top and bottom are the sill and head
/// (a door reaching the floor has only a head). Straight walls only.
fn hole_in_body(
    body: &[[f64; 3]],
    start: [f64; 3],
    end: [f64; 3],
    at: f64,
) -> Option<vwx_model::Opening> {
    let d = [end[0] - start[0], end[1] - start[1]];
    let len = d[0].hypot(d[1]);
    if len <= 0.0 || body.is_empty() {
        return None;
    }
    let along = |v: &[f64; 3]| ((v[0] - start[0]) * d[0] + (v[1] - start[1]) * d[1]) / len;
    let left = body
        .iter()
        .map(along)
        .filter(|&x| x < at - 1.0)
        .fold(f64::MIN, f64::max);
    let right = body
        .iter()
        .map(along)
        .filter(|&x| x > at + 1.0)
        .fold(f64::MAX, f64::min);
    if left <= 0.5 || right >= len - 0.5 {
        return None;
    }
    let heights = |x: f64| {
        let mut z: Vec<f64> = body
            .iter()
            .filter(|v| (along(v) - x).abs() < 0.5)
            .map(|v| v[2])
            .collect();
        z.sort_by(f64::total_cmp);
        z.dedup_by(|a, b| (*a - *b).abs() < 0.5);
        z
    };
    let (zl, zr) = (heights(left), heights(right));
    let bottom = body.iter().map(|v| v[2]).fold(f64::MAX, f64::min);
    let top = body.iter().map(|v| v[2]).fold(f64::MIN, f64::max);
    let inner: Vec<f64> = zl
        .into_iter()
        .filter(|z| zr.iter().any(|w| (w - z).abs() < 0.5) && z - bottom > 0.5 && top - z > 0.5)
        .collect();
    let (sill, head) = match inner[..] {
        [h] => (bottom, h),
        [s, h] => (s, h),
        _ => return None,
    };
    Some(vwx_model::Opening {
        host: String::new(),
        offset: (left + right) / 2.0,
        width: Some(right - left),
        height: Some(head - sill),
        sill: Some(sill - bottom),
    })
}

/// Component list (type 69), child of a wall, a wall style (127), a slab or
/// a plug-in: u16 count, then fixed-size components that each start with a
/// 64-unit UTF-16 name and hold u16 function, u32 class and u32 material
/// (name-table indices; the function is the u16 just before the class) and f64 outer and inner offsets from the axis. The
/// header, component size and field position change with the version
/// (VW2026: count at 0x50, 0x128 per component, offsets at +0x9A; VW2022:
/// count at 0x48, 0x118, +0x8A), so they are found by requiring the layers
/// to tile the wall: each inner offset is the next outer one.
pub fn wall_components(
    r: &RawRecord<'_>,
    names: &NameTable,
) -> Option<Vec<vwx_model::WallComponent>> {
    let d = r.data;
    let (count_at, size, k, _) = component_layout(d)?;
    let n = u16::from_le_bytes(d.get(count_at..count_at + 2)?.try_into().ok()?) as usize;
    let first = count_at + 2;
    let f = |o: usize| {
        d.get(o..o + 8)
            .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
            .filter(|v| v.is_finite() && v.abs() < 1e6)
    };
    let u32_at = |o: usize| {
        d.get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    };
    let base = |i: usize| first + i * size;
    let name_of = |o: usize| {
        u32_at(o)
            .filter(|&v| v > 0)
            .and_then(|v| names.get(v))
            .map(str::to_string)
    };
    Some(
        (0..n)
            .map(|i| {
                let b = base(i);
                let units: Vec<u16> = crate::utf16le_units(&d[b..b + 0x80])
                    .into_iter()
                    .take_while(|&u| u != 0)
                    .collect();
                vwx_model::WallComponent {
                    name: String::from_utf16_lossy(&units),
                    class: name_of(b + k - 8),
                    material: name_of(b + k - 4),
                    function: u16::from_le_bytes([d[b + k - 10], d[b + k - 9]]),
                    outer: f(b + k).unwrap(),
                    inner: f(b + k + 8).unwrap(),
                }
            })
            .collect(),
    )
}

/// Where a component list (type 69) keeps its components: the offset of the
/// u16 count, the size of each component, the position of its outer offset
/// within it and the bytes after the last one (see [`wall_components`]).
pub fn component_layout(d: &[u8]) -> Option<(usize, usize, usize, usize)> {
    let f = |o: usize| {
        d.get(o..o + 8)
            .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
            .filter(|v| v.is_finite() && v.abs() < 1e6)
    };
    for count_at in [0x50, 0x48] {
        let n = u16::from_le_bytes(d.get(count_at..count_at + 2)?.try_into().ok()?) as usize;
        let first = count_at + 2;
        if n == 0 || n > 64 {
            continue;
        }
        for tail in [2, 0] {
            let body = d.len().checked_sub(first + tail)?;
            if !body.is_multiple_of(n) || body / n < 0xA0 {
                continue;
            }
            let size = body / n;
            let base = |i: usize| first + i * size;
            let fits = |k: usize| {
                (0..n).all(|i| matches!((f(base(i) + k), f(base(i) + k + 8)), (Some(a), Some(b)) if a - b >= 0.1))
                    && (1..n).all(|i| f(base(i - 1) + k + 8) == f(base(i) + k))
            };
            // Offsets seen: +0x9A (VW2026), +0x8A and +0x8E (VW2022); other
            // positions only when none of those fits.
            let Some(k) = [0x9A, 0x8A, 0x8E]
                .into_iter()
                .chain(0x80..0xA8)
                .find(|&k| fits(k))
            else {
                continue;
            };
            return Some((count_at, size, k, tail));
        }
    }
    None
}

/// Gives walls, slabs and roofs their components: their own component list
/// (a type 69 child), else for walls the one of the wall style named by the
/// u32 at 0xF7 (VW2021+ layout).
///
/// Named wall (127), slab (107) and roof (102) styles also go to
/// `Document::styles`; how a slab or roof names its style is not known yet.
///
/// Slabs (71) and roofs (83, 87) keep the same list layout, offsets measured
/// from the slab's middle plane. Lists of unstyled slabs hold one unnamed
/// component as thick as the slab; a few default lists hold a 2-unit
/// placeholder instead, so a slab list must add up to the slab thickness.
fn attach_components(
    doc: &mut Document,
    recs: &[RawRecord<'_>],
    parent: &[Option<usize>],
    object_of: &[Option<usize>],
    names: &NameTable,
    rev: u32,
) {
    use crate::geometry::{ROUND_WALL, SLAB, WALL};
    const COMPONENTS: u8 = 69;
    const ROOF: u8 = 83;
    const ROOF_ELEMENT: u8 = 87;
    const WALL_STYLE: u8 = 127;
    const SLAB_STYLE: u8 = 107;
    const ROOF_STYLE: u8 = 102;
    let mut own: BTreeMap<usize, Vec<vwx_model::WallComponent>> = BTreeMap::new();
    let mut styles: BTreeMap<u32, (Option<String>, Vec<vwx_model::WallComponent>)> =
        BTreeMap::new();
    for (i, r) in recs
        .iter()
        .enumerate()
        .filter(|(_, r)| r.type_code == COMPONENTS)
    {
        let Some(p) = parent[i] else { continue };
        let Some(list) = wall_components(r, names) else {
            continue;
        };
        match recs[p].type_code {
            WALL | ROUND_WALL | ROOF | ROOF_ELEMENT => {
                own.insert(p, list);
            }
            SLAB => {
                let total = list[0].outer - list[list.len() - 1].inner;
                if crate::geometry::extrusion_depth(&recs[p], rev)
                    .is_none_or(|(t, _)| (t - total).abs() < 0.01)
                {
                    own.insert(p, list);
                }
            }
            WALL_STYLE | SLAB_STYLE | ROOF_STYLE => {
                let kind = match recs[p].type_code {
                    WALL_STYLE => vwx_model::StyleKind::Wall,
                    SLAB_STYLE => vwx_model::StyleKind::Slab,
                    _ => vwx_model::StyleKind::Roof,
                };
                // The unnamed styles are the document defaults.
                let name = names.get(name_index(&recs[p])).map(|n| n.to_string());
                if let Some(name) = &name {
                    doc.styles.push(vwx_model::Style {
                        name: name.clone(),
                        kind,
                        components: list.clone(),
                    });
                }
                if kind == vwx_model::StyleKind::Wall {
                    styles.insert(name_index(&recs[p]), (name, list));
                }
            }
            _ => {}
        }
    }
    for (i, r) in recs.iter().enumerate() {
        let is_wall = r.type_code == WALL || r.type_code == ROUND_WALL;
        if !is_wall && !own.contains_key(&i) {
            continue;
        }
        let Some(oi) = object_of[i] else { continue };
        let style = (is_wall && rev >= crate::geometry::REVISION_2021)
            .then(|| {
                r.data
                    .get(0xF7..0xFB)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            })
            .flatten()
            .and_then(|k| styles.get(&k));
        if let Some(o) = doc.objects.get_mut(oi) {
            o.style = style.and_then(|(name, _)| name.clone());
        }
        if let Some(list) = own
            .remove(&i)
            .or_else(|| style.map(|(_, list)| list.clone()))
        {
            if let Some(o) = doc.objects.get_mut(oi) {
                o.components = list;
            }
        }
    }
}

/// Rough opening of a door or window from its area and perimeter (the plug-in
/// keeps no width and height for it): the two sides are the roots of
/// `x² − (P/2)·x + A`, the width being the one closer to the leaf `Width`.
/// Depending on the version the rough opening adds the shim gaps or the jamb
/// width to the leaf, so this beats any fixed rule.
fn rough_opening(
    area: Option<f64>,
    perimeter: Option<f64>,
    width: Option<f64>,
) -> Option<(f64, f64)> {
    let (a, half) = (area?, perimeter? / 2.0);
    let disc = half * half - 4.0 * a;
    if a <= 0.0 || disc < 0.0 {
        return None;
    }
    let (x, y) = ((half + disc.sqrt()) / 2.0, (half - disc.sqrt()) / 2.0);
    let w = width.unwrap_or(y);
    Some(if (x - w).abs() < (y - w).abs() {
        (x, y)
    } else {
        (y, x)
    })
}

/// Distance along a wall axis (line or arc) of the point's projection, if it
/// falls on the axis (with 1 mm of slack).
fn along_axis(axis: &Geometry, p: [f64; 2]) -> Option<f64> {
    match axis {
        Geometry::Line { start, end } => {
            let d = [end[0] - start[0], end[1] - start[1]];
            let len = d[0].hypot(d[1]);
            let t = ((p[0] - start[0]) * d[0] + (p[1] - start[1]) * d[1]) / len;
            (len > 0.0 && (-1.0..=len + 1.0).contains(&t)).then_some(t.clamp(0.0, len))
        }
        Geometry::Arc {
            center,
            radius,
            start_deg,
            sweep_deg,
        } => {
            let a = (p[1] - center[1]).atan2(p[0] - center[0]).to_degrees();
            let rel = if *sweep_deg >= 0.0 {
                (a - start_deg).rem_euclid(360.0)
            } else {
                (start_deg - a).rem_euclid(360.0)
            };
            (rel <= sweep_deg.abs() + 1e-6).then_some(rel.to_radians() * radius)
        }
        _ => None,
    }
}

/// Record type of the solid cache (wireframe + Parasolid body).
const SOLID_CACHE: u8 = 114;
const GROUP: u16 = 11;

/// Parasolid bodies are given in the frame of the object's parent (they
/// include the object's own transform), with z absolute (layer elevation
/// included) when no ancestor carries a transform;
/// bring each into its object's frame and add it as a triangle mesh.
fn attach_bodies(doc: &mut Document, bodies: Vec<(String, crate::xtmesh::Mesh)>) {
    for (id, mesh) in bodies {
        let Some(oi) = doc.objects.iter().position(|o| o.id == id) else {
            continue;
        };
        // Groups inside walls cache the wall's component pieces and face
        // sheets; the wall's body is the CSG solid next to them.
        let parent_type = doc.objects[oi]
            .parent
            .as_deref()
            .and_then(|p| doc.object(p))
            .map(|p| p.type_code);
        if doc.objects[oi].type_code == GROUP && parent_type == Some(crate::geometry::WALL as u16) {
            continue;
        }
        let own = doc.objects[oi]
            .transform
            .unwrap_or(vwx_model::Transform::IDENTITY);
        let Some(to_local) = invert(&own) else {
            continue;
        };
        let parent_frame = doc.objects[oi]
            .parent
            .as_deref()
            .map(|p| doc.world_transform(p));
        let elevation = if parent_frame.is_none_or(|t| t == vwx_model::Transform::IDENTITY) {
            layer_elevation(doc, oi)
        } else {
            0.0
        };
        let vertices = mesh
            .vertices
            .iter()
            .map(|p| to_local.apply([p[0], p[1], p[2] - elevation]))
            .collect();
        let faces = mesh.triangles.iter().map(|t| t.to_vec()).collect();
        doc.objects[oi]
            .geometry
            .push(Geometry::Mesh { vertices, faces });
    }
}

/// Inverse of an affine transform (`None` when singular).
fn invert(t: &vwx_model::Transform) -> Option<vwx_model::Transform> {
    let m = &t.matrix;
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let mut r = [[0.0; 4]; 3];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().take(3).enumerate() {
            // Cofactor of m[j][i] over the determinant.
            let (a, b) = ((j + 1) % 3, (j + 2) % 3);
            let (c, d) = ((i + 1) % 3, (i + 2) % 3);
            *cell = (m[a][c] * m[b][d] - m[a][d] * m[b][c]) / det;
        }
        row[3] = -(row[0] * m[0][3] + row[1] * m[1][3] + row[2] * m[2][3]);
    }
    Some(vwx_model::Transform { matrix: r })
}

/// Wall bases are stored absolute; the model keeps z relative to the layer,
/// as a translation on the wall.
fn place_walls(doc: &mut Document, recs: &[RawRecord<'_>], object_of: &[Option<usize>], rev: u32) {
    for (i, r) in recs.iter().enumerate() {
        if let (Some(oi), Some(w)) = (object_of[i], crate::geometry::wall_record(r, rev)) {
            doc.objects[oi].wall_record = Some(w);
        }
        let (Some(oi), Some(bottom)) = (object_of[i], crate::geometry::wall_bottom(r, rev)) else {
            continue;
        };
        if doc.objects[oi].geometry.is_empty() {
            continue;
        }
        let z = bottom - layer_elevation(doc, oi);
        if z != 0.0 && z.abs() < 1e7 {
            let mut t = vwx_model::Transform::IDENTITY;
            t.matrix[2][3] = z;
            doc.objects[oi].transform = Some(t);
        }
    }
}

fn layer_elevation(doc: &Document, oi: usize) -> f64 {
    doc.objects[oi]
        .layer
        .as_ref()
        .and_then(|l| doc.layers.iter().find(|x| &x.name == l))
        .map_or(0.0, |l| l.elevation)
}

/// Closed 2D outline of a geometry, if it has one.
fn outline(g: &Geometry) -> Option<Vec<[f64; 2]>> {
    match g {
        Geometry::Polyline {
            points,
            closed: true,
        }
        | Geometry::Path {
            points,
            closed: true,
            ..
        } => Some(points.iter().map(|p| [p[0], p[1]]).collect()),
        Geometry::Arc {
            center,
            radius,
            sweep_deg,
            ..
        } if sweep_deg.abs() >= 360.0 - 1e-9 => Some(
            (0..64)
                .map(|i| {
                    let a = std::f64::consts::TAU * i as f64 / 64.0;
                    [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
                })
                .collect(),
        ),
        _ => None,
    }
}

/// Any 2D curve as a profile for revolutions.
fn curve(g: &Geometry) -> Option<vwx_model::Profile2D> {
    let flat = |p: &[[f64; 3]]| p.iter().map(|q| [q[0], q[1]]).collect();
    match g {
        Geometry::Line { start, end } => Some(vwx_model::Profile2D {
            points: vec![[start[0], start[1]], [end[0], end[1]]],
            closed: false,
        }),
        Geometry::Polyline { points, closed } | Geometry::Path { points, closed, .. } => {
            Some(vwx_model::Profile2D {
                points: flat(points),
                closed: *closed,
            })
        }
        Geometry::Arc {
            center,
            radius,
            start_deg,
            sweep_deg,
        } => {
            let full = sweep_deg.abs() >= 360.0 - 1e-9;
            let n = ((sweep_deg.abs() / 360.0 * 64.0).ceil() as usize).max(2);
            let pts = (0..n + usize::from(!full))
                .map(|i| {
                    let a = (start_deg + sweep_deg * i as f64 / n as f64).to_radians();
                    [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
                })
                .collect();
            Some(vwx_model::Profile2D {
                points: pts,
                closed: full,
            })
        }
        _ => None,
    }
}

/// Extrusions (type 24) and slabs (type 71) take their profile from their
/// first child object, which is then dropped: in Vectorworks it is part of
/// the body, not an object of its own. The profile is in the local frame;
/// a slab's bottom height (stored absolute, made relative to the layer
/// here) becomes a z translation.
fn build_extrusions(
    doc: &mut Document,
    recs: &[RawRecord<'_>],
    object_of: &[Option<usize>],
    rev: u32,
) {
    let mut drop = std::collections::BTreeSet::new();
    let mut rec_of = vec![None; doc.objects.len()];
    for (i, o) in object_of.iter().enumerate() {
        if let Some(o) = *o {
            rec_of[o] = Some(i);
        }
    }
    for (i, r) in recs.iter().enumerate() {
        if let (Some(oi), Some((start_deg, angle_deg, pitch))) =
            (object_of[i], crate::geometry::sweep_params(r))
        {
            // Sweeps revolve every 2D child (one closed profile, or a set of
            // lines and arcs); loci stay as children.
            let id = doc.objects[oi].id.clone();
            let mut profiles = Vec::new();
            for (ci, c) in doc
                .objects
                .iter()
                .enumerate()
                .filter(|(_, o)| o.parent.as_deref() == Some(&id))
            {
                let lenient = || rec_of[ci].and_then(|ri| crate::geometry::profile(&recs[ri], rev));
                if let Some(p) = c
                    .geometry
                    .first()
                    .cloned()
                    .or_else(lenient)
                    .as_ref()
                    .and_then(curve)
                {
                    profiles.push(p);
                    drop.insert(c.id.clone());
                }
            }
            if !profiles.is_empty() {
                doc.objects[oi].geometry = vec![Geometry::Revolution {
                    profiles,
                    start_deg,
                    angle_deg,
                    pitch,
                }];
            }
            continue;
        }
        let (Some(oi), Some((depth, base))) =
            (object_of[i], crate::geometry::extrusion_depth(r, rev))
        else {
            continue;
        };
        let id = doc.objects[oi].id.clone();
        let child = doc
            .objects
            .iter()
            .position(|o| o.parent.as_deref() == Some(&id));
        let Some(ci) = child else { continue };
        let lenient = || {
            rec_of[ci]
                .and_then(|ri| crate::geometry::profile(&recs[ri], rev))
                .as_ref()
                .and_then(outline)
        };
        let Some(profile) = doc.objects[ci]
            .geometry
            .first()
            .and_then(outline)
            .or_else(lenient)
        else {
            continue;
        };
        doc.objects[oi].geometry = vec![Geometry::Extrusion {
            profile,
            holes: Vec::new(),
            depth,
        }];
        if r.type_code == crate::geometry::SLAB {
            doc.objects[oi].slab_base = Some(base);
        }
        // Slab heights are absolute; the model keeps z relative to the layer.
        let base = base - layer_elevation(doc, oi);
        if base != 0.0 && doc.objects[oi].transform.is_none() {
            let mut t = vwx_model::Transform::IDENTITY;
            t.matrix[2][3] = base;
            doc.objects[oi].transform = Some(t);
        }
        drop.insert(doc.objects[ci].id.clone());
    }
    doc.objects.retain(|o| !drop.contains(&o.id));
}

/// CSG solids reference their child objects as operands. Runs after
/// `build_extrusions`, so only object ids are used.
fn build_booleans(doc: &mut Document, recs: &[RawRecord<'_>], id_of: &[Option<String>], rev: u32) {
    use vwx_model::BooleanOp;
    let mut found = Vec::new();
    for (i, r) in recs.iter().enumerate() {
        let (Some(id), Some(code)) = (&id_of[i], crate::geometry::csg_operation(r, rev)) else {
            continue;
        };
        if code == crate::geometry::CSG_GENERIC {
            continue;
        }
        let operation = match code {
            1 => BooleanOp::Union,
            2 => BooleanOp::Intersection,
            3 => BooleanOp::Difference,
            c => BooleanOp::Other(c),
        };
        found.push((id.clone(), operation));
    }
    for (id, operation) in found {
        let operands: Vec<String> = doc
            .objects
            .iter()
            .filter(|o| o.parent.as_deref() == Some(id.as_str()))
            .map(|o| o.id.clone())
            .collect();
        if operands.is_empty() {
            continue;
        }
        if let Some(o) = doc.objects.iter_mut().find(|o| o.id == id) {
            o.geometry = vec![Geometry::Boolean {
                operation,
                operands,
            }];
        }
    }
}

/// Drawable and BIM object types that become [`Object`]s.
/// Resolves names and the crop and annotation groups of each viewport.
#[allow(clippy::too_many_arguments)]
fn build_viewports(
    recs: &[RawRecord<'_>],
    parent: &[Option<usize>],
    id_of: &[Option<String>],
    layer_of: &[Option<String>],
    layer_names: &BTreeMap<u32, String>,
    names: &NameTable,
    raw: Vec<(usize, crate::viewport::RawViewport)>,
    rev: u32,
) -> Vec<vwx_model::Viewport> {
    use crate::viewport::{aux_tag, ANNOTATIONS, CROP};
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, p) in parent.iter().enumerate() {
        if let Some(p) = p {
            if !is_end_marker(&recs[i]) {
                children.entry(*p).or_default().push(i);
            }
        }
    }
    let kids = |i: usize| children.get(&i).map(Vec::as_slice).unwrap_or(&[]);
    let overrides = |list: &[(u32, i16)], layer: bool| {
        list.iter()
            .filter_map(|&(idx, vis)| {
                let name = if layer {
                    layer_names.get(&idx).cloned()
                } else {
                    None
                }
                .or_else(|| names.get(idx).map(str::to_string))?;
                Some(vwx_model::VisibilityOverride {
                    name,
                    visible: vis != -1,
                    grayed: vis == 2,
                })
            })
            .collect::<Vec<_>>()
    };
    raw.into_iter()
        .map(|(i, v)| {
            let (mut crop, mut annotations) = (None, Vec::new());
            for &g in kids(i).iter().filter(|&&g| recs[g].type_code == 11) {
                let tag = kids(g).iter().find_map(|&c| {
                    aux_tag(&recs[c], rev).filter(|t| *t == ANNOTATIONS || *t == CROP)
                });
                let objects = kids(g).iter().filter_map(|&c| id_of[c].clone());
                match tag {
                    Some(CROP) => crop = objects.into_iter().next(),
                    Some(ANNOTATIONS) => annotations.extend(objects),
                    _ => {}
                }
            }
            vwx_model::Viewport {
                id: object_uuid(&recs[i]).unwrap_or_else(|| format!("rec{:08x}", recs[i].offset)),
                name: v.name,
                drawing_number: v.drawing_number,
                sheet_layer: layer_of[i].clone(),
                scale: v.scale,
                paper_box: v.paper_box,
                view: v.view,
                crop,
                annotations,
                layers: overrides(&v.layers, true),
                classes: overrides(&v.classes, false),
            }
        })
        .collect()
}

fn is_model_object(t: ObjectType) -> bool {
    use ObjectType::*;
    matches!(
        t,
        Line | Rectangle
            | Oval
            | Polygon
            | Arc
            | Freehand
            | Locus3D
            | Text
            | Group
            | RoundedRectangle
            | SymbolInstance
            | Locus2D
            | Polyline
            | Extrude
            | Polygon3D
            | Sweep
            | MultipleExtrude
            | Mesh
            | Dimension
            | Wall
            | ColumnFloorRoofFace
            | Light
            | RoofObject
            | CsgSolid
            | PluginObject
            | RoofElement
            | RoundWall
            | Solid
            | NurbsCurve
            | NurbsSurface
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_has_a_suffix_and_an_elevation() {
        let mut d = vec![0u8; 0x90];
        d[0x50..0x54].copy_from_slice(STORY_FOURCC);
        // L = 6: BOM, "3", NUL.
        d[0x64] = 6;
        d[0x68..0x6E].copy_from_slice(&[0xff, 0xfe, b'3', 0, 0, 0]);
        d[0x6E] = 8;
        d[0x72..0x7A].copy_from_slice(&3550.0f64.to_le_bytes());
        assert_eq!(story_level(&d), Some((3550.0, Some("3".to_string()))));
        // An empty suffix is no suffix.
        d[0x6A] = 0;
        assert_eq!(story_level(&d), Some((3550.0, None)));
    }

    #[test]
    fn layer_block_depends_on_the_saving_version() {
        let layer = |x: usize, elevation: f64| {
            let mut d = vec![0u8; 0x2C0];
            d[x + 0x2E] = 1;
            d[0x19] = 31;
            d[x..x + 8].copy_from_slice(&1000.0f64.to_le_bytes());
            d[x + 8] = 1;
            d[x + 0x6C..x + 0x74].copy_from_slice(&100.0f64.to_le_bytes());
            d[0x20E..0x216].copy_from_slice(&elevation.to_le_bytes());
            d
        };
        let levels = |d: &[u8]| {
            layer_levels(&RawRecord {
                offset: 0,
                len: d.len(),
                type_code: 31,
                index: 1,
                flags: 0,
                data: d,
            })
        };
        // VW2026: elevation at 0x20E.
        assert_eq!(
            levels(&layer(0x21E, 3550.0)),
            (3550.0, 0.0, Some(100.0), LayerKind::Design)
        );
        // VW2025 (show file): X at 0x220, elevation still at 0x20E, wall height at 0x216.
        let mut vw2025 = layer(0x220, 3550.0);
        vw2025[0x216..0x21E].copy_from_slice(&3000.0f64.to_le_bytes());
        assert_eq!(
            levels(&vw2025),
            (3550.0, 3000.0, Some(100.0), LayerKind::Design)
        );
        // VW2022: 0x20E holds X itself (1000), not an elevation; it is at 0x1FE.
        assert_eq!(
            levels(&layer(0x20E, 1000.0)),
            (0.0, 0.0, Some(100.0), LayerKind::Design)
        );
        let mut raised = layer(0x20E, 1000.0);
        raised[0x1FE..0x206].copy_from_slice(&250.0f64.to_le_bytes());
        assert_eq!(levels(&raised).0, 250.0);
        let mut sheet = layer(0x20E, 1000.0);
        sheet[0x20E + 0x2E] = 2;
        assert_eq!(levels(&sheet).3, LayerKind::Sheet);
    }

    #[test]
    fn wall_components_are_found_by_tiling() {
        // VW2026 layout: count at 0x50, 0x128 bytes each, offsets at +0x9A.
        let mut d = vec![0u8; 0x52 + 2 * 0x128 + 2];
        d[0x19] = 69;
        d[0x50] = 2;
        for (i, (name, outer, inner)) in [("Brick", 125.0, 15.0), ("Frame", 15.0, -125.0)]
            .into_iter()
            .enumerate()
        {
            let b = 0x52 + i * 0x128;
            for (j, u) in name.encode_utf16().enumerate() {
                d[b + 2 * j..b + 2 * j + 2].copy_from_slice(&u.to_le_bytes());
            }
            d[b + 0x90] = 4 - i as u8 * 3; // exterior finish, then load-bearing
            d[b + 0x9A..b + 0xA2].copy_from_slice(&f64::to_le_bytes(outer));
            d[b + 0xA2..b + 0xAA].copy_from_slice(&f64::to_le_bytes(inner));
        }
        let r = RawRecord {
            offset: 0,
            len: d.len(),
            type_code: 69,
            index: 0,
            flags: 0,
            data: &d,
        };
        let c = wall_components(&r, &NameTable::default()).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].name.as_str(), c[0].outer, c[0].inner, c[1].inner),
            ("Brick", 125.0, 15.0, -125.0)
        );
        assert_eq!((c[0].function, c[1].function), (4, 1));
    }

    #[test]
    fn rough_opening_from_area_and_perimeter() {
        // Bedlam door: leaf 762 wide, rough opening 787.4 x 1993.7 (12.7 shims).
        let (w, h) = rough_opening(Some(1569839.38), Some(5562.2), Some(762.0)).unwrap();
        assert!((w - 787.4).abs() < 1e-3 && (h - 1993.7).abs() < 1e-3);
        assert_eq!(rough_opening(Some(1.0), Some(1.0), None), None);
    }

    #[test]
    fn openings_are_placed_along_lines_and_arcs() {
        let line = Geometry::Line {
            start: [0.0, 0.0, 0.0],
            end: [0.0, 1579.0, 0.0],
        };
        assert_eq!(along_axis(&line, [0.0, 873.0]), Some(873.0));
        assert_eq!(along_axis(&line, [0.0, 2000.0]), None);
        let arc = Geometry::Arc {
            center: [0.0, 0.0, 0.0],
            radius: 1000.0,
            start_deg: 90.0,
            sweep_deg: -90.0,
        };
        let d = along_axis(
            &arc,
            [
                45f64.to_radians().cos() * 1000.0,
                45f64.to_radians().sin() * 1000.0,
            ],
        )
        .unwrap();
        assert!((d - 1000.0 * std::f64::consts::FRAC_PI_4).abs() < 1e-9);
    }

    #[test]
    fn inverts_affine_transforms() {
        let t = vwx_model::Transform {
            matrix: [
                [0.0, -2.0, 0.0, 5.0],
                [1.0, 0.0, 0.0, -3.0],
                [0.0, 0.0, 1.0, 7.0],
            ],
        };
        let inv = invert(&t).unwrap();
        let p = [1.5, -2.0, 4.0];
        let q = inv.apply(t.apply(p));
        assert!((0..3).all(|k| (p[k] - q[k]).abs() < 1e-12), "{q:?}");
    }

    #[test]
    fn formats_object_uuid() {
        let mut d = vec![0u8; 0x50];
        d[0x38..0x48].copy_from_slice(&[
            0x6a, 0x5d, 0xe7, 0x3c, 0x52, 0x7a, 0x4c, 0x96, 0x87, 0x35, 0x7d, 0x16, 0x77, 0x9d,
            0xde, 0x50,
        ]);
        let r = RawRecord {
            offset: 0,
            len: d.len(),
            type_code: 86,
            index: 0,
            flags: 0,
            data: &d,
        };
        assert_eq!(
            object_uuid(&r).as_deref(),
            Some("6a5de73c-527a-4c96-8735-7d16779dde50")
        );
        d[0x38..0x48].fill(0);
        let r = RawRecord {
            offset: 0,
            len: d.len(),
            type_code: 86,
            index: 0,
            flags: 0,
            data: &d,
        };
        assert_eq!(object_uuid(&r), None);
    }

    #[test]
    fn reads_trailing_layer_name() {
        let mut d = vec![0u8; 0x60];
        let name: Vec<u8> = "Design Layer-1"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        d.extend((name.len() as u32).to_le_bytes());
        d.extend(&name);
        d.extend([0u8; 8]);
        let r = RawRecord {
            offset: 0,
            len: d.len(),
            type_code: 31,
            index: 1,
            flags: 0x41,
            data: &d,
        };
        assert_eq!(trailing_name(&r).as_deref(), Some("Design Layer-1"));
    }
}
