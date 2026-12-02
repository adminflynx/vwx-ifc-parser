use serde::{Deserialize, Serialize};

/// Type of a record or plug-in parameter field.
///
/// Codes follow the "Plug-in Object Parameter Record Field Types" table in
/// <https://developer.vectorworks.net/index.php/VS:Function_Reference_Appendix_E>.
/// In JSON the type is written by name (`"real"`, `"text"`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Integer,
    Boolean,
    Real,
    Text,
    CoordDisp,
    PopupMenu,
    RadioButton,
    CoordLocX,
    CoordLocY,
    StaticText,
    ClassPopup,
    LayerPopup,
    Angle,
    Area,
    Volume,
    Class,
    Material,
    Fill,
    PenStyle,
    PenWeight,
    Color,
    Texture,
    Symbol,
    /// A code not in the documented table.
    Other(u16),
}

impl FieldType {
    pub fn from_code(code: u16) -> Self {
        use FieldType::*;
        match code {
            1 => Integer,
            2 => Boolean,
            3 => Real,
            4 => Text,
            7 => CoordDisp,
            8 => PopupMenu,
            9 => RadioButton,
            10 => CoordLocX,
            11 => CoordLocY,
            14 => StaticText,
            18 => ClassPopup,
            19 => LayerPopup,
            20 => Angle,
            21 => Area,
            22 => Volume,
            23 => Class,
            24 => Material,
            25 => Fill,
            26 => PenStyle,
            27 => PenWeight,
            28 => Color,
            29 => Texture,
            30 => Symbol,
            other => Other(other),
        }
    }

    pub fn code(self) -> u16 {
        use FieldType::*;
        match self {
            Integer => 1,
            Boolean => 2,
            Real => 3,
            Text => 4,
            CoordDisp => 7,
            PopupMenu => 8,
            RadioButton => 9,
            CoordLocX => 10,
            CoordLocY => 11,
            StaticText => 14,
            ClassPopup => 18,
            LayerPopup => 19,
            Angle => 20,
            Area => 21,
            Volume => 22,
            Class => 23,
            Material => 24,
            Fill => 25,
            PenStyle => 26,
            PenWeight => 27,
            Color => 28,
            Texture => 29,
            Symbol => 30,
            Other(c) => c,
        }
    }

    /// True when the value is a length (stored in mm in the model).
    pub fn is_length(self) -> bool {
        matches!(
            self,
            FieldType::CoordDisp | FieldType::CoordLocX | FieldType::CoordLocY
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_codes() {
        for code in 0..64u16 {
            assert_eq!(FieldType::from_code(code).code(), code);
        }
    }

    #[test]
    fn serialises_by_name() {
        assert_eq!(
            serde_json::to_string(&FieldType::CoordDisp).unwrap(),
            "\"coord_disp\""
        );
    }
}
