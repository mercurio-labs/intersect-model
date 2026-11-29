//! The scalar subset of EMF's EJavaObject wire format.
use crate::definitions::{
    conversion::{ConversionContract, ConversionProvider, ConversionRegistry, InvocationContext},
    datatypes::{Binding, Datatype},
    ecore::FeatureDefaultType,
    scalars::{Builtin, isolated_string_units},
};
use serde_json::Value;
use std::fmt::Write;

pub(crate) struct JavaObjectScalarConverter(pub ConversionContract);

// Java serialization class descriptors for the eight final boxed primitives.
// Each descriptor ends after the primitive field name and its annotation marker.
const BOXED: [(&str, BoxedPrimitive); 8] = [
    (
        "737200116A6176612E6C616E672E426F6F6C65616ECD207280D59CFAEE0200015A000576616C756578",
        BoxedPrimitive::Boolean,
    ),
    (
        "7372000E6A6176612E6C616E672E427974659C4E6084EE50F51C02000142000576616C756578",
        BoxedPrimitive::Integer(1),
    ), // Byte
    (
        "7372000F6A6176612E6C616E672E53686F7274684D37133460DA5202000153000576616C756578",
        BoxedPrimitive::Integer(2),
    ), // Short
    (
        "737200116A6176612E6C616E672E496E746567657212E2A0A4F781873802000149000576616C756578",
        BoxedPrimitive::Integer(4),
    ),
    (
        "7372000E6A6176612E6C616E672E4C6F6E673B8BE490CC8F23DF0200014A000576616C756578",
        BoxedPrimitive::Integer(8),
    ), // Long
    (
        "7372000F6A6176612E6C616E672E466C6F6174DAEDC9A2DB3CF0EC02000146000576616C756578",
        BoxedPrimitive::Float,
    ),
    (
        "737200106A6176612E6C616E672E446F75626C6580B3C24A296BFB0402000144000576616C756578",
        BoxedPrimitive::Double,
    ),
    (
        "737200136A6176612E6C616E672E436861726163746572348B47D96B1A267802000143000576616C756578",
        BoxedPrimitive::Character,
    ),
];
const NUMBER: &str = "7200106A6176612E6C616E672E4E756D62657286AC951D0B94E08B0200007870";

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoxedPrimitive {
    Boolean,
    Integer(usize),
    Float,
    Double,
    Character,
}

/// Box a checked native Ecore scalar into the pinned `EJavaObject` codec.
/// The registry must explicitly select the scalar converter for a present
/// value. This operation handles strings and the eight boxed primitive types.
pub fn box_ecore_scalar(
    codec: Builtin,
    value: &Value,
    registry: &ConversionRegistry<'_>,
) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let datatype = java_object_datatype()?;
    require_scalar_converter(registry, datatype)?;
    serde_json::to_value(registry.convert_scalar(datatype, codec, value)?)
        .map_err(|error| error.to_string())
}

pub(crate) fn box_feature_default(
    source: FeatureDefaultType<'_>,
    value: Value,
    registry: &ConversionRegistry<'_>,
) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    match source {
        FeatureDefaultType::Builtin(codec) => box_ecore_scalar(codec, &value, registry),
        FeatureDefaultType::Datatype(datatype) => {
            let target = java_object_datatype()?;
            if datatype.declaration() == target.declaration() {
                require_scalar_converter(registry, target)?;
                return Ok(value);
            }
            let Binding::Scalar { codec } = datatype.binding() else {
                return Err("Default has no supported EJavaObject scalar representation".into());
            };
            let checked = serde_json::from_value(value).map_err(|error| error.to_string())?;
            box_ecore_scalar(*codec, datatype.validate_value(&checked)?, registry)
        }
        FeatureDefaultType::Enumeration(_) => {
            Err("Enum default has no EJavaObject scalar representation".into())
        }
        FeatureDefaultType::NoDatatype => Err("Present feature default requires a datatype".into()),
    }
}

fn java_object_datatype() -> Result<&'static Datatype, String> {
    static DATATYPE: std::sync::OnceLock<Result<Datatype, String>> = std::sync::OnceLock::new();
    DATATYPE
        .get_or_init(|| crate::definitions::compiler::standard_datatype("EJavaObject"))
        .as_ref()
        .map_err(Clone::clone)
}

fn require_scalar_converter(
    registry: &ConversionRegistry<'_>,
    datatype: &Datatype,
) -> Result<(), String> {
    let contract = registry.require(datatype)?;
    if contract.provider.name != "ecore.java-object-scalar" || contract.provider.version != "1" {
        return Err("Boxing requires the pinned EJavaObject scalar converter".into());
    }
    Ok(())
}

fn boxed_primitive(codec: Builtin) -> Option<BoxedPrimitive> {
    use Builtin::*;
    Some(match codec {
        EBoolean | EBooleanObject => BoxedPrimitive::Boolean,
        EByte | EByteObject => BoxedPrimitive::Integer(1),
        EShort | EShortObject => BoxedPrimitive::Integer(2),
        EInt | EIntegerObject => BoxedPrimitive::Integer(4),
        ELong | ELongObject => BoxedPrimitive::Integer(8),
        EFloat | EFloatObject => BoxedPrimitive::Float,
        EDouble | EDoubleObject => BoxedPrimitive::Double,
        EChar | ECharacterObject => BoxedPrimitive::Character,
        _ => return None,
    })
}

fn encode_scalar(
    codec: Builtin,
    value: &Value,
    observation: &InvocationContext<'_>,
) -> Result<String, String> {
    if codec == Builtin::EString {
        return match value.as_str() {
            Some(text) => {
                observation.work(text.len())?;
                encode_string(text.encode_utf16(), observation)
            }
            None => {
                let units = value["units"]
                    .as_array()
                    .ok_or("Expected EString code units")?;
                observation.work(units.len())?;
                encode_string(isolated_string_units(value)?, observation)
            }
        };
    }
    let primitive = boxed_primitive(codec)
        .ok_or_else(|| format!("Unsupported EJavaObject scalar type {codec:?}"))?;
    let (descriptor, _) = BOXED
        .iter()
        .find(|(_, selected)| *selected == primitive)
        .ok_or("Missing boxed primitive descriptor")?;
    let superclass = match primitive {
        BoxedPrimitive::Boolean | BoxedPrimitive::Character => "70",
        _ => NUMBER,
    };
    let size = 8 + descriptor.len() + superclass.len() + 16;
    observation.work(size)?;
    observation.retain_storage(size)?;
    let mut stream = String::with_capacity(size);
    stream.push_str("ACED0005");
    stream.push_str(descriptor);
    stream.push_str(superclass);
    match primitive {
        BoxedPrimitive::Boolean => {
            stream.push_str(if value.as_bool() == Some(true) {
                "01"
            } else {
                "00"
            });
        }
        BoxedPrimitive::Character => {
            let unit = value["unit"].as_u64().ok_or("Missing UTF-16 unit")?;
            write!(stream, "{unit:04X}").map_err(|error| error.to_string())?;
        }
        BoxedPrimitive::Integer(width) => {
            let integer = if width == 8 {
                value["value"]
                    .as_str()
                    .ok_or("Missing exact Int64 value")?
                    .parse::<i64>()
                    .map_err(|error| error.to_string())?
            } else {
                value.as_i64().ok_or("Missing fixed integer value")?
            };
            for byte in &integer.to_be_bytes()[8 - width..] {
                write!(stream, "{byte:02X}").map_err(|error| error.to_string())?;
            }
        }
        BoxedPrimitive::Float | BoxedPrimitive::Double => {
            let bits = value["bits"].as_str().ok_or("Missing IEEE bits")?;
            for ch in bits.chars() {
                stream.push(ch.to_ascii_uppercase());
            }
        }
    }
    Ok(stream)
}

fn encode_string(
    units: impl Iterator<Item = u16> + Clone,
    observation: &InvocationContext<'_>,
) -> Result<String, String> {
    let modified_width = |unit| match unit {
        1..=0x7f => 1,
        0..=0x7ff => 2,
        _ => 3,
    };
    let length = units
        .clone()
        .try_fold(0usize, |length, unit| {
            length.checked_add(modified_width(unit))
        })
        .ok_or("EJavaObject string length overflow")?;
    let capacity = length
        .checked_mul(2)
        .and_then(|length| length.checked_add(26))
        .ok_or("EJavaObject string size overflow")?;
    observation.work(length)?;
    observation.retain_storage(capacity)?;
    let mut stream = String::new();
    stream
        .try_reserve_exact(capacity)
        .map_err(|error| error.to_string())?;
    stream.push_str("ACED0005");
    if u16::try_from(length).is_ok() {
        write!(stream, "74{length:04X}").map_err(|error| error.to_string())?;
    } else {
        write!(stream, "7C{length:016X}").map_err(|error| error.to_string())?;
    }
    for unit in units {
        let low = 0x80 | (unit & 0x3f);
        match modified_width(unit) {
            1 => write!(stream, "{unit:02X}"),
            2 => write!(stream, "{:02X}{low:02X}", 0xc0 | (unit >> 6)),
            _ => write!(
                stream,
                "{:02X}{:02X}{low:02X}",
                0xe0 | (unit >> 12),
                0x80 | ((unit >> 6) & 0x3f)
            ),
        }
        .map_err(|error| error.to_string())?;
    }
    Ok(stream)
}

impl BoxedPrimitive {
    fn accepts(self, stream: &str) -> bool {
        let superclass = match self {
            Self::Boolean | Self::Character => "70",
            _ => NUMBER,
        };
        let Some(payload) = stream.strip_prefix(superclass) else {
            return false;
        };
        match self {
            Self::Boolean => matches!(payload, "00" | "01"),
            Self::Character => payload.len() == 4,
            Self::Integer(width) => payload.len() == width * 2,
            Self::Float => {
                payload.len() == 8
                    && u32::from_str_radix(payload, 16)
                        .is_ok_and(|bits| !f32::from_bits(bits).is_nan() || payload == "7FC00000")
            }
            Self::Double => {
                payload.len() == 16
                    && u64::from_str_radix(payload, 16).is_ok_and(|bits| {
                        !f64::from_bits(bits).is_nan() || payload == "7FF8000000000000"
                    })
            }
        }
    }
}

impl ConversionProvider for JavaObjectScalarConverter {
    fn contract(&self) -> &ConversionContract {
        &self.0
    }

    fn parse(&self, text: &str) -> Result<Value, String> {
        let hex = text.to_ascii_uppercase();
        check_scalar(&hex)?;
        Ok(Value::String(hex))
    }

    fn format(&self, value: &Value) -> Result<String, String> {
        self.validate(value)?;
        Ok(string_payload(value)?.to_owned())
    }

    fn validate(&self, value: &Value) -> Result<(), String> {
        check_scalar(string_payload(value)?)
    }

    fn default_value(&self) -> Result<Option<Value>, String> {
        Ok(None)
    }

    fn supports_scalar_conversion(&self, source: Builtin) -> bool {
        source == Builtin::EString || boxed_primitive(source).is_some()
    }

    fn convert_scalar_observed(
        &self,
        source: Builtin,
        value: &Value,
        context: &InvocationContext<'_>,
    ) -> Result<Value, String> {
        encode_scalar(source, value, context).map(Value::String)
    }

    fn parse_observed(&self, text: &str, context: &InvocationContext<'_>) -> Result<Value, String> {
        context.work(text.len())?;
        context.retain_storage(text.len())?;
        self.parse(text)
    }

    fn format_observed(
        &self,
        value: &Value,
        context: &InvocationContext<'_>,
    ) -> Result<String, String> {
        self.validate_observed(value, context)?;
        let hex = string_payload(value)?;
        context.retain_storage(hex.len())?;
        Ok(hex.to_owned())
    }

    fn validate_observed(
        &self,
        value: &Value,
        context: &InvocationContext<'_>,
    ) -> Result<(), String> {
        let hex = string_payload(value)?;
        context.work(hex.len())?;
        check_scalar(hex)
    }
}

fn string_payload(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .ok_or_else(|| "EJavaObject scalar payload must be a hexadecimal string".into())
}

fn check_scalar(hex: &str) -> Result<(), String> {
    let invalid = || "Unsupported or malformed EJavaObject scalar stream".to_owned();
    if !hex.len().is_multiple_of(2)
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_lowercase())
    {
        return Err(invalid());
    }
    let stream = hex.strip_prefix("ACED0005").ok_or_else(invalid)?;
    if let Some(string) = stream.strip_prefix("74") {
        return check_string(string, 4).ok_or_else(invalid);
    }
    if let Some(string) = stream.strip_prefix("7C") {
        return check_string(string, 16).ok_or_else(invalid);
    }
    for (descriptor, primitive) in BOXED {
        if let Some(payload) = stream.strip_prefix(descriptor)
            && primitive.accepts(payload)
        {
            return Ok(());
        }
    }
    Err(invalid())
}

fn check_string(string: &str, length_digits: usize) -> Option<()> {
    let length = u64::from_str_radix(string.get(..length_digits)?, 16).ok()?;
    let encoded = string.get(length_digits..)?;
    if length != u64::try_from(encoded.len() / 2).ok()?
        || (length_digits == 16 && length <= u64::from(u16::MAX))
    {
        return None;
    }
    // Java's modified UTF-8 encodes UTF-16 units individually. Zero uses
    // C0 80, and surrogate units may appear alone or as adjacent pairs.
    let mut bytes = encoded.as_bytes().as_chunks::<2>().0.iter().map(|pair| {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => byte - b'0',
            _ => byte - b'A' + 10,
        };
        (digit(pair[0]) << 4) | digit(pair[1])
    });
    while let Some(first) = bytes.next() {
        match first {
            0x01..=0x7F => {}
            0xC0 if bytes.next() == Some(0x80) => {}
            0xC2..=0xDF if matches!(bytes.next(), Some(0x80..=0xBF)) => {}
            0xE0 if matches!(bytes.next(), Some(0xA0..=0xBF))
                && matches!(bytes.next(), Some(0x80..=0xBF)) => {}
            0xE1..=0xEF
                if matches!(bytes.next(), Some(0x80..=0xBF))
                    && matches!(bytes.next(), Some(0x80..=0xBF)) => {}
            _ => return None,
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definitions::{bundle::DefinitionBundle, conversion::ProviderId};

    #[test]
    fn portable_scalar_provider_checks_payloads_and_exact_datatype() {
        let standard = crate::definitions::compiler::standard_datatype_source();
        let datatype = java_object_datatype().unwrap();
        let bundle = DefinitionBundle {
            version: 1,
            sources: vec![standard],
            namespaces: vec![],
        };
        let contract = ConversionContract {
            declarations: vec![],
            members: vec![],
            datatype: datatype.declaration().clone(),
            provider: ProviderId {
                name: "ecore.java-object-scalar".into(),
                version: "1".into(),
            },
            serializable: true,
        };
        let registry = crate::conversion::build_catalog_policies(
            &bundle,
            std::slice::from_ref(&contract),
            &[],
            &[],
        )
        .unwrap();
        assert!(
            registry
                .supports_scalar_conversion(datatype, Builtin::EString)
                .unwrap()
        );
        let text = serde_json::json!("a");
        let value = registry
            .convert_scalar(datatype, Builtin::EString, &text)
            .unwrap();
        assert_eq!(
            registry
                .format_datatype(datatype, &serde_json::to_value(value).unwrap())
                .unwrap(),
            "ACED000574000161"
        );
        let units = crate::definitions::scalars::estring_from_utf16(&[0xD800]);
        let value = registry
            .convert_scalar(datatype, Builtin::EString, &units)
            .unwrap();
        assert_eq!(
            registry
                .format_datatype(datatype, &serde_json::to_value(value).unwrap())
                .unwrap(),
            "ACED0005740003EDA080"
        );
        assert!(registry.parse_datatype(datatype, "ACED000573").is_err());
        assert!(
            registry
                .parse_datatype(datatype, "ACED000574000261")
                .is_err()
        );

        let mut impostor = contract;
        impostor.datatype = crate::definitions::compiler::standard_datatype("EJavaClass")
            .unwrap()
            .declaration()
            .clone();
        assert!(crate::conversion::build_catalog_policies(&bundle, &[impostor], &[], &[]).is_err());
    }
}
