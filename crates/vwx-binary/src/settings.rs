//! Document settings: display units (in the header prefix block) and
//! geo-referencing (aux record `GRef`).

use crate::record::RawRecord;
use vwx_model::{CustomProperty, CustomPropertySet, Georeference};

/// Display units of the document, from the header prefix block.
#[derive(Debug, Clone, PartialEq)]
pub struct Units {
    /// Units per inch: 25.4 mm, 2.54 cm, 0.0254 m, 1 for inches and feet.
    pub per_inch: f64,
    /// Area and volume factors that follow it (0.0254² and 0.0254³ for
    /// metres, 1/144 and 1/1728 for feet).
    pub area: f64,
    pub volume: f64,
    /// Unit name as shown to the user ("Millimeters", "Feet & Inches").
    pub name: String,
    /// Unit mark ("mm", "cm", "m", `"`).
    pub mark: String,
}

/// Units block of the prefix block (the bytes between the header and the
/// body), at `B` = 0x118 from format revision 0x9e0 and 0x10C before:
///
/// | Offset | Content |
/// |---|---|
/// | B | f64 units per inch |
/// | B+0x08 | f64 area factor |
/// | B+0x10 | f64 volume factor |
/// | B+0x18 | u16 (2 for feet and inches, else 0) |
/// | B+0x1A | unit name, UTF-16LE, NUL-terminated, 42 bytes |
/// | B+0x44 | unit mark, UTF-16LE, NUL-terminated |
///
/// `prefix` starts at file offset 0x94 as [`crate::Container::prefix`].
pub fn units(prefix: &[u8], format_revision: u32) -> Option<Units> {
    let b = if format_revision >= crate::geometry::REVISION_2021 {
        0x118
    } else {
        0x10C
    };
    let f = |o: usize| {
        prefix
            .get(b + o..b + o + 8)
            .map(|x| f64::from_le_bytes(x.try_into().unwrap()))
    };
    let text = |from: usize, len: usize| -> Option<String> {
        let units: Vec<u16> = crate::utf16le_units(prefix.get(b + from..b + from + len)?)
            .into_iter()
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16(&units)
            .ok()
            .filter(|s| !s.is_empty() && s.chars().all(|c| !c.is_control()))
    };
    let (per_inch, area, volume) = (f(0)?, f(8)?, f(0x10)?);
    let sane = |v: f64| v.is_finite() && v > 0.0 && v < 1e4;
    if !(sane(per_inch) && sane(area) && sane(volume)) {
        return None;
    }
    Some(Units {
        per_inch,
        area,
        volume,
        name: text(0x1A, 42)?,
        mark: text(0x44, 16)?,
    })
}

/// Aux record FourCC of the geo-referencing block, stored reversed.
const GEOREF_FOURCC: &[u8; 4] = b"feRG";

/// Geo-referencing from the `GRef` aux record (type 76).
///
/// From 0x60 it holds a u32 byte length and then a group of values, each a
/// u32 length and its bytes (text is UTF-16LE with a BOM, numbers f64):
/// a flag, latitude, longitude and elevation of the reference point, three
/// flags, then the point's projected x, y and z (a VW2026 sample adds one
/// more number, empty in another). WallTest's (−33.85806, 151.21485) gives
/// (334861.36, 6252148.30) in GDA2020 / MGA zone 56. After the group come
/// other entries, the coordinate system name in some files and its WKT
/// (multi-line UTF-16 text); the EPSG code is the last `AUTHORITY["EPSG", …]`
/// (or `ID["EPSG", …]`) of it.
pub fn georeference(recs: &[RawRecord<'_>]) -> Option<Georeference> {
    let r = recs.iter().find(|r| r.fourcc() == Some(*GEOREF_FOURCC))?;
    let d = r.data;
    let group = u32::from_le_bytes(d.get(0x60..0x64)?.try_into().unwrap()) as usize;
    let end = (0x64 + group).min(d.len());
    let mut values: Vec<Value> = Vec::new();
    let mut o = 0x64;
    while o + 4 <= end {
        let l = u32::from_le_bytes(d[o..o + 4].try_into().unwrap()) as usize;
        // The group ends with a few bytes that are not a value.
        let Some(v) = d.get(o + 4..o + 4 + l).filter(|_| o + 4 + l <= end) else {
            break;
        };
        values.push(value(v));
        o += 4 + l;
    }
    let num = |i: usize| match values.get(i) {
        Some(Value::Number(v)) => Some(*v),
        _ => None,
    };
    let texts: Vec<String> = r.utf16_strings(3);
    let wkt = [
        "PROJCS[",
        "GEOGCS[",
        "COMPD_CS[",
        "PROJCRS[",
        "GEOGCRS[",
        "COMPOUNDCRS[",
    ]
    .iter()
    .find_map(|k| utf16_from(d, k))
    .map(|w| w.trim_end().to_string());
    let crs_name = texts
        .iter()
        .map(|s| s.trim_start_matches('\u{feff}'))
        .find(|s| s.contains('/') && !s.contains('['))
        .map(str::to_string);
    let (latitude, longitude) = (num(1), num(2));
    if latitude.is_none() && wkt.is_none() {
        return None;
    }
    Some(Georeference {
        epsg: wkt.as_deref().and_then(epsg),
        origin_x: num(7).unwrap_or(0.0),
        origin_y: num(8).unwrap_or(0.0),
        origin_z: num(9).unwrap_or(0.0),
        true_north_deg: 0.0,
        latitude,
        longitude,
        crs_name,
        wkt,
    })
}

enum Value {
    Number(f64),
    Text,
    Other,
}

fn value(v: &[u8]) -> Value {
    if v.len() == 8 {
        return Value::Number(f64::from_le_bytes(v.try_into().unwrap()));
    }
    if v.starts_with(&[0xff, 0xfe]) {
        return Value::Text;
    }
    Value::Other
}

/// UTF-16LE text starting with `head`, read up to its NUL.
fn utf16_from(d: &[u8], head: &str) -> Option<String> {
    let head: Vec<u8> = head.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let at = d.windows(head.len()).position(|w| w == head.as_slice())?;
    let units: Vec<u16> = d[at..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16(&units).ok()
}

/// EPSG code of a WKT: the last authority clause, which belongs to the
/// outermost coordinate system.
fn epsg(wkt: &str) -> Option<u32> {
    let i = wkt.rfind("\"EPSG\"")?;
    wkt[i + 6..]
        .trim_start_matches([',', ' ', '"'])
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Aux record FourCC of the IFC Data Manager's custom property sets.
const CUSTOM_PSETS_FOURCC: &[u8; 4] = b"TSPC";

/// User-defined IFC property sets: the `CustomPSetsData` XML of the `CPST`
/// aux record (bytes `TSPC`), UTF-16LE with a BOM after a few u32 lengths:
///
/// ```xml
/// <CustomPSetsData><CustomPSets version="1">
///   <CustomPSet enabled="true" name="A-G32-ePset-Window-nbl_All">
///     <Field name="BurglarResistant"><DataType>IfcBoolean</DataType><Unit>0</Unit></Field>
/// ```
pub fn custom_property_sets(recs: &[RawRecord<'_>]) -> Vec<CustomPropertySet> {
    let Some(r) = recs
        .iter()
        .find(|r| r.fourcc() == Some(*CUSTOM_PSETS_FOURCC))
    else {
        return Vec::new();
    };
    let Some(xml) = utf16_from(r.data, "<") else {
        return Vec::new();
    };
    parse_custom_psets(&xml)
}

fn parse_custom_psets(xml: &str) -> Vec<CustomPropertySet> {
    let mut out = Vec::new();
    for set in xml.split("<CustomPSet ").skip(1) {
        let head = &set[..set.find('>').unwrap_or(set.len())];
        let Some(name) = attr(head, "name") else {
            continue;
        };
        let body = &set[..set.find("</CustomPSet>").unwrap_or(set.len())];
        let properties = body
            .split("<Field ")
            .skip(1)
            .filter_map(|f| {
                let head = &f[..f.find('>').unwrap_or(f.len())];
                Some(CustomProperty {
                    name: attr(head, "name")?,
                    data_type: element(f, "DataType").unwrap_or_default(),
                    unit: element(f, "Unit"),
                })
            })
            .collect();
        out.push(CustomPropertySet {
            name,
            enabled: attr(head, "enabled").as_deref() != Some("false"),
            properties,
        });
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let k = format!("{name}=\"");
    let i = tag.find(&k)? + k.len();
    let len = tag[i..].find('"')?;
    Some(unescape(&tag[i..i + len]))
}

fn element(s: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let i = s.find(&open)? + open.len();
    let len = s[i..].find('<')?;
    Some(unescape(s[i..i + len].trim()))
}

/// XML character references and the five predefined entities.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let entity = &tail[1..end];
        let c = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn custom_psets_xml_is_read() {
        let xml = "<?xml version=\"1.0\"?>\n<CustomPSetsData>\n  <CustomPSets version=\"1\">\n    <CustomPSet enabled=\"true\" name=\"A&amp;B\">\n      <Field name=\"IssueDate&#x9;\">\n        <DataType>IfcText</DataType>\n        <Unit>0</Unit>\n      </Field>\n      <Field name=\"Safe\"><DataType>IfcBoolean</DataType><Unit>0</Unit></Field>\n    </CustomPSet>\n    <CustomPSet enabled=\"false\" name=\"Off\">\n    </CustomPSet>\n  </CustomPSets>\n</CustomPSetsData>";
        let sets = parse_custom_psets(xml);
        assert_eq!(sets.len(), 2);
        assert_eq!(
            (
                sets[0].name.as_str(),
                sets[0].enabled,
                sets[0].properties.len()
            ),
            ("A&B", true, 2)
        );
        assert_eq!(
            (
                sets[0].properties[0].name.as_str(),
                sets[0].properties[0].data_type.as_str()
            ),
            ("IssueDate\t", "IfcText")
        );
        assert_eq!(sets[0].properties[1].unit.as_deref(), Some("0"));
        assert!(!sets[1].enabled && sets[1].properties.is_empty());
    }

    use super::*;

    #[test]
    fn units_block_follows_the_revision() {
        let block = |b: usize, per_inch: f64, name: &str, mark: &str| {
            let mut p = vec![0u8; 0x200];
            p[b..b + 8].copy_from_slice(&per_inch.to_le_bytes());
            p[b + 8..b + 16].copy_from_slice(&0.00064516f64.to_le_bytes());
            p[b + 16..b + 24].copy_from_slice(&1.6387064e-5f64.to_le_bytes());
            for (i, u) in name.encode_utf16().enumerate() {
                p[b + 0x1A + 2 * i..b + 0x1C + 2 * i].copy_from_slice(&u.to_le_bytes());
            }
            for (i, u) in mark.encode_utf16().enumerate() {
                p[b + 0x44 + 2 * i..b + 0x46 + 2 * i].copy_from_slice(&u.to_le_bytes());
            }
            p
        };
        let u = units(&block(0x118, 25.4, "Millimeters", "mm"), 0x9e0).unwrap();
        assert_eq!(
            (u.per_inch, u.name.as_str(), u.mark.as_str()),
            (25.4, "Millimeters", "mm")
        );
        let u = units(&block(0x10C, 1.0, "Feet & Inches", "\""), 0x9c0).unwrap();
        assert_eq!((u.per_inch, u.mark.as_str()), (1.0, "\""));
        assert!(units(&block(0x10C, 25.4, "Millimeters", "mm"), 0x9e0).is_none());
    }

    #[test]
    fn epsg_is_the_outermost_authority() {
        let wkt = "PROJCS[\"GDA2020 / MGA zone 56\", GEOGCS[\"GDA2020\", AUTHORITY[\"EPSG\",\"7844\"]], UNIT[\"metre\",1, AUTHORITY[\"EPSG\",\"9001\"]], AUTHORITY[\"EPSG\",\"7856\"]]";
        assert_eq!(epsg(wkt), Some(7856));
        assert_eq!(epsg("PROJCRS[\"x\", ID[\"EPSG\",27700]]"), Some(27700));
        assert_eq!(epsg("LOCAL_CS[\"x\"]"), None);
    }
}
