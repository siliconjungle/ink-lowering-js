//! Private, typed bridges between exact-bit state and native F32 helpers.
//! No source arithmetic, ownership transfer or public codec changes occur here.
use super::{descriptor, quote, sum_layout::Sums};
use ink_core::{syntax::{Expr, Program, Type}, LangResult};
use std::collections::{BTreeMap, BTreeSet};

fn has_float(program: &Program, ty: &Type, seen: &mut BTreeSet<String>) -> bool {
    match ty {
        Type::F32=>true,
        Type::Named(n) if seen.insert(n.clone())=>program.records.get(n).is_some_and(|fields|fields.iter().any(|(_,t)|has_float(program,t,seen))),
        Type::List(t)|Type::Vector(t,_)|Type::Option(t)|Type::Buffer(t)=>has_float(program,t,seen),
        Type::Result(a,b)|Type::Map(a,b)|Type::Table(a,b)=>has_float(program,a,seen)||has_float(program,b,seen),
        _=>false,
    }
}

/// A checked value may promise uniqueness under stored-bit equality.
/// Converting its fields to Numbers can merge distinct NaNs *after* the
/// invariant was established. Preserve the existing exact carrier throughout
/// such a module, including constructors that precede any boundary check.
pub(super) fn requires_exact_values(program: &Program) -> bool {
    let mut seen = BTreeSet::new();
    program.contracts.value_invariants.keys().any(|name| {
        has_float(program, &Type::Named(name.clone()), &mut seen)
    })
}

/// A stateful helper can publish a stored sign or payload as a u32, where
/// a later Number conversion can no longer normalize the result. Narrowing
/// from f64 already canonicalizes any NaN on both lanes.
fn observes_stored_word(program: &Program) -> bool {
    // A declaration with no action or keep cannot exchange values with a
    // helper. Its functions retain the pure JavaScript Number contract.
    if program.actions.is_empty() && program.keeps.is_empty() { return false; }
    program.functions.iter().any(|function| {
        let mut observes = false;
        ink_core::analysis::walk(&function.body, |expr| {
            if let Expr::Call(name, args) = expr {
                if name == "f32_bits" {
                    observes |= !matches!(args.as_slice(),
                        [Expr::Call(conversion, _)] if conversion == "f32_from_f64");
                }
            }
        });
        observes
    })
}

pub(super) struct Bridges<'a> {
    program: &'a Program,
    elisions: &'a BTreeSet<String>,
    sums: &'a Sums,
    conversions: BTreeMap<String, (String, String)>,
    conversion_bytes: usize,
    wrappers: String,
    functions: BTreeSet<usize>,
}

impl<'a> Bridges<'a> {
    /// Optional literal representation support. Unsupported ownership/recursive
    /// float shapes or exhausted schema/source budgets keep the old bit lane.
    pub fn prepare(program: &'a Program, elisions: &'a BTreeSet<String>, sums: &'a Sums) -> Option<Self> {
        let mut bridge=Self {program,elisions,sums,conversions:BTreeMap::new(),conversion_bytes:0,wrappers:String::new(),functions:BTreeSet::new()};
        for (index,f) in program.functions.iter().enumerate() {
            let params=(0..f.params.len()).map(|i|format!("a{i}")).collect::<Vec<_>>();
            let args=f.params.iter().zip(&params).map(|((_,ty),arg)|bridge.convert(ty,arg,true)).collect::<LangResult<Vec<_>>>().ok()?;
            let call=format!("__fn{index}({})",args.join(","));
            let result=bridge.convert(&f.result,&call,false).ok()?;
            if args==params && result==call {continue;}
            bridge.functions.insert(index);
            bridge.wrappers.push_str(&format!("function __stateFn{index}({}){{return {result};}}\n",params.join(",")));
            // Each conversion contributes once, even when many wrappers share it.
            if bridge.conversion_bytes + bridge.wrappers.len() > 262_144 {return None;}
        }
        if observes_stored_word(program) { return None; }
        Some(bridge)
    }

    pub fn source(&self) -> String {
        let size = self.conversion_bytes + self.wrappers.len();
        let mut source = String::with_capacity(size);
        for (_, code) in self.conversions.values() {
            source.push_str(code);
        }
        source.push_str(&self.wrappers);
        debug_assert_eq!(source.len(), size);
        source
    }

    pub fn functions(&self) -> BTreeSet<usize> {self.functions.clone()}

    fn convert(&mut self, ty: &Type, value: &str, native: bool) -> LangResult<String> {
        if !has_float(self.program,ty,&mut BTreeSet::new()) {return Ok(value.into());}
        if *ty==Type::F32 {return Ok(format!("{}({value})",if native {"__nfFromBits"}else{"__nfBits"}));}
        let key=serde_json::to_string(&(ty,native)).map_err(|e|e.to_string())?;
        if let Some((name,code))=self.conversions.get(&key) {
            if code.is_empty() {return Err("recursive state float bridge retains bit execution".into());}
            return Ok(format!("{name}({value})"));
        }
        if self.conversions.len()>=4096 {return Err("state float bridge schema limit".into());}
        let name=format!("__stateFloat{}",self.conversions.len());
        self.conversions.insert(key.clone(),(name.clone(),String::new()));
        let body=match ty {
            Type::Named(n)=>{
                let fields=self.program.records.get(n).ok_or("state float record")?.clone();
                if self.elisions.contains(n) {
                    self.convert(&fields[0].1,"value",native)?
                } else {
                    let fields=fields.iter().map(|(field,t)|Ok(format!("{}:{}",super::record_key(field),self.convert(t,&format!("value[{}]",quote(field)),native)?))).collect::<LangResult<Vec<_>>>()?;
                    format!("({{{}}})",fields.join(","))
                }
            }
            Type::List(t)|Type::Vector(t,_)=>format!("{}(value,item=>{})",match t.as_ref(){Type::F32|Type::F64=>"__mapFloats",Type::U32|Type::I32=>"__mapWords",_=>"__mapList"},self.convert(t,"item",native)?),
            Type::Option(t)=>format!("Object.hasOwn(value,'Some')?{{Some:{}}}:{{None:null}}",self.convert(t,"value.Some",native)?),
            Type::Result(a,b)=>{
                let schema=descriptor(ty,self.program,&mut BTreeSet::new())?;
                let view=self.sums.view(&schema,"value");
                let ok=self.convert(a,"branch.Ok",native)?;
                let err=self.convert(b,"branch.Err",native)?;
                let ok=self.sums.make(&schema,"Ok",&ok);
                let err=self.sums.make(&schema,"Err",&err);
                format!("(()=>{{const branch={view};return Object.hasOwn(branch,'Ok')?{ok}:{err};}})()")
            }
            // Converting an owned container would require a checked loan/move
            // bridge. Keep the established representation instead of copying or
            // mutating its private handle behind the ownership analysis.
            _=>return Err("owned state float bridge retains bit execution".into()),
        };
        let code = format!("function {name}(value){{return {body};}}\n");
        self.conversion_bytes += code.len();
        self.conversions.insert(key, (name.clone(), code));
        Ok(format!("{name}({value})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_conversions_count_once_and_wrappers_retain_the_source_budget() {
        let program = ink_core::syntax::parse(
            "module Shared;fn echo(xs:List<f32>)->List<f32>{return xs;}"
        ).unwrap();
        let helper = program.functions[0].clone();
        let sums = Sums::default();
        let elisions = BTreeSet::new();
        let prepare = |count: usize| {
            let mut p = program.clone();
            p.functions = (0..count).map(|i| {
                let mut f = helper.clone();
                f.name = format!("echo_{i}");
                f
            }).collect();
            Bridges::prepare(&p, &elisions, &sums).map(|b| (b.source(), b.conversions.len()))
        };
        let (source, conversions) = prepare(1800).unwrap();
        assert_eq!(conversions, 2);
        assert_eq!(source.matches("function __stateFn").count(), 1800);
        assert!(source.len() <= 262_144);
        assert!(prepare(4200).is_none());
    }
}
