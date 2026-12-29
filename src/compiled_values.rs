//! Literal private value boundaries. The checked source supplies every schema;
//! existing physical witnesses supply storage choices. No algorithm discovery.
use super::{descriptor, quote};
use ink_core::{
    syntax::{Expr,Function,Program, Type},
    LangResult,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The named records `root` can reach, by reference from any nested value.
/// A wire schema keeps only the records it visits, which is a subset of
/// these, so this gives it the same result without copying every record in
/// the program for each signature type.
fn reachable_records(root:&Value,named:&BTreeMap<String,Value>)->BTreeMap<String,Value> {
    let mut found=BTreeMap::new();
    let mut pending=vec![root];
    while let Some(value)=pending.pop() {
        match value {
            Value::Array(items)=>pending.extend(items),
            Value::Object(fields)=>{
                if fields.get("kind").and_then(Value::as_str)==Some("ref") {
                    if let Some((key,record))=fields.get("name").and_then(Value::as_str).and_then(|name|named.get_key_value(name)) {
                        if !found.contains_key(key) {
                            found.insert(key.clone(),record.clone());
                            pending.push(record);
                        }
                    }
                }
                pending.extend(fields.values());
            }
            _=>{}
        }
    }
    found
}

pub(super) fn require_capability(p:&Program,name:&str)->LangResult<()> {
    let function=p.functions.iter().find(|f|f.name==name).ok_or("immutable compiled value entry")?;
    let named=p.records.keys().map(|name|Ok((name.clone(),descriptor(&Type::Named(name.clone()),p,&mut BTreeSet::new())?)))
        .collect::<LangResult<BTreeMap<_,_>>>()?;
    for ty in function.params.iter().map(|(_,ty)|ty).chain([&function.result]) {
        if ink_core::local_collections::owned(ty,p) {return Err("immutable library endpoint has no compiled value ABI".into());}
        let logical=descriptor(ty,p,&mut BTreeSet::new())?;
        let records=reachable_records(&logical,&named);
        ink_abi::value_wire::Schema::new(logical,records)
            .map_err(|_|"immutable library endpoint has no compiled value ABI".to_string())?;
    }
    Ok(())
}

fn conjunction_guarantees(guard:Option<&Function>,params:&[(String,Type)],predicates:&[Vec<Expr>])->Vec<bool>{
    let fallback=vec![false;predicates.len()];
    let Some(guard)=guard.filter(|guard|guard.params==params)else{return fallback};
    let mut nodes=16384usize;let mut bytes=1_000_000usize;
    let mut key=|expression:&Expr|->Option<Vec<u8>>{
        nodes=nodes.checked_sub(ink_core::analysis::node_count(expression,nodes)?)?;
        let value=serde_json::to_vec(expression).ok()?;bytes=bytes.checked_sub(value.len())?;Some(value)
    };
    let mut pending=vec![&guard.body];let mut conjuncts=BTreeSet::new();let mut visits=0;
    while let Some(expression)=pending.pop(){
        visits+=1;if visits>4096{return fallback;}
        if let Expr::Binary(op,a,b)=expression{if op=="&&"{pending.push(a);pending.push(b);continue;}}
        let Some(value)=key(expression)else{return fallback};conjuncts.insert(value);
    }
    let mut established=vec![];
    for conditions in predicates{
        let mut found=!conditions.is_empty();
        for condition in conditions{
            let Some(value)=key(condition)else{return fallback};found&=conjuncts.contains(&value);
        }
        established.push(found);
    }
    established
}

/// The ordinary public carrier canonicalizes NaNs. A compiled handle
/// carrying a checked record must preserve its keys between libraries.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum F32Output {
    Native,
    CanonicalBits,
    CheckedBits,
}

impl F32Output {
    pub(super) fn word(self) -> &'static str {
        match self {
            Self::Native => "__nfBits(value)",
            Self::CanonicalBits => "__bits(__float(value))",
            Self::CheckedBits => "value>>>0",
        }
    }
}

struct Writers<'a> {
    limit: usize,
    elisions: &'a BTreeSet<String>,
    float_output: F32Output,
    sums:super::sum_layout::Sums,
    functions: BTreeMap<String, (String, String)>,
}
impl Writers<'_> {
    fn compile(&mut self, ty: &Value, named: &Value) -> LangResult<String> {
        if ty["kind"] == "ref" {
            return self.compile(
                &named[ty["name"].as_str().ok_or("private wire reference")?],
                named,
            );
        }
        let key = serde_json::to_string(ty).map_err(|e| e.to_string())?;
        if let Some((name, _)) = self.functions.get(&key) {
            return Ok(name.clone());
        }
        if self.functions.len() >= self.limit {
            return Err("private writer schema limit".into());
        }
        let name = format!("__privateWireWrite{}", self.functions.len());
        self.functions
            .insert(key.clone(), (name.clone(), String::new()));
        let body = match ty["kind"].as_str().ok_or("private writer kind")? {
            "unit" => String::new(),
            "bool" => "writer.byte(value?1:0);".into(),
            "u32" => "writer.word(value);".into(),
            "i32" => "writer.word(value>>>0);".into(),
            "u64" => "writer.wide(value);".into(),
            "f64" => "writer.wide(__dfBits(value));".into(),
            "f32" => format!("writer.word({});", self.float_output.word()),
            "int" => "writer.text(value.toString(),compact);".into(),
            "string" | "id" | "enum" => "writer.text(value,compact);".into(),
            "record" => {
                let mut out = String::new();
                let elided = ty["name"]
                    .as_str()
                    .is_some_and(|n| self.elisions.contains(n));
                let fields = ty["fields"].as_array().ok_or("private writer fields")?;
                if elided && fields.len() != 1 {
                    return Err("private writer record correspondence".into());
                }
                for field in fields {
                    let next = self.compile(&field["type"], named)?;
                    let value = if elided {
                        "value".into()
                    } else {
                        format!(
                            "value[{}]",
                            quote(field["name"].as_str().ok_or("private writer field")?)
                        )
                    };
                    out.push_str(&format!("{next}(writer,{value},compact);"));
                }
                out
            }
            "list" | "vector" => {
                let next = self.compile(&ty["element"], named)?;
                format!("writer.count(value.length);for(let i=0;i<value.length;i++){next}(writer,value[i],compact);")
            }
            "option" => {
                let next = self.compile(&ty["element"], named)?;
                format!("if(Object.hasOwn(value,'Some')){{writer.byte(1);{next}(writer,value.Some,compact);}}else{{writer.byte(0);}}")
            }
            "result" => {
                if self.sums.selected(ty){
                    let leaves=super::sum_layout::Sums::leaves(ty);let count=leaves.len()-1;let mut cases=String::new();
                    for (i,leaf) in leaves.iter().enumerate(){let next=self.compile(leaf,named)?;let levels=if i<count{i+1}else{count};
                        let mut body=format!("writer.byte({});{next}(writer,value.payload,compact);",if i<count{0}else{1});
                        for _ in 1..levels{body=format!("writer.byte(1);{{const frame=writer.openFrame();{body}writer.closeFrame(frame);}}");}
                        cases.push_str(&format!("case {i}:{{{body}break;}}"));
                    }
                    format!("switch(value.tag){{{cases}default:throw Error('private sum tag');}}")
                }else{let ok=self.compile(&ty["ok"],named)?;let err=self.compile(&ty["error"],named)?;
                    format!("if(Object.hasOwn(value,'Ok')){{writer.byte(0);{ok}(writer,value.Ok,compact);}}else{{writer.byte(1);{err}(writer,value.Err,compact);}}")}
            }
            _ => return Err("unsupported private writer type".into()),
        };
        self.functions.insert(
            key,
            (
                name.clone(),
                format!("function {name}(writer,value,compact){{const frame=writer.openFrame();{body}writer.closeFrame(frame);}}\n"),
            ),
        );
        Ok(name)
    }
}
pub(super) fn emit(
    p: &Program,
    elisions: &BTreeSet<String>,
    float_output: F32Output,
    sums:&super::sum_layout::Sums,
    boundaries:&[ink_core::physical::BoundaryReader],
    contract:&serde_json::Value,
    named: &BTreeMap<String, Value>,
) -> LangResult<String> {
    let native_f32 = float_output == F32Output::Native;
    let limit = super::schema_allowance(p);
    let mut capture = super::value_capture::Captures::new(limit, elisions, native_f32).with_sums(sums);
    let mut constructors=super::constructors::Constructors::new(limit, elisions,sums);
    let mut reductions=super::value_reduce::Reductions::new(limit, elisions,sums,float_output);
    let mut read = super::wire_values::WireValues::private(p, elisions, native_f32).with_sums(sums);
    let mut owned = super::owned_values::OwnedValues::private(p, elisions, float_output).with_sums(sums).with_namespace("__compiledOwnedValue");
    let mut destination = super::owned_values::OwnedValues::private(p, elisions, float_output).with_sums(sums).with_public_numbers().with_namespace("__destinationOwnedValue");
    let mut write = Writers {
        limit,
        elisions,
        float_output,
        sums:sums.clone(),
        functions: BTreeMap::new(),
    };
    let mut roots = BTreeMap::<String, String>::new();
    // A policy belongs to the actual source type in this checked module, not
    // a hash supplied at the ABI. Reader variants share that same private key.
    let mut policies = BTreeMap::<String, String>::new();
    // Exact private declaration literals share syntax only. A factory returns
    // a fresh object lazily, preserving ownership and avoiding a retained pool.
    let mut named_groups = BTreeMap::<String, (String, String)>::new();
    let mut definitions = String::new();
    let mut entries = vec![];
    let mut small_destination = false;
    let mut small_structured = false;
    let mut schemas = BTreeMap::<String, Option<Value>>::new();
    for (index, f) in p.functions.iter().enumerate() {
        if ink_core::local_collections::owned(&f.result, p)
            || f.params
                .iter()
                .any(|(_, t)| ink_core::local_collections::owned(t, p))
        {
            continue;
        }
        let portable=boundaries.iter().any(|b|b.function==f.name&&b.format==ink_core::physical::BoundaryFormat::Portable);
        let compact=boundaries.iter().any(|b|b.function==f.name&&b.format==ink_core::physical::BoundaryFormat::Compact);
        let mut codecs = vec![];
        let mut supported = true;
        for ty in f.params.iter().map(|(_, t)| t).chain([&f.result]) {
            // Most parameter types have already been seen. Resolve an existing
            // codec before touching its full recursive descriptor. Different
            // boundary policies share only the checked source schema.
            let type_key = serde_json::to_string(ty).map_err(|e| e.to_string())?;
            let key = format!("{type_key}:{portable}:{compact}");
            if let Some(name) = roots.get(&key) {
                codecs.push(name.clone());
                continue;
            }
            let schema = match schemas.entry(type_key.clone()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let logical = descriptor(ty, p, &mut BTreeSet::new())?;
                    let records = reachable_records(&logical, named);
                    entry.insert(ink_abi::value_wire::Schema::new(logical, records)
                        .ok()
                        .map(|schema| schema.descriptor()))
                }
            };
            let Some(schema) = schema.as_ref() else {
                supported = false;
                break;
            };
            let next_policy = policies.len();
            let policy = policies.entry(type_key)
                .or_insert_with(|| format!("__compiledPolicy{next_policy}"));
            let reader = read.for_schema(schema)?;
            let writer = write.compile(&schema["root"], &schema["named"])?;
            let copy = owned.for_type(ty)?;
            let name = format!("__compiledCodec{}", roots.len());
            // Factories remain lazy so unused exported value boundaries do not
            // eagerly construct recursive codecs at module initialization.
            let capture_name = capture.compile(&schema["root"], &schema["named"])?;
            let constructor_root=constructors.compile(&schema["root"],&schema["named"],&mut capture)?;
            let reduction_root=reductions.compile(&schema["root"],&schema["named"])?;
            let named_json = serde_json::to_string(&schema["named"]).map_err(|e|e.to_string())?;
            let group = if let Some((symbol,_)) = named_groups.get(&named_json) {symbol.clone()} else {
                let symbol=format!("__compiledNamed{}",named_groups.len());
                named_groups.insert(named_json.clone(),(symbol.clone(),format!("function {symbol}(){{return {named_json};}}\n")));
                symbol
            };
            let schema_literal=format!("{{{}}}",schema.as_object().ok_or("compiled schema object")?.iter().map(|(key,value)|{
                format!("{}:{}",quote(key),if key=="named" {format!("{group}()")}else{value.to_string()})
            }).collect::<Vec<_>>().join(","));
            definitions.push_str(&format!("let {name}Value;function {name}(){{return {name}Value??=__compiledCodec({schema_literal},{capture_name},{reader},{writer},{copy},{constructor_root},{reduction_root},__reduceValue{reduction_root},{portable},{compact},{policy}());}}\n"));
            roots.insert(key, name.clone());
            codecs.push(name);
        }
        if !supported {
            if portable||compact {return Err("selected boundary reader has no supported wire schema".into());}
            continue;
        }
        let result = codecs.pop().ok_or("compiled result codec")?;
        let args_read = if contract["functions"][&f.name]["unsupported"].is_null() {
            read.for_arguments_schema(&contract["functions"][&f.name]["arguments"])?
        } else {
            if portable||compact {return Err("selected boundary reader has no supported argument schema".into());}
            "null".into()
        };
        let mut predicates=Vec::new();let mut needs_invariants=Vec::new();let mut parameter_predicates=Vec::new();
        for (name,ty) in &f.params {
            let guards=ink_core::contracts::values::predicates(p,ty,Expr::Var(name.clone()))?;
            needs_invariants.push(!guards.is_empty());predicates.extend(guards.clone());parameter_predicates.push(guards);
        }
        let expected=predicates.iter().rev().cloned().fold(Expr::Bool(true),|rest,e|Expr::Binary("&&".into(),Box::new(e),Box::new(rest)));
        // Only exact source-derived type guards may consume a handle's checked
        // value guarantee. Additional declared requires clauses still execute.
        let only_type_guards=!predicates.is_empty()&&p.contracts.precondition_checks.get(&f.name)
            .and_then(|name|ink_core::declarations::function(p, name))
            .is_some_and(|guard|guard.params==f.params&&guard.body==expected);
        // A successful extra guard may establish a type predicate only when
        // that actual predicate is a required whole conjunction operand. Raw
        // validators/guard callbacks do not gain facts from their type labels.
        let guard=p.contracts.precondition_checks.get(&f.name).and_then(|name|ink_core::declarations::function(p, name));
        let establishes=conjunction_guarantees(guard,&f.params,&parameter_predicates);
        let into = if let Type::List(inner)=&f.result {
            let copy=destination.for_type(inner)?;
            let small = f.params.len() <= PREPARED_SLOTS.len() && guard.is_none();
            small_destination |= small;
            let direct=if matches!(inner.as_ref(),Type::Bool|Type::Unit|Type::U32|Type::I32|Type::U64|Type::F32|Type::F64|Type::Int|Type::String){
                format!("__into{index}")
            } else {
                small_structured |= small;
                "null".into()
            };
            format!("{{copy:{copy},direct:{direct}}}")
        }else{"null".into()};
        entries.push(format!(
            "[{},{{index:{index},params:[{}],result:{result},destination:{into},arguments:{args_read},argumentCodecs:[null,null],boundaryReaders:[{portable},{compact}],onlyTypeGuards:{only_type_guards},needsInvariants:{},establishesInvariants:{},precondition:{}}}]",
            quote(&f.name),
            codecs.join(","),
            serde_json::to_string(&needs_invariants).map_err(|e|e.to_string())?,
            serde_json::to_string(&establishes).map_err(|e|e.to_string())?,
            p.contracts
                .precondition_checks
                .get(&f.name)
                .and_then(|name| ink_core::declarations::resolve(p, name).map(|(i, _)| i))
                .map(|i| i.to_string())
                .unwrap_or("null".into())
        ));
    }
    let mut source = capture.source()
        + &read.source()
        + &owned.source();
    for policy in policies.values() {
        source += &format!("let {policy}Value;function {policy}(){{return {policy}Value??=Object.freeze({{}});}}\n");
    }
    // Helper namespaces are symbols, never replacements inside quoted source
    // field/type names or schema literals.
    source += &destination.source();
    source += &write
        .functions
        .values()
        .map(|(_, s)| s.as_str())
        .collect::<String>();
    source += include_str!("compiled_values.mjs");
    source += &constructors.source();
    source += &reductions.source();
    source += &named_groups.values().map(|(_,code)|code.as_str()).collect::<String>();
    source += &definitions;
    source += &format!(
        "const __compiledEntries=new Map([{}]);\n",
        entries.join(",")
    );
    source += r#"
export const compiledValues=Object.freeze(Object.fromEntries([...__compiledEntries].map(([name,entry])=>[name,Object.freeze({get params(){return Object.freeze(entry.params.map(codec=>codec()));},get result(){return entry.result();}})])));
function __compiledValidate(entry,owned){
 const values=owned.map(v=>v.value);
 const established=entry.onlyTypeGuards&&entry.needsInvariants.every((needed,i)=>!needed||owned[i].guaranteed);
 if(entry.precondition!==null&&!established){
  if(__implementations[entry.precondition](...values)!==true)throw Error('contract precondition failed');
  for(let i=0;i<owned.length;i++)if(entry.establishesInvariants[i])owned[i].guaranteed=true;
 }
 return values;
}
export function callCompiled(name,args){
 const entry=__compiledEntries.get(name);
 if(!entry||!Array.isArray(args)||args.length!==entry.params.length)throw Error('unsupported compiled call');
 const owned=entry.params.map((codec,i)=>__compiledTypedEntry(args[i],codec())),values=__compiledValidate(entry,owned);
 // Checked source outputs satisfy their declared value interfaces. Private
 // handles expose only detached copies and never retain mutable host inputs.
 return __compiledResult(entry.result(),__implementations[entry.index](...values));
}

// Explicit sealed-value partial application. Each token owns a bounded set of
// lexical caches; no mutable host object, global memo table or error is retained.
class __PreparedToken{
 #entry;
 constructor(entry){this.#entry=entry;Object.freeze(this);}
 static entry(token){return token!==null&&typeof token==='object'&&#entry in token?token.#entry:undefined;}
}
Object.setPrototypeOf(__PreparedToken.prototype,null);delete __PreparedToken.prototype.constructor;Object.freeze(__PreparedToken.prototype);
export function prepareCompiled(name,bindings){
 const entry=__compiledEntries.get(name);
 if(!entry||!Array.isArray(bindings)||bindings.length>entry.params.length)throw Error('unsupported prepared compiled call');
 const captured=new Array(entry.params.length),fixed=new Array(entry.params.length).fill(false);
 for(const binding of bindings){
  if(!Array.isArray(binding)||binding.length!==2)throw Error('prepared compiled binding');
  const [index,handle]=binding;
  if(!Number.isInteger(index)||index<0||index>=fixed.length||fixed[index])throw Error('prepared compiled parameter');
  captured[index]=__compiledTypedEntry(handle,entry.params[index]());fixed[index]=true;
 }
 const remaining=[];for(let i=0;i<fixed.length;i++)if(!fixed[i])remaining.push(i);
 const factory=__preparedFactories.get(entry.index);
 const run=factory?factory(fixed):__implementations[entry.index];
 return new __PreparedToken({entry,captured,remaining,run});
}
export function callPreparedCompiled(token,args){
 const prepared=__PreparedToken.entry(token);
 if(!prepared||!Array.isArray(args)||args.length!==prepared.remaining.length)throw Error('invalid prepared compiled call');
 const {entry,captured,remaining,run}=prepared,owned=captured.slice();
 for(let i=0;i<remaining.length;i++){const at=remaining[i];owned[at]=__compiledTypedEntry(args[i],entry.params[at]());}
 const values=__compiledValidate(entry,owned);
 return __compiledResult(entry.result(),run(...values));
}
// The caller owns sufficiently large, disjoint destination storage. This is
// the trusted Into ABI, not a bounded wire/materialization operation. Private
// retained containers never escape: structured elements are deeply detached.
const __destinationBudget=Object.freeze({remaining:Infinity,enter(){},text(){}});
export function callPreparedCompiledInto(token,args,destination){
 const prepared=__PreparedToken.entry(token);
 if(!prepared||!prepared.entry.destination||!Array.isArray(args)||args.length!==prepared.remaining.length)throw Error('invalid prepared compiled destination call');
"#;
    // Keep modules without eligible signatures unchanged. All per-invocation
    // eligibility checks remain necessary for modules with mixed signatures.
    if small_destination {
        emit_small_destination(&mut source, small_structured);
    }
    source += r#" const {entry,captured,remaining,run}=prepared,owned=captured.slice();
 for(let i=0;i<remaining.length;i++){const at=remaining[i];owned[at]=__compiledTypedEntry(args[i],entry.params[at]());}
 const values=__compiledValidate(entry,owned),into=entry.destination;
 // Ordinary scalar-list bodies can write the terminal stage directly. A
 // residual body keeps its lexical caches and copies only its final elements.
 if(into.direct&&run===__implementations[entry.index])return into.direct(...values,destination);
"#;
    if small_structured {
        source += r#" return __copyPreparedList(run(...values),into,destination);
}
function __copyPreparedList(result,into,destination){
 const n=result.length;
"#;
    } else {
        source += " const result=run(...values),n=result.length;\n";
    }
    source += r#" for(let i=0;i<n;i++)destination[i]=into.copy(result[i],__destinationBudget,0);
 return n;
}
"#;
    Ok(source)
}

// Fixed upper bound on emitted adapter code per module. Each changing
// parameter consumes the next handle exactly once. Stop at the actual arity
// so that no getter or codec for a later parameter runs.
const PREPARED_SLOTS: [&str; 4] = ["a0", "a1", "a2", "a3"];

fn emit_small_destination(source: &mut String, structured: bool) {
    use std::fmt::Write;

    *source += " {\n  const {entry,captured,remaining,run}=prepared,into=entry.destination;\n";
    // Keep the scalar-only adapter unchanged. Small structured lists share
    // its argument handling, never the scalar terminal writer.
    let direct_guard = if structured {
        *source += r#"  // Read dynamic slots once, in order. Only the argument vectors are
  // elided here. Structured results still need full detachment.
"#;
        ""
    } else {
        *source += r#"  // A direct, unguarded destination already has all the information it
  // needs in the sealed entries. Read dynamic slots once in source order.
  // No transient arrays, shared scratch or cached host argument containers.
"#;
        "into.direct&&"
    };
    let limit = PREPARED_SLOTS.len();
    *source += "  const nparams=captured.length;\n";
    writeln!(source, "  if(nparams<={limit}&&entry.precondition===null&&{direct_guard}run===__implementations[entry.index]){{").unwrap();
    for n in 0..=limit {
        if n == 1 {
            *source += "   let next=0;\n";
        }
        if n > 0 {
            let i = n - 1;
            let slot = PREPARED_SLOTS[i];
            let next = if n == limit { "next" } else { "next++" };
            writeln!(source, "   const {slot}=(next<remaining.length&&remaining[next]==={i}?__compiledTypedEntry(args[{next}],entry.params[{i}]()):captured[{i}]).value;").unwrap();
        }
        *source += "   ";
        if n < limit {
            write!(source, "if(nparams==={n})").unwrap();
        }
        let args = PREPARED_SLOTS[..n].join(",");
        let comma = if n == 0 { "" } else { "," };
        let direct = format!("into.direct({args}{comma}destination)");
        if structured {
            writeln!(
                source,
                "return into.direct?{direct}:__copyPreparedList(run({args}),into,destination);"
            )
            .unwrap();
        } else {
            writeln!(source, "return {direct};").unwrap();
        }
    }
    *source += "  }\n }\n";
}
