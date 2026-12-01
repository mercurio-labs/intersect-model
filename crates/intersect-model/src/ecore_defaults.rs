//! Native defaults for linked Ecore classifiers and structural features.

use crate::{
    core::{query::QueryBudget, storage::ModelRead},
    definitions::{
        conversion::ConversionRegistry, datatypes::Binding, ecore::FeatureDefaultType,
        generic_resolution::Resolver, resources::DeclarationId, schema::Schema,
    },
    ecore_features::{
        class_key, read_bound, read_type_links, read_value, require_class, require_revision,
    },
};
use serde_json::Value;
use std::collections::BTreeMap;

/// Read the intrinsic default of a live Ecore classifier. The caller's
/// declaration index binds datatype and enum literal object identities to
/// their exact sources. An enum uses the first literal in the current model.
pub fn read_classifier_default(
    schema: &Schema,
    sources: &Resolver,
    store: &dyn ModelRead,
    classifier: &str,
    declarations: &BTreeMap<String, DeclarationId>,
    budget: &mut QueryBudget,
) -> Result<Value, String> {
    project_live_classifier_default(
        schema,
        sources,
        store,
        classifier,
        declarations,
        budget,
        |_, value| Ok(value),
    )
}

/// Project the classifier default through the explicitly selected pinned scalar
/// codec. Native enum values are available through [`read_classifier_default`].
pub fn read_boxed_classifier_default(
    schema: &Schema,
    sources: &Resolver,
    store: &dyn ModelRead,
    classifier: &str,
    declarations: &BTreeMap<String, DeclarationId>,
    conversions: &ConversionRegistry<'_>,
    budget: &mut QueryBudget,
) -> Result<Value, String> {
    project_live_classifier_default(
        schema,
        sources,
        store,
        classifier,
        declarations,
        budget,
        |datatype, value| {
            crate::java_object_conversion::box_feature_default(datatype, value, conversions)
        },
    )
}

fn project_live_classifier_default(
    schema: &Schema,
    sources: &Resolver,
    store: &dyn ModelRead,
    classifier: &str,
    declarations: &BTreeMap<String, DeclarationId>,
    budget: &mut QueryBudget,
    project: impl FnOnce(FeatureDefaultType<'_>, Value) -> Result<Value, String>,
) -> Result<Value, String> {
    require_revision(schema, store, budget)?;
    let class = class_key(schema, "EClass", budget)?;
    let classifier_class = class_key(schema, "EClassifier", budget)?;
    let actual = require_class(schema, store, classifier, classifier_class, budget)?;
    if schema.conforms(&actual, class) {
        return Ok(Value::Null);
    }
    let datatype = class_key(schema, "EDataType", budget)?;
    if !schema.conforms(&actual, datatype) {
        return Err("Unsupported Ecore classifier default receiver".into());
    }
    let enumeration = class_key(schema, "EEnum", budget)?;
    let first = if schema.conforms(&actual, enumeration) {
        budget.charge()?;
        if store.value_len(classifier, "eLiterals")?.unwrap_or(0) == 0 {
            return Ok(Value::Null);
        }
        budget.charge()?;
        let page = store.collection_page(classifier, "eLiterals", 0, 1)?;
        let [Value::String(id)] = page.as_slice() else {
            return Err("Invalid first Ecore enum literal".into());
        };
        if store.is_pending_reference(classifier, "eLiterals", 0, id) {
            return Err("Unresolved first Ecore enum literal".into());
        }
        let literal_class = class_key(schema, "EEnumLiteral", budget)?;
        require_class(schema, store, id, literal_class, budget)?;
        Some(
            declarations
                .get(id)
                .ok_or("No source declaration for first Ecore enum literal")?,
        )
    } else {
        None
    };
    let declaration = declarations
        .get(classifier)
        .ok_or("No source declaration for Ecore datatype")?;
    sources
        .project_classifier_type(Some(declaration), |datatype| {
            let value = match (datatype, first) {
                (FeatureDefaultType::Enumeration(enumeration), Some(literal)) => {
                    serde_json::to_value(enumeration.value_by_id(literal)?)
                        .map_err(|error| error.to_string())?
                }
                (FeatureDefaultType::Builtin(codec), None) => codec.default_value(),
                (FeatureDefaultType::Datatype(datatype), None) => match datatype.binding() {
                    Binding::Scalar { .. } => datatype.default_value()?,
                    Binding::Unsupported { .. } => Value::Null,
                },
                _ => {
                    return Err(
                        "Source declaration disagrees with live Ecore classifier kind".into(),
                    );
                }
            };
            project(datatype, value)
        })
        .map_err(|error| error.to_string())
}

/// Read a default from the current stored feature and linked classifier. The
/// caller's classifier index maps actual model identities to exact sources.
/// The caller must select any required nominal conversion explicitly.
pub fn read_feature_default(
    schema: &Schema,
    sources: &Resolver,
    store: &dyn ModelRead,
    feature: &str,
    classifiers: &BTreeMap<String, DeclarationId>,
    conversions: Option<&ConversionRegistry<'_>>,
    budget: &mut QueryBudget,
) -> Result<Value, String> {
    let input = feature_default_inputs(schema, store, feature, classifiers, budget)?;
    sources
        .project_classifier_default(
            input.target,
            input.upper,
            input.literal.as_deref(),
            conversions,
            |_, value| Ok(value),
        )
        .map_err(|error| error.to_string())
}

/// Read the live feature default as the selected pinned `EJavaObject` scalar
/// datatype. Absent values stay absent. Other present values require a
/// representable scalar and the explicit scalar conversion policy.
pub fn read_boxed_feature_default(
    schema: &Schema,
    sources: &Resolver,
    store: &dyn ModelRead,
    feature: &str,
    classifiers: &BTreeMap<String, DeclarationId>,
    conversions: &ConversionRegistry<'_>,
    budget: &mut QueryBudget,
) -> Result<Value, String> {
    let input = feature_default_inputs(schema, store, feature, classifiers, budget)?;
    sources
        .project_classifier_default(
            input.target,
            input.upper,
            input.literal.as_deref(),
            Some(conversions),
            |datatype, value| {
                crate::java_object_conversion::box_feature_default(datatype, value, conversions)
            },
        )
        .map_err(|error| error.to_string())
}

struct FeatureDefaultInputs<'a> {
    target: Option<&'a DeclarationId>,
    literal: Option<String>,
    upper: i32,
}

fn feature_default_inputs<'a>(
    schema: &Schema,
    store: &dyn ModelRead,
    feature: &str,
    classifiers: &'a BTreeMap<String, DeclarationId>,
    budget: &mut QueryBudget,
) -> Result<FeatureDefaultInputs<'a>, String> {
    require_revision(schema, store, budget)?;
    let structural = class_key(schema, "EStructuralFeature", budget)?;
    let classifier = class_key(schema, "EClassifier", budget)?;
    require_class(schema, store, feature, structural, budget)?;
    let upper = read_bound(store, feature, "upperBound", 1, budget)?;
    let literal = match read_value(store, feature, "defaultValueLiteral", budget)? {
        Value::Null => None,
        Value::String(text) => {
            budget.charge_many(text.len().div_ceil(256))?;
            Some(text)
        }
        _ => return Err("Invalid Ecore defaultValueLiteral value".into()),
    };

    let (direct, generic) = read_type_links(schema, store, feature, budget)?;
    let mut resolve = |id: String| {
        require_class(schema, store, &id, classifier, budget)?;
        classifiers
            .get(&id)
            .ok_or_else(|| format!("No source declaration for linked Ecore classifier {id}"))
    };
    let direct = direct.map(&mut resolve).transpose()?;
    let generic = generic.map(resolve).transpose()?;
    if direct
        .zip(generic)
        .is_some_and(|(left, right)| left != right)
    {
        return Err("Linked Ecore eType disagrees with eGenericType".into());
    }
    Ok(FeatureDefaultInputs {
        target: direct.or(generic),
        literal,
        upper,
    })
}
