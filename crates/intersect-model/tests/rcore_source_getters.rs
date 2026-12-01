//! The same source getter lifecycle, budget and rejection controls run in WASM.
#[path = "../../../fixtures/rcore-getter-service/direct.rs"]
mod direct;

#[test]
fn source_getters_load_read_reload_and_reject_through_the_public_api() -> Result<(), String> {
    direct::verify()
}

#[test]
fn frozen_scalar_getters_use_bounded_reads_of_the_exact_metamodel() -> Result<(), String> {
    use intersect_model::{
        core::frozen::{ById, Metamodel, ModelBuilder},
        definitions::{
            rcore_behavior::ir_v2::Limits,
            rcore_getter::{compile_getter, source_getter_rules},
            schema::Expression,
        },
        frozen_scopes::{FrozenScalarGetter, RcoreScopes},
    };
    use serde_json::json;
    use std::sync::Arc;

    let source = r#"rcore 1;
package frozen.getter version "1";
metamodel "urn:frozen-getter" prefix m {
  class Entry { attr input: String [0,1]; attr label: String [0,1] derived; }
  class Other {}
}
behavior {
  import model "urn:frozen-getter" as m;
  derive m.Entry.label(self) -> Option<String> = label(self);
  fn label(self:m.Entry) -> Option<String> = self.input;
}
"#;
    let package = intersect_model::compile_rcore_at("memory:frozen-getter.rcore", source)
        .map_err(|e| e.to_string())?;
    let entry = package
        .sources()
        .sources
        .iter()
        .find(|source| source.id == *package.entry())
        .ok_or("missing entry")?;
    let rules = source_getter_rules(entry, package.schema(), Default::default())
        .map_err(|e| format!("{e:?}"))?;
    let rule = rules.first().ok_or("missing selector")?;
    let Expression::Source {
        source,
        declaration,
    } = &rule.expression
    else {
        return Err("expected source getter".into());
    };
    let getter = compile_getter(
        package.sources(),
        source,
        *declaration,
        &Limits::default(),
        Default::default(),
    )
    .map_err(|e| format!("{e:?}"))?;
    let metamodel = Arc::new(Metamodel::freeze(package.schema()).map_err(|e| e.to_string())?);
    let class = metamodel.class(&rule.class).ok_or("missing class")?;
    let input = metamodel.feature(class, "input").ok_or("missing input")?;
    let foreign = Metamodel::freeze(package.schema()).map_err(|e| e.to_string())?;
    let other = metamodel
        .class(package.schema().language_class_key("Other")?)
        .ok_or("missing other class")?;
    let mut builder = ModelBuilder::new(metamodel.clone());
    let named = builder
        .create("named", class, "memory:model")
        .map_err(|e| e.to_string())?;
    builder
        .create("empty", class, "memory:model")
        .map_err(|e| e.to_string())?;
    builder
        .create("other", other, "memory:model")
        .map_err(|e| e.to_string())?;
    builder
        .set_str(named, input, "native")
        .map_err(|e| e.to_string())?;
    let model = builder
        .link(&ById)
        .and_then(|linked| linked.validate())
        .map_err(|e| format!("{e:?}"))?;
    let reader = FrozenScalarGetter::prepare(&getter, &metamodel).map_err(|e| e.to_string())?;
    let foreign_reader =
        FrozenScalarGetter::prepare(&getter, &foreign).map_err(|e| e.to_string())?;
    let limits = RcoreScopes::default_limits();
    model.with_read_view(|view| {
        assert_eq!(
            reader
                .read(view, "named", &limits)
                .map_err(|e| e.to_string())?,
            json!("native")
        );
        assert_eq!(
            reader
                .read(view, "empty", &limits)
                .map_err(|e| e.to_string())?,
            json!(null)
        );
        assert!(reader.read(view, "missing", &limits).is_err());
        assert!(reader.read(view, "other", &limits).is_err());
        assert!(foreign_reader.read(view, "named", &limits).is_err());
        let mut short = limits;
        short.scalar.max_steps = 0;
        assert!(reader.read(view, "named", &short).is_err());
        Ok(())
    })
}
