//! Language-owned portable class descriptors. Never loads or reflects host classes.
use crate::{
    core::{query::QueryBudget, storage::ModelRead},
    definitions::{
        compiler::class_descriptor_datatype, conversion::ConversionRegistry, schema::Schema,
    },
    ecore_features::{class_key, read_value, require_class, require_revision},
};
use intersect_model::definitions::conversion::{
    ConversionContract, ConversionProvider, InvocationContext, ProviderId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const PRIMITIVES: [(&str, &str); 9] = [
    ("boolean", "Z"),
    ("byte", "B"),
    ("char", "C"),
    ("double", "D"),
    ("float", "F"),
    ("int", "I"),
    ("long", "J"),
    ("short", "S"),
    ("void", "V"),
];

/// Project a classifier's live instance name through the selected portable
/// `EJavaClass` provider. An unregistered name is absent from the portable
/// catalog. Provider and observer errors remain visible to the caller.
pub fn read_instance_class(
    schema: &Schema,
    store: &dyn ModelRead,
    classifier: &str,
    registry: &ConversionRegistry<'_>,
    budget: &mut QueryBudget,
) -> Result<Value, String> {
    require_revision(schema, store, budget)?;
    let eclassifier = class_key(schema, "EClassifier", budget)?;
    require_class(schema, store, classifier, eclassifier, budget)?;
    let datatype = class_descriptor_datatype()?;
    let provider = &registry.require(datatype)?.provider;
    if provider.name != "ecore.class" || provider.version != "1" {
        return Err("Instance class requires the selected Ecore class descriptor provider".into());
    }
    let class_name = read_value(store, classifier, "instanceClassName", budget)?;
    let name = match class_name {
        Value::String(name) => {
            budget.charge_many(name.len().div_ceil(256))?;
            name
        }
        Value::Null => match read_value(store, classifier, "instanceTypeName", budget)? {
            Value::String(name) => {
                budget.charge_many(name.len().div_ceil(256))?;
                erase_type_name(&name)?
            }
            Value::Null => return Ok(Value::Null),
            _ => return Err("Invalid Ecore instanceTypeName value".into()),
        },
        _ => return Err("Invalid Ecore instanceClassName value".into()),
    };
    if name == "void" {
        return Ok(Value::Null);
    }
    registry.lookup_datatype(datatype, &descriptor_name(&name)?)
}

fn erase_type_name(name: &str) -> Result<String, String> {
    let (base, suffix) = if let Some((base, arguments)) = name.split_once('<') {
        let (_, suffix) = arguments
            .rsplit_once('>')
            .ok_or("Unclosed Ecore instance type arguments")?;
        (base, suffix)
    } else {
        let split = name.find('[').unwrap_or(name.len());
        name.split_at(split)
    };
    let base = if name.contains('.')
        || PRIMITIVES
            .iter()
            .any(|(primitive, _)| *primitive == base && base != "void")
    {
        base
    } else {
        "java.lang.Object"
    };
    Ok(format!("{base}{suffix}"))
}

fn descriptor_name(name: &str) -> Result<String, String> {
    if name.starts_with('[') {
        return Ok(name.to_owned());
    }
    let Some(split) = name.find('[') else {
        return Ok(name.to_owned());
    };
    let (base, array) = name.split_at(split);
    if !array.as_bytes().chunks(2).all(|pair| pair == b"[]") {
        return Err("Invalid Ecore instance class array suffix".into());
    }
    let rank = u8::try_from(array.len() / 2).map_err(|_| "Class array rank exceeds 255")?;
    let mut descriptor = "[".repeat(usize::from(rank));
    if let Some((_, code)) = PRIMITIVES.iter().find(|(primitive, _)| *primitive == base) {
        descriptor.push_str(code);
    } else {
        descriptor.push('L');
        descriptor.push_str(base);
        descriptor.push(';');
    }
    Ok(descriptor)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Component {
    Primitive { name: String },
    Named { name: String, identity: ProviderId },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    component: Component,
    dimensions: u8,
}

/// Checked name/version resolution supplied by a language package, not a class loader.
/// The table is immutable after construction; replacing it requires a new converter.
pub struct ClassConverter {
    contract: ConversionContract,
    names: BTreeMap<String, ProviderId>,
}
impl ClassConverter {
    /// Installed portable Java core names. These are descriptors, never host classes.
    pub fn portable_core(contract: ConversionContract) -> Result<Self, String> {
        let names = [
            "Object",
            "String",
            "Class",
            "Boolean",
            "Byte",
            "Character",
            "Double",
            "Float",
            "Integer",
            "Long",
            "Short",
            "Void",
        ]
        .into_iter()
        .map(|name| {
            (
                format!("java.lang.{name}"),
                ProviderId {
                    name: "intersect.portable-java-core".into(),
                    version: "1".into(),
                },
            )
        })
        .collect();
        Self::new(contract, names)
    }
    pub fn new(
        contract: ConversionContract,
        names: BTreeMap<String, ProviderId>,
    ) -> Result<Self, String> {
        for (name, identity) in &names {
            if !valid_name(name) || PRIMITIVES.iter().any(|(primitive, _)| name == primitive) {
                return Err(format!("Invalid registered class name {name:?}"));
            }
            if identity.name.trim().is_empty() || identity.version.trim().is_empty() {
                return Err(
                    "Named class descriptor requires a nonempty identity and version".into(),
                );
            }
        }
        Ok(Self { contract, names })
    }

    fn named(&self, name: &str) -> Option<Component> {
        let identity = self.names.get(name)?;
        Some(Component::Named {
            name: name.into(),
            identity: identity.clone(),
        })
    }

    fn check(&self, descriptor: &Descriptor) -> Result<(), String> {
        match &descriptor.component {
            Component::Primitive { name } => {
                if !PRIMITIVES.iter().any(|(primitive, _)| name == primitive) {
                    return Err("Unknown primitive class descriptor".into());
                }
                if name == "void" && descriptor.dimensions != 0 {
                    return Err("Void cannot be an array component".into());
                }
            }
            Component::Named { name, identity } => {
                if self.names.get(name) != Some(identity) {
                    return Err("Unresolved or mismatched named class identity/version".into());
                }
            }
        }
        Ok(())
    }

    fn decode(&self, value: &Value) -> Result<Descriptor, String> {
        let descriptor: Descriptor = serde_json::from_value(value.clone())
            .map_err(|error| format!("Invalid class descriptor: {error}"))?;
        self.check(&descriptor)?;
        Ok(descriptor)
    }
}
fn valid_name(name: &str) -> bool {
    name.split('.').all(|part| {
        !part.is_empty()
            && part.chars().all(|ch| {
                !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '[' | ']' | ';' | '/')
            })
    })
}
impl ConversionProvider for ClassConverter {
    fn contract(&self) -> &ConversionContract {
        &self.contract
    }
    fn parse(&self, text: &str) -> Result<Value, String> {
        self.lookup_descriptor(text)?
            .ok_or_else(|| format!("Unresolved portable class descriptor {text:?}"))
    }
    fn lookup_observed(
        &self,
        text: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>, String> {
        context.work(text.len())?;
        self.lookup_descriptor(text)
    }

    fn format(&self, value: &Value) -> Result<String, String> {
        let descriptor = self.decode(value)?;
        let mut result = "[".repeat(usize::from(descriptor.dimensions));
        match descriptor.component {
            Component::Primitive { name } => {
                if descriptor.dimensions == 0 {
                    result.push_str(&name);
                } else {
                    let (_, code) = PRIMITIVES
                        .iter()
                        .find(|(primitive, _)| *primitive == name)
                        .ok_or("Unknown primitive class descriptor")?;
                    result.push_str(code);
                }
            }
            Component::Named { name, .. } => {
                if descriptor.dimensions != 0 {
                    result.push('L');
                }
                result.push_str(&name);
                if descriptor.dimensions != 0 {
                    result.push(';');
                }
            }
        }
        Ok(result)
    }
    fn validate(&self, value: &Value) -> Result<(), String> {
        self.decode(value).map(|_| ())
    }
    fn default_value(&self) -> Result<Option<Value>, String> {
        Ok(None)
    }
}

impl ClassConverter {
    fn lookup_descriptor(&self, text: &str) -> Result<Option<Value>, String> {
        let rank = text.bytes().take_while(|byte| *byte == b'[').count();
        let dimensions = u8::try_from(rank).map_err(|_| "Class array rank exceeds 255")?;
        let component = if rank == 0 {
            if PRIMITIVES.iter().any(|(name, _)| *name == text) {
                Some(Component::Primitive { name: text.into() })
            } else {
                self.named(text)
            }
        } else {
            let suffix = &text[rank..];
            if let Some((name, _)) = PRIMITIVES.iter().find(|(_, code)| *code == suffix) {
                Some(Component::Primitive {
                    name: (*name).into(),
                })
            } else {
                let name = suffix
                    .strip_prefix('L')
                    .and_then(|s| s.strip_suffix(';'))
                    .ok_or("Invalid array class descriptor")?;
                self.named(name)
            }
        };
        let Some(component) = component else {
            return Ok(None);
        };
        let descriptor = Descriptor {
            component,
            dimensions,
        };
        self.check(&descriptor)?;
        serde_json::to_value(descriptor)
            .map(Some)
            .map_err(|error| error.to_string())
    }
}
