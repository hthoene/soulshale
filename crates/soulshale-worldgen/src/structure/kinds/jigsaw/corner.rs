//! `CornerConstraint`: where a pool element may stand, by the density at its box's corners.

use serde_json::Value;
use soulshale_base::BlockPos;
use soulshale_nbt::{Compound, List, Tag};

use crate::Error;
use crate::density::SamplerContext;
use crate::feature::field;
use crate::generator::TerrainGenerator;
use crate::structure::{CornerDensityId, StructureParser};
use crate::template::BoundingBox;
use soulshale_data::registry::qualify;

/// `CornerConstraint`: every predicate must hold.
#[derive(Debug)]
pub struct CornerConstraint {
    predicates: Vec<DensityPredicate>,
}

/// `CornerConstraint.DensityPredicate`.
#[derive(Debug)]
struct DensityPredicate {
    /// `densityFunction`: always a registry entry.
    density: CornerDensityId,
    density_name: String,
    /// `acceptableDensity`, both inclusive.
    acceptable: (f64, f64),
    padding: i32,
    corners: Corners,
    /// `requiredCorners`, both inclusive.
    required: (i32, i32),
}

/// `CornersToCheck`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Corners {
    Top,
    Bottom,
    All,
}

impl CornerConstraint {
    /// The optional `corner_constraint` of a pool element.
    pub(super) fn parse_of(
        element: &Value,
        parser: &mut StructureParser<'_>,
    ) -> Result<Option<Self>, Error> {
        let Some(json) = element.get("corner_constraint") else {
            return Ok(None);
        };
        let predicates = json
            .as_array()
            .filter(|list| (1..=10).contains(&list.len()))
            .ok_or_else(|| Error::new("corner_constraint is not a list of 1 to 10 predicates"))?
            .iter()
            .map(|json| DensityPredicate::parse(json, parser))
            .collect::<Result<_, _>>()?;
        Ok(Some(Self { predicates }))
    }

    /// `test(boundingBox, randomState)`.
    pub fn test(&self, bb: &BoundingBox, generator: &TerrainGenerator) -> bool {
        self.predicates.iter().all(|p| p.test(bb, generator))
    }

    /// `CornerConstraint.CODEC` encoded to NBT.
    pub(super) fn save_data(&self) -> List {
        List(
            self.predicates
                .iter()
                .map(|p| Tag::Compound(p.save_data()))
                .collect(),
        )
    }
}

impl DensityPredicate {
    fn parse(json: &Value, parser: &mut StructureParser<'_>) -> Result<Self, Error> {
        let name = field(json, "density_function")?.as_str().ok_or_else(|| {
            Error::new("the density_function of a corner constraint is not an id")
        })?;
        let corner_count = |value: &Value| {
            value
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .filter(|v| (1..=8).contains(v))
        };
        let corners = match json.get("corners") {
            None => Corners::All,
            Some(value) => match value.as_str() {
                Some("top") => Corners::Top,
                Some("bottom") => Corners::Bottom,
                Some("all") => Corners::All,
                _ => return Err(Error::new(format!("invalid corners {value}"))),
            },
        };
        let required = range(json, "required_corners", corner_count)?;
        if corners != Corners::All && required.1 > 4 {
            return Err(Error::new(
                "required_corners must be at most 4 for the top or bottom corners",
            ));
        }
        Ok(Self {
            density: parser.corner_density(name)?,
            density_name: qualify(name).into_owned(),
            acceptable: range(json, "acceptable_density", Value::as_f64)?,
            padding: match json.get("padding") {
                None => 0,
                Some(value) => value
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .filter(|v| (0..=8).contains(v))
                    .ok_or_else(|| Error::new(format!("padding {value} outside [0, 8]")))?,
            },
            corners,
            required,
        })
    }

    fn test(&self, bb: &BoundingBox, generator: &TerrainGenerator) -> bool {
        let bb = bb.inflated_by(self.padding, self.padding, self.padding);
        let ys: &[i32] = match self.corners {
            Corners::Top => &[bb.max_y()],
            Corners::Bottom => &[bb.min_y()],
            Corners::All => &[bb.max_y(), bb.min_y()],
        };
        // `EMPTY_UNCACHED`: the values depend on the position alone, so neither the order of the
        // corners nor Vanilla's early exits change the result.
        let mut ctx = SamplerContext::new(false);
        let mut accepted = 0;
        for z in [bb.max_z(), bb.min_z()] {
            for &y in ys {
                for x in [bb.max_x(), bb.min_x()] {
                    let density = generator.structures().corner_density(
                        generator,
                        &mut ctx,
                        self.density,
                        BlockPos::new(x, y, z),
                    );
                    // `Double.compareTo`.
                    let density = f64::from(density);
                    accepted += i32::from(
                        density.total_cmp(&self.acceptable.0).is_ge()
                            && density.total_cmp(&self.acceptable.1).is_le(),
                    );
                }
            }
        }
        (self.required.0..=self.required.1).contains(&accepted)
    }

    fn save_data(&self) -> Compound {
        let (min, max) = self.acceptable;
        let mut data = Compound::new()
            .with("density_function", self.density_name.as_str())
            .with(
                "acceptable_density",
                if min.total_cmp(&max).is_eq() {
                    Tag::Double(min)
                } else {
                    Tag::List(List(vec![Tag::Double(min), Tag::Double(max)]))
                },
            );
        if self.padding != 0 {
            data.insert("padding", self.padding);
        }
        match self.corners {
            Corners::Top => data.insert("corners", "top"),
            Corners::Bottom => data.insert("corners", "bottom"),
            Corners::All => {}
        }
        let (min, max) = self.required;
        data.with(
            "required_corners",
            if min == max {
                Tag::Int(min)
            } else {
                Tag::IntArray(vec![min, max])
            },
        )
    }
}

/// `InclusiveRange.codec`: one value, `[min, max]` or `{min_inclusive, max_inclusive}`.
fn range<T: PartialOrd + Copy>(
    json: &Value,
    name: &str,
    value: impl Fn(&Value) -> Option<T>,
) -> Result<(T, T), Error> {
    let json = field(json, name)?;
    let bounds = match json {
        Value::Array(list) => match list.as_slice() {
            [min, max] => value(min).zip(value(max)),
            _ => None,
        },
        Value::Object(map) => map
            .get("min_inclusive")
            .and_then(&value)
            .zip(map.get("max_inclusive").and_then(&value)),
        single => value(single).map(|v| (v, v)),
    };
    bounds
        .filter(|(min, max)| min <= max)
        .ok_or_else(|| Error::new(format!("invalid {name} {json}")))
}
