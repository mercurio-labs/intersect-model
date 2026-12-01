use intersect_model::definitions::{
    bundle::{DefinitionBundle, DefinitionSource, SourceKind},
    generic_resolution::Resolver,
    generic_types::Type,
    rcore::compile_structure,
    resources::ResourceSet,
};

fn source(body: &str) -> DefinitionSource {
    DefinitionSource::new(
        "memory:extensions.rcore",
        SourceKind::Rcore,
        format!(
            "rcore 1; package extensions version \"1\"; metamodel \"urn:extensions\" prefix e {{ {body} }}"
        ),
    )
}
fn bundle(source: &DefinitionSource) -> DefinitionBundle {
    DefinitionBundle {
        version: 1,
        sources: vec![source.clone()],
        namespaces: vec![],
    }
}

#[test]
fn source_getter_preserves_conversions_across_metadata_and_execution() {
    use intersect_model::{
        api::BasicModel,
        core::query::QueryBudget,
        definitions::{
            compiler::{standard_datatype, standard_datatype_source},
            conversion::{ConversionContract, ConversionRegistry, ProviderId},
            declarations::DeclarationCollection,
            ecore::ParseLimits,
            generic_types::RuntimeType,
            model_definition::{
                CompiledStructure, ModelDefinitionView, ModelPreparationMode, PhysicalInputCapture,
                StructureSelection,
            },
            rcore_behavior::checking,
            scalars::{Builtin, estring_from_utf16},
        },
        rcore_getters::RcoreGetters,
    };

    let standard = standard_datatype_source();
    let mut structure = DefinitionSource::new(
        "memory:/extensions.ecore",
        SourceKind::Ecore,
        r##"<ecore:EPackage xmlns:ecore="http://www.eclipse.org/emf/2002/Ecore"
          xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" name="extensions" nsURI="urn:extensions">
          <eClassifiers xsi:type="ecore:EDataType" name="Opaque" instanceClassName="example.Opaque">
            <eTypeParameters name="T"/>
          </eClassifiers>
          <eClassifiers xsi:type="ecore:EClass" name="Entry">
            <eStructuralFeatures xsi:type="ecore:EAttribute" name="payload"
              eType="ecore:EDataType http://www.eclipse.org/emf/2002/Ecore#//EJavaObject"/>
            <eStructuralFeatures xsi:type="ecore:EAttribute" name="payloadCopy" derived="true"
              changeable="false" eType="ecore:EDataType http://www.eclipse.org/emf/2002/Ecore#//EJavaObject"/>
            <eStructuralFeatures xsi:type="ecore:EAttribute" name="name"
              eType="ecore:EDataType http://www.eclipse.org/emf/2002/Ecore#//EString"/>
            <eStructuralFeatures xsi:type="ecore:EAttribute" name="label" derived="true" changeable="false"
              eType="ecore:EDataType http://www.eclipse.org/emf/2002/Ecore#//EString"/>
            <eOperations name="unused">
              <eGenericType eClassifier="#//Opaque">
                <eTypeArguments eClassifier="#//Entry"/>
              </eGenericType>
            </eOperations>
          </eClassifiers>
        </ecore:EPackage>"##,
    );
    structure.dependencies.push(standard.id.clone());
    let mut behavior = DefinitionSource::new(
        "memory:/extensions-behavior.rcore",
        SourceKind::RcoreBehavior,
        r#"rcore 1; package extensions.behavior version "1";
        import model "urn:extensions" as m;
        import model "http://www.eclipse.org/emf/2002/Ecore" as emf;
        derive m.Entry.label(self) -> Option<String> = label(self);
        fn label(entry:m.Entry) -> Option<String> = entry.name;
        derive m.Entry.payloadCopy(self) -> Option<emf.EJavaObject> = payloadCopy(self);
        fn payloadCopy(entry:m.Entry) -> Option<emf.EJavaObject> = entry.payload;"#,
    );
    behavior
        .dependencies
        .extend([structure.id.clone(), standard.id.clone()]);
    let bundle = intersect_model::migration::migrate_ecore_bundle_with_limits(
        DefinitionBundle {
            version: 1,
            sources: vec![structure.clone(), behavior, standard],
            namespaces: vec![],
        },
        &[(structure.id, "memory:/extensions.rcore".into())].into(),
        ParseLimits::default(),
    )
    .unwrap()
    .converted
    .unwrap();
    let source = |uri| {
        &bundle
            .sources
            .iter()
            .find(|src| src.id.uri == uri)
            .unwrap()
            .id
    };
    let structure = source("memory:/extensions.rcore");
    let behavior = source("memory:/extensions-behavior.rcore");
    let registry = intersect_model::conversion::build_catalog_policies(
        &bundle,
        &[ConversionContract {
            declarations: vec![],
            members: vec![],
            datatype: standard_datatype("EJavaObject")
                .unwrap()
                .declaration()
                .clone(),
            provider: ProviderId {
                name: "ecore.java-object-scalar".into(),
                version: "1".into(),
            },
            serializable: true,
        }],
        &[],
        &[],
    )
    .unwrap();
    assert!(checking::check(&bundle, behavior).is_err());
    checking::check_with_conversions(&bundle, behavior, &registry).unwrap();

    let resources = ResourceSet::new(&bundle).unwrap();
    let types = [RuntimeType::new(Type::Classifier {
        declaration: resources.resolve(structure, "#//Entry").unwrap(),
        arguments: vec![],
        raw: false,
    })
    .unwrap()];
    let compile_structure = || {
        CompiledStructure::prepare(
            StructureSelection {
                bundle: &bundle,
                entry: structure,
                namespace: "urn:extensions",
                materialized_types: &types,
            },
            DeclarationCollection::None,
            PhysicalInputCapture::None,
            Some(&registry),
            ParseLimits::default(),
        )
        .unwrap()
    };
    let definition = compile_structure()
        .check_behavior(behavior, Some(&registry), ParseLimits::default())
        .unwrap()
        .finish(
            ParseLimits::default(),
            true,
            ModelPreparationMode::Strict,
            &[],
        )
        .unwrap();
    let getters = RcoreGetters::from_checked_structure_with_conversions(
        ModelDefinitionView::new(definition.schema(), definition.semantics()),
        compile_structure().into_checked(),
        behavior,
        Some(&registry),
        &Default::default(),
        Default::default(),
        ParseLimits::default(),
    )
    .unwrap();
    let mut model =
        BasicModel::new_with_conversions(definition.schema().clone(), &registry).unwrap();
    let class = definition.schema().language_class_key("Entry").unwrap();
    model
        .create_with_conversions("entry", class, "memory:/values", &registry)
        .unwrap();
    model
        .set_with_conversions("entry", "name", serde_json::json!("catalog"), &registry)
        .unwrap();
    assert_eq!(
        getters
            .read_model(&model, "entry", "label", &mut QueryBudget::new(100_000))
            .unwrap(),
        serde_json::json!("catalog")
    );
    let read_copy = |model: &BasicModel| {
        getters.read_model(
            model,
            "entry",
            "payloadCopy",
            &mut QueryBudget::new(100_000),
        )
    };
    assert_eq!(read_copy(&model).unwrap(), serde_json::Value::Null);
    let datatype = standard_datatype("EJavaObject").unwrap();
    for source in [
        Builtin::EString,
        Builtin::EInt,
        Builtin::ELong,
        Builtin::EBoolean,
    ] {
        assert!(
            registry
                .supports_scalar_conversion(&datatype, source)
                .unwrap()
        );
    }
    assert!(
        !registry
            .supports_scalar_conversion(&datatype, Builtin::EDate)
            .unwrap()
    );
    assert!(
        ConversionRegistry::default()
            .supports_scalar_conversion(&datatype, Builtin::EString)
            .is_err()
    );
    let isolated = estring_from_utf16(&[u16::from(b'a'), 0xd800, u16::from(b'b')]);
    let boxed = registry
        .convert_scalar(&datatype, Builtin::EString, &isolated)
        .unwrap();
    assert_eq!(
        serde_json::to_value(boxed).unwrap()["value"],
        "ACED000574000561EDA08062"
    );
    let payload = registry
        .parse_datatype(&datatype, "ACED0005740005636F72652E")
        .unwrap();
    model
        .set_with_conversions("entry", "payload", payload.clone(), &registry)
        .unwrap();
    assert_eq!(read_copy(&model).unwrap(), payload);
}

#[test]
fn positional_links_export_readable_targets_and_relative_self_ids_resolve() {
    use intersect_model::definitions::{ecore_document, rcore::lower_structure};
    let source = DefinitionSource::new(
        "model.rcore",
        SourceKind::Rcore,
        "rcore 1; package test version \"1\"; metamodel \"urn:test\" prefix t { class Base {} class Child extends generic external \"#//@eClassifiers.0\" { ref base: external \"#//@eClassifiers.0\" [0,1]; } }",
    );
    let compiled = compile_structure(&bundle(&source), &source.id).unwrap();
    assert_eq!(
        compiled.schema.classes["Child"]
            .parents
            .first()
            .map(String::as_str),
        Some("Base")
    );
    let exported = lower_structure(source, "memory:diagram.ecore").unwrap();
    assert!(exported.generated.text.contains("eType=\"#//Base\""));
    let diagram = ecore_document::inspect(&exported.generated.text).unwrap();
    assert!(diagram.warnings.is_empty(), "{:?}", diagram.warnings);
    let child = diagram.classes.iter().find(|c| c.name == "Child").unwrap();
    assert_eq!(child.super_types, ["Base"]);
    assert_eq!(child.features[0].type_name, "Base");
}

#[test]
fn generic_classes_operations_f_bounds_and_wildcards_retain_authored_identity() {
    let source = source(
        r#"
        class Comparable<T> {}
        class Box<T extends Comparable<T>> {
            ref value: T [0,1];
            op convert<U>(input: T [0,1]) -> U [0,1];
        }
        class Holder { ref raw: Box [0,1]; ref boxed: Box<?> [0,1]; }
    "#,
    );
    let bundle = bundle(&source);
    let resources = ResourceSet::new(&bundle).unwrap();
    let resolver = Resolver::new(&bundle).unwrap();
    let t = resources.resolve(&source.id, "#//Box/T").unwrap();
    let value = resources
        .resolve(&source.id, "#//Box/value/@eGenericType.0")
        .unwrap();
    assert_eq!(
        resolver.type_expression(&value).unwrap().expression,
        Type::Parameter {
            declaration: t.clone()
        }
    );
    let bound = resources
        .resolve(&source.id, "#//Box/T/@eBounds.0")
        .unwrap();
    let Type::Classifier { arguments, .. } = resolver.type_expression(&bound).unwrap().expression
    else {
        panic!("classifier bound")
    };
    assert_eq!(arguments, vec![Type::Parameter { declaration: t }]);
    let output = resources
        .resolve(&source.id, "#//Box/convert/@eGenericType.0")
        .unwrap();
    assert_eq!(
        resolver.type_expression(&output).unwrap().expression,
        Type::Parameter {
            declaration: resources.resolve(&source.id, "#//Box/convert/U").unwrap()
        }
    );
    let wildcard = resources
        .resolve(
            &source.id,
            "#//Holder/boxed/@eGenericType.0/@eTypeArguments.0",
        )
        .unwrap();
    assert_eq!(
        resolver.type_expression(&wildcard).unwrap().expression,
        Type::Wildcard {
            upper: None,
            lower: None
        }
    );
    let inventory = resolver.resolve_all().unwrap();
    assert_eq!(inventory.parameters.len(), 3);
    // A generic declaration is resolved here; an executable schema requires an
    // explicit closed application, tested separately below.
    assert!(compile_structure(&bundle, &source.id).is_err());
}

#[test]
fn cross_resource_types_require_exact_retained_dependencies() {
    let dependency = DefinitionSource::new(
        "memory:types.rcore",
        SourceKind::Rcore,
        "rcore 1; package types version \"1\"; metamodel \"urn:types\" prefix t { class Target {} }",
    );
    let mut source =
        source("class Holder { ref target: external \"memory:types.rcore#//Target\" [0,1]; }");
    source.dependencies.push(dependency.id.clone());
    let bundle = DefinitionBundle {
        version: 1,
        sources: vec![source.clone(), dependency.clone()],
        namespaces: vec![],
    };
    let compiled = compile_structure(&bundle, &source.id).unwrap();
    assert!(
        compiled
            .schema
            .declarations
            .values()
            .any(|id| id.source == dependency.id)
    );
    let mut missing = bundle.clone();
    missing.sources.pop();
    assert!(compile_structure(&missing, &source.id).is_err());
    let mut changed = bundle;
    changed.sources[1].text.push(' ');
    assert!(compile_structure(&changed, &source.id).is_err());
}

#[test]
fn nested_packages_datatypes_annotations_and_void_signatures_are_native_declarations() {
    let source = source(
        r##"
        annotation "documentation" { detail "text" = "café 😀"; reference "#//Holder"; }
        datatype Token instanceClass "java.lang.String" {}
        class Holder {
            annotation "class-doc" { detail "body" = "preserved, not executed"; }
            attr token: Token [0,1];
            attr byte: EByte [0,1] default "42";
            ref item: nested::Item [0,1];
            op clear() -> void;
        }
        package nested namespace "urn:nested" prefix n { class Item {} }
    "##,
    );
    let bundle = bundle(&source);
    let resources = ResourceSet::new(&bundle).unwrap();
    assert!(resources.resolve(&source.id, "#//nested/Item").is_ok());
    let datatype = resources.resolve(&source.id, "#//Token").unwrap();
    let node = resources.node(&datatype).unwrap();
    assert!(
        node.attributes
            .iter()
            .any(|a| a.name.local == "instanceClassName" && a.value == "java.lang.String")
    );
    let compiled = compile_structure(&bundle, &source.id).unwrap();
    assert_eq!(compiled.operations.len(), 1);
    assert!(compiled.classifiers.iter().any(|c| c.name == "Item"));
    assert!(
        compiled
            .schema
            .generic_signatures
            .as_ref()
            .unwrap()
            .retained_payloads
            .len()
            >= 2
    );
}

#[test]
fn generic_schema_retains_operation_datatypes_before_installing_codecs() {
    use intersect_model::definitions::{
        compiler::materialize_runtime_bundle, conversion::ConversionRegistry,
        generic_types::RuntimeType,
    };
    let structure = r#"
        datatype Handle instanceClass "host.Handle" nonserializable {}
        datatype Cursor<T> instanceClass "host.Cursor" nonserializable {}
        class Item {}
        class Root { op cursor(handle: Handle [0,1]) -> Cursor<Item> [0,1]; }
    "#;
    let compile = |text, conversions: Option<&ConversionRegistry<'_>>| {
        let source = source(text);
        let bundle = bundle(&source);
        let resources = ResourceSet::new(&bundle).unwrap();
        let root = RuntimeType::new(Type::Classifier {
            declaration: resources.resolve(&source.id, "#//Root").unwrap(),
            arguments: vec![],
            raw: false,
        })
        .unwrap();
        materialize_runtime_bundle(&bundle, &source.id, "urn:extensions", &[root], conversions)
    };
    let schema = compile(structure, None).unwrap();
    assert_eq!(
        compile(structure, Some(&ConversionRegistry::default())).unwrap(),
        schema
    );
    let class = schema.language_class_key("Root").unwrap();
    let [operation] = schema.classes[class].operations.as_slice() else {
        panic!("Expected the retained operation");
    };
    assert_eq!(
        schema.operation_signature(operation).unwrap().name,
        "cursor"
    );
    assert!(schema.resolved_operations(class).is_ok());
    for target in [
        operation.parameters[0].value.target.as_ref(),
        operation.result.target.as_ref(),
    ] {
        assert!(schema.operation_parameter_type(target.unwrap()).is_err());
    }
    assert!(schema.conversion_contracts.is_empty());
    assert!(schema.applied_conversion_contracts.is_empty());

    let stored = structure.replace("class Root {", "class Root { attr value: Handle [0,1];");
    assert!(
        compile(&stored, None)
            .unwrap_err()
            .message
            .contains("conversion registry required")
    );
}

#[test]
fn imported_transient_host_attribute_preserves_unset_values() {
    use intersect_model::{
        definitions::{compiler::materialize_runtime_bundle, generic_types::RuntimeType},
        model::Model,
    };
    use serde_json::{Value, json};

    let compile = |field: &str, datatype_flags: &str| {
        let source = source(&format!(
            r#"datatype Handle instanceClass "java.lang.Runnable" {datatype_flags} {{}}
               class Root {{ {field} }}"#
        ));
        let bundle = bundle(&source);
        let resources = ResourceSet::new(&bundle).unwrap();
        let root = RuntimeType::new(Type::Classifier {
            declaration: resources.resolve(&source.id, "#//Root").unwrap(),
            arguments: vec![],
            raw: false,
        })
        .unwrap();
        materialize_runtime_bundle(&bundle, &source.id, "urn:extensions", &[root], None)
    };
    let schema = compile("attr handle: Handle [0,1] transient;", "nonserializable").unwrap();
    let class = schema.language_class_key("Root").unwrap();
    let field = &schema.classes[class].features["handle"];
    assert!(field.transient);
    assert_eq!(field.default, Value::Null);
    assert!(schema.conversion_contracts.is_empty());
    assert!(
        schema
            .require_runtime_attribute_conversion(class, field, None)
            .is_err()
    );
    let mut model = Model::default();
    let index = model
        .create(&schema, "one", class, "memory:/one", 0, 1)
        .unwrap();
    model.validate(&schema).unwrap();
    model.elements[index]
        .values
        .insert("handle".into(), json!("opaque"));
    assert!(model.validate(&schema).is_err());
    assert!(compile("attr handle: Handle [0,1];", "nonserializable").is_err());
    assert!(compile("attr handle: Handle [1,1] transient;", "nonserializable").is_err());
    assert!(compile("attr handle: Handle [0,1] transient;", "").is_err());
}

#[test]
fn explicitly_prepared_optional_opaque_attribute_requires_conversion_only_for_values() {
    use intersect_model::definitions::{
        declarations::DeclarationCollection,
        ecore::ParseLimits,
        generic_types::RuntimeType,
        model_definition::{CompiledStructure, PhysicalInputCapture, StructureSelection},
    };
    use intersect_model::model::Model;
    use serde_json::{Value, json};

    let source = source(
        r#"datatype Handle instanceClass "host.Handle" nonserializable {}
           class Root { attr handle: Handle [0,1]; attr handles: Handle [0,2] unsettable; }"#,
    );
    let bundle = bundle(&source);
    let resources = ResourceSet::new(&bundle).unwrap();
    let root = RuntimeType::new(Type::Classifier {
        declaration: resources.resolve(&source.id, "#//Root").unwrap(),
        arguments: vec![],
        raw: false,
    })
    .unwrap();
    let selection = |materialized_types| StructureSelection {
        bundle: &bundle,
        entry: &source.id,
        namespace: "urn:extensions",
        materialized_types,
    };
    for materialized_types in [&[][..], std::slice::from_ref(&root)] {
        assert!(
            CompiledStructure::prepare(
                selection(materialized_types),
                DeclarationCollection::None,
                PhysicalInputCapture::None,
                None,
                ParseLimits::default(),
            )
            .is_err()
        );
        let prepared = CompiledStructure::prepare_with_deferred_opaque_attributes(
            selection(materialized_types),
            DeclarationCollection::None,
            PhysicalInputCapture::None,
            None,
            ParseLimits::default(),
        )
        .unwrap();
        let schema = prepared.schema();
        let class = schema.language_class_key("Root").unwrap();
        let field = schema.effective_feature(class, "handle").unwrap().feature;
        assert!(!field.transient);
        assert_eq!(field.default, Value::Null);
        let list = schema.effective_feature(class, "handles").unwrap().feature;
        assert_eq!(list.default, json!([]));
        assert_eq!(list.upper, 2);
        let mut model = Model::default();
        let row = model
            .create(schema, "one", class, "memory:/one", 0, 1)
            .unwrap();
        model.validate(schema).unwrap();
        let mut with_member = model.clone();
        let object = &mut with_member.elements[row];
        object.values.insert("handles".into(), json!(["value"]));
        object.assignment_state = Some(
            object
                .assignment_state
                .as_ref()
                .unwrap()
                .with_assignment("handles", true)
                .unwrap(),
        );
        assert!(with_member.validate(schema).is_err());
        model.elements[row]
            .values
            .insert("handle".into(), json!("value"));
        assert!(model.validate(schema).is_err());
    }
}

#[test]
fn explicitly_prepared_required_opaque_attributes_keep_lower_bounds() {
    use intersect_model::definitions::{
        declarations::DeclarationCollection,
        ecore::ParseLimits,
        generic_types::RuntimeType,
        model_definition::{CompiledStructure, PhysicalInputCapture, StructureSelection},
    };
    use intersect_model::{core::storage, model::Model};
    use serde_json::{Value, json};

    for (class, multiplicity, default, present) in [
        ("Scalar", "[1,1]", Value::Null, json!("value")),
        ("Collection", "[1,2]", json!([]), json!(["value"])),
    ] {
        let source = source(&format!(
            "datatype Handle instanceClass \"host.Handle\" nonserializable {{}}
             class {class} {{ attr payload: Handle {multiplicity}; }}"
        ));
        let bundle = bundle(&source);
        let resources = ResourceSet::new(&bundle).unwrap();
        let runtime = RuntimeType::new(Type::Classifier {
            declaration: resources
                .resolve(&source.id, &format!("#//{class}"))
                .unwrap(),
            arguments: vec![],
            raw: false,
        })
        .unwrap();
        for materialized_types in [&[][..], std::slice::from_ref(&runtime)] {
            let selection = StructureSelection {
                bundle: &bundle,
                entry: &source.id,
                namespace: "urn:extensions",
                materialized_types,
            };
            assert!(
                CompiledStructure::prepare(
                    selection,
                    DeclarationCollection::None,
                    PhysicalInputCapture::None,
                    None,
                    ParseLimits::default(),
                )
                .is_err()
            );
            let prepared = CompiledStructure::prepare_with_deferred_opaque_attributes(
                selection,
                DeclarationCollection::None,
                PhysicalInputCapture::None,
                None,
                ParseLimits::default(),
            )
            .unwrap();
            let schema = prepared.schema();
            let key = schema.language_class_key(class).unwrap();
            let field = schema.effective_feature(key, "payload").unwrap().feature;
            assert_eq!(field.lower, 1);
            assert_eq!(field.default, default);

            let mut model = Model::default();
            let row = model
                .create(schema, "one", key, "memory:/one", 0, 1)
                .unwrap();
            storage::validate_draft(&storage::ModelView::new(&model).unwrap(), schema).unwrap();
            assert_eq!(
                model.validate(schema).unwrap_err(),
                format!("Multiplicity violation: {key}.payload")
            );
            model.elements[row]
                .values
                .insert("payload".into(), present.clone());
            let error = storage::validate_draft(&storage::ModelView::new(&model).unwrap(), schema)
                .unwrap_err();
            assert!(error.contains("conversion"), "{error}");
        }
    }
}

#[test]
fn deferred_serializable_opaque_collection_accepts_null_without_a_converter() {
    use intersect_model::definitions::{
        declarations::DeclarationCollection,
        ecore::ParseLimits,
        model_definition::{CompiledStructure, PhysicalInputCapture, StructureSelection},
    };
    use intersect_model::model::Model;
    use serde_json::json;

    let source = source(
        r#"datatype Handle instanceClass "host.Handle" {}
           class Root { attr handles: Handle [0,2] unsettable; }"#,
    );
    let bundle = bundle(&source);
    let selection = StructureSelection {
        bundle: &bundle,
        entry: &source.id,
        namespace: "urn:extensions",
        materialized_types: &[],
    };
    assert!(
        CompiledStructure::prepare(
            selection,
            DeclarationCollection::None,
            PhysicalInputCapture::None,
            None,
            ParseLimits::default(),
        )
        .is_err()
    );
    let prepared = CompiledStructure::prepare_with_deferred_opaque_attributes(
        selection,
        DeclarationCollection::None,
        PhysicalInputCapture::None,
        None,
        ParseLimits::default(),
    )
    .unwrap();
    let schema = prepared.schema();
    let field = schema.effective_feature("Root", "handles").unwrap().feature;
    assert!(schema.datatypes[&field.target].serializable());
    assert!(schema.conversion_contracts.is_empty());
    let mut model = Model::default();
    let row = model
        .create(schema, "root", "Root", "memory:/root", 0, 1)
        .unwrap();
    model.validate(schema).unwrap();
    let object = &mut model.elements[row];
    object.assignment_state = Some(
        object
            .assignment_state
            .as_ref()
            .unwrap()
            .with_assignment("handles", true)
            .unwrap(),
    );
    object.values.insert("handles".into(), json!([null]));
    model.validate(schema).unwrap();
    assert!(model.is_set(schema, "root", "handles").unwrap());

    model.elements[row]
        .values
        .insert("handles".into(), json!([null, null]));
    assert!(model.validate(schema).is_err());
    model.elements[row]
        .values
        .insert("handles".into(), json!([null, "value"]));
    let error = model.validate(schema).unwrap_err();
    assert!(error.contains("conversion"), "{error}");
}

#[test]
fn runtime_materialization_follows_exact_specialized_targets_and_cycles() {
    use intersect_model::definitions::{
        compiler::{materialize_runtime_bundle, materialize_runtime_bundle_closure_with_limits},
        generic_types::RuntimeType,
    };
    let source = source(
        "class Value { ref owner: Root [0,1]; }
         class Box<T> { ref value: T [0,1]; }
         class Output {}
         class Root { ref boxed: Box<Value> [0,1]; op create() -> Output [0,1]; }",
    );
    let bundle = bundle(&source);
    let resources = ResourceSet::new(&bundle).unwrap();
    let ty = |name: &str, arguments| {
        RuntimeType::new(Type::Classifier {
            declaration: resources
                .resolve(&source.id, &format!("#//{name}"))
                .unwrap(),
            arguments,
            raw: false,
        })
        .unwrap()
    };
    let root = ty("Root", vec![]);
    let value = ty("Value", vec![]);
    let boxed = ty("Box", vec![value.expression().clone()]);
    let output = ty("Output", vec![]);
    assert!(
        materialize_runtime_bundle(
            &bundle,
            &source.id,
            "urn:extensions",
            std::slice::from_ref(&root),
            None
        )
        .unwrap_err()
        .message
        .contains("missing reference/operation target")
    );
    let actual = materialize_runtime_bundle_closure_with_limits(
        &bundle,
        &source.id,
        "urn:extensions",
        std::slice::from_ref(&root),
        None,
        Default::default(),
    )
    .unwrap();
    let expected = materialize_runtime_bundle(
        &bundle,
        &source.id,
        "urn:extensions",
        &[root, boxed, value, output],
        None,
    )
    .unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn native_generic_application_constructs_and_checks_model_references() {
    use intersect_model::core::model::Model;
    use intersect_model::definitions::{
        compiler::materialize_closed_types, generic_types::ClosedType,
    };
    let source = source(
        "class Value {} class Other {} class Box<T> { ref value: T [0,1]; } class ValueBox extends Box<Value> {}",
    );
    let bundle = bundle(&source);
    let resources = ResourceSet::new(&bundle).unwrap();
    let closed = |name: &str| {
        ClosedType::new(Type::Classifier {
            declaration: resources
                .resolve(&source.id, &format!("#//{name}"))
                .unwrap(),
            arguments: vec![],
            raw: false,
        })
        .unwrap()
    };
    let value = closed("Value");
    let other = closed("Other");
    let child = closed("ValueBox");
    let schema =
        materialize_closed_types(&bundle, &[value.clone(), other.clone(), child.clone()]).unwrap();
    let value_key = schema
        .class_key(&source.id, "urn:extensions", "Value")
        .unwrap()
        .to_owned();
    let other_key = schema
        .class_key(&source.id, "urn:extensions", "Other")
        .unwrap()
        .to_owned();
    let box_key = schema
        .class_key(&source.id, "urn:extensions", "ValueBox")
        .unwrap()
        .to_owned();
    let mut model = Model::default();
    model
        .create(&schema, "value", &value_key, "memory:objects", 0, 0)
        .unwrap();
    model
        .create(&schema, "other", &other_key, "memory:objects", 0, 0)
        .unwrap();
    model
        .create(&schema, "box", &box_key, "memory:objects", 0, 0)
        .unwrap();
    model
        .edit(
            &schema,
            &[("box".into(), "value".into(), serde_json::json!("value"))],
        )
        .unwrap();
    let before = model.clone();
    assert!(
        model
            .edit(
                &schema,
                &[("box".into(), "value".into(), serde_json::json!("other"))]
            )
            .is_err()
    );
    assert_eq!(model, before);
}

#[test]
fn malformed_extended_syntax_and_missing_generic_types_report_original_spans() {
    for body in [
        "class A<T,T> {}",
        "class A<T extends Missing> {}",
        "class A { ref x: Missing<String> [0,1]; }",
        "class A { op broken() -> void throws Missing; }",
        "datatype D instanceClass \"a\" instanceClass \"b\" {}",
    ] {
        let source = source(body);
        let errors = compile_structure(&bundle(&source), &source.id).unwrap_err();
        assert!(errors.iter().all(|e| e.span.source == source.id), "{body}");
    }
}

#[test]
fn generic_ecore_migration_retains_definition_graph_and_reports_runtime_selection() {
    use intersect_model::migration::migrate_ecore;
    let original = DefinitionSource::new(
        "memory:generic.ecore",
        SourceKind::Ecore,
        include_str!("../../../fixtures/ecore-generics/signatures.ecore"),
    );
    let report = migrate_ecore(original.clone(), "memory:generic.rcore").unwrap();
    let converted = report
        .converted
        .as_ref()
        .unwrap_or_else(|| panic!("{:?}", report.issues));
    assert!(
        report
            .issues
            .iter()
            .any(|i| i.code == "runtime_requirement" && !i.blocks_conversion)
    );
    let inventory = Resolver::new(&bundle(converted))
        .unwrap()
        .resolve_all()
        .unwrap();
    assert_eq!(inventory.parameters.len(), 3);
    assert_eq!(report.original, original);
    assert!(
        report
            .correspondence
            .iter()
            .all(|m| m.original.source == original.id && m.converted.source == converted.id)
    );
}

#[test]
fn whole_bundle_migration_rewrites_cycles_positional_links_and_exact_dependencies() {
    use intersect_model::migration::migrate_ecore_bundle;
    use std::collections::BTreeMap;
    let mut a = DefinitionSource::new(
        "https://example.test/a.ecore",
        SourceKind::Ecore,
        r##"
      <e:EPackage xmlns:e="http://www.eclipse.org/emf/2002/Ecore" xmlns:x="http://www.w3.org/2001/XMLSchema-instance" name="a" nsURI="urn:a">
        <eClassifiers x:type="e:EEnum" name="Mode"><eLiterals name="One"/></eClassifiers>
        <eClassifiers x:type="e:EClass" name="A"><eStructuralFeatures x:type="e:EReference" name="b" eType="b.ecore#//B" eOpposite="b.ecore#//B/a"/></eClassifiers>
      </e:EPackage>"##,
    );
    let mut b = DefinitionSource::new(
        "https://example.test/b.ecore",
        SourceKind::Ecore,
        r##"
      <e:EPackage xmlns:e="http://www.eclipse.org/emf/2002/Ecore" xmlns:x="http://www.w3.org/2001/XMLSchema-instance" name="b" nsURI="urn:b">
        <eClassifiers x:type="e:EClass" name="B"><eStructuralFeatures x:type="e:EReference" name="a" eType="a.ecore#//@eClassifiers.1" eOpposite="a.ecore#//A/b"/></eClassifiers>
      </e:EPackage>"##,
    );
    a.dependencies.push(b.id.clone());
    b.dependencies.push(a.id.clone());
    let original = DefinitionBundle {
        version: 1,
        sources: vec![a.clone(), b.clone()],
        namespaces: vec![],
    };
    let targets = BTreeMap::from([
        (a.id.clone(), "https://example.test/a.rcore".into()),
        (b.id.clone(), "https://example.test/b.rcore".into()),
    ]);
    let report = migrate_ecore_bundle(original.clone(), &targets).unwrap();
    let converted = report
        .converted
        .as_ref()
        .unwrap_or_else(|| panic!("{:?}", report.reports));
    assert_eq!(report.original, original);
    assert_eq!(
        converted.sources[0].dependencies,
        [converted.sources[1].id.clone()]
    );
    assert_eq!(
        converted.sources[1].dependencies,
        [converted.sources[0].id.clone()]
    );
    assert!(!converted.sources.iter().any(|s| s.text.contains(".ecore")));
    let schema = compile_structure(converted, &converted.sources[0].id)
        .unwrap()
        .schema;
    assert_eq!(schema.classes.len(), 2);
    let resources = ResourceSet::new(converted).unwrap();
    for m in report.reports.iter().flat_map(|r| &r.correspondence) {
        resources.node(&m.converted).unwrap();
    }
}

#[test]
fn multiple_package_roots_require_selection_and_preserve_cross_root_targets() {
    use intersect_model::{
        definitions::rcore::compile_structure_selected, migration::migrate_ecore_bundle,
    };
    use std::collections::BTreeMap;
    let original = DefinitionSource::new(
        "memory:roots.ecore",
        SourceKind::Ecore,
        r##"
      <x:XMI xmlns:x="http://www.omg.org/XMI" xmlns:e="http://www.eclipse.org/emf/2002/Ecore" xmlns:t="http://www.w3.org/2001/XMLSchema-instance">
        <e:EPackage name="a" nsURI="urn:a"><eClassifiers t:type="e:EClass" name="A"/></e:EPackage>
        <e:EPackage name="b" nsURI="urn:b"><eClassifiers t:type="e:EClass" name="B"><eStructuralFeatures t:type="e:EReference" name="a" eType="#/0/A"/></eClassifiers></e:EPackage>
      </x:XMI>"##,
    );
    let migrated = migrate_ecore_bundle(
        bundle(&original),
        &BTreeMap::from([(original.id.clone(), "memory:roots.rcore".into())]),
    )
    .unwrap();
    let converted = migrated
        .converted
        .as_ref()
        .unwrap_or_else(|| panic!("{:?}", migrated.reports));
    let id = &converted.sources[0].id;
    assert!(
        compile_structure(converted, id).unwrap_err()[0]
            .message
            .contains("selection")
    );
    let compiled = compile_structure_selected(converted, id, Some("urn:b")).unwrap();
    assert_eq!(compiled.schema.declarations["B"].path, [1, 0]);
    assert_eq!(compiled.namespace, "urn:b");
    assert_eq!(compiled.schema.classes.len(), 2);
}

#[test]
fn bundle_migration_retains_existing_rcore_and_text_sources_with_exact_edges() {
    use intersect_model::{definitions::bundle::NamespaceBinding, migration::migrate_ecore_bundle};
    use std::collections::BTreeMap;
    let existing = source("class Value {}");
    let mut original = DefinitionSource::new(
        "memory:holder.ecore",
        SourceKind::Ecore,
        r#"<e:EPackage xmlns:e="http://www.eclipse.org/emf/2002/Ecore" xmlns:t="http://www.w3.org/2001/XMLSchema-instance" name="holder" nsURI="urn:holder"><eClassifiers t:type="e:EClass" name="Holder"><eStructuralFeatures t:type="e:EReference" name="value" eType="memory:extensions.rcore#//Value"/></eClassifiers></e:EPackage>"#,
    );
    original.dependencies.push(existing.id.clone());
    let mut text = DefinitionSource::new(
        "memory:holder.xtext",
        SourceKind::Xtext,
        "retained, not compiled here",
    );
    text.dependencies.push(original.id.clone());
    let inputs = DefinitionBundle {
        version: 1,
        sources: vec![original.clone(), existing.clone(), text.clone()],
        namespaces: vec![NamespaceBinding {
            namespace: "urn:holder".into(),
            source: original.id.clone(),
        }],
    };
    let report = migrate_ecore_bundle(
        inputs.clone(),
        &BTreeMap::from([(original.id.clone(), "memory:holder.rcore".into())]),
    )
    .unwrap();
    assert_eq!(report.original, inputs);
    let converted = report
        .converted
        .as_ref()
        .unwrap_or_else(|| panic!("{:?}", report.reports));
    assert_eq!(converted.source(&existing.id).unwrap(), &existing);
    let retained = converted.source(&text.id).unwrap();
    assert_eq!(retained.text, text.text);
    let migrated = &converted.sources[0];
    assert_eq!(retained.dependencies, std::slice::from_ref(&migrated.id));
    assert_eq!(migrated.dependencies, std::slice::from_ref(&existing.id));
    assert_eq!(converted.namespaces[0].source, migrated.id);
    let resources = ResourceSet::new(converted).unwrap();
    let reference = resources.resolve(&migrated.id, "#//Holder/value").unwrap();
    let target = resources
        .node(&reference)
        .unwrap()
        .attributes
        .iter()
        .find(|a| a.name.local == "eType")
        .unwrap();
    assert_eq!(
        resources.resolve(&migrated.id, &target.value).unwrap(),
        resources.resolve(&existing.id, "#//Value").unwrap()
    );
    assert_eq!(
        compile_structure(converted, &migrated.id)
            .unwrap()
            .schema
            .classes
            .len(),
        2
    );
}

#[test]
fn public_generic_model_selection_survives_reload_and_rejects_ambiguous_names() {
    use intersect_model::definitions::generic_types::RuntimeType;
    use intersect_model::{api::ModelEdit, compile_rcore_bundle_selected, rcore::RcorePackage};
    let source = source("class Value {} class Other {} class Box<T> { ref value: T [0,1]; }");
    let bundle = bundle(&source);
    let resources = ResourceSet::new(&bundle).unwrap();
    let ty = |name: &str, arguments| {
        RuntimeType::new(Type::Classifier {
            declaration: resources
                .resolve(&source.id, &format!("#//{name}"))
                .unwrap(),
            arguments,
            raw: false,
        })
        .unwrap()
    };
    let value = ty("Value", vec![]);
    let other = ty("Other", vec![]);
    let boxed_value = ty("Box", vec![value.expression().clone()]);
    let boxed_other = ty("Box", vec![other.expression().clone()]);
    let package = compile_rcore_bundle_selected(
        bundle,
        &source.id,
        "urn:extensions",
        &[
            value.clone(),
            other,
            boxed_value.clone(),
            boxed_other.clone(),
        ],
    )
    .unwrap();
    let mut model = package.new_model().unwrap();
    model.create_typed("v", &value, "memory:objects").unwrap();
    model
        .create_typed("box", &boxed_value, "memory:objects")
        .unwrap();
    assert!(model.create("ambiguous", "Box", "memory:objects").is_err());
    model.set("box", "value", serde_json::json!("v")).unwrap();
    let saved = package.save(&model).unwrap();
    let (restored, mut model) = RcorePackage::reload(&saved).unwrap();
    assert_eq!(restored.save(&model).unwrap(), saved);
    model
        .create_typed("other-box", &boxed_other, "memory:objects")
        .unwrap();
    assert!(
        model
            .set("other-box", "value", serde_json::json!("v"))
            .is_err()
    );
    let mut forged: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    forged.as_object_mut().unwrap().remove("types");
    assert!(RcorePackage::reload(&serde_json::to_vec(&forged).unwrap()).is_err());
}

#[test]
fn source_bound_xml_projection_preserves_provenance_and_exact_structural_grants() {
    use intersect_model::definitions::{bundle::NamespaceBinding, ecore_document, rcore};
    let grammar = DefinitionSource::new(
        "memory:provenance.xtext",
        SourceKind::Xtext,
        "retained provenance",
    );
    let mut model = DefinitionSource::new(
        "memory:self-context.rcore",
        SourceKind::Rcore,
        r#"rcore 1; package preview version "1"; metamodel "urn:preview:self" prefix p { class Fields { attr name: String [0,1]; } class Model extends external "urn:preview:self#//Fields" {} }"#,
    );
    model.dependencies.push(grammar.id.clone());
    let bundle = DefinitionBundle {
        version: 1,
        sources: vec![model.clone(), grammar.clone()],
        namespaces: vec![NamespaceBinding {
            namespace: "urn:preview:self".into(),
            source: model.id.clone(),
        }],
    };
    let projected =
        rcore::lower_structure_bundle(&bundle, &model.id, "urn:preview:self", "memory:projection")
            .unwrap();
    assert_eq!(projected.original, bundle);
    assert_eq!(projected.lowerings[0].original, model);
    let xml = projected.bundle.source(&projected.entry).unwrap();
    assert!(xml.dependencies.is_empty());
    assert_ne!(xml.id, model.id);
    assert_eq!(projected.bundle.namespaces[0].source, xml.id);
    let inspected =
        ecore_document::inspect_in_bundle(&projected.bundle, &projected.entry, "urn:preview:self")
            .unwrap();
    assert!(inspected.warnings.is_empty());
    assert_eq!(
        inspected
            .classes
            .iter()
            .find(|c| c.name == "Model")
            .unwrap()
            .super_types,
        ["Fields"]
    );
    let mut invalid = bundle.clone();
    invalid.namespaces.clear();
    assert!(
        rcore::lower_structure_bundle(&invalid, &model.id, "urn:preview:self", "memory:projection")
            .is_err()
    );
    let mut invalid = bundle.clone();
    invalid.sources[0].text.push(' ');
    assert!(
        rcore::lower_structure_bundle(&invalid, &model.id, "urn:preview:self", "memory:projection")
            .is_err()
    );
}
