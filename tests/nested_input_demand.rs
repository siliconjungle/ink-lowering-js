use ink_core::{core::CheckedModule, syntax::parse};
use std::{fs, process::Command};

const SOURCE: &str = r#"module nested_input;
record Detail{key:u32,other:u32,weight:f64,padding:f64,}
record Row{detail:Detail,items:List<Detail>,unused:f64,}
fn twice(r:Row)->u32{return r.detail.key+r.detail.key;}
fn shared(a:Row,b:Row)->u32{return a.detail.key+b.detail.key+b.detail.other;}
fn distinct(a:Detail,b:Row)->f64{return a.weight+b.detail.weight;}
fn rows(xs:List<Row>)->u32{return sum(xs.map(fn(r)=>r.detail.key));}
fn items(r:Row)->u32{return sum(r.items.map(fn(d)=>d.key));}
fn weight(r:Row)->f64{return r.detail.weight;}
fn escaped(r:Row)->Detail{return r.detail;}
fn source_read(r:Row)->u32{let weight=r.detail.weight;return r.detail.key;}
spec fn checked(r:Row)->u32 requires r.detail.key==7;ensures true;
implementation checked_body for checked{return r.detail.key;}
"#;

#[test]
fn nested_conversion_preserves_observed_getters_aliases_raw_bits_and_complete_contracts() {
    let checked = CheckedModule::from_source(parse(SOURCE).unwrap()).unwrap();
    let emitted = ink_lowering_js::lower(&checked).unwrap();
    assert!(emitted.javascript.contains("input_snapshot"));
    let stateful =
        CheckedModule::from_source(parse(&(SOURCE.to_owned() + "state Counter:u32=0;")).unwrap())
            .unwrap();
    let stateful = ink_lowering_js::lower(&stateful).unwrap();
    let dir = std::env::temp_dir().join(format!("ink-nested-demand-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("program.mjs"), &emitted.javascript).unwrap();
    fs::write(dir.join("stateful.mjs"), &stateful.javascript).unwrap();
    fs::write(dir.join("run.mjs"),r#"
import assert from 'node:assert/strict';
import * as m from './program.mjs';
import * as stateful from './stateful.mjs';
const detail=(key=7)=>({key,other:3,weight:-0,padding:123.5});
const row=d=>({detail:d,items:[d,d],unused:0});
let reads=0;
const d=detail();Object.defineProperty(d,'key',{enumerable:true,get(){reads++;return 7;}});
assert.equal(m.functions.twice(row(d)),14);assert.equal(reads,1,'retained source fields retain their original eager conversion snapshot');
reads=0;let others=0;Object.defineProperty(d,'other',{enumerable:true,get(){others++;return 3;}});
assert.equal(m.functions.shared(row(d),row(d)),17);assert.equal(reads,1,'equal old schemas share their union of demanded fields');assert.equal(others,1);
let weights=0;const same=detail();Object.defineProperty(same,'weight',{enumerable:true,get(){return ++weights;}});
assert.equal(m.functions.distinct(same,row(same)),3);assert.equal(weights,2,'previously different schemas keep separate snapshot identities');
reads=0;assert.equal(m.functions.rows([row(d),row(d)]),14);assert.equal(reads,1,'list element aliases stay invocation-local');
reads=0;assert.equal(m.functions.items(row(d)),14);assert.equal(reads,1,'nested list aliases stay invocation-local');
// Typed source reads are retained even when their result is unused.
const throwing=detail();Object.defineProperty(throwing,'weight',{enumerable:true,get(){throw Error('source read');}});
assert.throws(()=>m.functions.source_read(row(throwing)),/source read/);
const view=new DataView(new ArrayBuffer(8));
const rawBits=value=>{if(typeof value==='object')return value.F64Bits;view.setFloat64(0,value,true);return view.getBigUint64(0,true).toString();};
for(const bits of ['0','9223372036854775808','9221120237041090626','9218868437227405313']){
 const value={F64Bits:bits};const r=row({...detail(),weight:value});
 const expected=m.functions.weight(r);assert.equal(rawBits(expected),bits,'independent raw IEEE bits');assert.equal(rawBits(m.call('weight',[r])),bits);
 const escaped=m.functions.escaped(r);assert.deepEqual(escaped.weight,expected);assert.notEqual(escaped,r.detail);
}
assert.throws(()=>m.functions.checked(row(detail(8))),/contract precondition failed/);
assert.equal(m.functions.checked(row(detail(7))),7);
// Exported schemas retain every logical field, including fields not converted.
const type=m.metadata.functions.find(f=>f.name==='twice').params[0].type;
assert.deepEqual(type.fields.map(f=>f.name),['detail','items','unused']);
assert.deepEqual(type.fields[0].type.fields.map(f=>f.name),['key','other','weight','padding']);
assert.equal(stateful.functions.twice(row(detail())),14);
const r=row(detail());assert.equal(m.functions.twice(r),14);r.detail.key=9;assert.equal(m.functions.twice(r),18,'a later call captures fresh host input');
console.log('nested demand: getter snapshots, aliases, source reads, raw F64, preconditions, state fallback and fresh inputs pass');
"#).unwrap();
    let output = Command::new("node")
        .arg(dir.join("run.mjs"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(dir).unwrap();
}
