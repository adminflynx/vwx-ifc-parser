//! Record formats (object type 47) and record instances (type 48).
//!
//! Record format payload, starting at the payload offset `P` (0x48 in
//! VW2018 files, 0x50 in VW2021+; found by the exact-size rule below):
//!
//! ```text
//! P+0x00  u32 field count N
//! P+0x04  u32 timestamp or zero
//! P+0x10  N x 136-byte fields:
//!           u16 field type (1 integer, 2 boolean, 3 real, 4 text, 7 coordinate...)
//!           u16 value offset inside the record value block
//!           u16 unknown, u16 unit hint (5 on coordinates)
//!           UTF-16LE name, 64 units, NUL terminated
//! ```
//!
//! The record length is exactly `P + 0x10 + N * 136`.
//!
//! Record instance payload:
//!
//! ```text
//! P+0x00  u32 index of the record format (same index as the name table)
//! P+0x04  u16 field count N, then (VW2021+) N flag bytes (1 = default?)
//! S       value block, S = P+6 (VW2018) or P+6+N (VW2021+)
//!           each field at its value offset:
//!             integer  i32
//!             boolean  u8 (0/1) in a slot of 2 or 4 bytes
//!             class, material, fill, pen style, texture, symbol: i32 reference (-1 none)
//!             pen weight u8, colour u16
//!             real     f64 (+2 bytes)
//!             text     u32 byte length, u32 offset from S of a UTF-16LE string
//! ```
//!
//! IFC data from the Data Manager is stored with this same mechanism:
//! formats named `NNA_Pset_*` hold property sets as `prmN_name`,
//! `prmN_type`, `prmN_value` text triples, and `NNA_Ifc*` / `NNA_TIfc*`
//! formats tag the IFC entity.

use crate::record::RawRecord;
use vwx_model::{FieldDef, FieldType, Value};

pub const RECORD_FORMAT_TYPE: u8 = 47;
pub const RECORD_TYPE: u8 = 48;
const FIELD_SIZE: usize = 136;

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub type_code: u16,
    pub value_offset: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Format {
    /// Index used by records and the name table.
    pub index: u32,
    /// Payload offset `P` detected for this record.
    pub payload: usize,
    pub fields: Vec<Field>,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

fn utf16_until_nul(d: &[u8]) -> String {
    let units: Vec<u16> = crate::utf16le_units(d)
        .into_iter()
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

impl Format {
    pub fn parse(rec: &RawRecord<'_>) -> Option<Self> {
        if rec.type_code != RECORD_FORMAT_TYPE {
            return None;
        }
        let d = rec.data;
        let payload = (0x30..0x70).find(|&p| {
            u32_at(d, p).is_some_and(|n| {
                n > 0 && n < 10_000 && p + 0x10 + n as usize * FIELD_SIZE == d.len()
            })
        })?;
        let count = u32_at(d, payload)? as usize;
        let fields = (0..count)
            .map(|i| {
                let k = payload + 0x10 + i * FIELD_SIZE;
                Field {
                    type_code: u16_at(d, k).unwrap_or(0),
                    value_offset: u16_at(d, k + 2).unwrap_or(0),
                    name: utf16_until_nul(&d[k + 8..k + FIELD_SIZE]),
                }
            })
            .collect();
        Some(Format {
            index: u32_at(d, 0x1A)?,
            payload,
            fields,
        })
    }

    pub fn field_defs(&self) -> Vec<FieldDef> {
        self.fields
            .iter()
            .map(|f| FieldDef {
                name: f.name.clone(),
                field_type: FieldType::from_code(f.type_code),
                default: None,
            })
            .collect()
    }

    /// Size of the fixed part of the value block.
    fn fixed_size(&self) -> usize {
        self.fields
            .iter()
            .map(|f| f.value_offset as usize + slot_size(f.type_code))
            .max()
            .unwrap_or(0)
    }

    /// Decodes a record instance of this format. Returns `(field name, value)`.
    pub fn values(&self, rec: &RawRecord<'_>) -> Option<Vec<(String, Value)>> {
        let d = rec.data;
        if rec.type_code != RECORD_TYPE || u32_at(d, self.payload)? != self.index {
            return None;
        }
        let fixed = self.fixed_size();
        // VW2021+: u32 format index, u16 field count, one flag byte per
        // field, then the values. VW2018 has no flag bytes. Pick the start
        // that makes every text reference valid.
        let n = self.fields.len();
        [self.payload + 6 + n, self.payload + 6]
            .into_iter()
            .find_map(|s| self.decode_at(d, s, fixed))
    }

    fn decode_at(&self, d: &[u8], s: usize, fixed: usize) -> Option<Vec<(String, Value)>> {
        if s + fixed > d.len() {
            return None;
        }
        let mut out = Vec::with_capacity(self.fields.len());
        let mut saw_text = false;
        for f in &self.fields {
            let o = s + f.value_offset as usize;
            let v = match FieldType::from_code(f.type_code) {
                FieldType::Text
                | FieldType::PopupMenu
                | FieldType::RadioButton
                | FieldType::StaticText
                | FieldType::ClassPopup
                | FieldType::LayerPopup => {
                    let len = u32_at(d, o)? as usize;
                    let off = u32_at(d, o + 4)? as usize;
                    if off < fixed || !len.is_multiple_of(2) || s + off + len > d.len() {
                        return None;
                    }
                    saw_text = true;
                    let units: Vec<u16> = crate::utf16le_units(&d[s + off..s + off + len]);
                    Value::Text(String::from_utf16_lossy(&units))
                }
                FieldType::Boolean => Value::Bool(*d.get(o)? != 0),
                // Resource and attribute references are 4-byte indices (-1: none).
                FieldType::Integer
                | FieldType::Class
                | FieldType::Material
                | FieldType::Fill
                | FieldType::PenStyle
                | FieldType::Texture
                | FieldType::Symbol => {
                    Value::Int(i32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?) as i64)
                }
                FieldType::PenWeight => Value::Int(*d.get(o)? as i64),
                FieldType::Color => {
                    Value::Int(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?) as i64)
                }
                FieldType::Real
                | FieldType::CoordDisp
                | FieldType::CoordLocX
                | FieldType::CoordLocY
                | FieldType::Angle
                | FieldType::Area
                | FieldType::Volume => {
                    let x = f64::from_le_bytes(d.get(o..o + 8)?.try_into().ok()?);
                    if !x.is_finite() {
                        return None;
                    }
                    Value::Real(x)
                }
                _ => continue,
            };
            out.push((f.name.clone(), v));
        }
        // Without text fields both candidates "work"; prefer the first only
        // when the block fits the record exactly or text confirmed it.
        (saw_text || s + fixed <= d.len()).then_some(out)
    }
}

/// Bytes used by one value slot, by field type.
fn slot_size(type_code: u16) -> usize {
    match FieldType::from_code(type_code) {
        FieldType::Integer
        | FieldType::Class
        | FieldType::Material
        | FieldType::Fill
        | FieldType::PenStyle
        | FieldType::Texture
        | FieldType::Symbol
        | FieldType::Other(16) => 4,
        FieldType::Boolean | FieldType::Color => 2,
        FieldType::PenWeight => 1,
        FieldType::Real
        | FieldType::CoordDisp
        | FieldType::CoordLocX
        | FieldType::CoordLocY
        | FieldType::Angle
        | FieldType::Area
        | FieldType::Volume => 10,
        _ => 8,
    }
}

/// Splits `NNA_Pset_*` style records into (property name, value) pairs using
/// the `prmN_name` / `prmN_value` convention. Empty names are skipped.
pub fn pset_properties(values: &[(String, Value)]) -> Vec<(String, Value)> {
    let get = |k: &str| values.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    let mut out = Vec::new();
    for i in 0.. {
        let (Some(Value::Text(name)), value) =
            (get(&format!("prm{i}_name")), get(&format!("prm{i}_value")))
        else {
            if get(&format!("prm{i}_name")).is_none() {
                break;
            }
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let kind = match get(&format!("prm{i}_type")) {
            Some(Value::Int(t)) => Some(*t),
            Some(Value::Text(t)) => t.parse().ok(),
            _ => None,
        };
        let value = match value {
            Some(Value::Text(t)) => typed_ifc_value(t, kind),
            Some(v) => v.clone(),
            None => Value::Text(String::new()),
        };
        out.push((name.clone(), value));
    }
    out
}

/// Value of an IFC property from its text and its `prmN_type`. The low byte
/// of the type is the kind of value, as the corpus shows it: 1 an entity
/// attribute (`ObjectPlacement`, `OwnerHistory`), 2 a real, 3 a boolean
/// stored as 0 / -1 (Pascal `TRUE`), 4 an integer, 5 an integer written as
/// a real (`NumberOfRiser` "8.0000000000"), 7 text, 8 an enumeration
/// (`PredefinedType` "GUARDRAIL"). Bits 0x4000 and 0x8000 are flags of
/// unknown meaning (0x4000 is set on most empty values). Without a type the
/// text is read as a number or boolean when it looks like one.
fn typed_ifc_value(t: &str, kind: Option<i64>) -> Value {
    let real = || t.trim().parse::<f64>().ok();
    match kind.map(|k| k & 0xFF) {
        Some(2) => real().map_or_else(|| Value::Text(t.to_string()), Value::Real),
        Some(3) => match t.trim() {
            "0" | "FALSE" | "False" | "false" => Value::Bool(false),
            "" => Value::Text(String::new()),
            s if s.parse::<f64>().is_ok_and(|v| v != 0.0) => Value::Bool(true),
            "TRUE" | "True" | "true" => Value::Bool(true),
            _ => Value::Text(t.to_string()),
        },
        Some(4) | Some(5) => real()
            .filter(|v| v.fract() == 0.0 && v.abs() < 9e15)
            .map_or_else(|| Value::Text(t.to_string()), |v| Value::Int(v as i64)),
        Some(1) | Some(7) | Some(8) => Value::Text(t.to_string()),
        _ => parse_ifc_text(t),
    }
}

/// IFC property values are stored as text; turn obvious numbers back into numbers.
fn parse_ifc_text(t: &str) -> Value {
    if let Ok(i) = t.parse::<i64>() {
        return Value::Int(i);
    }
    if let Ok(x) = t.parse::<f64>() {
        return Value::Real(x);
    }
    match t {
        "TRUE" | "True" | "true" => Value::Bool(true),
        "FALSE" | "False" | "false" => Value::Bool(false),
        _ => Value::Text(t.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifc_values_follow_their_type() {
        assert_eq!(typed_ifc_value("-1", Some(16387)), Value::Bool(true));
        assert_eq!(typed_ifc_value("0", Some(3)), Value::Bool(false));
        assert_eq!(
            typed_ifc_value("774.69999", Some(2)),
            Value::Real(774.69999)
        );
        assert_eq!(typed_ifc_value("8.0000000000", Some(5)), Value::Int(8));
        assert_eq!(typed_ifc_value("11", Some(7)), Value::Text("11".into()));
        assert_eq!(
            typed_ifc_value("GUARDRAIL", Some(8)),
            Value::Text("GUARDRAIL".into())
        );
        assert_eq!(typed_ifc_value("12", None), Value::Int(12));
    }

    fn field(type_code: u16, off: u16, name: &str) -> Vec<u8> {
        let mut f = vec![0u8; FIELD_SIZE];
        f[0..2].copy_from_slice(&type_code.to_le_bytes());
        f[2..4].copy_from_slice(&off.to_le_bytes());
        for (i, u) in name.encode_utf16().enumerate() {
            f[8 + 2 * i..10 + 2 * i].copy_from_slice(&u.to_le_bytes());
        }
        f
    }

    fn rec(type_code: u8, data: &[u8]) -> RawRecord<'_> {
        RawRecord {
            offset: 0,
            len: data.len(),
            type_code,
            index: data[0x1A],
            flags: 0,
            data,
        }
    }

    #[test]
    fn parses_format_and_record() {
        let p = 0x50;
        let mut f = vec![0u8; p];
        f[0x19] = RECORD_FORMAT_TYPE;
        f[0x1A] = 10;
        f.extend(3u32.to_le_bytes());
        f.extend([0u8; 12]);
        f.extend(field(4, 0, "prm0_name"));
        f.extend(field(1, 8, "prm0_type"));
        f.extend(field(4, 12, "prm0_value"));
        let fr = rec(RECORD_FORMAT_TYPE, &f);
        let fmt = Format::parse(&fr).unwrap();
        assert_eq!(fmt.payload, p);
        assert_eq!(fmt.fields[2].name, "prm0_value");

        // Record: fmt index, field count, 3 flag bytes, value block at P+9, then string pool.
        let mut r = vec![0u8; p];
        r[0x19] = RECORD_TYPE;
        r.extend(10u32.to_le_bytes());
        r.extend(3u16.to_le_bytes());
        r.extend([1u8; 3]);
        let name: Vec<u8> = "IsExternal"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let val: Vec<u8> = "1".encode_utf16().flat_map(u16::to_le_bytes).collect();
        r.extend((name.len() as u32).to_le_bytes());
        r.extend(20u32.to_le_bytes());
        r.extend(3u32.to_le_bytes());
        r.extend((val.len() as u32).to_le_bytes());
        r.extend((20 + name.len() as u32).to_le_bytes());
        r.extend(&name);
        r.extend(&val);
        let vals = fmt.values(&rec(RECORD_TYPE, &r)).unwrap();
        assert_eq!(
            vals[0],
            ("prm0_name".into(), Value::Text("IsExternal".into()))
        );
        // prm0_type 3: a boolean.
        assert_eq!(
            pset_properties(&vals),
            vec![("IsExternal".into(), Value::Bool(true))]
        );
    }
}
