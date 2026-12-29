//! Application state uses self-contained ABI descriptors except at recursive
//! back-edges. Private loop records are never public application entry points.
use super::{descriptor, BTreeMap, BTreeSet, Exports, LangResult, Program, Type, Value};

fn references(value: &Value, pending: &mut BTreeSet<String>) {
    match value {
        Value::Object(row) => {
            if row.get("kind").and_then(Value::as_str) == Some("ref") {
                if let Some(name) = row.get("name").and_then(Value::as_str) {
                    pending.insert(name.to_owned());
                }
            }
            for child in row.values() {
                references(child, pending);
            }
        }
        Value::Array(items) => {
            for child in items {
                references(child, pending);
            }
        }
        _ => {}
    }
}

pub(super) fn collect(
    p: &Program,
    exports: Exports,
    state: Option<&Value>,
) -> LangResult<BTreeMap<String, Value>> {
    let mut pending = BTreeSet::new();
    match exports {
        // A standalone module promises the complete named_types manifest.
        Exports::Module { .. } => pending.extend(p.records.keys().cloned()),
        Exports::Application => {
            if let Some(state) = state {
                references(state, &mut pending);
            }
        }
    }
    let mut named = BTreeMap::new();
    while let Some(name) = pending.pop_first() {
        if named.contains_key(&name) {
            continue;
        }
        let ty = descriptor(&Type::Named(name.clone()), p, &mut BTreeSet::new())?;
        if exports == Exports::Application {
            references(&ty, &mut pending);
        }
        named.insert(name, ty);
    }
    Ok(named)
}
