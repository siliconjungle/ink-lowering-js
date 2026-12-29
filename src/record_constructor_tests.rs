use super::super::*;
use std::{fs, process::Command, sync::atomic::{AtomicUsize,Ordering}};
static NEXT:AtomicUsize=AtomicUsize::new(0);

#[test]
fn shared_record_masks_keep_order_across_word_boundaries_and_reordered_fields(){
 let fields=(0..96).map(|i|format!("f{i}:u32")).collect::<Vec<_>>().join(",");
 for reverse in [false,true]{
  let order=if reverse{(0..96).rev().collect::<Vec<_>>()}else{(0..96).collect::<Vec<_>>()};
  let changed=[0,31,32,63,64,95];
  let values=order.iter().enumerate().map(|(position,index)|format!("f{index}:{}",if changed.contains(&position){"y.value".to_string()}else{format!("x.f{index}")})).collect::<Vec<_>>().join(",");
  let source=format!("module masks;record R{{{fields},}}record Y{{value:u32,}}fn update(x:R,y:Y)->R{{return R{{{values},}};}}");
  let old=emit(&source,false);let shared=emit(&source,true);
  assert!(shared.javascript.contains("function __recordConstruct0("));
  node(&[("old.mjs",&old.javascript),("new.mjs",&shared.javascript),("order.json",&serde_json::to_string(&order).unwrap())],r#"
import assert from 'node:assert/strict';import fs from 'node:fs';
import * as old from './old.mjs';import * as shared from './new.mjs';
const order=JSON.parse(fs.readFileSync(new URL('./order.json',import.meta.url)));
const changed=new Set([0,31,32,63,64,95]);
for(const api of [old,shared]){
 const x={},y={},seen=[];let value=0;
 for(const [position,index]of order.entries())Object.defineProperty(x,`f${index}`,{get(){assert.ok(!changed.has(position),'overridden field read');seen.push(`f${index}`);return index;}});
 Object.defineProperty(y,'value',{get(){seen.push('override');return value++;}});
 const result=api.functions.update(x,y);
 assert.deepEqual(seen,order.map((index,position)=>changed.has(position)?'override':`f${index}`));
 let expected=0;for(const[position,index]of order.entries())assert.equal(result[`f${index}`],changed.has(position)?expected++:index);
 assert.equal(expected,6);
}
"#);
 }
}

fn emit(source:&str,shared:bool)->Emission{
 let module=CheckedModule::from_source(ink_core::syntax::parse(source).unwrap()).unwrap();
 lower_with_layout_inner(&module,None,&BTreeSet::new(),&[],&[],None,&[],shared,&BTreeMap::new(),Exports::module(MetadataEncoding::Literal)).unwrap()
}
fn node(files:&[(&str,&str)],script:&str){
 let root=std::env::temp_dir().join(format!("ink-record-constructors-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
 fs::create_dir_all(&root).unwrap();for(name,body)in files{fs::write(root.join(name),body).unwrap();}
 fs::write(root.join("check.mjs"),script).unwrap();
 let result=Command::new("node").arg(root.join("check.mjs")).output().unwrap();
 assert!(result.status.success(),"{}\n{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
 fs::remove_dir_all(root).unwrap();
}

#[test]
fn static_record_keys_keep_index_order_escaped_names_and_own_data_properties() {
    // The lower-level key writer also receives schema labels. Exercise names
    // beyond Ink's bare identifier syntax, including canonical array indexes.
    let fields = [
        "plain", "10", "2", "01", "0", "4294967295", "4294967294", "-0",
        "1e3", "constructor", "__proto__", "prototype", "toString", "class", "",
        "comma,:]", "quote\"\\\n", "雪", "__proto__suffix",
    ].map(String::from);
    let names = serde_json::to_string(&fields).unwrap();
    let locals = (0..fields.len()).map(|i| format!("v{i}")).collect::<Vec<_>>();
    let literal = fields.iter().zip(&locals)
        .map(|(key,local)| format!("{}:{local}",record_key(key)))
        .collect::<Vec<_>>().join(",");
    let expression = format!("({{{literal}}})");
    assert_eq!(record_literal_fields(&expression,&fields),Some(locals));
    assert_eq!(record_literal_fields("({\"x\":v1,})",&["x".into()]),None);
    assert_eq!(record_literal_fields("({\"x\":v1.y})",&["x".into()]),None);
    let entries = fields.iter().enumerate()
        .map(|(i,key)|format!("{}:read({i})",record_key(key)))
        .collect::<Vec<_>>().join(",");
    assert!(entries.starts_with(r#""plain":read(0),"10":read(1),"2":read(2)"#));
    assert_eq!(entries.matches(r#"["__proto__"]:"#).count(),1);
    assert!(!entries.contains(r#"["constructor"]:"#));
    let module = format!("export const names={names}; export function make(read){{return {{{entries}}};}}");
    node(&[("keys.mjs",&module)],r#"
import assert from 'node:assert/strict';
import {names,make} from './keys.mjs';
const values=names.map(key=>({key})),seen=[];
const actual=make(i=>{seen.push(names[i]);return values[i];});
const expected=Object.fromEntries(names.map((key,i)=>[key,values[i]]));
assert.deepEqual(seen,names);
assert.equal(Object.getPrototypeOf(actual),Object.prototype);
assert.deepEqual(Reflect.ownKeys(actual),Reflect.ownKeys(expected));
assert.deepEqual(Object.keys(actual).slice(0,4),['0','2','10','4294967294']);
for(const [i,key] of names.entries()){
  assert.equal(actual[key],values[i]);
  assert.deepEqual(Object.getOwnPropertyDescriptor(actual,key),
    {value:values[i],enumerable:true,configurable:true,writable:true});
}
"#);
}

#[test]
fn static_record_keys_preserve_spread_reads_and_proto_in_both_emitters() {
    let source = r#"module labels;
record R{stamp:u32,constructor:u32,__proto__:u32,toString:u32,prototype:u32,hasOwnProperty:u32,}
fn patch(x:R,y:R)->R{return R{..x,stamp:y.stamp};}"#;
    let ordinary = emit(source,false);
    let shared = emit(source,true);
    assert!(ordinary.javascript.contains(r#""constructor":v"#));
    assert!(shared.javascript.contains(r#""constructor":(mask"#));
    for js in [&ordinary.javascript,&shared.javascript] {
        assert!(js.contains(r#"["__proto__"]:"#));
        assert!(!js.contains(r#"["constructor"]:"#));
    }
    node(&[("ordinary.mjs",&ordinary.javascript),("shared.mjs",&shared.javascript)],r#"
import assert from 'node:assert/strict';
import * as ordinary from './ordinary.mjs';
import * as shared from './shared.mjs';
const names=['stamp','constructor','__proto__','toString','prototype','hasOwnProperty'];
for(const api of [ordinary,shared]){
  const seen=[],base={},over={};
  Object.defineProperty(over,'stamp',{get(){seen.push('override');return 99;}});
  Object.defineProperty(base,'stamp',{get(){throw Error('shadowed field read');}});
  for(let i=1;i<names.length;i++)Object.defineProperty(base,names[i],
    {get(){seen.push(names[i]);return i;}});
  const result=api.functions.patch(base,over);
  assert.deepEqual(seen,['override',...names.slice(1)]);
  assert.equal(Object.getPrototypeOf(result),Object.prototype);
  assert.deepEqual(Reflect.ownKeys(result),names);
  for(const [i,name] of names.entries())assert.deepEqual(Object.getOwnPropertyDescriptor(result,name),
    {value:i||99,writable:true,enumerable:true,configurable:true});
}
"#);
}

#[test]
fn shared_record_construction_keeps_getter_order_unknown_fields_prototypes_and_retries(){
 let source="module records;record R{a:u32,b:u32,__proto__:u32,c:u32,d:u32,e:u32,f:u32,g:u32,}fn update(x:R,y:R)->R{return R{a:x.a,b:x.b,__proto__:x.__proto__,c:y.c,d:x.d,e:x.e,f:x.f,g:x.g};}";
 let old=emit(source,false);let new=emit(source,true);
 assert!(new.javascript.contains("function __recordConstruct0("));
 let checked=CheckedModule::from_source(ink_core::syntax::parse(source).unwrap()).unwrap();
 assert_eq!(lower(&checked).unwrap().javascript,old.javascript,"already-supported modules keep their original emission");
 node(&[("old.mjs",&old.javascript),("new.mjs",&new.javascript)],r#"
import assert from 'node:assert/strict';
import * as old from './old.mjs';import * as shared from './new.mjs';
for(const api of [old,shared]){
 const seen=[],x={},y={};let d=4,fail=true;const error=new Error('field failure');
 for(const name of ['a','b','__proto__','d','e','f','g'])Object.defineProperty(x,name,{enumerable:true,get(){seen.push(name);return name==='__proto__'?313:name==='d'?d:5;}});
 Object.defineProperty(x,'c',{get(){throw Error('overridden source field must not be read');}});
 Object.defineProperty(x,'extra',{get(){throw Error('unknown field must not be read');}});
 Object.defineProperty(y,'c',{get(){seen.push('override');if(fail)throw error;d=99;return 7;}});
 assert.throws(()=>api.functions.update(x,y),e=>e===error);
 assert.deepEqual(seen,['a','b','__proto__','override']);
 fail=false;seen.length=0;const result=api.functions.update(x,y);
 assert.deepEqual(seen,['a','b','__proto__','override','d','e','f','g']);
 assert.equal(result.d,99);assert.equal(result.__proto__,313);
 assert.equal(Object.getPrototypeOf(result),Object.prototype);
 assert.deepEqual(Object.keys(result),['a','b','__proto__','c','d','e','f','g']);
}
"#);
}

#[test]
fn float_record_construction_keeps_exact_words_and_tag_getter_demand_in_all_carriers(){
 let words=[0u32,0x80000000,1,0x80000001,0x007fffff,0x00800000,0x3f800001,0xbf800001,0x7f7fffff,0xff7fffff,0x7f800000,0xff800000,0x7fc00000,0x7fc00000,0x7fc00000];
 for mode in ["borrowed","captured","bits"]{
  let mut source="module floats;record R{a:f32,b:f32,c:f32,d:f32,e:f32,f:f32,g:f32,h:f32,}fn update(x:R,y:R)->R{return R{a:x.a,b:x.b,c:y.c,d:x.d,e:x.e,f:x.f,g:x.g,h:x.h};}".to_string();
  if mode!="borrowed"{source.push_str("state Count:u32=0;");}
  if mode=="bits"{source.push_str("fn owned(x:Buffer<f32>)->Buffer<f32>{return x;}");}
  let checked=CheckedModule::from_source(ink_core::syntax::parse(&source).unwrap()).unwrap();
  let old=emit(&source,false);let new=emit(&source,true);assert!(new.javascript.contains("function __recordConstruct0("),"{mode}");
  let function=checked.program().functions.iter().find(|f|f.name=="update").unwrap();let mut cases=vec![];
  for i in 0..words.len(){
   let record=|offset:usize|['a','b','c','d','e','f','g','h'].iter().enumerate().map(|(j,n)|(n.to_string(),json!({"F32Bits":words[(i+j+offset)%words.len()]}))).collect::<serde_json::Map<_,_>>();
   let args=vec![Value::Object(record(0)),Value::Object(record(4))];
   let values=args.iter().zip(&function.params).map(|(v,(_,t))|ink_core::eval::Value::from_program_json(v,t,checked.program()).unwrap()).collect();
   let ink_core::eval::Value::Record(_,result)=ink_core::eval::call(checked.program(),"update",values,&mut 100000).unwrap()else{panic!("record expected")};
   let expected:serde_json::Map<_,_>=result.into_iter().map(|(name,v)|{let ink_core::eval::Value::F32(bits)=v else{panic!("f32 expected")};(name,json!(bits))}).collect();
   cases.push(json!({"args":args,"expected":expected}));
  }
  node(&[("old.mjs",&old.javascript),("new.mjs",&new.javascript),("cases.json",&serde_json::to_string(&cases).unwrap())],r#"
import assert from 'node:assert/strict';import fs from 'node:fs';
import * as old from './old.mjs';import * as shared from './new.mjs';
const cases=JSON.parse(fs.readFileSync(new URL('./cases.json',import.meta.url)));
const bits=x=>{if(x&&typeof x==='object'&&Object.hasOwn(x,'F32Bits'))return Number(x.F32Bits);const b=new DataView(new ArrayBuffer(4));b.setFloat32(0,x,true);return b.getUint32(0,true);};
for(const c of cases){const results=[];for(const api of [old,shared]){
 const reads=[];const args=c.args.map((record,i)=>Object.fromEntries(Object.entries(record).map(([key,tag])=>[key,tag])));
 for(const [i,record]of args.entries())for(const key of Object.keys(record)){
  const tag=record[key],wrapped={};Object.defineProperty(wrapped,'F32Bits',{enumerable:true,get(){reads.push(`${i}.${key}.bits`);return tag.F32Bits;}});
  Object.defineProperty(record,key,{enumerable:true,get(){reads.push(`${i}.${key}`);return wrapped;}});
 }
 const output=api.functions.update(...args);const actual=Object.fromEntries(Object.entries(output).map(([key,value])=>[key,bits(value)]));
 assert.deepEqual(actual,c.expected);results.push(reads);
}assert.deepEqual(results[0],results[1],'record or NaN-tag getter demand changed');}
"#);
 }
}

#[test]
fn scoped_record_overrides_materialize_loop_results_without_leaking_locals(){
 let mut source="module loops;record P{a:u32,b:u32,}record R{a:P,b:P,c:P,d:P,e:P,f:P,g:P,h:P,}".to_string();
 source.push_str("fn update(x:R,n:u32)->R{return R{a:x.a,b:x.b,c:repeat_until(n,P{a:1,b:2},fn(p)=>false,fn(i)=>fn(p)=>P{a:p.a+i,b:p.b+1}),d:x.d,e:x.e,f:repeat_until(n,P{a:7,b:9},fn(p)=>false,fn(i)=>fn(p)=>P{a:p.a+1,b:p.b+i}),g:x.g,h:x.h};}");
 let old=emit(&source,false);let new=emit(&source,true);assert!(new.javascript.contains("function __recordConstruct0("));
 node(&[("old.mjs",&old.javascript),("new.mjs",&new.javascript)],r#"
import assert from 'node:assert/strict';import * as old from './old.mjs';import * as shared from './new.mjs';
for(let n=0;n<9;n++){const input=Object.fromEntries('abcdefgh'.split('').map((key,i)=>[key,{a:i,b:i+1}]));assert.deepEqual(shared.functions.update(input,n),old.functions.update(input,n));}
"#);
}

#[test]
fn repeated_record_construction_exceeding_the_original_ast_budget_uses_shared_templates(){
 let fields=(0..64).map(|i|format!("f{i}:u32")).collect::<Vec<_>>().join(",");
 let values=(0..64).map(|i|format!("f{i}:{}",if i==0{"4294967295".to_string()}else{format!("base.f{i}")})).collect::<Vec<_>>().join(",");
 let source=format!("module many;record R{{{fields},}}fn copy(base:R)->R{{return R{{{values},}};}}");
 let mut program=ink_core::syntax::parse(&source).unwrap();let original=program.functions[0].clone();program.functions.clear();
 for i in 0..1400{let mut f=original.clone();f.name=format!("copy_{i}");program.functions.push(f);}
 // Balanced scalar expressions keep this a valid checked core while pushing
 // actual ordinary emission beyond its existing budget. Literal-cache hits
 // alone do not consume that budget.
 fn tree(depth:usize)->Expr{if depth==0{Expr::Var("value".into())}else{Expr::Binary("+".into(),Box::new(tree(depth-1)),Box::new(tree(depth-1)))}}
 let padding=ink_core::syntax::parse("module pad;fn padding(value:u32)->u32{return value;}").unwrap().functions.remove(0);
 for i in 0..2{let mut f=padding.clone();f.name=format!("padding_{i}");f.body=tree(13);program.functions.push(f);}
 let checked=CheckedModule::from_source(program).unwrap();
 let nodes:usize=checked.program().functions.iter().map(|f|ink_core::analysis::node_count(&f.body,512000).unwrap()).sum();assert!(nodes>200000);
 let emission=lower(&checked).unwrap();assert!(emission.javascript.contains("function __recordConstruct0("));
 node(&[("program.mjs",&emission.javascript)],r#"
import assert from 'node:assert/strict';import {functions}from'./program.mjs';
for(const name of ['copy_0','copy_699','copy_1399']){
 const input=Object.fromEntries(Array.from({length:64},(_,i)=>[`f${i}`,i]));
 const result=functions[name](input);assert.equal(result.f0,4294967295);for(let i=1;i<64;i++)assert.equal(result[`f${i}`],i);
}
for(const name of ['padding_0','padding_1'])assert.equal(functions[name](17),139264);
"#);
}
