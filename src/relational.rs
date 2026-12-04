//! Optional literal controller for checked private scalar record indexes.
use ink_core::{
    core::CheckedModule,
    maintained_relations::{CheckedRelations, Site},
    syntax::Type,
    LangResult,
};
use std::{collections::BTreeMap, fmt::Write};
fn encode(ty: &Type, place: &str, p: &ink_core::syntax::Program) -> LangResult<String> {
    Ok(match ty {
        Type::U64 | Type::Bool => place.into(),
        Type::U32 => format!("BigInt({place})"),
        Type::I32 => format!("BigInt.asUintN(32,BigInt({place}))"),
        Type::Unit => "__node(0,[])".into(),
        Type::Named(n) if p.records.contains_key(n) => format!(
            "__node(0,[{}])",
            p.records[n]
                .iter()
                .map(|(f, t)| encode(t, &format!("{place}[{}]", super::quote(f)), p))
                .collect::<LangResult<Vec<_>>>()?
                .join(",")
        ),
        _ => return Err("JavaScript relational scalar source codec".into()),
    })
}
fn once(s: &mut String, old: &str, new: &str) -> LangResult<()> {
    if s.matches(old).count() != 1 {
        return Err("JavaScript relational runtime hook mismatch".into());
    }
    *s = s.replacen(old, new, 1);
    Ok(())
}
pub(crate) fn install(
    module: &CheckedModule,
    checked: &CheckedRelations,
    s: &mut String,
) -> LangResult<()> {
    checked.require_module(module)?;
    let p = module.program();
    if checked.package().joins.iter().any(|j| j.site != Site::Keep) {
        return Err("JavaScript relational query sites are not implemented".into());
    }
    let mut projections = String::new();
    for n in &checked.package().projections {
        let root = p
            .states
            .iter()
            .position(|r| r.name == n.table)
            .ok_or("JavaScript relational root")?;
        let Type::Table(_, row) = &p.states[root].ty else {
            return Err("JavaScript relational table".into());
        };
        writeln!(
            projections,
            "{{root:{root},project:(key,row)=>f_{}(key,{}),active:f_{},group:f_{}}},",
            n.project,
            encode(row, "row", p)?,
            n.active,
            n.group
        )
        .unwrap();
    }
    let joins = checked
        .package()
        .joins
        .iter()
        .map(|j| format!("{{left:{},right:{},pair:f_{}}}", j.left, j.right, j.pair))
        .collect::<Vec<_>>()
        .join(",");
    let literal = super::definition_literal::lower(checked.definition(), &BTreeMap::new())?;
    if literal.len() > 1_000_000 {
        return Err("JavaScript relational callback source bound".into());
    }
    let support=format!("const __relationPolicy=(()=>{{{literal}return {{projections:[{projections}],joins:[{joins}]}};}})();\n{}\n",include_str!("relational.mjs"));
    // All substitutions name compiler-owned runtime hooks. No schema, quoted
    // source field/type name, or source-derived callback body is text rewritten.
    once(
        s,
        "function __writeCell(rt,index,key,next,prior){",
        "function __writeCell(rt,index,key,next,prior){\n __relationWrite(rt,index,key,next);",
    )?;
    once(s,"const [index,key,present,value]=rt.undo[i];const table=rt.tables[index];","const [index,key,present,value]=rt.undo[i];if(index===-1){key();continue;}const table=rt.tables[index];")?;
    once(
        s,
        "rt.busy=true;rt.cellMode=a.singleCell&&!rt.host;",
        "rt.relationAction=true;rt.busy=true;rt.cellMode=false;",
    )?;
    once(
        s,
        "const successful=rt.actionSuccessful,single=rt.cellMode;",
        "rt.relationAction=false;const successful=rt.actionSuccessful,single=rt.cellMode;",
    )?;
    once(
        s,
        "for(const a of actionMap.values())if(__statePreflightFactories[a.index]){",
        "for(const a of actionMap.values())if(false){",
    )?;
    once(s,"return (__statePreflightFactories[a.index]||__stateBoundFactories[a.index])(run,a,inputs,a.output,resultOnly,rt,begin,complete,abort,end);","return __stateBoundFactories[a.index](run,a,inputs,a.output,resultOnly,rt,begin,complete,abort,end);")?;
    // Explicit restore and validated worker installation invalidate this private cache.
    let hook = "rt.activeViewRoots=candidate.activeViewRoots;";
    if s.matches(hook).count() != 2 {
        return Err("JavaScript relational restore hook mismatch".into());
    }
    *s = s.replace(hook, &format!("{hook}rt.relationCache=undefined;"));
    for (i, j) in checked.package().joins.iter().enumerate() {
        let keep = p
            .keeps
            .iter()
            .position(|k| k.name == j.name)
            .ok_or("JavaScript relational keep")?;
        once(s,&format!("function __keep{keep}(ctx,rt){{return __cachedKeep(ctx,rt,{keep},__computeKeep{keep});}}"),&format!("function __keep{keep}(ctx,rt){{return __relationRead(rt,{i});}}"))?;
    }
    s.insert_str(0, &support);
    Ok(())
}
