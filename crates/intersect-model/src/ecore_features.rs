//! Reflective reads of linked Ecore structural and typed elements.

use crate::{
    core::{query::QueryBudget, storage::ModelRead},
    definitions::{compiler::standard_datatype_source_id, ecore::ECORE, schema::Schema},
};
use serde_json::Value;

/// The effective datatype linked to this EAttribute. An absent or ill-typed
/// effective classifier has no EAttribute type.
pub fn read_attribute_type(
    schema: &Schema,
    store: &dyn ModelRead,
    attribute: &str,
    budget: &mut QueryBudget,
) -> Result<Option<String>, String> {
    read_feature_type(schema, store, attribute, "EAttribute", "EDataType", budget)
}

/// The effective class linked to this EReference. An absent or ill-typed
/// effective classifier has no EReference type.
pub fn read_reference_type(
    schema: &Schema,
    store: &dyn ModelRead,
    reference: &str,
    budget: &mut QueryBudget,
) -> Result<Option<String>, String> {
    read_feature_type(schema, store, reference, "EReference", "EClass", budget)
}

/// Determine whether the linked opposite is a containment reference.
pub fn read_reference_container(
    schema: &Schema,
    store: &dyn ModelRead,
    reference: &str,
    budget: &mut QueryBudget,
) -> Result<bool, String> {
    require_revision(schema, store, budget)?;
    let reference_class = class_key(schema, "EReference", budget)?;
    require_class(schema, store, reference, reference_class, budget)?;
    let Some(opposite) = read_reference(store, reference, "eOpposite", budget)? else {
        return Ok(false);
    };
    require_class(schema, store, &opposite, reference_class, budget)?;
    read_flag(store, &opposite, "containment", budget)
}

pub(crate) fn read_flag(
    store: &dyn ModelRead,
    id: &str,
    member: &str,
    budget: &mut QueryBudget,
) -> Result<bool, String> {
    match read_value(store, id, member, budget)? {
        Value::Null => Ok(false),
        Value::Bool(value) => Ok(value),
        _ => Err(format!("Invalid Ecore {member} value")),
    }
}

/// Determine whether an ETypedElement allows more than one value.
pub fn read_many(
    schema: &Schema,
    store: &dyn ModelRead,
    element: &str,
    budget: &mut QueryBudget,
) -> Result<bool, String> {
    require_typed_element(schema, store, element, budget)?;
    let upper = read_bound(store, element, "upperBound", 1, budget)?;
    Ok(upper > 1 || upper == -1)
}

/// Determine whether an ETypedElement requires at least one value.
pub fn read_required(
    schema: &Schema,
    store: &dyn ModelRead,
    element: &str,
    budget: &mut QueryBudget,
) -> Result<bool, String> {
    require_typed_element(schema, store, element, budget)?;
    Ok(read_bound(store, element, "lowerBound", 0, budget)? > 0)
}

fn require_typed_element(
    schema: &Schema,
    store: &dyn ModelRead,
    element: &str,
    budget: &mut QueryBudget,
) -> Result<(), String> {
    require_revision(schema, store, budget)?;
    let typed = class_key(schema, "ETypedElement", budget)?;
    require_class(schema, store, element, typed, budget)?;
    Ok(())
}

pub(crate) fn read_bound(
    store: &dyn ModelRead,
    id: &str,
    member: &str,
    default: i32,
    budget: &mut QueryBudget,
) -> Result<i32, String> {
    match read_value(store, id, member, budget)? {
        Value::Null => Ok(default),
        value => value
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .ok_or_else(|| format!("Invalid Ecore {member} value")),
    }
}

fn read_feature_type(
    schema: &Schema,
    store: &dyn ModelRead,
    feature: &str,
    receiver: &str,
    result: &str,
    budget: &mut QueryBudget,
) -> Result<Option<String>, String> {
    require_revision(schema, store, budget)?;
    let receiver = class_key(schema, receiver, budget)?;
    require_class(schema, store, feature, receiver, budget)?;
    let (direct, generic) = read_type_links(schema, store, feature, budget)?;
    if let (Some(left), Some(right)) = (&direct, &generic)
        && left != right
    {
        return Err("Linked Ecore eType disagrees with eGenericType".into());
    }
    let Some(target) = direct.or(generic) else {
        return Ok(None);
    };
    let classifier = class_key(schema, "EClassifier", budget)?;
    let result = class_key(schema, result, budget)?;
    let actual = require_class(schema, store, &target, classifier, budget)?;
    Ok(schema.conforms(&actual, result).then_some(target))
}

pub(crate) fn read_type_links(
    schema: &Schema,
    store: &dyn ModelRead,
    feature: &str,
    budget: &mut QueryBudget,
) -> Result<(Option<String>, Option<String>), String> {
    let direct = read_reference(store, feature, "eType", budget)?;
    let Some(generic) = read_reference(store, feature, "eGenericType", budget)? else {
        return Ok((direct, None));
    };
    let generic_type = class_key(schema, "EGenericType", budget)?;
    let classifier =
        read_concrete_generic_classifier(schema, store, &generic, generic_type, budget)?;
    Ok((direct, Some(classifier)))
}

pub(crate) fn read_concrete_generic_classifier(
    schema: &Schema,
    store: &dyn ModelRead,
    generic: &str,
    generic_type: &str,
    budget: &mut QueryBudget,
) -> Result<String, String> {
    require_class(schema, store, generic, generic_type, budget)?;
    if read_reference(store, generic, "eTypeParameter", budget)?.is_some() {
        return Err(
            "Live Ecore type requires the resolved raw classifier of the type parameter".into(),
        );
    }
    read_reference(store, generic, "eClassifier", budget)?.ok_or_else(|| {
        "Live Ecore type requires the resolved raw classifier of the generic type".into()
    })
}

pub(crate) fn require_revision(
    schema: &Schema,
    store: &dyn ModelRead,
    budget: &mut QueryBudget,
) -> Result<(), String> {
    budget.charge()?;
    if store.revision()? != schema.revision {
        return Err("Ecore read belongs to another schema revision".into());
    }
    Ok(())
}

pub(crate) fn class_key<'a>(
    schema: &'a Schema,
    class: &str,
    budget: &mut QueryBudget,
) -> Result<&'a str, String> {
    budget.charge_many(schema.declarations.len())?;
    schema.class_key(standard_datatype_source_id(), ECORE, class)
}

pub(crate) fn require_class(
    schema: &Schema,
    store: &dyn ModelRead,
    id: &str,
    expected: &str,
    budget: &mut QueryBudget,
) -> Result<String, String> {
    budget.charge()?;
    let actual = store
        .class(id)?
        .ok_or_else(|| format!("Missing Ecore object {id}"))?;
    if !schema.conforms(&actual, expected) {
        return Err(format!("Ecore object {id} does not conform to {expected}"));
    }
    Ok(actual)
}

pub(crate) fn read_value(
    store: &dyn ModelRead,
    id: &str,
    member: &str,
    budget: &mut QueryBudget,
) -> Result<Value, String> {
    budget.charge()?;
    Ok(store.value(id, member)?.unwrap_or(Value::Null))
}

pub(crate) fn read_reference(
    store: &dyn ModelRead,
    id: &str,
    member: &str,
    budget: &mut QueryBudget,
) -> Result<Option<String>, String> {
    match read_value(store, id, member, budget)? {
        Value::Null => Ok(None),
        Value::String(target) if !store.is_pending_reference(id, member, 0, &target) => {
            Ok(Some(target))
        }
        Value::String(_) => Err(format!("Unresolved Ecore reference {id}.{member}")),
        _ => Err(format!("Invalid Ecore reference {id}.{member}")),
    }
}
