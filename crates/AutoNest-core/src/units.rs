//! Length units used when entering or displaying measurements.
//!
//! The engine works in the file's native units (millimetres by convention).
//! These helpers convert between the base unit (mm) and what the user sees.

/// A length unit selectable in the CLI / GUI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Unit {
    /// Millimetres (base unit).
    #[default]
    Mm,
    /// Centimetres (10 mm).
    Cm,
}

impl Unit {
    /// How many base units (mm) one unit represents.
    pub fn factor(self) -> f64 {
        match self {
            Unit::Mm => 1.0,
            Unit::Cm => 10.0,
        }
    }

    /// Convert a value given in this unit to the base unit (mm).
    pub fn to_base(self, value: f64) -> f64 {
        value * self.factor()
    }

    /// Convert a value in the base unit (mm) to this unit.
    pub fn from_base(self, value: f64) -> f64 {
        value / self.factor()
    }

    /// Convert an area in base units squared to this unit squared.
    pub fn area_from_base(self, area: f64) -> f64 {
        area / (self.factor() * self.factor())
    }

    /// Short display suffix, e.g. `mm`.
    pub fn suffix(self) -> &'static str {
        match self {
            Unit::Mm => "mm",
            Unit::Cm => "cm",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions() {
        assert_eq!(Unit::Mm.to_base(2.0), 2.0);
        assert_eq!(Unit::Cm.to_base(2.0), 20.0);
        assert!((Unit::Cm.from_base(25.0) - 2.5).abs() < 1e-12);
        assert!((Unit::Cm.area_from_base(100.0) - 1.0).abs() < 1e-12);
        assert_eq!(Unit::Cm.suffix(), "cm");
    }
}
