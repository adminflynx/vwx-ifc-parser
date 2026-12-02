//! Parasolid XT neutral binary ("transmit file"), as embedded in the solid
//! cache (type 114) of CSG solids, walls, slabs and plug-ins.
//!
//! Layout (big-endian, see docs/FORMAT.md 1.15): `PS`, two strings
//! (`u32` length + text: the modeller banner and the schema key), 6 bytes,
//! then nodes until node type 1. A node is `u16` type; on the first node of a
//! type, its schema (unchanged base schema, edits of it, or a new type); a
//! `u32` element count when its last field is variable-length; a `u16` index;
//! then its fields. Pointers are node indices (1 = null).

use std::collections::HashMap;

/// One field value. Single values are 1-element vectors.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Ptr(Vec<u16>),
    Int(Vec<i32>),
    Real(Vec<f64>),
    Vector(Vec<[f64; 3]>),
    Byte(Vec<u8>),
    Short(Vec<i16>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Kind {
    code: u8,
    count: usize,
    variable: bool,
}

#[derive(Debug, Clone)]
struct Field {
    name: String,
    kind: Kind,
}

/// A node: its type and its fields by name.
#[derive(Debug, Clone)]
pub struct Node {
    pub node_type: u16,
    pub index: u16,
    fields: Vec<(std::rc::Rc<str>, Value)>,
}

impl Node {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.fields
            .iter()
            .find(|(n, _)| &**n == name)
            .map(|(_, v)| v)
    }
    /// Pointer field (`None` for null or missing).
    pub fn ptr(&self, name: &str) -> Option<u16> {
        match self.get(name) {
            Some(Value::Ptr(p)) => p.first().copied().filter(|&p| p != 1),
            _ => None,
        }
    }
    pub fn vector(&self, name: &str) -> Option<[f64; 3]> {
        match self.get(name) {
            Some(Value::Vector(v)) => v.first().copied(),
            _ => None,
        }
    }
    pub fn real(&self, name: &str) -> Option<f64> {
        match self.get(name) {
            Some(Value::Real(v)) => v.first().copied(),
            _ => None,
        }
    }
    /// Integer field of any width (`d`, `n`, `c`/`l`/`u`).
    pub fn int(&self, name: &str) -> Option<i64> {
        match self.get(name)? {
            Value::Int(v) => v.first().map(|&x| x as i64),
            Value::Short(v) => v.first().map(|&x| x as i64),
            Value::Byte(v) => v.first().map(|&x| x as i64),
            _ => None,
        }
    }
    /// All values of a numeric field as reals (knots, vertices, multiplicities).
    pub fn reals(&self, name: &str) -> Option<Vec<f64>> {
        Some(match self.get(name)? {
            Value::Real(v) => v.clone(),
            Value::Int(v) => v.iter().map(|&x| x as f64).collect(),
            Value::Short(v) => v.iter().map(|&x| x as f64).collect(),
            Value::Byte(v) => v.iter().map(|&x| x as f64).collect(),
            _ => return None,
        })
    }
    pub fn byte(&self, name: &str) -> Option<u8> {
        match self.get(name) {
            Some(Value::Byte(v)) => v.first().copied(),
            _ => None,
        }
    }
    /// Sense field: `-` reverses.
    pub fn reversed(&self) -> bool {
        self.byte("sense") == Some(b'-')
    }
}

/// A parsed transmit file.
#[derive(Debug, Clone, Default)]
pub struct Xt {
    pub nodes: HashMap<u16, Node>,
}

impl Xt {
    pub fn node(&self, index: Option<u16>) -> Option<&Node> {
        self.nodes.get(&index?)
    }
    pub fn of_type(&self, t: u16) -> impl Iterator<Item = &Node> {
        self.nodes.values().filter(move |n| n.node_type == t)
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum XtError {
    #[error("not a Parasolid transmit file")]
    NotXt,
    #[error("truncated at {0:#x}")]
    Truncated(usize),
    #[error("unknown node type {0} at {1:#x}")]
    UnknownType(u16, usize),
    #[error("bad schema edit {0:#x} at {1:#x}")]
    BadEdit(u8, usize),
    #[error("unknown field kind {0:?}")]
    BadKind(char),
}

pub mod types {
    pub const BODY: u16 = 12;
    pub const SHELL: u16 = 13;
    pub const FACE: u16 = 14;
    pub const LOOP: u16 = 15;
    pub const EDGE: u16 = 16;
    pub const FIN: u16 = 17;
    pub const VERTEX: u16 = 18;
    pub const POINT: u16 = 29;
    pub const LINE: u16 = 30;
    pub const CIRCLE: u16 = 31;
    pub const ELLIPSE: u16 = 32;
    pub const PLANE: u16 = 50;
    pub const CYLINDER: u16 = 51;
    pub const CONE: u16 = 52;
    pub const SPHERE: u16 = 53;
    pub const TORUS: u16 = 54;
    pub const OFFSET_SURF: u16 = 60;
    pub const SWEPT_SURF: u16 = 67;
    pub const B_SURFACE: u16 = 124;
    pub const NURBS_SURF: u16 = 126;
    pub const TRIMMED_CURVE: u16 = 133;
}

const G5: &str =
    "node_id:d attributes_groups:p owner:p next:p previous:p geometric_owner:p sense:c";

/// Base schema of the node types met so far: `name:kind` with kind a field
/// code, a count suffix (`f2`) or a `*` prefix for the variable-length field.
fn base_schema(t: u16) -> Option<String> {
    let own = match t {
        12 => "highest_node_id:d attributes_groups:p attribute_chains:p surface:p curve:p point:p child:p res_size:f res_linear:f ref_instance:p next:p previous:p state:u deleted:n body_type:u nom_geom_state:u shell:p boundary_surface:p boundary_curve:p boundary_point:p region:p edge:p vertex:p",
        13 => "node_id:d attributes_groups:p body:p next:p face:p edge:p vertex:p region:p front_face:p",
        14 => "node_id:d attributes_groups:p tolerance:f next:p previous:p loop:p shell:p surface:p sense:c next_on_surface:p previous_on_surface:p next_front:p previous_front:p front_shell:p",
        15 => "node_id:d attributes_groups:p fin:p face:p next:p",
        16 => "node_id:d attributes_groups:p tolerance:f fin:p previous:p next:p curve:p next_on_curve:p previous_on_curve:p owner:p",
        17 => "attributes_groups:p loop:p forward:p backward:p vertex:p other:p edge:p curve:p next_at_vx:p sense:c",
        18 => "node_id:d attributes_groups:p fin:p previous:p next:p point:p tolerance:f owner:p",
        19 => "node_id:d attributes_groups:p body:p next:p previous:p shell:p region_type:c",
        29 => "node_id:d attributes_groups:p owner:p next:p previous:p pvec:v",
        40 => "base_parameter:f base_scale:f chart_count:d chordal_error:f angular_error:f parameter_error:f2 hvec:*v",
        41 => "limit_type:c hvec:*v",
        45 => "vertices:*f",
        70 => "node_id:d owner:p next:p previous:p x5:u length:d block_length:d x8:u list_block:p",
        74 => "n_entries:d next_block:p entries:*p",
        79 | 84 => "values:*c",
        80 => "next:p identifier:p type_id:d actions:d x5:n legal_owners:l15 fields:*d",
        81 => "node_id:d definition:p owner:p next:p previous:p next_of_type:p previous_of_type:p fields:*p",
        82 => "values:*d",
        83 => "values:*f",
        98 => "values:*n",
        125 => "intervals:f8 self_int:u ends:c8 flags:c4 forms:p4",
        126 => "u_periodic:l v_periodic:l u_degree:n v_degree:n n_u_vertices:d n_v_vertices:d u_knot_type:u v_knot_type:u n_u_knots:d n_v_knots:d rational:l u_closed:l v_closed:l surface_form:u vertex_dim:n bspline_vertices:p u_knot_mult:p v_knot_mult:p u_knots:p v_knots:p",
        127 => "mult:*n",
        128 => "knots:*f",
        135 => "self_int:u analytic_form:p",
        136 => "degree:n n_vertices:d vertex_dim:n n_knots:d knot_type:u periodic:l closed:l rational:l curve_form:u bspline_vertices:p knot_mult:p knots:p",
        141 => "a:p b:p c:p d:p",
        // Helix forms hung off B-surface (125) and B-curve (135) data.
        163 => "axis_pt:v axis_dir:v hand:c turns:f2 pitch:f gap:f tol:f",
        184 => "axis_pt:v axis_dir:v point:v hand:c turns:f2 pitch:f tol:f",
        _ => {
            let geometric = match t {
                30 => "pvec:v direction:v",
                31 => "centre:v normal:v x_axis:v radius:f",
                32 => "centre:v normal:v x_axis:v major_radius:f minor_radius:f",
                38 => "surface:p2 chart:p start:p end:p",
                50 => "pvec:v normal:v x_axis:v",
                51 => "pvec:v axis:v radius:f x_axis:v",
                52 => "pvec:v axis:v radius:f sin_half_angle:f cos_half_angle:f x_axis:v",
                53 => "centre:v radius:f axis:v x_axis:v",
                54 => "centre:v axis:v major_radius:f minor_radius:f x_axis:v",
                56 => "blend_type:c surface:p2 spine:p range:f2 thumb_weight:f2 boundary:p2 start:p end:p",
                59 => "boundary:n blend:p",
                60 => "check:c true_offset:l surface:p offset:f scale:f",
                67 => "section:p sweep:v scale:f",
                124 | 134 => "nurbs:p data:p",
                133 => "basis_curve:p point_1:v point_2:v parm_1:f parm_2:f",
                137 => "surface:p b_curve:p original:p tolerance_to_original:f",
                _ => return None,
            };
            return Some(format!("{G5} {geometric}"));
        }
    };
    Some(own.to_string())
}

fn parse_schema(text: &str) -> Vec<Field> {
    text.split_whitespace()
        .map(|f| {
            let (name, k) = f.split_once(':').unwrap();
            let variable = k.starts_with('*');
            let k = k.trim_start_matches('*').as_bytes();
            let count = std::str::from_utf8(&k[1..])
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            Field {
                name: name.to_string(),
                kind: Kind {
                    code: k[0],
                    count,
                    variable,
                },
            }
        })
        .collect()
}

struct Reader<'a> {
    b: &'a [u8],
    o: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], XtError> {
        let s = self
            .b
            .get(self.o..self.o + n)
            .ok_or(XtError::Truncated(self.o))?;
        self.o += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, XtError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, XtError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, XtError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f64(&mut self) -> Result<f64, XtError> {
        Ok(f64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self) -> Result<String, XtError> {
        let n = self.u8()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn field_def(&mut self) -> Result<Field, XtError> {
        let name = self.string()?;
        let class = self.u16()?;
        let count = self.u16()? as usize;
        let code = if class == 0 {
            self.u8()?;
            self.u8()?
        } else {
            b'p'
        };
        Ok(Field {
            name,
            kind: Kind {
                code,
                count,
                variable: false,
            },
        })
    }
    fn value(&mut self, kind: Kind, n: usize) -> Result<Value, XtError> {
        macro_rules! many {
            ($v:ident, $e:expr) => {{
                let mut out = Vec::with_capacity(n.min(1 << 16));
                for _ in 0..n {
                    out.push($e);
                }
                Value::$v(out)
            }};
        }
        Ok(match kind.code {
            b'p' => many!(Ptr, self.u16()?),
            b'd' => many!(Int, self.u32()? as i32),
            b'f' => many!(Real, self.f64()?),
            b'v' => many!(Vector, [self.f64()?, self.f64()?, self.f64()?]),
            b'c' | b'l' | b'u' => many!(Byte, self.u8()?),
            b'n' => many!(Short, self.u16()? as i16),
            c => return Err(XtError::BadKind(c as char)),
        })
    }
}

/// Does `b` start with a length-prefixed upper-case identifier (a new type)?
fn looks_like_type_name(b: &[u8]) -> bool {
    let Some((&n, rest)) = b.split_first() else {
        return false;
    };
    let Some(name) = rest.get(..n as usize) else {
        return false;
    };
    (1..64).contains(&n)
        && name
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
        && name.iter().any(|c| c.is_ascii_uppercase())
}

/// Parse a transmit file (starting at `PS`).
pub fn parse(b: &[u8]) -> Result<Xt, XtError> {
    let mut r = Reader { b, o: 0 };
    if r.take(2).ok() != Some(b"PS".as_slice()) {
        return Err(XtError::NotXt);
    }
    for _ in 0..2 {
        let n = r.u32()? as usize;
        r.take(n)?;
    }
    r.take(6)?;
    let mut schemas: HashMap<u16, Vec<Field>> = HashMap::new();
    let mut names: HashMap<String, std::rc::Rc<str>> = HashMap::new();
    let mut xt = Xt::default();
    while r.o + 1 < b.len() {
        let start = r.o;
        let t = r.u16()?;
        if t <= 1 {
            break;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = schemas.entry(t) {
            let count = r.u8()?;
            let base = base_schema(t).map(|s| parse_schema(&s));
            let fields = if base.is_none() && count != 0xff && looks_like_type_name(&b[r.o..]) {
                r.string()?; // name
                r.string()?; // description
                let mut fields = (0..count)
                    .map(|_| r.field_def())
                    .collect::<Result<Vec<_>, _>>()?;
                if r.u8()? != 0 {
                    if let Some(last) = fields.last_mut() {
                        last.kind.variable = true;
                    }
                }
                fields
            } else if count == 0xff {
                base.ok_or(XtError::UnknownType(t, start))?
            } else {
                let base = base.unwrap_or_default();
                let mut fields = Vec::new();
                let mut bi = 0;
                loop {
                    match r.u8()? {
                        b'Z' => break,
                        b'C' => {
                            fields
                                .push(base.get(bi).ok_or(XtError::UnknownType(t, start))?.clone());
                            bi += 1;
                        }
                        b'D' => bi += 1,
                        b'I' | b'A' => fields.push(r.field_def()?),
                        c => return Err(XtError::BadEdit(c, r.o - 1)),
                    }
                }
                fields.extend(base.into_iter().skip(bi));
                fields
            };
            slot.insert(fields);
        }
        let schema = &schemas[&t];
        let length = if schema.iter().any(|f| f.kind.variable) {
            r.u32()? as usize
        } else {
            0
        };
        let index = r.u16()?;
        let mut fields = Vec::with_capacity(schema.len());
        for f in schema {
            let n = if f.kind.variable {
                length
            } else {
                f.kind.count
            };
            let name = names
                .entry(f.name.clone())
                .or_insert_with(|| f.name.as_str().into())
                .clone();
            fields.push((name, r.value(f.kind, n)?));
        }
        xt.nodes.insert(
            index,
            Node {
                node_type: t,
                index,
                fields,
            },
        );
    }
    Ok(xt)
}

/// The XT stream inside a solid cache record, if any.
pub fn find_in(record: &[u8]) -> Option<&[u8]> {
    let k = record.windows(5).position(|w| w == b"PS\0\0\0")?;
    Some(&record[k..])
}

/// Model units of a transmit file: 1 XT unit = 10 m (VW mm = XT x 10000).
pub const MM_PER_UNIT: f64 = 10000.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Vec<u8> {
        let mut b = b"PS".to_vec();
        for s in [b"modeller".as_slice(), b"SCH_1_1_13006"] {
            b.extend((s.len() as u32).to_be_bytes());
            b.extend(s);
        }
        b.extend([0; 6]);
        b
    }

    #[test]
    fn reads_base_and_edited_schemas() {
        let mut b = header();
        // POINT (29) with its base schema, index 5.
        b.extend([0, 29, 0xff, 0, 5]);
        b.extend(7i32.to_be_bytes());
        b.extend([0, 1, 0, 1, 0, 1, 0, 1]);
        for v in [1.0f64, 2.0, 3.0] {
            b.extend(v.to_be_bytes());
        }
        // LOOP (15) edited: copy 2, delete fin, add an i32 "extra", then the rest.
        b.extend([0, 15, 4, b'C', b'C', b'D', b'I', 5]);
        b.extend(b"extra");
        b.extend([0, 0, 0, 1, 1, b'd', b'Z']);
        b.extend([0, 9]); // index
        b.extend(3i32.to_be_bytes()); // node_id
        b.extend([0, 1]); // attributes_groups
        b.extend(42i32.to_be_bytes()); // extra
        b.extend([0, 20, 0, 1]); // face, next
        b.extend([0, 1]); // end of file
        let xt = parse(&b).unwrap();
        assert_eq!(xt.nodes[&5].vector("pvec"), Some([1.0, 2.0, 3.0]));
        let lp = &xt.nodes[&9];
        assert_eq!(lp.get("extra"), Some(&Value::Int(vec![42])));
        assert_eq!(lp.ptr("face"), Some(20));
        assert_eq!(lp.ptr("next"), None);
        assert!(lp.get("fin").is_none());
    }

    #[test]
    fn rejects_other_data() {
        assert_eq!(parse(b"XX").unwrap_err(), XtError::NotXt);
    }
}
