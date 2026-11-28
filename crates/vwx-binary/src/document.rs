//! Builds a [`vwx_model::Document`] from the decoded records.
//!
//! What is filled today: source info, layers (with names), classes and
//! record formats (names), and one [`vwx_model::Object`] per drawable or BIM
//! record with its type, name and layer. Geometry, record values and IFC
//! data are not decoded yet.

use crate::container::Container;
use crate::names::NameTable;
use crate::record::{records, RawRecord, RecordError};
use vwx_model::{Class, Document, Layer, LayerKind, Object, ObjectType, RecordFormat, SourceInfo, SCHEMA_VERSION};

/// End-of-list marker records: type 0, length 0x58.
fn is_end_marker(r: &RawRecord<'_>) -> bool {
    r.type_code == 0 && r.len == 0x58
}

/// Owner (container) reference stored by every record at 0x26.
pub fn owner_ref(r: &RawRecord<'_>) -> u64 {
    r.data.get(0x26..0x2E).map(|b| u64::from_le_bytes(b.try_into().unwrap())).unwrap_or(0)
}

/// Name index stored at 0x1A.
pub fn name_index(r: &RawRecord<'_>) -> u32 {
    u32::from_le_bytes(r.data[0x1A..0x1E].try_into().unwrap())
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
        let units: Vec<u16> = d[start + 4..end].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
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

pub fn build(container: &Container, file_name: Option<String>) -> Result<Document, RecordError> {
    let recs = records(&container.body)?;
    let names = NameTable::from_records(&recs);
    let h = &container.header;

    let mut doc = Document {
        schema_version: SCHEMA_VERSION,
        source: SourceInfo {
            file_name,
            vectorworks_version: Some(format!("{}.{}.{}", h.app_version.0, h.app_version.1, h.app_version.2)),
            display_unit: None,
            producer: Some(concat!("vwx-binary ", env!("CARGO_PKG_VERSION")).to_string()),
            georeference: None,
        },
        stories: Vec::new(),
        layers: Vec::new(),
        classes: Vec::new(),
        record_formats: Vec::new(),
        symbol_definitions: Vec::new(),
        materials: Vec::new(),
        objects: Vec::new(),
    };

    let name_of = |r: &RawRecord<'_>| names.get(name_index(r)).map(str::to_string).or_else(|| trailing_name(r));

    let mut current_layer: Option<String> = None;
    for r in &recs {
        if is_end_marker(r) {
            continue;
        }
        match ObjectType::from_code(r.type_code as u16) {
            ObjectType::Layer => {
                let name = name_of(r).unwrap_or_else(|| format!("Layer {}", name_index(r)));
                current_layer = Some(name.clone());
                doc.layers.push(Layer {
                    name,
                    kind: LayerKind::Design,
                    story: None,
                    elevation: 0.0,
                    wall_height: 0.0,
                    scale: None,
                    visible: true,
                });
            }
            ObjectType::ClassDefinition => {
                if let Some(name) = names.get(name_index(r)) {
                    doc.classes.push(Class { name: name.to_string(), visible: true });
                }
            }
            ObjectType::RecordFormat => {
                if let Some(name) = names.get(name_index(r)) {
                    doc.record_formats.push(RecordFormat {
                        name: name.to_string(),
                        fields: Vec::new(),
                        is_plugin_parameters: false,
                    });
                }
            }
            t if is_model_object(t) => {
                doc.objects.push(Object {
                    id: format!("rec{:08x}", r.offset),
                    type_code: r.type_code as u16,
                    name: names.get(name_index(r)).map(str::to_string),
                    layer: current_layer.clone(),
                    class: None,
                    parent: None,
                    plugin_name: None,
                    parameters: Default::default(),
                    records: Vec::new(),
                    ifc: None,
                    symbol: None,
                    transform: None,
                    geometry: Vec::new(),
                });
            }
            _ => {}
        }
    }
    Ok(doc)
}

/// Drawable and BIM object types that become [`Object`]s.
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
    fn reads_trailing_layer_name() {
        let mut d = vec![0u8; 0x60];
        let name: Vec<u8> = "Design Layer-1".encode_utf16().flat_map(u16::to_le_bytes).collect();
        d.extend((name.len() as u32).to_le_bytes());
        d.extend(&name);
        d.extend([0u8; 8]);
        let r = RawRecord { offset: 0, len: d.len(), type_code: 31, index: 1, flags: 0x41, data: &d };
        assert_eq!(trailing_name(&r).as_deref(), Some("Design Layer-1"));
    }
}
