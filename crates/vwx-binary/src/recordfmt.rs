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

impl Format {
    /// Start of the value block of a record of this format (see [`values`]).
    fn value_start(&self, d: &[u8]) -> Option<usize> {
        let fixed = self.fixed_size();
        let n = self.fields.len();
        [self.payload + 6 + n, self.payload + 6]
            .into_iter()
            .find(|&s| self.decode_at(d, s, fixed).is_some())
    }

    /// The record data `d` with the values in `set` (by field name) written
    /// over its own. Fields not in `set` keep their value. Texts live in a
    /// heap after the fixed slots; each keeps its place in the heap (and
    /// whatever lies between texts stays), only shifted by the texts before
    /// it that changed length. Returns `None` if `d` is not a record of this
    /// format or a value does not fit its field type.
    pub fn encode(&self, d: &[u8], set: &[(String, Value)]) -> Option<Vec<u8>> {
        let s = self.value_start(d)?;
        let fixed = self.fixed_size();
        self.decode_at(d, s, fixed)?;
        // A name used by several fields reads as the last one (the model
        // keeps values by name), so a value goes to that one.
        let new = |f: &Field| {
            let last = self.fields.iter().rev().find(|g| g.name == f.name);
            if !last.is_some_and(|g| std::ptr::eq(g, f)) {
                return None;
            }
            set.iter().rev().find(|(n, _)| *n == f.name).map(|(_, v)| v)
        };
        let mut out = d.to_vec();
        for f in self.fields.iter().filter(|f| !is_text(f.type_code)) {
            let o = s + f.value_offset as usize;
            let Some(v) = new(f) else { continue };
            match FieldType::from_code(f.type_code) {
                FieldType::Boolean => out[o] = matches!(v, Value::Bool(true)) as u8,
                FieldType::Integer
                | FieldType::Class
                | FieldType::Material
                | FieldType::Fill
                | FieldType::PenStyle
                | FieldType::Texture
                | FieldType::Symbol => {
                    let x = as_i64(v)? as i32;
                    out[o..o + 4].copy_from_slice(&x.to_le_bytes());
                }
                FieldType::PenWeight => out[o] = as_i64(v)? as u8,
                FieldType::Color => {
                    out[o..o + 2].copy_from_slice(&(as_i64(v)? as u16).to_le_bytes())
                }
                FieldType::Real
                | FieldType::CoordDisp
                | FieldType::CoordLocX
                | FieldType::CoordLocY
                | FieldType::Angle
                | FieldType::Area
                | FieldType::Volume => {
                    let x = match v {
                        Value::Real(x) => *x,
                        Value::Int(i) => *i as f64,
                        _ => return None,
                    };
                    out[o..o + 8].copy_from_slice(&x.to_le_bytes());
                }
                _ => {}
            }
        }
        // Texts in heap order (ties in field order).
        let mut texts: Vec<(usize, usize, usize, Option<Vec<u8>>)> = self
            .fields
            .iter()
            .filter(|f| is_text(f.type_code))
            .filter_map(|f| {
                let o = s + f.value_offset as usize;
                let bytes = new(f).map(|v| {
                    value_text(v)
                        .encode_utf16()
                        .flat_map(|u| u.to_le_bytes())
                        .collect::<Vec<u8>>()
                });
                Some((u32_at(d, o + 4)? as usize, o, u32_at(d, o)? as usize, bytes))
            })
            .collect();
        texts.sort_by_key(|t| t.0);
        if texts.iter().all(|t| t.3.is_none()) {
            return Some(out);
        }
        let start = texts.first().map_or(fixed, |t| t.0.max(fixed));
        let mut heap = Vec::new();
        let mut pos = start;
        for (off, slot, len, bytes) in &texts {
            if *off > pos {
                heap.extend_from_slice(&d[s + pos..s + off]);
                pos = *off;
            }
            if *off < pos {
                // Shares bytes with the text before: keep it that way.
                if bytes.is_some() {
                    return None;
                }
                let at = start + heap.len() - (pos - off);
                out[slot + 4..slot + 8].copy_from_slice(&(at as u32).to_le_bytes());
                pos = pos.max(off + len);
                continue;
            }
            let at = start + heap.len();
            let b = bytes
                .clone()
                .unwrap_or_else(|| d[s + off..s + off + len].to_vec());
            out[*slot..slot + 4].copy_from_slice(&(b.len() as u32).to_le_bytes());
            out[slot + 4..slot + 8].copy_from_slice(&(at as u32).to_le_bytes());
            heap.extend_from_slice(&b);
            pos = off + len;
        }
        out.truncate(s + start);
        out.extend_from_slice(&heap);
        out.extend_from_slice(&d[s + pos..]);
        Some(out)
    }
}

fn is_text(type_code: u16) -> bool {
    matches!(
        FieldType::from_code(type_code),
        FieldType::Text
            | FieldType::PopupMenu
            | FieldType::RadioButton
            | FieldType::StaticText
            | FieldType::ClassPopup
            | FieldType::LayerPopup
    )
}

fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(*i),
        Value::Bool(b) => Some(*b as i64),
        Value::Real(x) if x.fract() == 0.0 => Some(*x as i64),
        _ => None,
    }
}

fn value_text(v: &Value) -> String {
    match v {
        Value::Text(t) => t.clone(),
        Value::Int(i) => i.to_string(),
        Value::Real(x) => x.to_string(),
        Value::Bool(b) => b.to_string(),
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

/// The values to write in a `prmN_*` record (as read by
/// [`pset_properties`]) so that it reads as `props`, in their order: each
/// property goes to the slot that already has its name, or to a free slot
/// (empty name); a named slot whose property is not in `props` is emptied.
/// Returns the values and how many properties found no slot.
pub fn pset_updates(
    values: &[(String, Value)],
    props: &[(String, Value)],
) -> (Vec<(String, Value)>, usize) {
    let get = |k: &str| values.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v);
    let mut slots: Vec<(usize, String, Option<i64>, String)> = Vec::new();
    for i in 0.. {
        let Some(name) = get(&format!("prm{i}_name")) else {
            break;
        };
        let name = match name {
            Value::Text(t) => t.clone(),
            _ => continue,
        };
        let kind = match get(&format!("prm{i}_type")) {
            Some(Value::Int(t)) => Some(*t),
            Some(Value::Text(t)) => t.parse().ok(),
            _ => None,
        };
        let old = match get(&format!("prm{i}_value")) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        };
        slots.push((i, name, kind, old));
    }
    let mut out = Vec::new();
    let mut used = vec![false; slots.len()];
    let mut missing = Vec::new();
    for (name, v) in props {
        match slots.iter().position(|s| &s.1 == name) {
            Some(k) if !used[k] => {
                used[k] = true;
                let (i, _, kind, old) = &slots[k];
                out.push((
                    format!("prm{i}_value"),
                    Value::Text(ifc_text(v, *kind, old)),
                ));
            }
            _ => missing.push((name, v)),
        }
    }
    for (k, s) in slots.iter().enumerate() {
        if !used[k] && !s.1.is_empty() {
            used[k] = true;
            out.push((format!("prm{}_name", s.0), Value::Text(String::new())));
        }
    }
    let mut left = 0;
    for (name, v) in missing {
        match (0..slots.len()).find(|&k| !used[k] && slots[k].1.is_empty()) {
            Some(k) => {
                used[k] = true;
                let i = slots[k].0;
                out.push((format!("prm{i}_name"), Value::Text(name.clone())));
                out.push((format!("prm{i}_value"), Value::Text(ifc_text(v, None, ""))));
            }
            None => left += 1,
        }
    }
    (out, left)
}

/// The text of an IFC property value: the stored text `old` if it already
/// reads as `v`, else `v` written the way its type stores it.
pub fn ifc_text(v: &Value, kind: Option<i64>, old: &str) -> String {
    if typed_ifc_value(old, kind) == *v {
        return old.to_string();
    }
    match (v, kind.map(|k| k & 0xFF)) {
        (Value::Bool(b), Some(3)) => if *b { "-1" } else { "0" }.to_string(),
        (Value::Bool(b), _) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        (Value::Int(i), Some(5)) => format!("{i}.0000000000"),
        (Value::Int(i), _) => i.to_string(),
        (Value::Real(x), _) => x.to_string(),
        (Value::Text(t), _) => t.clone(),
    }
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
