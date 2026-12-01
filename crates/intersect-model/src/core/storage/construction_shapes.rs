//! Borrowed construction-only shape input to the existing structural engine.
//! This carries no completed graph facts and is never retained on its holders.
use super::*;
use crate::core::query::QueryBudget;

pub(super) trait ConstructionShapes {
    const ENABLED: bool;
    const REPEATED_REFERENCES: bool = false;
    fn repeated_reference(&self, _: &str, _: &str, _: usize, _: &str) -> bool {
        false
    }
    fn has_reference_views(&self) -> bool {
        false
    }
    fn reference_view(&self, _: &str, _: &str, _: usize, _: &str) -> Option<&str> {
        None
    }
    fn absent(
        &mut self,
        element: ObjectView<'_>,
        name: &str,
        fields: &impl initialization::MemberLookup,
        observation: &InvocationContext<'_>,
    ) -> StorageResult<bool>;
}

/// Exact positions and targets retained by the parser or linker during one load.
/// The evidence applies only to validation of that completed construction.
#[derive(Default)]
pub struct ResolvedReferenceOccurrences {
    slots: BTreeMap<String, BTreeMap<String, BTreeMap<usize, String>>>,
    reference_views: BTreeMap<String, BTreeMap<String, BTreeMap<usize, ReferenceViewRecord>>>,
}

struct ReferenceViewRecord {
    target: String,
    raw: String,
}

impl ResolvedReferenceOccurrences {
    pub fn record(&mut self, owner: &str, feature: &str, index: usize, target: &str) {
        self.slots
            .entry(owner.to_owned())
            .or_default()
            .entry(feature.to_owned())
            .or_default()
            .insert(index, target.to_owned());
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.reference_views.is_empty()
    }

    /// Record the class projection used for one source-authored reference write.
    /// Validation independently checks that both views share a declaration.
    pub fn record_reference_view(
        &mut self,
        owner: String,
        feature: String,
        index: usize,
        target: String,
        raw: String,
    ) {
        self.reference_views
            .entry(owner)
            .or_default()
            .entry(feature)
            .or_default()
            .insert(index, ReferenceViewRecord { target, raw });
    }

    pub(crate) fn matches(&self, owner: &str, feature: &str, index: usize, target: &str) -> bool {
        self.slots
            .get(owner)
            .and_then(|fields| fields.get(feature))
            .and_then(|slots| slots.get(&index))
            .is_some_and(|recorded| recorded == target)
    }
}

impl ConstructionShapes for &ResolvedReferenceOccurrences {
    const ENABLED: bool = false;
    const REPEATED_REFERENCES: bool = true;
    fn repeated_reference(&self, owner: &str, feature: &str, index: usize, target: &str) -> bool {
        self.matches(owner, feature, index, target)
    }

    fn has_reference_views(&self) -> bool {
        !self.reference_views.is_empty()
    }
    fn reference_view(&self, owner: &str, name: &str, index: usize, target: &str) -> Option<&str> {
        self.reference_views
            .get(owner)
            .and_then(|fields| fields.get(name))
            .and_then(|positions| positions.get(&index))
            .filter(|record| record.target == target)
            .map(|record| record.raw.as_str())
    }

    fn absent(
        &mut self,
        _: ObjectView<'_>,
        _: &str,
        _: &impl initialization::MemberLookup,
        _: &InvocationContext<'_>,
    ) -> StorageResult<bool> {
        Ok(false)
    }
}
pub(super) struct NoConstructionShapes;
impl ConstructionShapes for NoConstructionShapes {
    const ENABLED: bool = false;
    fn absent(
        &mut self,
        _: ObjectView<'_>,
        _: &str,
        _: &impl initialization::MemberLookup,
        _: &InvocationContext<'_>,
    ) -> StorageResult<bool> {
        Ok(false)
    }
}
pub(super) struct BudgetConstructionShapes<'a, 'context> {
    pub context: &'a DraftConstructionContext<'context>,
    pub budget: &'a mut QueryBudget,
}
fn absent(
    context: &DraftConstructionContext<'_>,
    element: ObjectView<'_>,
    name: &str,
    fields: &impl initialization::MemberLookup,
    charge: &mut impl FnMut() -> StorageResult<()>,
) -> StorageResult<bool> {
    // Exactly the former NI lookup charge/order, now shared by both carriers.
    charge()?;
    let identity = fields
        .member_identity(name)
        .ok_or("Missing structural member identity")?;
    context.permits_absent_physical_slot(element, name, identity, charge)
}
impl ConstructionShapes for BudgetConstructionShapes<'_, '_> {
    const ENABLED: bool = true;
    fn absent(
        &mut self,
        element: ObjectView<'_>,
        name: &str,
        fields: &impl initialization::MemberLookup,
        _: &InvocationContext<'_>,
    ) -> StorageResult<bool> {
        absent(self.context, element, name, fields, &mut || {
            self.budget.charge()
        })
    }
}
// New ephemeral source carrier; existing default carriers keep their fields.
pub(super) struct LeasedConstructionShapes<'a, 'context, 'source, 'metadata> {
    pub context: &'a DraftConstructionContext<'context>,
    pub source: &'a DraftConstructionSource<'source, 'metadata>,
    pub budget: &'a mut QueryBudget,
}
impl ConstructionShapes for LeasedConstructionShapes<'_, '_, '_, '_> {
    const ENABLED: bool = true;
    fn absent(
        &mut self,
        element: ObjectView<'_>,
        name: &str,
        fields: &impl initialization::MemberLookup,
        _: &InvocationContext<'_>,
    ) -> StorageResult<bool> {
        self.budget.charge()?;
        let identity = fields
            .member_identity(name)
            .ok_or("Missing structural member identity")?;
        self.source
            .permits_absence(self.context, element, name, identity, &mut || {
                self.budget.charge()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nullable_attribute_members_keep_their_collection_positions() -> StorageResult<()> {
        let package = crate::compile_rcore(
            r#"rcore 1; package null_members version "1";
            metamodel "urn:null-members" prefix t {
                datatype TextAlias instanceClass "java.lang.String" {}
                datatype IntAlias instanceClass "int" {}
                class Node {
                    attr note: EString [0,1];
                    attr names: EString [1,2];
                    attr numbers: EInt [0,*];
                    attr labels: TextAlias [0,*];
                    attr counts: IntAlias [0,*];
                    ref links: Node [0,*];
                }
            }"#,
        )
        .map_err(|error| error.to_string())?;
        let schema = package.schema();
        let class = schema.language_class_key("Node")?;
        let mut model = Model::default();
        model.create(schema, "owner", class, "memory:/model", 0, 0)?;
        model.elements[0]
            .values
            .insert("names".into(), json!([null]));
        validate(&ModelView::new(&model)?, schema)?;

        model.elements[0]
            .values
            .insert("names".into(), json!(["one", null]));
        model.elements[0]
            .values
            .insert("labels".into(), json!([null]));
        validate(&ModelView::new(&model)?, schema)?;
        model.edit(schema, &[("owner".into(), "note".into(), json!("kept"))])?;
        let before = model.clone();
        assert!(
            model
                .edit(schema, &[("owner".into(), "names".into(), json!([null]))])
                .is_err()
        );
        assert_eq!(model, before);
        let conversions = ConversionRegistry::default();
        assert!(model.edit_collection_with_conversions(
            schema,
            "owner",
            "names",
            CollectionEdit::Replace {
                index: 1,
                value: json!("added"),
            },
            &conversions,
        )?);
        let error = model
            .edit_collection_with_conversions(
                schema,
                "owner",
                "names",
                CollectionEdit::Replace {
                    index: 1,
                    value: Value::Null,
                },
                &conversions,
            )
            .unwrap_err();
        assert!(error.contains("Null is absence"), "{error}");
        for (field, invalid, message) in [
            ("names", json!([null, null]), "Duplicate value"),
            ("numbers", json!([null]), "Null is absence"),
            ("labels", json!([null, null]), "Duplicate value"),
            ("counts", json!([null]), "Null is absence"),
            ("links", json!([null]), "Reference must be an identity"),
        ] {
            let old = model.elements[0]
                .values
                .insert(field.into(), invalid)
                .unwrap();
            let error = validate(&ModelView::new(&model)?, schema).unwrap_err();
            assert!(error.contains(message), "{field}: {error}");
            model.elements[0].values.insert(field.into(), old);
        }
        Ok(())
    }

    #[test]
    fn occurrence_validation_checks_exact_slot_and_retains_other_constraints() -> StorageResult<()>
    {
        let package = crate::compile_rcore(
            r#"rcore 1; package occurrences version "1";
            metamodel "urn:occurrences" prefix t {
                class Node {
                    ref links: Node [0,2];
                    attr names: String [0,*];
                }
            }"#,
        )
        .map_err(|error| error.to_string())?;
        let schema = package.schema();
        let node = schema.language_class_key("Node")?;
        assert!(schema.effective_feature(node, "links")?.feature.unique);
        assert!(schema.effective_feature(node, "names")?.feature.unique);
        let mut model = Model::default();
        model.create(schema, "owner", node, "memory:/model", 0, 0)?;
        model.create(schema, "target", node, "memory:/model", 0, 0)?;
        model.elements[0]
            .values
            .insert("links".into(), json!(["target", "target"]));

        let mut occurrences = ResolvedReferenceOccurrences::default();
        occurrences.record("owner", "links", 0, "target");
        occurrences.record("owner", "links", 1, "wrong-target");
        let duplicate = format!("Duplicate value: {node}.links");
        let view = ModelView::new(&model)?;
        assert_eq!(validate(&view, schema).unwrap_err(), duplicate);
        assert_eq!(
            validate_with_resolved_occurrences(&view, schema, None, &occurrences).unwrap_err(),
            duplicate,
        );
        occurrences.record("owner", "links", 1, "target");
        validate_with_resolved_occurrences(&view, schema, None, &occurrences)?;

        model.elements[0]
            .values
            .insert("names".into(), json!(["name", "name"]));
        occurrences.record("owner", "names", 1, "name");
        assert_eq!(
            validate_with_resolved_occurrences(
                &ModelView::new(&model)?,
                schema,
                None,
                &occurrences
            )
            .unwrap_err(),
            format!("Duplicate value: {node}.names"),
        );
        model.elements[0].values.insert("names".into(), json!([]));
        model.elements[0]
            .values
            .insert("links".into(), json!(["target", "target", "target"]));
        occurrences.record("owner", "links", 2, "target");
        assert_eq!(
            validate_with_resolved_occurrences(
                &ModelView::new(&model)?,
                schema,
                None,
                &occurrences
            )
            .unwrap_err(),
            format!("Multiplicity violation: {node}.links"),
        );
        Ok(())
    }
}
