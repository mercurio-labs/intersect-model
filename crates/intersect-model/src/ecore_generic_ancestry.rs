//! Generic EClass ancestry over live, linked EGenericType objects.
use crate::{
    core::{query::QueryBudget, storage::ModelRead},
    definitions::schema::Schema,
    ecore_classes::{ordered_class_closure, read_references},
    ecore_features::{class_key, read_reference, require_class, require_revision},
};
use std::collections::{BTreeMap, BTreeSet};

/// Return the original model identities of the inherited generic type uses.
/// Parameter bindings affect duplicate detection. The returned type uses keep
/// their authored arguments. Each raw edge needs a linked EGenericType view.
pub fn read_all_generic_super_types(
    schema: &Schema,
    store: &dyn ModelRead,
    class: &str,
    budget: &mut QueryBudget,
) -> Result<Vec<String>, String> {
    require_revision(schema, store, budget)?;
    let eclass = class_key(schema, "EClass", budget)?;
    let owners = ordered_class_closure(schema, store, class, eclass, budget)?;
    let reader = TypeReader {
        schema,
        store,
        generic: class_key(schema, "EGenericType", budget)?,
        classifier: class_key(schema, "EClassifier", budget)?,
        parameter: class_key(schema, "ETypeParameter", budget)?,
    };
    let mut ancestry = BTreeMap::<String, Vec<String>>::new();
    let mut shapes = BTreeMap::<String, TypeUse>::new();
    for owner in owners {
        let direct = read_references(store, &owner, "eGenericSuperTypes", budget)?;
        if direct.is_empty() && !read_references(store, &owner, "eSuperTypes", budget)?.is_empty() {
            return Err(format!(
                "Raw EClass edge on {owner} requires a linked EGenericType view"
            ));
        }
        let mut uses = Vec::new();
        let mut seen = BTreeSet::new();
        for edge in direct {
            let shape = reader.read(&edge, budget, 0)?;
            let TypeUse::Application { classifier, .. } = &shape else {
                return Err("Generic superclass requires an EClass application".into());
            };
            let inherited = ancestry
                .get(classifier)
                .ok_or("Missing ordered generic superclass")?;
            budget.charge_many(inherited.len())?;
            for ancestor in inherited {
                if seen.insert(ancestor.clone()) {
                    uses.push(ancestor.clone());
                }
            }
            if seen.insert(edge.clone()) {
                uses.push(edge.clone());
            }
            shapes.insert(edge, shape);
        }
        let mut bindings = BTreeMap::new();
        for shape in uses.iter().map(|id| &shapes[id]) {
            if let TypeUse::Application {
                classifier,
                arguments,
            } = shape
                && !arguments.is_empty()
            {
                let parameters = read_references(store, classifier, "eTypeParameters", budget)?;
                if arguments.len() != parameters.len() {
                    return Err(format!(
                        "Generic superclass argument count differs for {classifier}"
                    ));
                }
                for (parameter, actual) in parameters.into_iter().zip(arguments) {
                    require_class(schema, store, &parameter, reader.parameter, budget)?;
                    bindings.entry(parameter).or_insert(actual);
                }
            }
        }
        let mut distinct = Vec::<String>::new();
        // Compare against all earlier uses. A raw use can match two otherwise
        // distinct applications even when the raw use itself is a duplicate.
        for (index, id) in uses.iter().enumerate() {
            let mut duplicate = false;
            for earlier in &uses[..index] {
                if equivalent(&shapes[id], &shapes[earlier], &bindings, budget, 0)? {
                    duplicate = true;
                    break;
                }
            }
            if !duplicate {
                distinct.push(id.clone());
            }
        }
        ancestry.insert(owner, distinct);
    }
    ancestry
        .remove(class)
        .ok_or_else(|| "Missing generic ancestry for EClass".into())
}

enum TypeUse {
    Application {
        classifier: String,
        arguments: Vec<TypeUse>,
    },
    Parameter(String),
    Wildcard,
}

struct TypeReader<'a> {
    schema: &'a Schema,
    store: &'a dyn ModelRead,
    generic: &'a str,
    classifier: &'a str,
    parameter: &'a str,
}

impl TypeReader<'_> {
    fn read(&self, id: &str, budget: &mut QueryBudget, depth: usize) -> Result<TypeUse, String> {
        check_depth(budget, depth)?;
        require_class(self.schema, self.store, id, self.generic, budget)?;
        let classifier = read_reference(self.store, id, "eClassifier", budget)?;
        let parameter = read_reference(self.store, id, "eTypeParameter", budget)?;
        match (classifier, parameter) {
            (Some(classifier), None) => {
                require_class(
                    self.schema,
                    self.store,
                    &classifier,
                    self.classifier,
                    budget,
                )?;
                let arguments = read_references(self.store, id, "eTypeArguments", budget)?
                    .iter()
                    .map(|id| self.read(id, budget, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(TypeUse::Application {
                    classifier,
                    arguments,
                })
            }
            (None, Some(parameter)) => {
                require_class(self.schema, self.store, &parameter, self.parameter, budget)?;
                Ok(TypeUse::Parameter(parameter))
            }
            (None, None) => Ok(TypeUse::Wildcard),
            _ => Err("EGenericType declares both a classifier and a type parameter".into()),
        }
    }
}

fn check_depth(budget: &mut QueryBudget, depth: usize) -> Result<(), String> {
    budget.charge()?;
    if depth >= 128 {
        return Err("Generic ancestry type depth exceeds 128".into());
    }
    Ok(())
}

fn resolve<'a>(
    mut value: &'a TypeUse,
    bindings: &BTreeMap<String, &'a TypeUse>,
    budget: &mut QueryBudget,
    mut depth: usize,
) -> Result<&'a TypeUse, String> {
    while let TypeUse::Parameter(parameter) = value {
        check_depth(budget, depth)?;
        depth += 1;
        let Some(actual) = bindings.get(parameter) else {
            break;
        };
        if matches!(actual, TypeUse::Parameter(other) if parameter == other) {
            break;
        }
        value = actual;
    }
    Ok(value)
}

fn equivalent(
    left: &TypeUse,
    right: &TypeUse,
    bindings: &BTreeMap<String, &TypeUse>,
    budget: &mut QueryBudget,
    depth: usize,
) -> Result<bool, String> {
    check_depth(budget, depth)?;
    match (
        resolve(left, bindings, budget, depth)?,
        resolve(right, bindings, budget, depth)?,
    ) {
        (
            TypeUse::Application {
                classifier: a,
                arguments: aa,
            },
            TypeUse::Application {
                classifier: b,
                arguments: bb,
            },
        ) if a == b => {
            if aa.len() != bb.len() {
                return Ok(aa.is_empty() || bb.is_empty());
            }
            for (a, b) in aa.iter().zip(bb) {
                if !equivalent(a, b, bindings, budget, depth + 1)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (TypeUse::Parameter(a), TypeUse::Parameter(b)) => Ok(a == b),
        (TypeUse::Wildcard, TypeUse::Wildcard) => Ok(true),
        _ => Ok(false),
    }
}
