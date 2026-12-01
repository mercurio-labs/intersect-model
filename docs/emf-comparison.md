# EMF and Intersect Model

Both frameworks let generic tools inspect model objects at runtime and let
domain code use generated types. Intersect Model puts reflective reads and
checked edits on the model and its edit sessions.

## `EObject` and reflective access

EMF exposes `eClass()`, `eGet(feature)`, and `eSet(feature, value)` on each
`EObject`. In Intersect, `DynamicModel::object(id)` resolves an element ID to a
store-scoped `ObjectHandle`. Given that handle, `model.class(&object)` returns
its `EClass` and `model.get(&object, &feature)` reads an `EFeature`. The returned
`DynamicValue` provides runtime-checked conversions such as `as_str()` and
`as_object()`. [EMF `EObject` reference](https://download.eclipse.org/modeling/emf/emf/javadoc/2.11/org/eclipse/emf/ecore/EObject.html) ·
[Dynamic model API](../crates/intersect-model/src/core/dynamic.rs)

For example, this discovers `title` at runtime and edits it in a transaction.

```rust
let book = model.object("book-1")?;
let title = model.class(&book)?.feature("title")?;
model.transaction(|edit| edit.set(&book, &title, "Dune"))?;
assert_eq!(model.get(&book, &title)?.as_str()?, "Dune");
```

`ModelEdit` also exposes checked `is_set` and `unset` and maintains declared
opposite references during edits. For immutable models, `frozen::Obj` exposes
its class, resource, container, and feature values directly. Per-object EMF
`Notifier` adapters have no direct counterpart in these APIs. [Dynamic Library example](../crates/intersect-model/examples/dynamic_library.rs) ·
[Checked edits](../crates/intersect-model/src/core/api.rs) ·
[Frozen objects](../crates/intersect-model/src/core/frozen/model.rs)

Intersect can also use the canonical Ecore `EObject` as a universal reference
type and preserve its operation signatures through explicit materialization.
Those signatures are retained schema metadata. [EObject materialization tests](../tests/model-acceptance/tests/definitions/eobject_construction.rs)

## Generated typed access

EMF generates Java interfaces with methods such as `getTitle()` and
`setTitle(String)`. Intersect's `codegen` feature generates Rust wrappers from
Rcore or a checked schema. A generated wrapper resolves an element ID against
the supplied model, checks the schema and class, and delegates edits to the same
checked model API. [EMF generated `Book` API](https://download.eclipse.org/modeling/emf/emf/javadoc/2.11/org/eclipse/emf/examples/extlibrary/Book.html) ·
[Rust generator](../crates/intersect-model/src/codegen.rs)

In the generated Library example, `copy` is a `BookCopy`. `title` returns
`Result<Option<String>, String>` and `library` returns a typed reference to a
`Library` when one is set. [Generated Library example](../tests/rust-bindings/examples/generated_library.rs)

```rust
model.transaction(|edit| copy.set_title(edit, Some("Dune")))?;
assert_eq!(copy.title(&model)?.as_deref(), Some("Dune"));
let owner = copy.library(&model)?;
```

The mutable generator supports string, 32-bit integer, and boolean attributes,
typed references, and single inheritance. Schemas with enums, custom datatypes,
generics, interfaces, multiple inheritance, or operations fall outside that
profile. The separate frozen generator provides typed reads for the pinned
SysML metamodel, including enum values and conversions to ancestor types. It
accepts explicit providers for derived getters and emits typed operation
declarations. Operation execution belongs to the language runtime.
[Mutable generator](../crates/intersect-model/src/codegen.rs) ·
[Frozen bindings guide](model-guide.md#frozen-rust-bindings) ·
[SysML binding tests](../tests/rust-bindings/src/sysml_tests.rs)

Run both Library examples from the Model repository root.

```sh
cargo run --locked -p intersect-model --example dynamic_library
cargo run --locked -p intersect-rust-bindings-tests --example generated_library
```
