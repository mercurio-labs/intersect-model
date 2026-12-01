//! Reflective raw classifiers over the linked Ecore model.

use crate::{
    core::{
        query::QueryBudget,
        storage::{ModelRead, Query},
    },
    definitions::schema::Schema,
    ecore_classes::read_references,
    ecore_features::{class_key, read_reference, require_class, require_revision},
};
use serde_json::Value;
use std::collections::BTreeSet;

/// Object identities of the standard Ecore classifiers in the caller's
/// linked resource set. Hosts obtain them from their selected Ecore resource.
#[derive(Clone, Copy)]
pub struct RawTypeDefaults<'a> {
    pub object: &'a str,
    pub java_object: &'a str,
}

/// Read the raw EClassifier of a live EGenericType. Applied types return their
/// linked classifier. Type parameters select the first compatible bound in
/// declaration order. Wildcards and parameters without a compatible bound
/// use the supplied Ecore classifier identities.
pub fn read_raw_type(
    schema: &Schema,
    store: &dyn ModelRead,
    generic: &str,
    defaults: RawTypeDefaults<'_>,
    budget: &mut QueryBudget,
) -> Result<String, String> {
    require_revision(schema, store, budget)?;
    let reader = RawTypeReader {
        schema,
        store,
        generic: class_key(schema, "EGenericType", budget)?,
        classifier: class_key(schema, "EClassifier", budget)?,
        defaults,
    };
    reader.read(generic, true, &mut BTreeSet::new(), budget)
}

struct RawTypeReader<'a> {
    schema: &'a Schema,
    store: &'a dyn ModelRead,
    generic: &'a str,
    classifier: &'a str,
    defaults: RawTypeDefaults<'a>,
}

impl RawTypeReader<'_> {
    fn read(
        &self,
        generic: &str,
        root: bool,
        active: &mut BTreeSet<String>,
        budget: &mut QueryBudget,
    ) -> Result<String, String> {
        require_class(self.schema, self.store, generic, self.generic, budget)?;
        let parameter = read_reference(self.store, generic, "eTypeParameter", budget)?;
        let classifier = read_reference(self.store, generic, "eClassifier", budget)?;
        match (classifier, parameter) {
            (Some(classifier), None) => {
                require_class(
                    self.schema,
                    self.store,
                    &classifier,
                    self.classifier,
                    budget,
                )?;
                Ok(classifier)
            }
            (None, None) => self.fallback(None, budget),
            (Some(_), Some(_)) => {
                Err("EGenericType has both a classifier and a type parameter".into())
            }
            (None, Some(parameter)) => {
                if active.len() >= 128 {
                    return Err("Raw type derivation depth exceeds 128".into());
                }
                if !active.insert(generic.to_owned()) {
                    return Err("Cyclic raw type derivation".into());
                }
                let result = self.parameter(generic, &parameter, root, active, budget);
                active.remove(generic);
                result
            }
        }
    }

    fn parameter(
        &self,
        generic: &str,
        parameter: &str,
        root: bool,
        active: &mut BTreeSet<String>,
        budget: &mut QueryBudget,
    ) -> Result<String, String> {
        let parameter_class = class_key(self.schema, "ETypeParameter", budget)?;
        require_class(self.schema, self.store, parameter, parameter_class, budget)?;
        // Bounds are contained by ETypeParameter, so only the root use can
        // inherit an EClass, EReference or EAttribute containment constraint.
        let expected = if root {
            self.required_kind(generic, budget)?
        } else {
            None
        };
        for bound in read_references(self.store, parameter, "eBounds", budget)? {
            let raw = self.read(&bound, false, active, budget)?;
            if let Some(kind) = expected {
                budget.charge()?;
                let actual = self
                    .store
                    .class(&raw)?
                    .ok_or("Missing Ecore raw classifier")?;
                if !self
                    .schema
                    .conforms(&actual, class_key(self.schema, kind, budget)?)
                {
                    continue;
                }
            }
            return Ok(raw);
        }
        self.fallback(expected, budget)
    }

    fn fallback(&self, kind: Option<&str>, budget: &mut QueryBudget) -> Result<String, String> {
        let (id, class) = if kind == Some("EClass") {
            (self.defaults.object, "EClass")
        } else {
            (self.defaults.java_object, "EDataType")
        };
        require_class(
            self.schema,
            self.store,
            id,
            class_key(self.schema, class, budget)?,
            budget,
        )?;
        Ok(id.to_owned())
    }

    fn required_kind(
        &self,
        generic: &str,
        budget: &mut QueryBudget,
    ) -> Result<Option<&'static str>, String> {
        let reference = class_key(self.schema, "EReference", budget)?;
        let attribute = class_key(self.schema, "EAttribute", budget)?;
        let class = class_key(self.schema, "EClass", budget)?;
        let value = Value::String(generic.to_owned());
        let mut expected = None;
        for field in ["eGenericType", "eGenericSuperTypes"] {
            let query = Query::Value(field, &value);
            let mut after = None;
            loop {
                budget.charge()?;
                let limit = budget.remaining().clamp(1, 64);
                let batch = self.store.query_candidates(query, after, limit)?;
                budget.charge_many(batch.rows.len())?;
                for (_, owner) in batch.rows {
                    let owner_class = self.store.class(&owner)?.ok_or("Missing Ecore owner")?;
                    let kind = if field == "eGenericType"
                        && self.schema.conforms(&owner_class, reference)
                    {
                        "EClass"
                    } else if field == "eGenericType"
                        && self.schema.conforms(&owner_class, attribute)
                    {
                        "EDataType"
                    } else if field == "eGenericSuperTypes"
                        && self.schema.conforms(&owner_class, class)
                    {
                        "EClass"
                    } else {
                        continue;
                    };
                    if !batch.exact {
                        budget.charge()?;
                        if !self.store.matches(&owner, query)? {
                            continue;
                        }
                    }
                    let linked = if field == "eGenericType" {
                        read_reference(self.store, &owner, field, budget)?.as_deref()
                            == Some(generic)
                    } else {
                        read_references(self.store, &owner, field, budget)?
                            .iter()
                            .any(|id| id == generic)
                    };
                    if linked && expected.replace(kind).is_some() {
                        return Err("EGenericType has multiple containment owners".into());
                    }
                }
                if batch.exhausted {
                    break;
                }
                if batch.after <= after {
                    return Err("Ecore containment query did not advance".into());
                }
                after = batch.after;
            }
        }
        Ok(expected)
    }
}
