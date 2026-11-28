use serde::{Deserialize, Serialize};

macro_rules! object_types {
    ($($name:ident = $code:literal),* $(,)?) => {
        /// Vectorworks object type numbers, as returned by `GetTypeN` / `h.type`.
        ///
        /// Source: <https://developer.vectorworks.net/index.php/VS:GetTypeN>.
        /// Codes not documented there map to [`ObjectType::Unknown`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum ObjectType {
            $($name,)*
            Unknown(u16),
        }

        impl ObjectType {
            pub fn from_code(code: u16) -> Self {
                match code {
                    $($code => ObjectType::$name,)*
                    other => ObjectType::Unknown(other),
                }
            }

            pub fn code(self) -> u16 {
                match self {
                    $(ObjectType::$name => $code,)*
                    ObjectType::Unknown(c) => c,
                }
            }
        }
    };
}

object_types! {
    Line = 2,
    Rectangle = 3,
    Oval = 4,
    Polygon = 5,
    Arc = 6,
    Freehand = 8,
    Locus3D = 9,
    Text = 10,
    Group = 11,
    RoundedRectangle = 13,
    BitmapImage = 14,
    SymbolInstance = 15,
    SymbolDefinition = 16,
    Locus2D = 17,
    Worksheet = 18,
    Polyline = 21,
    PictImage = 22,
    Extrude = 24,
    Polygon3D = 25,
    LayerLink = 29,
    Layer = 31,
    Sweep = 34,
    MultipleExtrude = 38,
    Mesh = 40,
    MeshVertex = 41,
    RecordFormat = 47,
    Record = 48,
    DocumentScript = 49,
    ScriptPalette = 51,
    WorksheetContainer = 56,
    Dimension = 63,
    HatchDefinition = 66,
    Wall = 68,
    ColumnFloorRoofFace = 71,
    Light = 81,
    RoofEdge = 82,
    RoofObject = 83,
    CsgSolid = 84,
    PluginObject = 86,
    RoofElement = 87,
    RoundWall = 89,
    SymbolFolder = 92,
    Texture = 93,
    ClassDefinition = 94,
    Solid = 95,
    TextureDefinition = 97,
    NurbsCurve = 111,
    NurbsSurface = 113,
    ImageFillDefinition = 119,
    GradientFillDefinition = 120,
    FillSpace = 121,
    Viewport = 122,
}

impl ObjectType {
    /// True for objects that usually carry a 3D body worth exporting to IFC.
    pub fn is_3d(self) -> bool {
        matches!(
            self,
            ObjectType::Extrude
                | ObjectType::Polygon3D
                | ObjectType::Sweep
                | ObjectType::MultipleExtrude
                | ObjectType::Mesh
                | ObjectType::Wall
                | ObjectType::RoundWall
                | ObjectType::ColumnFloorRoofFace
                | ObjectType::RoofObject
                | ObjectType::RoofElement
                | ObjectType::CsgSolid
                | ObjectType::Solid
                | ObjectType::NurbsSurface
                | ObjectType::PluginObject
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_codes() {
        for code in 0..200u16 {
            assert_eq!(ObjectType::from_code(code).code(), code);
        }
        assert_eq!(ObjectType::from_code(68), ObjectType::Wall);
        assert_eq!(ObjectType::from_code(7), ObjectType::Unknown(7));
    }
}
