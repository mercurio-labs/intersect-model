//! Direct source activation remains bounded; no Xtext feature/dependency required.
#[path = "../../../fixtures/rcore-model-rule-service/direct.rs"]
mod direct;
use intersect_model::compile_rcore_at;

#[test]
fn authored_builtin_rules_execute_reload_and_recover_through_the_direct_api() -> Result<(), String>
{
    direct::verify()
}

#[test]
fn opaque_derived_implementations_and_missing_providers_remain_explicit() {
    let source = r#"rcore 1; package boolRules version "1";
metamodel "urn:bool-rules" prefix b {
 class Item { attr input: Bool [1,1]; attr output: Bool [1,1] derived; }
}
behavior {
 import model "urn:bool-rules" as m;
 extern fn custom(value: Bool) -> Bool;
 pub derive m.Item.output(self) -> Bool = custom(self.input);
}"#;
    assert!(compile_rcore_at("memory:opaque-rule.rcore", source).is_err());
    let structural = source.split("behavior {").next().unwrap();
    let package = compile_rcore_at("memory:unimplemented-rule.rcore", structural).unwrap();
    let model = package.new_model().unwrap();
    assert!(package.evaluate_model_rules(&model).is_err());
}

#[test]
fn lowering_errors_preserve_selected_identity_offsets_and_detail() -> Result<(), String> {
    direct::verify_diagnostics()
}

#[test]
fn strict_compilation_binds_a_live_optional_external_getter() -> Result<(), String> {
    use intersect_model::{
        core::{
            frozen::{FrozenStore, Metamodel},
            query::{DerivedValues, QueryBudget},
            storage::{ModelRead, ModelStore},
        },
        definitions::{
            bundle::{DefinitionBundle, DefinitionSource, SourceKind},
            declarations::DeclarationCollection,
            ecore::ParseLimits,
            model_definition::{
                CompiledStructure, ModelPreparationMode, PhysicalInputCapture, StructureSelection,
            },
        },
        rcore_getters::ExternalGetter,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    let model = DefinitionSource::new(
        "memory:/external.rcore",
        SourceKind::Rcore,
        r#"
        rcore 1; package external version "1";
        metamodel "urn:external-getter" prefix m {
            class Item { attr input: String [0,1]; attr result: String [0,1] derived; }
        }
    "#,
    );
    let mut behavior = DefinitionSource::new(
        "memory:/external-behavior.rcore",
        SourceKind::RcoreBehavior,
        r#"
        rcore 1; package externalBehavior version "1";
        import model "urn:external-getter" as m;
        extern fn result(self: m.Item) -> Option<String>;
        derive m.Item.result(self) -> Option<String> = result(self);
    "#,
    );
    behavior.dependencies.push(model.id.clone());
    let bundle = DefinitionBundle {
        version: 1,
        sources: vec![model.clone(), behavior.clone()],
        namespaces: vec![],
    };
    let limits = ParseLimits::default();
    let compiled = CompiledStructure::prepare(
        StructureSelection {
            bundle: &bundle,
            entry: &model.id,
            namespace: "urn:external-getter",
            materialized_types: &[],
        },
        DeclarationCollection::None,
        PhysicalInputCapture::None,
        None,
        limits,
    )
    .map_err(|error| error.to_string())?
    .check_behavior(&behavior.id, None, limits)
    .and_then(|checked| checked.finish(limits, false, ModelPreparationMode::Strict, &[]))
    .map_err(|errors| format!("{errors:?}"))?;
    let schema = compiled.schema();
    let class = schema.language_class_key("Item")?;
    let getter = ExternalGetter::bind(
        &compiled,
        class,
        "result",
        "result",
        None,
        |store: &dyn ModelRead, id: &str, budget: &mut QueryBudget| {
            budget.charge()?;
            Ok(store.value(id, "input")?.unwrap_or(Value::Null))
        },
    )?;
    let mut store = FrozenStore::new(Arc::new(
        Metamodel::freeze(schema).map_err(|error| error.to_string())?,
    ));
    let transaction = store.begin()?;
    store.create_element(schema, "item", class, "memory:/data", 0, 0)?;
    let mut budget = QueryBudget::new(100);
    assert_eq!(
        getter.read(&store, "item", "result", &mut budget)?,
        Value::Null
    );
    store.set_value("item", "input", Some(json!("live")))?;
    assert_eq!(
        getter.read(&store, "item", "result", &mut budget)?,
        json!("live")
    );
    store.commit(&transaction)
}
