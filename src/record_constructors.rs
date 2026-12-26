//! Shared literal record construction. Getter/override order stays explicit.
use super::{quote, scalar_records, Emitter, Env};
use ink_core::{syntax::*, LangResult};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub(super) struct Constructors {
    pub enabled: bool,
    keys: BTreeMap<String, usize>,
    definitions: Vec<String>,
    bytes: usize,
}
impl Constructors {
    pub fn new(enabled: bool) -> Self { Self { enabled, ..Self::default() } }
    pub fn source(&self) -> String { self.definitions.concat() }
}

fn unchanged<'a>(expr: &'a Expr, field: &str, base: &str) -> Option<&'a Expr> {
    if let Expr::Field(value, name) = expr {
        if name == field && matches!(value.as_ref(), Expr::Var(n) if n == base) { return Some(value); }
    }
    None
}

pub(super) fn construct(e: &mut Emitter<'_>, name: &str, fields: &[(String, Expr)], env: &Env, ty: &Type) -> LangResult<Option<String>> {
    if !e.record_constructors.enabled || fields.len() < 4 || ink_core::local_collections::owned(ty, e.p) {
        return Ok(None);
    }
    let mut bases = BTreeMap::<String, usize>::new();
    for (field, expr) in fields {
        if let Expr::Field(value, key) = expr {
            if key == field {
                if let Expr::Var(base) = value.as_ref() {
                    if base != "None" && env.get(base).is_some_and(|(value, t)| t == ty
                        && e.immutable_locals.contains(value) && !e.split.contains_key(value)
                        && e.local_values.slots(value).is_none()) {
                        *bases.entry(base.clone()).or_default() += 1;
                    }
                }
            }
        }
    }
    let Some((base, count)) = bases.into_iter().max_by_key(|(_, count)| *count) else { return Ok(None) };
    if count < 4 || count * 2 < fields.len() { return Ok(None); }
    // Existing private projection facts can have a different carrier/read
    // expression. Leave those exact paths with the ordinary emitter.
    for (field, expr) in fields {
        if unchanged(expr, field, &base).is_some() && scalar_records::projection(e, expr, env).is_some() {
            return Ok(None);
        }
    }
    let schema = e.p.records.get(name).ok_or("record constructor schema missing")?.clone();
    let mask = fields.iter().map(|(field, expr)| unchanged(expr, field, &base).is_none()).collect::<Vec<_>>();
    let key = serde_json::to_string(&(name, fields.iter().map(|(field, _)| field).collect::<Vec<_>>(), e.native_f32, e.captured_f32)).map_err(|error| error.to_string())?;
    let id = if let Some(id) = e.record_constructors.keys.get(&key) { *id } else {
        if e.record_constructors.definitions.len() >= 128 { return Ok(None); }
        let id = e.record_constructors.definitions.len();
        let words = fields.len().div_ceil(32);
        let mut args = vec!["base".to_string()];
        args.extend((0..words).map(|index|format!("mask{index}")));
        args.push("changes".into());
        let mut values = vec![];
        for (index,(field, _)) in fields.iter().enumerate() {
            let value = format!("base[{}]", quote(field));
            let field_type = &schema.iter().find(|(key, _)| key == field).ok_or("record constructor field missing")?.1;
            let value = if e.native_f32 && !e.captured_f32 && *field_type == Type::F32 { format!("__nfValue({value})") } else { value };
            let value = format!("(mask{}&{})!==0?changes[cursor++]():{value}",index/32,1u32<<(index%32));
            values.push(format!("{}:{value}", super::record_key(field)));
        }
        let definition = format!("function __recordConstruct{id}({}){{let cursor=0;return ({{{}}});}}\n", args.join(","), values.join(","));
        // New template work is charged once; ordinary call/override emission
        // still consumes the unchanged per-candidate node/depth budgets.
        let work = fields.len()*4 + 1;
        if definition.len() > 65_536 || e.record_constructors.bytes + definition.len() > 262_144 || e.budget < work {
            return Ok(None);
        }
        e.budget -= work;
        e.record_constructors.bytes += definition.len();
        e.record_constructors.definitions.push(definition);
        e.record_constructors.keys.insert(key, id);
        id
    };
    let value = fields.iter().find_map(|(field, expr)| unchanged(expr, field, &base)).unwrap();
    let mut args = vec![e.expr(value, env, Some(ty))?];
    let mut words=vec![0u32;fields.len().div_ceil(32)];
    for(index,changed)in mask.iter().enumerate(){if *changed{words[index/32]|=1u32<<(index%32);}}
    if e.budget<words.len()+1{return Err("JavaScript emission budget exceeded".into());}
    e.budget-=words.len()+1;
    args.extend(words.iter().map(u32::to_string));
    let mut changes=vec![];
    for ((field, expr), changed) in fields.iter().zip(mask) {
        if changed {
            let field_type = &schema.iter().find(|(key, _)| key == field).unwrap().1;
            changes.push(thunk(e, expr, env, field_type)?);
        }
    }
    args.push(format!("[{}]",changes.join(",")));
    Ok(Some(format!("__recordConstruct{id}({})", args.join(","))))
}

fn thunk(e: &mut Emitter<'_>, expr: &Expr, env: &Env, ty: &Type) -> LangResult<String> {
    let start = e.lines.len();
    let mut required=ink_core::analysis::free_variables(expr).iter().filter_map(|name|env.get(name).map(|(value,_)|value.clone())).collect::<std::collections::BTreeSet<_>>();
    let mut pending=required.iter().cloned().collect::<Vec<_>>();
    while let Some(value)=pending.pop(){if let Some(fields)=e.split.get(&value){for(_,child)in fields.iter(){if required.insert(child.clone()){pending.push(child.clone());}}}}
    let local = std::mem::take(&mut e.local_values);
    let split = std::mem::take(&mut e.split);
    e.split=split.iter().filter(|(key,_)|required.contains(*key)).map(|(key,value)|(key.clone(),value.clone())).collect();
    let immutable = std::mem::take(&mut e.immutable_locals);
    e.immutable_locals=immutable.intersection(&required).cloned().collect();
    let floats = std::mem::take(&mut e.f32_numbers);
    e.f32_numbers=floats.intersection(&required).cloned().collect();
    let normalized = std::mem::take(&mut e.normalized_f32);
    e.normalized_f32=normalized.intersection(&required).cloned().collect();
    let bit_floats = std::mem::take(&mut e.bit_f32_numbers);
    e.bit_f32_numbers=bit_floats.intersection(&required).cloned().collect();
    let sums = std::mem::take(&mut e.prepared_sums);
    let result = e.expr(expr, env, Some(ty)).map(|value|{
        let value=e.lexical_value(&value,ty);
        if e.split.contains_key(&value){e.rebuild(&value)}else{value}
    });
    let body = e.lines.split_off(start);
    e.local_values = local;
    e.split = split;
    e.immutable_locals = immutable;
    e.f32_numbers = floats;
    e.normalized_f32 = normalized;
    e.bit_f32_numbers = bit_floats;
    e.prepared_sums = sums;
    Ok(format!("()=>{{{body}return {};}}", result?))
}

#[cfg(test)]
#[path="record_constructor_tests.rs"]
mod tests;
