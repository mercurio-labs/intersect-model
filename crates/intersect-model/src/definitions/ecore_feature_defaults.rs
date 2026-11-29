//! Reflective default values for Ecore structural feature declarations.
use crate::definitions::{
    conversion::ConversionRegistry,
    datatypes::{Binding, Datatype},
    enums::Enumeration,
    scalars::Builtin,
};
use serde_json::Value;

/// The selected Ecore type of a structural feature.
#[derive(Clone, Copy)]
pub enum FeatureDefaultType<'a> {
    /// An absent type or an EClass has no scalar default.
    NoDatatype,
    Builtin(Builtin),
    Enumeration(&'a Enumeration),
    Datatype(&'a Datatype),
}

/// Compute the reflective value of `EStructuralFeature.defaultValue`.
///
/// The result uses the selected datatype's native storage representation. A
/// null result denotes absence. Failed built-in literal conversion also yields
/// absence. An explicit host converter's errors are returned to the caller so
/// observer, resource and provider failures remain visible.
pub fn feature_default_value(
    datatype: FeatureDefaultType<'_>,
    upper: i32,
    literal: Option<&str>,
    conversions: Option<&ConversionRegistry<'_>>,
) -> Result<Value, String> {
    if literal.is_none() && (upper == -1 || upper > 1) {
        return Ok(Value::Null);
    }
    match datatype {
        FeatureDefaultType::NoDatatype => Ok(Value::Null),
        FeatureDefaultType::Builtin(codec) => Ok(match literal {
            Some(text) => codec.parse(text).unwrap_or(Value::Null),
            None => codec.default_value(),
        }),
        FeatureDefaultType::Enumeration(enumeration) => {
            let value = match literal {
                Some(text) => enumeration.parse(text).ok(),
                None => enumeration.default_value(),
            };
            serde_json::to_value(value).map_err(|error| error.to_string())
        }
        FeatureDefaultType::Datatype(datatype) => match (datatype.binding(), literal) {
            (_, Some(_)) if !datatype.serializable() => Ok(Value::Null),
            (Binding::Scalar { .. }, Some(text)) => {
                serde_json::to_value(datatype.parse(text).ok()).map_err(|error| error.to_string())
            }
            (Binding::Scalar { .. }, None) => datatype.default_value(),
            (Binding::Unsupported { .. }, literal) => {
                let registry =
                    conversions.ok_or("Default requires the selected datatype converter")?;
                match literal {
                    Some(text) => registry.parse_datatype(datatype, text),
                    None => registry.datatype_default(datatype),
                }
            }
        },
    }
}
