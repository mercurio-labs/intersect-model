//! Rcore `bind validate` on the frozen engine: read-only functions that return
//! `Sequence<Issue>` for every object of a class, run over a validated model.
use intersect_model::{
    core::{
        frozen::{ById, FrozenStore, INTERNAL_VALIDATION, Metamodel, Model, ObjectIssue, Severity},
        storage::{self, ModelStore},
    },
    definitions::{
        bundle::{DefinitionBundle, DefinitionSource, SourceKind},
        compiler::compile_structure_bundle,
        ecore::ParseLimits,
        rcore_behavior::ir_v2::Limits,
        rcore_scope::{
            BindingKind, VerifiedScope, compile_binding_kinds_with_source_limits,
            compile_validate_with_source_limits, load_bindings, save_bindings,
            source_validate_bindings,
        },
        schema::Schema,
    },
    frozen_scopes::{Execution, RcoreScopes},
};
use std::sync::Arc;

const SOURCE: &str = r##"rcore 1;
package example.frozenValidate version "1";
metamodel "urn:frozen-validate" prefix m {
  class Node { attr name: String [0,1]; ref members: Node [0,*] containment; }
  class Special extends Node { }
}
behavior {
  import model "urn:frozen-validate" as m;
  bind validate m.Node = named;
  bind validate m.Special = small;
  bind validate m.Node = deep;
  fn named(n:m.Node)->Sequence<Issue> = match n.name {
    Some(_) => [],
    None => [issue("warning", "test.named", "A node should have a name")]
  };
  fn small(n:m.Special)->Sequence<Issue> =
    if size(n.members) > 1 {
      [issue_rule("error", "test.small", "A special node has at most one member", "members",
        "Test.small")]
    } else { [] };
  // Visits every member twice: cheap, but more than a tiny step budget.
  fn deep(n:m.Node)->Sequence<Issue> =
    n.members.flatMap(|c| c.members.map(|g| issue("info", "test.deep", "grandchild")));
}
"##;

fn err(e: impl std::fmt::Debug) -> String {
    format!("{e:?}")
}

fn bundle(uri: &str, text: &str) -> DefinitionBundle {
    DefinitionBundle {
        version: 1,
        sources: vec![DefinitionSource::new(uri, SourceKind::Rcore, text)],
        namespaces: vec![],
    }
}

fn class_key(schema: &Schema, name: &str) -> Result<String, String> {
    schema
        .declarations
        .iter()
        .find(|(k, d)| d.name == name && schema.classes.contains_key(*k))
        .map(|(k, _)| k.clone())
        .ok_or_else(|| format!("Missing class {name}"))
}

struct Fixture {
    bundle: DefinitionBundle,
    schema: Schema,
    validations: Vec<VerifiedScope>,
    metamodel: Arc<Metamodel>,
}

fn fixture() -> Result<Fixture, String> {
    let bundle = bundle("memory:frozen-validate.rcore", SOURCE);
    let entry = bundle.sources[0].id.clone();
    let schema = compile_structure_bundle(&bundle, &entry, "urn:frozen-validate").map_err(err)?;
    let declarations: Vec<_> = source_validate_bindings(&bundle.sources[0], ParseLimits::default())
        .map_err(err)?
        .iter()
        .map(|b| (b.declaration, BindingKind::Validate))
        .collect();
    assert_eq!(declarations.len(), 3);
    let validations = compile_binding_kinds_with_source_limits(
        &bundle,
        &entry,
        &declarations,
        &Limits::default(),
        ParseLimits::default(),
    )
    .map_err(err)?;
    assert!(validations.iter().all(VerifiedScope::is_validate));
    let metamodel = Arc::new(Metamodel::freeze(&schema).map_err(err)?);
    Ok(Fixture {
        bundle,
        schema,
        validations,
        metamodel,
    })
}

/// `plain` (unnamed Node), `special` (unnamed Special with two members, one of
/// which has a member) and its named members.
fn model(f: &Fixture) -> Result<Model, String> {
    let node = class_key(&f.schema, "Node")?;
    let special = class_key(&f.schema, "Special")?;
    let schema = &f.schema;
    let mut store = FrozenStore::new(f.metamodel.clone());
    storage::atomic(&mut store, |s| {
        storage::bind_schema(s, schema)?;
        s.create_element(schema, "plain", &node, "memory:r", 0, 4)?;
        s.create_element(schema, "special", &special, "memory:r", 5, 20)?;
        s.create_element(schema, "a", &node, "memory:r", 6, 8)?;
        s.create_element(schema, "b", &node, "memory:r", 9, 12)?;
        s.create_element(schema, "c", &node, "memory:r", 10, 11)?;
        for named in ["a", "b", "c"] {
            s.set_value(named, "name", Some(serde_json::json!(named)))?;
        }
        s.set_value("special", "members", Some(serde_json::json!(["a", "b"])))?;
        s.set_value("b", "members", Some(serde_json::json!(["c"])))
    })?;
    store
        .into_builder()
        .map_err(err)?
        .link(&ById)
        .map_err(err)?
        .validate()
        .map_err(err)
}

fn summary(
    model: &Model,
    issues: &[ObjectIssue],
) -> Vec<(String, Severity, String, Option<String>)> {
    issues
        .iter()
        .map(|found| {
            (
                model
                    .obj(found.object)
                    .map(|o| o.identity().to_owned())
                    .unwrap_or_default(),
                found.issue.severity,
                found.issue.code.clone(),
                found.issue.feature.clone(),
            )
        })
        .collect()
}

/// Issues come in object order, then binding declaration order; a binding
/// applies to its class and its subclasses; both executors agree.
#[test]
fn validations_report_issues_in_object_then_declaration_order() -> Result<(), String> {
    let f = fixture()?;
    let model = model(&f)?;
    let expected = vec![
        (
            "plain".to_owned(),
            Severity::Warning,
            "test.named".to_owned(),
            None,
        ),
        (
            "special".to_owned(),
            Severity::Warning,
            "test.named".to_owned(),
            None,
        ),
        (
            "special".to_owned(),
            Severity::Error,
            "test.small".to_owned(),
            Some("members".to_owned()),
        ),
        (
            "special".to_owned(),
            Severity::Info,
            "test.deep".to_owned(),
            None,
        ),
    ];
    for execution in [Execution::Fast, Execution::Shadow, Execution::Vm] {
        let scopes = RcoreScopes::new(&f.metamodel, &f.bundle, &f.validations)
            .map_err(err)?
            .with_execution(execution);
        let issues = model.check(&scopes);
        assert_eq!(summary(&model, &issues), expected, "{execution:?}");
        let stats = scopes.stats();
        if execution == Execution::Vm {
            assert_eq!(stats.fast, 0);
        } else {
            assert_eq!(stats.deferred, 0, "{execution:?}: {stats:?}");
            assert!(stats.fast > 0);
        }
    }
    let scopes = RcoreScopes::new(&f.metamodel, &f.bundle, &f.validations).map_err(err)?;
    let issues = model.check(&scopes);
    assert_eq!(
        issues[2].issue.message,
        "A special node has at most one member"
    );
    assert_eq!(issues[2].issue.rule.as_deref(), Some("Test.small"));
    assert_eq!(issues[0].issue.rule, None);
    assert_eq!(issues, model.check(&scopes), "deterministic");
    Ok(())
}

/// A validation whose budget runs out is reported as an internal error issue
/// on the object, not a panic, and the other objects are still checked.
#[test]
fn exhausted_budget_is_an_internal_issue() -> Result<(), String> {
    let f = fixture()?;
    let model = model(&f)?;
    let mut limits = RcoreScopes::default_limits();
    limits.scalar.max_steps = 12;
    let scopes = RcoreScopes::new(&f.metamodel, &f.bundle, &f.validations)
        .map_err(err)?
        .with_limits(limits)
        .with_budget(12);
    let issues = model.check(&scopes);
    let internal: Vec<_> = issues
        .iter()
        .filter(|found| found.issue.code == INTERNAL_VALIDATION)
        .collect();
    assert!(!internal.is_empty(), "{issues:?}");
    assert!(
        internal
            .iter()
            .all(|found| found.issue.severity == Severity::Error)
    );
    // Objects whose validations fit the budget still report their issues.
    assert!(
        issues.iter().any(|found| found.issue.code == "test.named"),
        "{issues:?}"
    );
    Ok(())
}

/// Only objects added after a prepared model are checked.
#[test]
fn prepared_objects_are_not_checked_again() -> Result<(), String> {
    let f = fixture()?;
    let prepared = model(&f)?;
    let node = class_key(&f.schema, "Node")?;
    let mut store = FrozenStore::from_model(prepared);
    let schema = &f.schema;
    storage::atomic(&mut store, |s| {
        s.create_element(schema, "later", &node, "memory:s", 0, 5)
    })?;
    let model = store
        .into_builder()
        .map_err(err)?
        .link(&ById)
        .map_err(err)?
        .validate()
        .map_err(err)?;
    assert_eq!(model.prepared(), 5);
    let scopes = RcoreScopes::new(&f.metamodel, &f.bundle, &f.validations).map_err(err)?;
    assert_eq!(
        summary(&model, &model.check(&scopes)),
        vec![(
            "later".to_owned(),
            Severity::Warning,
            "test.named".to_owned(),
            None
        )]
    );
    Ok(())
}

/// Saved validations load with their kind and run like the compiled ones.
#[test]
fn saved_validations_round_trip() -> Result<(), String> {
    let f = fixture()?;
    let saved = save_bindings(&f.validations, "compiler-a")?;
    let loaded = load_bindings(&saved, &f.bundle, "compiler-a")?;
    assert!(loaded.iter().all(|s| s.kind() == BindingKind::Validate));
    let image = |s: &VerifiedScope| format!("{:?}\n{:?}", s.binding(), s.executable());
    assert_eq!(
        loaded.iter().map(image).collect::<Vec<_>>(),
        f.validations.iter().map(image).collect::<Vec<_>>()
    );
    let model = model(&f)?;
    let compiled = RcoreScopes::new(&f.metamodel, &f.bundle, &f.validations).map_err(err)?;
    let reloaded = RcoreScopes::new(&f.metamodel, &f.bundle, &loaded).map_err(err)?;
    assert_eq!(model.check(&compiled), model.check(&reloaded));
    Ok(())
}

fn refused(body: &str, expected: &str) -> Result<(), String> {
    let text = format!(
        "rcore 1;\npackage example.refused version \"1\";\n\
         metamodel \"urn:refused\" prefix m {{ class Node {{ attr name: String [0,1]; }} }}\n\
         behavior {{\n  import model \"urn:refused\" as m;\n{body}\n}}\n"
    );
    let bundle = bundle("memory:refused.rcore", &text);
    let entry = bundle.sources[0].id.clone();
    let declaration = source_validate_bindings(&bundle.sources[0], ParseLimits::default())
        .map_err(err)?
        .first()
        .map(|b| b.declaration)
        .ok_or("validate binding")?;
    let error = compile_validate_with_source_limits(
        &bundle,
        &entry,
        declaration,
        &Limits::default(),
        ParseLimits::default(),
    )
    .err()
    .ok_or_else(|| format!("must not compile: {body}"))?;
    assert!(
        error.iter().any(|d| d.message.contains(expected)),
        "{expected}: {error:?}"
    );
    Ok(())
}

/// The contract: one receiver parameter, `Sequence<Issue>`, read-only.
#[test]
fn validations_with_another_contract_are_refused() -> Result<(), String> {
    refused(
        "bind validate m.Node = f;\nfn f(n:m.Node)->Sequence<String> = [];",
        "must return Sequence<Issue>",
    )?;
    refused(
        "bind validate m.Node = f;\n\
         fn f(n:m.Node)->Sequence<{severity: String, rule: String}> = [];",
        "must return Sequence<Issue>",
    )?;
    refused(
        "bind validate m.Node = f;\nfn f(n:m.Node)->Issue = issue(\"error\", \"c\", \"m\");",
        "must return Sequence<Issue>",
    )?;
    refused(
        "bind validate m.Node = f;\nfn f(n:m.Node, s:String)->Sequence<Issue> = [];",
        "exactly the receiver model parameter",
    )?;
    refused(
        "bind validate m.Node = f;\n\
         fn f(n:m.Node)->Sequence<Issue> = match Some(new m.Node { name: \"x\" }) {\n\
           Some(_) => [], None => [] };",
        "`new` is allowed only",
    )?;
    Ok(())
}

const INT32_SOURCE: &str = r##"rcore 1;
package example.frozenInt32 version "1";
metamodel "urn:frozen-int32" prefix m {
  class Node { attr size: Int32 [0,1]; attr sizes: Int32 [0,*]; }
}
behavior {
  import model "urn:frozen-int32" as m;
  bind validate m.Node = sized;
  bind validate m.Node = squared;
  // Int32 stored values, literals, comparisons, negation and arithmetic.
  fn sized(n:m.Node)->Sequence<Issue> = match n.size {
    Some(s) => {
      let limit:Int32 = 10;
      let found = Sequence(n.sizes).exists(|x| x == s + 1);
      if s > limit || -s > 0 || s - 1 >= limit || found {
        [issue("warning", "test.size", "size out of range")]
      } else { [] }
    },
    None => []
  };
  // Overflows Int32 for sizes above 46340: the VM reports the error.
  fn squared(n:m.Node)->Sequence<Issue> = match n.size {
    Some(s) => if s * s > 2000000000 { [issue("info", "test.square", "large")] } else { [] },
    None => []
  };
}
"##;

/// Int32 values run on the direct executor with the VM's results; an Int32
/// overflow defers to the VM, which reports it.
#[test]
fn int32_validations_run_on_the_direct_executor() -> Result<(), String> {
    let bundle = bundle("memory:frozen-int32.rcore", INT32_SOURCE);
    let entry = bundle.sources[0].id.clone();
    let schema = compile_structure_bundle(&bundle, &entry, "urn:frozen-int32").map_err(err)?;
    let declarations: Vec<_> = source_validate_bindings(&bundle.sources[0], ParseLimits::default())
        .map_err(err)?
        .iter()
        .map(|b| (b.declaration, BindingKind::Validate))
        .collect();
    let validations = compile_binding_kinds_with_source_limits(
        &bundle,
        &entry,
        &declarations,
        &Limits::default(),
        ParseLimits::default(),
    )
    .map_err(err)?;
    let metamodel = Arc::new(Metamodel::freeze(&schema).map_err(err)?);
    let node = class_key(&schema, "Node")?;
    let build = |values: &[(&str, Option<i64>, &[i64])]| -> Result<Model, String> {
        let mut store = FrozenStore::new(metamodel.clone());
        storage::atomic(&mut store, |s| {
            storage::bind_schema(s, &schema)?;
            for (index, (id, size, sizes)) in values.iter().enumerate() {
                s.create_element(&schema, id, &node, "memory:r", index * 2, index * 2 + 1)?;
                if let Some(size) = size {
                    s.set_value(id, "size", Some(serde_json::json!(size)))?;
                }
                s.set_value(id, "sizes", Some(serde_json::json!(sizes)))?;
            }
            Ok(())
        })?;
        store
            .into_builder()
            .map_err(err)?
            .link(&ById)
            .map_err(err)?
            .validate()
            .map_err(err)
    };
    let in_range = build(&[
        ("none", None, &[]),
        ("small", Some(3), &[1, 2]),
        ("large", Some(11), &[]),
        ("negative", Some(-2), &[]),
        ("next", Some(5), &[6]),
        ("square", Some(46000), &[]),
        ("lowest", Some(i64::from(i32::MIN) + 1), &[]),
    ])?;
    let expected = [
        ("large", "test.size"),
        ("negative", "test.size"),
        ("next", "test.size"),
        ("square", "test.size"),
        ("square", "test.square"),
    ];
    let codes = |model: &Model, issues: &[ObjectIssue]| -> Vec<(String, String)> {
        summary(model, issues)
            .into_iter()
            .map(|(id, _, code, _)| (id, code))
            .collect()
    };
    let mut results = Vec::new();
    for execution in [Execution::Fast, Execution::Shadow, Execution::Vm] {
        let scopes = RcoreScopes::new(&metamodel, &bundle, &validations)
            .map_err(err)?
            .with_execution(execution);
        let issues = in_range.check(&scopes);
        let found = codes(&in_range, &issues);
        let wanted: Vec<_> = expected
            .iter()
            .map(|(id, code)| ((*id).to_owned(), (*code).to_owned()))
            .collect();
        // `lowest` squared overflows: an internal issue from the VM.
        let lowest: Vec<_> = issues
            .iter()
            .filter(|f| in_range.obj(f.object).map(|o| o.identity()) == Some("lowest"))
            .collect();
        assert!(
            lowest.len() == 1 && lowest[0].issue.code == INTERNAL_VALIDATION,
            "{execution:?}: {lowest:?}"
        );
        assert_eq!(
            found
                .into_iter()
                .filter(|(id, _)| id != "lowest")
                .collect::<Vec<_>>(),
            wanted,
            "{execution:?}"
        );
        let stats = scopes.stats();
        if execution == Execution::Vm {
            assert_eq!(stats.fast, 0);
        } else {
            // Only the overflow defers.
            assert_eq!(
                stats.deferred_by_reason,
                vec![("integer overflow or division", 1)],
                "{execution:?}: {stats:?}"
            );
        }
        results.push(issues);
    }
    assert_eq!(results[0], results[2], "direct and VM issues agree");
    Ok(())
}

#[test]
fn validation_can_discriminate_the_declared_class_of_missing_targets() -> Result<(), String> {
    use intersect_model::core::frozen::{FrozenError, LinkError, ModelBuilder, Validators};
    let source = r#"rcore 1;
package example.validationProxies version "1";
metamodel "urn:validation-proxies" prefix m {
  abstract class Base { attr marked: Bool [1,1] default true; }
  class Specific extends Base {}
  class Owner { ref targets: Base [0,*]; ref target: Base [0,1]; }
  class PayloadReader extends Owner { ref payload: Base [1,1]; }
}
behavior {
  import model "urn:validation-proxies" as m;
  bind validate m.PayloadReader = read_payload;
  bind validate m.Owner = check_targets;
  fn check_targets(o:m.Owner)->Sequence<Issue> =
    o.targets.flatMap(|t| specific(t, resource(o))).concat(optional_target(o));
  fn optional_target(o:m.Owner)->Sequence<Issue> = match o.target {
    Some(t) => specific(t, resource(o)),
    None => []
  };
  fn specific(t:m.Base, uri:String)->Sequence<Issue> =
    if isUnresolved(t) {
      if oclIsKindOf::<m.Specific>(t) {
        [issue("error", "test.unexpectedProxyClass", uri)]
      } else { [issue("error", "test.nonSpecific", uri)] }
    } else { [] };
  fn read_payload(o:m.PayloadReader)->Sequence<Issue> =
    if o.payload.marked { [issue("info", "test.marked", "Marked by default")] } else { [] };
}
"#;
    let bundle = bundle("memory:validation-proxies.rcore", source);
    let entry = &bundle.sources[0].id;
    let schema = compile_structure_bundle(&bundle, entry, "urn:validation-proxies").map_err(err)?;
    let declarations: Vec<_> = source_validate_bindings(&bundle.sources[0], ParseLimits::default())
        .map_err(err)?
        .iter()
        .map(|b| (b.declaration, BindingKind::Validate))
        .collect();
    let validations = compile_binding_kinds_with_source_limits(
        &bundle,
        entry,
        &declarations,
        &Limits::default(),
        ParseLimits::default(),
    )
    .map_err(err)?;
    let mm = Arc::new(Metamodel::freeze(&schema).map_err(err)?);
    let class = |name| {
        mm.class(&class_key(&schema, name)?)
            .ok_or_else(|| format!("Missing {name}"))
    };
    let owner = class("Owner")?;
    let marked = mm
        .feature(class("Base")?, "marked")
        .ok_or("missing marked")?;
    let specific = class("Specific")?;
    let payload = class("PayloadReader")?;
    let targets = mm.feature(owner, "targets").ok_or("missing targets")?;
    let target = mm.feature(owner, "target").ok_or("missing target")?;
    let payload_target = mm
        .feature(payload, "payload")
        .ok_or("missing payload target")?;
    let mut b = ModelBuilder::new(mm.clone());
    let checked = b.create("checked", owner, "memory:/é-🚀").map_err(err)?;
    let missing = b.create("missing", payload, "memory:r").map_err(err)?;
    let errored = b.create("errored", owner, "memory:r").map_err(err)?;
    let empty = b.create("empty", owner, "memory:r").map_err(err)?;
    b.create("#unresolved/5", specific, "memory:r")
        .map_err(err)?;
    b.add_proxy(checked, targets, "unresolved").map_err(err)?;
    b.add_proxy(checked, targets, "#unresolved/5")
        .map_err(err)?;
    b.add_proxy(checked, target, "unresolved").map_err(err)?;
    b.add_proxy(missing, payload_target, "unresolved")
        .map_err(err)?;
    b.add_proxy(missing, targets, "unresolved").map_err(err)?;
    b.add_proxy(errored, target, "resolver-failed")
        .map_err(err)?;
    let mut policies = Vec::new();
    for mode in [Execution::Fast, Execution::Vm, Execution::Shadow] {
        policies.push((
            mode,
            RcoreScopes::new(&mm, &bundle, &validations)
                .map_err(err)?
                .with_execution(mode),
        ));
    }
    let linked = b.link_with_failure_view(
        &|view: &intersect_model::core::frozen::LinkView<'_>, _, _, name: &str| {
            if name == "resolver-failed" {
                Err(FrozenError::Scope("resolver failed".into()))
            } else {
                Ok(view.lookup(name))
            }
        },
        |view, diagnostics| {
            assert_eq!(diagnostics.len(), 5);
            assert_eq!(view.item(checked, targets, 0), Err(LinkError::Unresolved));
            for (mode, scopes) in &policies {
                assert!(scopes.issues(view, checked).is_err(), "{mode:?}");
                let issues = scopes
                    .check_with_declared_proxy_types(view, [checked, empty])
                    .unwrap_or_else(|error| panic!("{mode:?}: {error}"));
                assert_eq!(issues.len(), 2, "{mode:?}: {issues:?}");
                assert!(issues.iter().all(|issue| issue.object == checked
                    && issue.issue.code == "test.nonSpecific"
                    && issue.issue.message == "memory:/é-🚀"));
                assert!(
                    scopes
                        .check_with_declared_proxy_types(view, [missing])
                        .is_err(),
                    "{mode:?}"
                );
                assert!(
                    scopes
                        .check_with_declared_proxy_types(view, [errored])
                        .is_err(),
                    "{mode:?}"
                );
                let mut visited = Vec::new();
                scopes
                    .visit_declared_proxy_checks(
                        view,
                        [missing, checked],
                        &[],
                        &[],
                        |object, _, outcome| {
                            visited.push((object, outcome.map(|issues| issues.len()).ok()));
                        },
                    )
                    .unwrap();
                assert_eq!(
                    visited,
                    [(missing, None), (missing, Some(1)), (checked, Some(2))],
                    "{mode:?}"
                );
                let mut selected = Vec::new();
                scopes
                    .visit_declared_proxy_checks(view, [missing], &[], &[marked], |_, _, result| {
                        selected.extend(result.unwrap().into_iter().map(|issue| issue.code));
                    })
                    .unwrap();
                assert_eq!(selected, ["test.marked", "test.nonSpecific"], "{mode:?}");
                assert!(
                    scopes
                        .visit_declared_proxy_checks(view, [missing], &[], &[target], |_, _, _| {
                            panic!(
                                "invalid default selection must report before visiting bindings"
                            );
                        })
                        .is_err()
                );
            }
            assert_eq!(view.value(checked, target), Err(LinkError::Unresolved));
        },
    );
    assert!(linked.is_err());
    Ok(())
}

#[test]
fn partial_validation_can_read_selected_ownership_defaults_without_writing() -> Result<(), String> {
    use intersect_model::core::frozen::{LinkValue, ModelBuilder};
    let source = r#"rcore 1;
package example.validationDefaults version "1";
metamodel "urn:validation-defaults" prefix m {
  class Group { ref children: Child [0,*] containment opposite Child.home; }
  class Child {
    attr isMarked: Bool [1,1] default false;
    ref home: Group [0,1] opposite Group.children;
    ref group: Group [1,1];
    ref trigger: Group [0,1];
  }
}
behavior {
  import model "urn:validation-defaults" as m;
  bind default m.Child.group = owning;
  bind default m.Child.isMarked = marked;
  bind validate m.Child = checked;
  fn owning(c:m.Child)->Sequence<m.Group> = match c.home {
    Some(group) => Sequence([group]),
    None => []
  };
  fn marked(c:m.Child)->Sequence<Bool> = match c.home { Some(_) => [true], None => [false] };
  fn checked(c:m.Child)->Sequence<Issue> =
    [issue("info", "test.owner", identity(c.group) + (if c.isMarked { ":yes" } else { ":no" }))];
}
"#;
    let bundle = bundle("memory:validation-defaults.rcore", source);
    let entry = &bundle.sources[0].id;
    let schema =
        compile_structure_bundle(&bundle, entry, "urn:validation-defaults").map_err(err)?;
    let limits = ParseLimits::default();
    let declarations: Vec<_> = intersect_model::definitions::rcore_scope::source_default_bindings(
        &bundle.sources[0],
        limits,
    )
    .map_err(err)?
    .into_iter()
    .map(|binding| (binding.declaration, BindingKind::Default))
    .chain(
        source_validate_bindings(&bundle.sources[0], limits)
            .map_err(err)?
            .into_iter()
            .map(|binding| (binding.declaration, BindingKind::Validate)),
    )
    .collect();
    let bindings = compile_binding_kinds_with_source_limits(
        &bundle,
        entry,
        &declarations,
        &Limits::default(),
        ParseLimits::default(),
    )
    .map_err(err)?;
    let mm = Arc::new(Metamodel::freeze(&schema).map_err(err)?);
    let group_class = mm
        .class(&class_key(&schema, "Group")?)
        .ok_or("missing Group")?;
    let child_class = mm
        .class(&class_key(&schema, "Child")?)
        .ok_or("missing Child")?;
    let children = mm
        .feature(group_class, "children")
        .ok_or("missing children")?;
    let home = mm.feature(child_class, "home").ok_or("missing home")?;
    let default = mm.feature(child_class, "group").ok_or("missing group")?;
    let trigger = mm
        .feature(child_class, "trigger")
        .ok_or("missing trigger")?;
    let marker = mm
        .feature(child_class, "isMarked")
        .ok_or("missing isMarked")?;
    let mut b = ModelBuilder::new(mm.clone());
    let parent = b.create("parent", group_class, "memory:r").map_err(err)?;
    let other = b.create("manual", group_class, "memory:r").map_err(err)?;
    let child = b.create("child", child_class, "memory:r").map_err(err)?;
    let manual = b.create("override", child_class, "memory:r").map_err(err)?;
    b.add_ref(parent, children, child).map_err(err)?;
    b.add_ref(parent, children, manual).map_err(err)?;
    b.add_ref(manual, default, other).map_err(err)?;
    b.set_attribute(manual, marker, serde_json::json!(false))
        .map_err(err)?;
    b.add_proxy(child, trigger, "missing").map_err(err)?;
    let mut policies = Vec::new();
    for execution in [Execution::Fast, Execution::Vm, Execution::Shadow] {
        policies.push(
            RcoreScopes::new(&mm, &bundle, &bindings)
                .map_err(err)?
                .with_execution(execution),
        );
    }
    let linked = b.link_with_failure_view(&ById, |view, _| {
        let original_home = view.value(child, home);
        let original_group = view.value(child, default);
        let original_marker = view.value(child, marker);
        assert!(!matches!(original_home, Ok(Some(LinkValue::Ref(_)))));
        assert!(!matches!(original_group, Ok(Some(LinkValue::Ref(_)))));
        for scopes in &policies {
            let mut visited = Vec::new();
            scopes
                .visit_declared_proxy_checks(
                    view,
                    [child, manual],
                    &[default, marker],
                    &[],
                    |_, _, result| {
                        visited.extend(result.unwrap().into_iter().map(|issue| issue.message));
                    },
                )
                .unwrap();
            assert_eq!(visited, ["parent:yes", "manual:no"]);
        }
        assert_eq!(view.value(child, home), original_home);
        assert_eq!(view.value(child, default), original_group);
        assert_eq!(view.value(child, marker), original_marker);
    });
    assert!(linked.is_err());
    Ok(())
}
