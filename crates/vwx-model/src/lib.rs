//! Neutral data model of a Vectorworks document.
//!
//! This is the target of the reverse-engineered binary reader (`vwx-binary`):
//! everything we decode from a `.vwx` ends up in a [`Document`], which the IFC
//! writer consumes. It can also be saved and loaded as JSON, which is handy for
//! snapshot tests and for feeding other tools.
//!
//! Conventions:
//! * All lengths are in **millimetres** (Vectorworks' internal `WorldCoord` unit).
//! * Angles are in **degrees**.
//! * Every object has a stable `id`: the Vectorworks object UUID (kept across
//!   saves, distinct from the Data Manager `IFC_UUID`), or `rec<offset>` when a
//!   record has none.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod field_type;
mod object_type;
mod path;

pub use field_type::FieldType;
pub use object_type::ObjectType;
pub use path::{tessellate, PathVertex, VertexKind, CURVE_SEGMENTS};

/// Version of the JSON dump layout. Bump when the shape changes.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Document {
    pub schema_version: u32,
    pub source: SourceInfo,
    #[serde(default)]
    pub stories: Vec<Story>,
    #[serde(default)]
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub classes: Vec<Class>,
    #[serde(default)]
    pub record_formats: Vec<RecordFormat>,
    #[serde(default)]
    pub symbol_definitions: Vec<SymbolDefinition>,
    #[serde(default)]
    pub materials: Vec<Material>,
    /// Named wall, slab and roof styles with their layers
    /// (`IfcWallType` / `IfcSlabType` / `IfcRoofType` with an
    /// `IfcMaterialLayerSet`).
    #[serde(default)]
    pub styles: Vec<Style>,
    /// Property sets defined by the user in the IFC Data Manager
    /// (`IfcPropertySetTemplate`).
    #[serde(default)]
    pub custom_property_sets: Vec<CustomPropertySet>,
    #[serde(default)]
    pub objects: Vec<Object>,
    /// Viewports placed on sheet layers (drawings ready to print).
    #[serde(default)]
    pub viewports: Vec<Viewport>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SourceInfo {
    /// File name of the original `.vwx`.
    pub file_name: Option<String>,
    /// Application version string, e.g. "2025 SP2".
    pub vectorworks_version: Option<String>,
    /// Unit mark of the document's display unit, e.g. "mm", "m" or `"`.
    /// Coordinates are always millimetres whatever the display unit.
    pub display_unit: Option<String>,
    /// Name of the display unit as Vectorworks shows it, e.g. "Millimeters"
    /// or "Feet & Inches" (localised in some files).
    #[serde(default)]
    pub display_unit_name: Option<String>,
    /// Display units per inch: 25.4 mm, 2.54 cm, 0.0254 m, 1 inch or feet.
    #[serde(default)]
    pub units_per_inch: Option<f64>,
    /// Tool and version that produced this document, e.g. "vwx-binary 0.1.0".
    pub producer: Option<String>,
    /// Geo-referencing, when the document has it.
    pub georeference: Option<Georeference>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Georeference {
    /// EPSG code of the projected (or geographic) coordinate system.
    pub epsg: Option<u32>,
    /// Projected coordinates (CRS units, usually metres) of the geographic
    /// location below, the document's reference point.
    pub origin_x: f64,
    pub origin_y: f64,
    pub origin_z: f64,
    pub true_north_deg: f64,
    /// Geographic location of the reference point, in degrees.
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub longitude: Option<f64>,
    /// Name of the coordinate system as Vectorworks lists it, when stored.
    #[serde(default)]
    pub crs_name: Option<String>,
    /// Coordinate system as OGC WKT (`IfcProjectedCRS`).
    #[serde(default)]
    pub wkt: Option<String>,
}

/// A user-defined IFC property set: its name and the type of each property.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CustomPropertySet {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub properties: Vec<CustomProperty>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CustomProperty {
    pub name: String,
    /// IFC measure or value type, e.g. "IfcText", "IfcBoolean", "IfcReal".
    pub data_type: String,
    /// Unit code as stored (0 in every sample).
    #[serde(default)]
    pub unit: Option<String>,
}

/// Kind of object a [`Style`] applies to.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StyleKind {
    Wall,
    Slab,
    Roof,
}

/// A named object style and its component layers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Style {
    pub name: String,
    pub kind: StyleKind,
    #[serde(default)]
    pub components: Vec<WallComponent>,
}

/// A building story (maps to `IfcBuildingStorey`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Story {
    pub name: String,
    pub elevation: f64,
    #[serde(default)]
    pub suffix: Option<String>,
}

/// A viewport: a scaled, cropped view of the design layers placed on a
/// sheet layer, as it would be printed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Viewport {
    /// Object UUID of the viewport.
    pub id: String,
    /// Viewport name (the drawing title shown by its drawing label).
    #[serde(default)]
    pub name: Option<String>,
    /// Drawing number on its sheet.
    #[serde(default)]
    pub drawing_number: Option<String>,
    /// Sheet layer the viewport is placed on.
    #[serde(default)]
    pub sheet_layer: Option<String>,
    /// Scale denominator, e.g. 50.0 for 1:50.
    #[serde(default)]
    pub scale: Option<f64>,
    /// Box on the sheet in paper millimetres `[x_min, y_min, x_max, y_max]`
    /// (sheet origin at the page centre). It includes the drawing label.
    #[serde(default)]
    pub paper_box: Option<[f64; 4]>,
    /// View rotation, row-major 3x3 (identity = top/plan view).
    pub view: [f64; 9],
    /// Object holding the crop outline, in design-layer coordinates.
    #[serde(default)]
    pub crop: Option<String>,
    /// Annotation objects drawn on the viewport (drawing label, notes,
    /// dimensions), in paper coordinates.
    #[serde(default)]
    pub annotations: Vec<String>,
    /// Layers shown by the viewport, with their visibility in it.
    #[serde(default)]
    pub layers: Vec<VisibilityOverride>,
    /// Class visibility inside the viewport.
    #[serde(default)]
    pub classes: Vec<VisibilityOverride>,
}

/// Visibility of a layer or class inside a viewport.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VisibilityOverride {
    pub name: String,
    pub visible: bool,
    #[serde(default)]
    pub grayed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    Design,
    Sheet,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Layer {
    pub name: String,
    pub kind: LayerKind,
    /// Story this layer belongs to, by name.
    #[serde(default)]
    pub story: Option<String>,
    /// Layer elevation (Z of its ground plane). Object geometry z values are
    /// relative to it.
    #[serde(default)]
    pub elevation: f64,
    /// Default wall height of the layer.
    #[serde(default)]
    pub wall_height: f64,
    /// Drawing scale denominator, e.g. 50.0 for 1:50.
    #[serde(default)]
    pub scale: Option<f64>,
    /// False for hidden layers. Grayed layers are visible and `grayed`.
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub grayed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Class {
    /// Full class name; Vectorworks uses `-` as the hierarchy separator.
    pub name: String,
    /// False for hidden classes. Grayed classes are visible and `grayed`.
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub grayed: bool,
}

impl Class {
    /// Class hierarchy segments, e.g. `"Muros-Exteriores"` -> `["Muros", "Exteriores"]`.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.name.split('-')
    }
}

/// A record format (Vectorworks "Record Definition", object type 47).
/// IFC property sets and plug-in parameter records use the same mechanism.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordFormat {
    pub name: String,
    #[serde(default)]
    pub fields: Vec<FieldDef>,
    /// True for the hidden parameter record of a plug-in object.
    #[serde(default)]
    pub is_plugin_parameters: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub field_type: FieldType,
    #[serde(default)]
    pub default: Option<Value>,
}

/// A value stored in a record field or an IFC property.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Real(f64),
    Text(String),
}

/// A record instance attached to an object (object type 48).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub format: String,
    #[serde(default)]
    pub values: BTreeMap<String, Value>,
}

/// IFC data attached to an object through the Vectorworks Data Manager.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IfcData {
    /// IFC entity, e.g. "IfcWall".
    pub entity: String,
    #[serde(default)]
    pub predefined_type: Option<String>,
    #[serde(default)]
    pub global_id: Option<String>,
    #[serde(default)]
    pub property_sets: Vec<PropertySet>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PropertySet {
    pub name: String,
    #[serde(default)]
    pub properties: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SymbolDefinition {
    pub name: String,
    /// Ids of the objects inside the definition.
    #[serde(default)]
    pub children: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Material {
    pub name: String,
    #[serde(default)]
    pub records: Vec<Record>,
}

/// Any drawable or container object.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Object {
    pub id: String,
    /// Raw Vectorworks object type number (`GetTypeN`).
    pub type_code: u16,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub layer: Option<String>,
    #[serde(default)]
    pub class: Option<String>,
    /// Parent object id (group, symbol definition, plug-in container...).
    #[serde(default)]
    pub parent: Option<String>,
    /// Plug-in object name, e.g. "Door", "Window", "Slab".
    #[serde(default)]
    pub plugin_name: Option<String>,
    /// Parameters of a plug-in object (its hidden parameter record).
    #[serde(default)]
    pub parameters: BTreeMap<String, Value>,
    #[serde(default)]
    pub records: Vec<Record>,
    #[serde(default)]
    pub ifc: Option<IfcData>,
    /// Symbol definition name, for symbol instances (type 15).
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub transform: Option<Transform>,
    #[serde(default)]
    pub geometry: Vec<Geometry>,
    /// Set on doors, windows and other objects inserted in a wall (their
    /// `parent`): where the opening sits and how large it is
    /// (`IfcOpeningElement` + `IfcRelFillsElement`).
    #[serde(default)]
    pub opening: Option<Opening>,
    /// Layers of a wall, from the first (left of the axis, usually the
    /// exterior) to the last, or of a slab or roof, from the top down
    /// (`IfcMaterialLayerSet`). Slab and roof offsets are measured from the
    /// middle plane.
    #[serde(default)]
    pub components: Vec<WallComponent>,
    /// Name of the [`Style`] the object uses, when known (walls only: how a
    /// slab or a roof names its style is not known yet).
    #[serde(default)]
    pub style: Option<String>,
    /// The numbers a straight wall keeps in its own record, exactly as
    /// stored, so a writer can put them back bit for bit (the plan line and
    /// the heights the model gives are recomputed from them in metres).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_record: Option<WallRecord>,
    /// Absolute z of the base a slab (type 71) keeps in its record, as
    /// stored (the model keeps it relative to the layer, in `transform`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slab_base: Option<f64>,
}

/// What a straight wall (type 68) stores in its record, in document units:
/// its line in plan (x, y), its thickness and the absolute z of its top and
/// its bottom.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct WallRecord {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub thickness: f64,
    pub top: f64,
    pub bottom: f64,
}

/// One layer of a wall. Offsets are signed distances from the wall axis in
/// mm, positive to the left of the drawing direction; the layer runs from
/// `outer` to `inner` (`outer - inner` is its thickness).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallComponent {
    pub name: String,
    #[serde(default)]
    pub class: Option<String>,
    /// Material resource name, when the component has one.
    #[serde(default)]
    pub material: Option<String>,
    /// Vectorworks component function, as `GetComponentFunction` numbers it:
    /// 0 other, 1 load-bearing, 2 insulation, 3 inner finish, 4 outer
    /// finish, 5 air gap.
    #[serde(default)]
    pub function: u16,
    pub outer: f64,
    pub inner: f64,
}

/// An object inserted in a wall. Lengths in mm.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Opening {
    /// Id of the host wall.
    pub host: String,
    /// Distance from the start of the wall axis to the insert's centre,
    /// measured along the axis (arc length for round walls).
    pub offset: f64,
    /// Rough opening width and height (plug-in `Width` / `Height`).
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    /// Bottom of the opening above the wall base (0 for doors).
    #[serde(default)]
    pub sill: Option<f64>,
}

impl Object {
    pub fn object_type(&self) -> ObjectType {
        ObjectType::from_code(self.type_code)
    }
}

/// Row-major 3x4 affine matrix: rotation (3x3) plus translation (mm).
/// On an object it maps the object's local frame, in which its geometry
/// is given, to its parent's frame (see [`Document::world_transform`]).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Transform {
    pub matrix: [[f64; 4]; 3],
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        matrix: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    };

    pub fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        let m = &self.matrix;
        [
            m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
            m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
            m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
        ]
    }

    /// `self ∘ inner`: applies `inner` first, then `self`.
    pub fn compose(&self, inner: &Transform) -> Transform {
        let (a, b) = (&self.matrix, &inner.matrix);
        let mut m = [[0.0; 4]; 3];
        for r in 0..3 {
            for c in 0..4 {
                m[r][c] = (0..3).map(|k| a[r][k] * b[k][c]).sum::<f64>()
                    + if c == 3 { a[r][3] } else { 0.0 };
            }
        }
        Transform { matrix: m }
    }
}

/// Geometry representations. An object can carry several (e.g. a 2D plan
/// symbol and a 3D body). `Mesh` is the universal fallback for IFC
/// (`IfcTriangulatedFaceSet` / `IfcPolygonalFaceSet`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Geometry {
    Line {
        start: [f64; 3],
        end: [f64; 3],
    },
    Polyline {
        points: Vec<[f64; 3]>,
        closed: bool,
    },
    /// Polyline with curve vertices, as Vectorworks stores it. `points` is
    /// its tessellation ([`tessellate`]) for consumers that need segments.
    Path {
        vertices: Vec<PathVertex>,
        closed: bool,
        points: Vec<[f64; 3]>,
    },
    Arc {
        center: [f64; 3],
        radius: f64,
        start_deg: f64,
        sweep_deg: f64,
    },
    Extrusion {
        profile: Vec<[f64; 2]>,
        #[serde(default)]
        holes: Vec<Vec<[f64; 2]>>,
        depth: f64,
    },
    /// Polygon mesh (`faces` index `vertices`). Also the evaluated body of
    /// solids, walls, plug-ins and NURBS surfaces, triangulated from their
    /// Parasolid cache; it sits after any parametric representation.
    Mesh {
        vertices: Vec<[f64; 3]>,
        faces: Vec<Vec<u32>>,
    },
    /// CSG solid (type 84): `operation` applied to the child objects listed in
    /// `operands`, in order (the first is the base of a difference). Operands
    /// keep their own geometry and transform, relative to this object, and
    /// should not be exported on their own (`IfcBooleanResult`).
    Boolean {
        operation: BooleanOp,
        operands: Vec<String>,
    },
    /// Sweep (type 34): the profiles revolved about the local y axis through
    /// the origin, from `start_deg` over `angle_deg`, rising `pitch` along the
    /// axis per turn (0 for a plain revolution: `IfcRevolvedAreaSolid` with
    /// axis (0, 1, 0) for a closed profile).
    Revolution {
        profiles: Vec<Profile2D>,
        start_deg: f64,
        angle_deg: f64,
        #[serde(default)]
        pitch: f64,
    },
    /// 2D or 3D locus (types 17 and 9).
    Point {
        position: [f64; 3],
    },
    /// Text block (type 10). `position` is the anchor named by the two
    /// alignments; `angle_deg` is counter-clockwise from the x axis; lines are
    /// separated by `\n`. `size_pt` is the font size in points (paper size).
    Text {
        text: String,
        position: [f64; 3],
        angle_deg: f64,
        #[serde(default)]
        size_pt: Option<f64>,
        #[serde(default)]
        horizontal: Option<TextHorizontal>,
        #[serde(default)]
        vertical: Option<TextVertical>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextHorizontal {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextVertical {
    Top,
    TopBaseline,
    Center,
    BottomBaseline,
    Bottom,
}

/// A 2D curve in an object's local frame, for revolutions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile2D {
    pub points: Vec<[f64; 2]>,
    pub closed: bool,
}

/// Operation of a CSG solid.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BooleanOp {
    Union,
    Intersection,
    Difference,
    /// A one-operand feature (fillet, chamfer, shell...) whose parameters are
    /// not decoded yet: the raw operation code.
    Other(u8),
}

fn default_true() -> bool {
    true
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("invalid JSON dump: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported schema_version {found}, expected {expected}")]
    SchemaVersion { found: u32, expected: u32 },
}

impl Document {
    pub fn from_json(text: &str) -> Result<Self, ModelError> {
        let doc: Document = serde_json::from_str(text)?;
        if doc.schema_version != SCHEMA_VERSION {
            return Err(ModelError::SchemaVersion {
                found: doc.schema_version,
                expected: SCHEMA_VERSION,
            });
        }
        Ok(doc)
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("model is always serialisable")
    }

    pub fn object(&self, id: &str) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    /// Maps the geometry of object `id` to document coordinates: its own
    /// transform, then those of its ancestors (for example a door's 2D and
    /// 3D parts are given relative to the door).
    pub fn world_transform(&self, id: &str) -> Transform {
        let mut t = Transform::IDENTITY;
        let mut cur = self.object(id);
        let mut guard = 0;
        while let Some(o) = cur {
            if let Some(own) = &o.transform {
                t = own.compose(&t);
            }
            cur = o.parent.as_deref().and_then(|p| self.object(p));
            guard += 1;
            if guard > 256 {
                break;
            }
        }
        t
    }

    /// Objects whose layer is `layer`.
    pub fn objects_on_layer<'a>(&'a self, layer: &'a str) -> impl Iterator<Item = &'a Object> + 'a {
        self.objects
            .iter()
            .filter(move |o| o.layer.as_deref() == Some(layer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "schema_version": 1,
      "source": {"file_name": "muro.vwx", "vectorworks_version": "2025", "producer": "test"},
      "stories": [{"name": "Piso 1", "elevation": 0.0}],
      "layers": [{"name": "Diseño-1", "kind": "design", "story": "Piso 1", "wall_height": 2800.0}],
      "classes": [{"name": "Muros-Exteriores"}],
      "record_formats": [{"name": "Datos", "fields": [{"name": "Costo", "field_type": "real"}]}],
      "objects": [{
        "id": "A1", "type_code": 68, "layer": "Diseño-1", "class": "Muros-Exteriores",
        "records": [{"format": "Datos", "values": {"Costo": 12.5}}],
        "ifc": {"entity": "IfcWall", "property_sets": [{"name": "Pset_WallCommon", "properties": {"IsExternal": true}}]},
        "geometry": [{"kind": "line", "start": [0,0,0], "end": [5000,0,0]}]
      }]
    }"#;

    #[test]
    fn parses_sample_dump() {
        let doc = Document::from_json(SAMPLE).unwrap();
        let wall = doc.object("A1").unwrap();
        assert_eq!(wall.object_type(), ObjectType::Wall);
        assert_eq!(
            wall.ifc.as_ref().unwrap().property_sets[0].properties["IsExternal"],
            Value::Bool(true)
        );
        assert_eq!(wall.records[0].values["Costo"], Value::Real(12.5));
        assert_eq!(
            doc.classes[0].segments().collect::<Vec<_>>(),
            ["Muros", "Exteriores"]
        );
        assert_eq!(doc.objects_on_layer("Diseño-1").count(), 1);
        // Round trip
        assert_eq!(Document::from_json(&doc.to_json_pretty()).unwrap(), doc);
    }

    #[test]
    fn rejects_other_schema_version() {
        let text = SAMPLE.replace("\"schema_version\": 1", "\"schema_version\": 99");
        assert!(matches!(
            Document::from_json(&text),
            Err(ModelError::SchemaVersion { found: 99, .. })
        ));
    }

    #[test]
    fn transform_applies_translation() {
        let mut t = Transform::IDENTITY;
        t.matrix[0][3] = 10.0;
        assert_eq!(t.apply([1.0, 2.0, 3.0]), [11.0, 2.0, 3.0]);
    }
}

#[cfg(test)]
mod transform_tests {
    use super::*;

    #[test]
    fn compose_applies_inner_first() {
        let rot = Transform {
            matrix: [
                [0.0, -1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        };
        let shift = Transform {
            matrix: [
                [1.0, 0.0, 0.0, 10.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        };
        let p = [1.0, 0.0, 0.0];
        assert_eq!(rot.compose(&shift).apply(p), rot.apply(shift.apply(p)));
        assert_eq!(rot.compose(&shift).apply(p), [0.0, 11.0, 0.0]);
    }
}
