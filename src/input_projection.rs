//! Narrow only borrowed conversion schemas. Public metadata and eager captures
//! keep their complete established meanings.
use ink_core::input_demand::Demand;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Origins {
    keys: BTreeMap<String, usize>,
    bytes: usize,
}
impl Origins {
    fn intern(&mut self, key: &str) -> Option<usize> {
        if let Some(id) = self.keys.get(key) {
            return Some(*id);
        }
        if self.keys.len() >= 16_384 || key.len() > 4_000_000usize.saturating_sub(self.bytes) {
            return None;
        }
        let id = self.keys.len();
        self.bytes += key.len();
        self.keys.insert(key.into(), id);
        Some(id)
    }
}

pub(super) fn has_nested_record(ty: &Value) -> bool {
    match ty["kind"].as_str() {
        Some("list") => has_nested_record(&ty["element"]),
        Some("record") => ty["fields"].as_array().is_some_and(|fields| {
            fields.iter().any(|field| {
                field["type"]["kind"] == "record"
                    || field["type"]["kind"] == "list" && has_record_element(&field["type"])
            })
        }),
        _ => false,
    }
}

fn has_record_element(ty: &Value) -> bool {
    match ty["kind"].as_str() {
        Some("record") => true,
        Some("list") => has_record_element(&ty["element"]),
        _ => false,
    }
}

pub(super) fn eligible(ty: &Value, native_f32: bool) -> bool {
    has_nested_record(ty) && converts(ty, native_f32)
}

pub(super) fn project(ty: &mut Value, demand: &Demand) {
    match demand {
        Demand::All => {}
        Demand::Record(fields) if ty["kind"] == "record" => {
            if let Some(values) = ty["fields"].as_array_mut() {
                values.retain(|field| {
                    field["name"]
                        .as_str()
                        .is_some_and(|name| fields.contains_key(name))
                });
                for field in values {
                    if let Some(child) = field["name"].as_str().and_then(|name| fields.get(name)) {
                        project(&mut field["type"], child);
                    }
                }
            }
        }
        Demand::List(element) if ty["kind"] == "list" => project(&mut ty["element"], element),
        // Recursive references, sums and unknown carriers retain their schemas.
        _ => {}
    }
}

// Conversion schemas are also memoisation identities. Equal original schemas
// must retain one shared converted image even when different sites need different
// subsets. Conversely, previously different schemas must not become one identity.
fn union(original: &Value, left: &Value, right: &Value) -> Value {
    let mut result = original.clone();
    match original["kind"].as_str() {
        Some("record") => {
            let find = |value: &Value, name: &Value| {
                value["fields"]
                    .as_array()
                    .and_then(|fields| fields.iter().find(|f| &f["name"] == name))
                    .cloned()
            };
            if let Some(fields) = result["fields"].as_array_mut() {
                fields.retain_mut(|field| {
                    match (find(left, &field["name"]), find(right, &field["name"])) {
                        (None, None) => false,
                        (Some(a), Some(b)) => {
                            field["type"] = union(&field["type"], &a["type"], &b["type"]);
                            true
                        }
                        (Some(a), None) | (None, Some(a)) => {
                            *field = a;
                            true
                        }
                    }
                });
            }
        }
        Some("list") => {
            result["element"] = union(&original["element"], &left["element"], &right["element"])
        }
        _ => {}
    }
    result
}

struct Groups {
    values: BTreeMap<String, Value>,
    visits: usize,
    bytes: usize,
}
impl Groups {
    fn key(&mut self, original: &Value) -> Option<String> {
        if self.visits == 0 {
            return None;
        }
        self.visits -= 1;
        let key = original.to_string();
        if key.len() > self.bytes {
            return None;
        }
        self.bytes -= key.len();
        Some(key)
    }
    fn collect(&mut self, original: &Value, narrowed: &Value) -> Option<()> {
        let key = self.key(original)?;
        self.values
            .entry(key)
            .and_modify(|value| *value = union(original, value, narrowed))
            .or_insert_with(|| narrowed.clone());
        match original["kind"].as_str() {
            Some("record") => {
                for field in narrowed["fields"].as_array()? {
                    let old = original["fields"]
                        .as_array()?
                        .iter()
                        .find(|f| f["name"] == field["name"])?;
                    self.collect(&old["type"], &field["type"])?;
                }
            }
            Some("list") => self.collect(&original["element"], &narrowed["element"])?,
            _ => {}
        }
        Some(())
    }
    fn apply(
        &mut self,
        original: &Value,
        native_f32: bool,
        origins: &mut Origins,
    ) -> Option<Value> {
        let key = self.key(original)?;
        let mut result = self.values.get(&key)?.clone();
        match original["kind"].as_str() {
            Some("record") => {
                for field in result["fields"].as_array_mut()? {
                    let old = original["fields"]
                        .as_array()?
                        .iter()
                        .find(|f| f["name"] == field["name"])?;
                    field["type"] = self.apply(&old["type"], native_f32, origins)?;
                }
            }
            Some("list") => {
                result["element"] = self.apply(&original["element"], native_f32, origins)?
            }
            _ => {}
        }
        if result != *original {
            if original["kind"] == "record"
                && result["fields"].as_array().map(Vec::len)
                    != original["fields"].as_array().map(Vec::len)
            {
                result["input_shape"] = Value::Bool(true);
            }
            // Preserve eager reads of the retained fields when removing the last
            // child conversion. A private schema token preserves alias classes.
            if original["kind"] == "record" && converts(original, native_f32) {
                result["input_snapshot"] = Value::Bool(true);
            }
            // Exact compiler-local interning retains distinct original schemas;
            // hashes are not used to establish their equality. Small ordinals
            // also avoid shipping high-entropy digest text in each descriptor.
            result["input_origin"] = Value::from(origins.intern(&key)?);
        }
        Some(result)
    }
}

// The existing borrowed input converter's identity cases. Flattened sum/record
// layouts are excluded by the caller; references and other opaque shapes remain
// unprojected. This describes fixed conversion, not a numeric or equality fact.
fn converts(ty: &Value, native_f32: bool) -> bool {
    match ty["kind"].as_str() {
        Some("f32") => !native_f32,
        Some("f64" | "int" | "id" | "ref") => true,
        Some("list" | "vector" | "option") => converts(&ty["element"], native_f32),
        Some("result") => converts(&ty["ok"], native_f32) || converts(&ty["error"], native_f32),
        Some("record") => ty["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|f| converts(&f["type"], native_f32))),
        _ => false,
    }
}

/// Retain established per-schema snapshots and aliases. On optional work-budget
/// exhaustion the caller keeps all original conversion descriptors.
pub(super) fn preserve(
    original: &[Value],
    narrowed: &[Value],
    captures: &[bool],
    native_f32: bool,
    origins: &mut Origins,
) -> Option<Vec<Value>> {
    let mut groups = Groups {
        values: BTreeMap::new(),
        visits: 20_000,
        bytes: 4_000_000,
    };
    for ((old, new), capture) in original.iter().zip(narrowed).zip(captures) {
        if !capture {
            groups.collect(old, new)?;
        }
    }
    original
        .iter()
        .zip(captures)
        .map(|(old, capture)| {
            if *capture {
                Some(old.clone())
            } else {
                groups.apply(old, native_f32, origins)
            }
        })
        .collect()
}

/// An unchanged parameter already has a complete descriptor in the public
/// signature. Keep just the private overrides until the module is serialized.
pub(super) struct Row {
    captures: Vec<bool>,
    overrides: Vec<Option<Value>>,
}

impl Row {
    pub(super) fn new(captures: Vec<bool>, types: Vec<Cow<'_, Value>>) -> Self {
        let overrides = types
            .into_iter()
            .map(|ty| match ty {
                Cow::Borrowed(_) => None,
                Cow::Owned(ty) => Some(ty),
            })
            .collect();
        Self {
            captures,
            overrides,
        }
    }

    pub(super) fn types<'a>(&'a self, signature: &'a Value) -> impl Iterator<Item = &'a Value> {
        self.overrides.iter().enumerate().map(move |(i, ty)| {
            ty.as_ref()
                .unwrap_or_else(|| &signature["params"][i]["type"])
        })
    }
}

pub(super) fn encode(rows: &[Row], functions: &[Value]) -> Result<String, String> {
    let mut bytes = vec![b'['];
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            bytes.push(b',');
        }
        bytes.extend_from_slice(br#"{"capture":"#);
        serde_json::to_writer(&mut bytes, &row.captures).map_err(|e| e.to_string())?;
        bytes.extend_from_slice(br#","types":"#);
        let types = row.types(&functions[i]).collect::<Vec<_>>();
        serde_json::to_writer(&mut bytes, &types).map_err(|e| e.to_string())?;
        bytes.push(b'}');
    }
    bytes.push(b']');
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

pub(super) fn select<'a>(ty: &'a Value, fields: Option<&BTreeSet<String>>) -> Cow<'a, Value> {
    let Some(fields) = fields else {
        return Cow::Borrowed(ty);
    };
    let list = ty["kind"] == "list";
    let carrier = if list { &ty["element"] } else { ty };
    if carrier["kind"] != "record" {
        return Cow::Borrowed(ty);
    }
    let Some(values) = carrier["fields"].as_array() else {
        return Cow::Borrowed(ty);
    };
    let selected = |field: &Value| field["name"].as_str().is_some_and(|n| fields.contains(n));
    if values.iter().all(selected) {
        return Cow::Borrowed(ty);
    }
    let mut owned = ty.clone();
    let record = if list {
        &mut owned["element"]
    } else {
        &mut owned
    };
    record["fields"].as_array_mut().unwrap().retain(selected);
    Cow::Owned(owned)
}

#[cfg(test)]
mod row_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sparse_rows_reproduce_complete_descriptors_and_projected_lists() {
        let full = json!({"kind":"record","name":"Leaf's 🍁","fields":[
            {"name":"x","type":{"kind":"f32"}},{"name":"y","type":{"kind":"int"}}
        ]});
        let list = json!({"kind":"list","element":full});
        let keep = BTreeSet::from(["y".to_owned()]);
        let all = BTreeSet::from(["x".to_owned(), "y".to_owned()]);
        let function = json!({"params":[{"type":list},{"type":full},{"type":full}]});
        let row = Row::new(
            vec![false, true, false],
            vec![
                select(&list, Some(&keep)),
                select(&full, None),
                select(&full, Some(&all)),
            ],
        );
        assert!(row.overrides[0].is_some());
        assert!(row.overrides[1..].iter().all(Option::is_none));
        let mut narrowed = list.clone();
        narrowed["element"]["fields"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        let expected = json!([
            {"capture":[false,true,false],"types":[narrowed,full,full]},
            {"capture":[],"types":[]}
        ]);
        let rows = [row, Row::new(vec![], vec![])];
        let encoded = encode(&rows, &[function, json!({"params":[]})]).unwrap();
        assert_eq!(encoded, expected.to_string());
        assert_eq!(encode(&[], &[]).unwrap(), "[]");
    }
}
