//! Live reflection over linked Ecore class inheritance and declarations.

use crate::{
    core::{query::QueryBudget, storage::ModelRead},
    definitions::schema::Schema,
    ecore_features::{
        class_key, read_concrete_generic_classifier, read_flag, require_class, require_revision,
    },
};
use serde_json::Value;
use std::collections::BTreeSet;

/// EClass projections backed by linked live model objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassProperty {
    AllAttributes,
    AllReferences,
    Attributes,
    References,
    AllContainments,
    AllOperations,
    AllStructuralFeatures,
    AllSuperTypes,
    IdAttribute,
}

/// Read an EClass projection using declared parent order and identity-based
/// uniqueness. References are returned as model identities in a list, or as
/// an optional single identity for `IdAttribute`.
pub fn read_class_property(
    schema: &Schema,
    store: &dyn ModelRead,
    class: &str,
    property: ClassProperty,
    budget: &mut QueryBudget,
) -> Result<Value, String> {
    use ClassProperty::*;
    require_revision(schema, store, budget)?;
    let eclass = class_key(schema, "EClass", budget)?;
    let mut owners = if matches!(property, Attributes | References) {
        require_class(schema, store, class, eclass, budget)?;
        vec![class.to_owned()]
    } else {
        ordered_class_closure(schema, store, class, eclass, budget)?
    };
    let (stored, base_type, select_type) = match property {
        AllAttributes | Attributes | IdAttribute => (
            "eStructuralFeatures",
            "EStructuralFeature",
            Some("EAttribute"),
        ),
        AllReferences | References | AllContainments => (
            "eStructuralFeatures",
            "EStructuralFeature",
            Some("EReference"),
        ),
        AllOperations => ("eOperations", "EOperation", None),
        AllStructuralFeatures => ("eStructuralFeatures", "EStructuralFeature", None),
        AllSuperTypes => {
            owners.pop();
            return Ok(Value::Array(
                owners.into_iter().map(Value::String).collect(),
            ));
        }
    };
    let base_type = class_key(schema, base_type, budget)?;
    let select_type = select_type
        .map(|kind| class_key(schema, kind, budget))
        .transpose()?;
    let mut members = Vec::new();
    let mut seen = BTreeSet::new();
    for owner in owners {
        for member in read_references(store, &owner, stored, budget)? {
            let actual = require_class(schema, store, &member, base_type, budget)?;
            if select_type.is_some_and(|kind| !schema.conforms(&actual, kind)) {
                continue;
            }
            match property {
                IdAttribute if read_flag(store, &member, "iD", budget)? => {
                    return Ok(Value::String(member));
                }
                IdAttribute => continue,
                AllContainments if !read_flag(store, &member, "containment", budget)? => continue,
                _ => {}
            }
            if seen.insert(member.clone()) {
                members.push(Value::String(member));
            }
        }
    }
    Ok(if property == IdAttribute {
        Value::Null
    } else {
        Value::Array(members)
    })
}

pub(crate) fn ordered_class_closure(
    schema: &Schema,
    store: &dyn ModelRead,
    root: &str,
    eclass: &str,
    budget: &mut QueryBudget,
) -> Result<Vec<String>, String> {
    enum Visit {
        Enter(String),
        Leave(String),
    }
    let mut pending = vec![Visit::Enter(root.to_owned())];
    let mut active = BTreeSet::new();
    let mut complete = BTreeSet::new();
    let mut ordered = Vec::new();
    while let Some(visit) = pending.pop() {
        budget.charge()?;
        match visit {
            Visit::Enter(class) => {
                if complete.contains(&class) {
                    continue;
                }
                if !active.insert(class.clone()) {
                    return Err(format!("Cyclic EClass inheritance at {class}"));
                }
                require_class(schema, store, &class, eclass, budget)?;
                let parents = direct_super_types(schema, store, &class, budget)?;
                pending.push(Visit::Leave(class));
                pending.extend(parents.into_iter().rev().map(Visit::Enter));
            }
            Visit::Leave(class) => {
                active.remove(&class);
                complete.insert(class.clone());
                ordered.push(class);
            }
        }
    }
    Ok(ordered)
}

fn direct_super_types(
    schema: &Schema,
    store: &dyn ModelRead,
    class: &str,
    budget: &mut QueryBudget,
) -> Result<Vec<String>, String> {
    let direct = read_references(store, class, "eSuperTypes", budget)?;
    let generic = read_references(store, class, "eGenericSuperTypes", budget)?;
    if generic.is_empty() {
        return Ok(direct);
    }
    let generic_type = class_key(schema, "EGenericType", budget)?;
    let classifiers = generic
        .into_iter()
        .map(|generic| {
            read_concrete_generic_classifier(schema, store, &generic, generic_type, budget)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !direct.is_empty() && classifiers != direct {
        return Err(format!("Linked EClass supertypes disagree for {class}"));
    }
    Ok(classifiers)
}

pub(crate) fn read_references(
    store: &dyn ModelRead,
    owner: &str,
    feature: &str,
    budget: &mut QueryBudget,
) -> Result<Vec<String>, String> {
    budget.charge()?;
    let len = store.value_len(owner, feature)?.unwrap_or(0);
    let mut result = Vec::new();
    while result.len() < len {
        let offset = result.len();
        let limit = (len - offset).min(64);
        budget.charge_many(limit)?;
        let page = store.collection_page(owner, feature, offset, limit)?;
        if page.len() != limit {
            return Err(format!(
                "Incomplete Ecore reference page for {owner}.{feature}"
            ));
        }
        for (index, item) in page.into_iter().enumerate() {
            let Value::String(target) = item else {
                return Err(format!("Invalid Ecore reference {owner}.{feature}"));
            };
            if store.is_pending_reference(owner, feature, offset + index, &target) {
                return Err(format!("Unresolved Ecore reference {owner}.{feature}"));
            }
            result.push(target);
        }
    }
    Ok(result)
}
