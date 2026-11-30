# Architecture

Intersect Model owns: Native modeling, definitions, Rcore/Ecore import, execution, code generation and host adapters.

The dependency direction is host/application → language package → Model → definitions.
Model owns structural services, native resource storage and execution. Text
owns grammar compilation, inference, scoping adapters and text interpretation.
Language packages own domain algorithms, standard libraries and delegates.
Unsupported constructs remain explicit. Importing data does not qualify native
semantic support; imported, consumed and semantically verified are separate.

Model-only acceptance, Rust bindings, semantic bindings and shared Model test
support live in Model. Text acceptance, model/text parity, resource-lifecycle
integration, Library and Web live in Text; Toolkit lives in Examples. Production libraries do not
depend on harness support. The shared harness helpers are implemented once in
Model and consumed at the same Model Git revision as the runtime library.

Clocks, I/O, scheduling and host resources use explicit adapters. Libraries
remain compatible with wasm32-unknown-unknown; Java is an independent oracle,
never a production requirement. Generated and handwritten boundaries are marked.

See [repository development](repository-development.md) and the current
[release plan](release-plan.md) for source pairing and qualification.

## Consumer boundaries

| Layer | Responsibility | Start here |
| --- | --- | --- |
| Host/application | Physical I/O, cancellation, memory admission and publication | `intersect-project-host`, application adapters |
| Language package | Domain rules, standard library, scope and provider policy | Independent language repositories |
| Text | Grammar compilation, inference, linking adapters, documents and text edits | Intersect Text; optional for Model consumers |
| Model | Checked object/resource operations, storage, transactions and execution | `compile_rcore`, `api`, `resource_set`, `storage` |
| Definitions | Source graph, structural checking, materialization and behavior compilation | `definitions`; advanced public surface under release review |

Model's `core` and `definitions` are modules of one crate, not separate runtime
packages. Their logical dependency direction still matters. `intersect-run` is a
separate deterministic execution kernel. Execution hosts use
`intersect-run-catalog` for versioned engine IDs and behavior capabilities.
Each host registers the engines and request inputs it accepts and validates
its own language-specific bindings.

`intersect_run::component` is the language-neutral execution contract. A
component declares its variables and events in a descriptor and is advanced by
an external coordinator through `initialize`, `set`, `get`, `deliver`, `step`
and `terminate`. Variables may carry a unit as data and the language's key for
the model element they realise; Run interprets neither. A host installs engines
in an open `Registry` keyed by `owner.name@version` identifiers. The state-machine
engine is the first one available this way, as `intersect.state-machine@1`.
`intersect_run::signal_trace` is the version 2 trace: a declared signal table and
entries that carry only the values that changed. It reads a version 1 trace when
the language supplies a signal table for its observations.

`intersect_run::coordinator` is the one master. It takes a plan (a clock,
connections, threshold rules that send events, and outputs selected by a state)
and a set of components. At each communication point it reads, decides, delivers,
propagates, records and advances, and it returns a version 2 trace. A plan is
checked against the components' descriptors before anything runs.

A component may declare that an event it emits reports a crossing: a signal
coming to be at or below the level held by one of its parameters. Such a
component finds the moment itself and returns from its step there. The
coordinator steps it before the others, advances them to the same tick, reacts
to the event (by delivering an event to another component or by noting the
moment in the trace) and resumes toward the same communication point. Sampled
rules are still read only at communication points. When two components stop
short at different ticks, the ones that went past the earlier stop are returned
to where they were and stepped to it instead. For that each must declare
`SaveState`: `save_state` remembers a component as it is and `restore_state`
returns it there, time included. A state machine does, and so does an FMU that
can hand over its state. One that cannot is refused when it would be needed. A
plan lists the level each such parameter must hold; the host supplies it when
it builds the component and the coordinator checks it after initialization.

A trace carries its plan as it ran: the clock, every rule and level, and the
digest of each component. A state machine and a set of constants are named by
the content of their engine input, an FMU by its file. `Coordinator::new`
accepts that plan again and refuses a component whose digest differs, so a run
can be repeated from its trace and the components it names.

`intersect_run::bridge` is a component that lives outside the process. It forwards
each contract call as one JSON request over a `Transport`. `ProcessTransport`
talks to a child process over its standard streams, one JSON line each way, and
is not built for WebAssembly. `crates/intersect-run/bridges/fmpy_bridge.py` is
such a process: it runs one FMI 2.0 or 3.0 Co-Simulation FMU through FMPy. Given
the signal, level parameter and Boolean output of a crossing, it runs an FMI 3.0
FMU with event mode and early return and reports the output as an emitted event.

`intersect_run::constants` is a component that only holds fixed values, such as
the limits a requirement states, as `intersect.constants@1`.

`intersect_run::compose` is the binding language. A binding names participants by
an opaque kind and target, optionally with the model element each stands for, sets one clock, and states threshold rules, outputs
selected by a state, connections and what to record. Parsing needs only the
text. `Binding::plan` resolves it against the participants' descriptors and a
table of units into a coordinator plan; each rule's identifier is its source
lines. The module knows no unit of its own. The host resolves participants to
components. A rule that acts at a crossing stands outside the clock block and
is matched to a crossing the signal's component declares; its level must be a
parameter with a value, since it is fixed before the run. `record … every` may
set the clock in place of an `every` block.

`intersect_run::binding_host` is what every binding host does once it has
resolved the participants: state the units a catalog gives, resolve the binding
into a plan, give each bridged component its levels, and run. It also holds the
catalog format that names FMUs and the crossings they report. A host supplies
the components, the units and the transport to anything bridged.

`intersect-build-support` runs on the build host to calculate compiler identities.

The [model guide](model-guide.md) explains facade selection and atomicity. The
[Rcore guide](rcore-guide.md) distinguishes direct package execution, frozen
bindings and provider adapters. Metadata registration, type checking and runtime
activation are distinct steps. The [release plan](release-plan.md)
identifies which public contracts need qualification before compatibility freezes.

## Released runtime adapters

Unpublished host/example adapters consume the exact released Model/Text crates.
Model owns `intersect-project-host` and `intersect-model-example-support`.
Visualization contracts and the client moved to the independent local
`intersect-views` repository in view-engine M10, after consumer qualification.
The example adapter compiles the
existing shared binding fixture sources against the registry Model types; it
does not duplicate their implementations. Text Library/Web adapters likewise use
registry runtime types. Source qualification harnesses retain their original
workspace/Git runtime identities. Ordinary downstream builds use no local patches.
