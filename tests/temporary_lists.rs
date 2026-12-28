use ink_core::{core::CheckedModule, syntax::parse};
use std::{fs, process::Command};

const SOURCE: &str = r#"module TemporaryLists;
fn total(xs:List<u32>,cut:u32)->u32{
    let kept=xs.filter(fn(x)=>x<cut);
    let scores=kept.map(fn(x)=>x*7+1);
    return sum(scores);
}
fn shared(xs:List<u32>)->u32{
    let kept=xs.filter(fn(x)=>x>0);
    return sum(kept)+length(kept);
}
fn first(xs:List<u32>,fallback:List<u32>)->u32{
    return xs.filter(fn(x)=>x>=7).at_or(0,fallback.at_or(0,99));
}
fn later(xs:List<u32>,k:u32)->u32{return xs.filter(fn(x)=>x>=7).at_or(k,99);}
fn a()->List<f32>{return [1.25,-0.0,-7.0];}
fn b()->List<f32>{return [2.5,-1.5];}
fn row(i:u32)->List<f32>{return choose(i<3,a(),b());}
fn read(i:u32,k:u32)->f32{
    let low=row(i);let high=row(i+1);
    return low.at_or(k,high.at_or(0,0.0));
}
fn escape(i:u32)->List<f32>{let r=row(i);return r;}
fn nested(xs:List<List<u32>>)->List<u32>{return xs.filter(fn(x)=>length(x)>0).at_or(0,[]);}
"#;

#[test]
fn retain_observations_and_transfer_only_owned_results() {
    let module = CheckedModule::from_source(parse(SOURCE).unwrap()).unwrap();
    let js = ink_lowering_js::lower(&module).unwrap().javascript;
    let body = |i: usize| {
        js.split_once(&format!("function __fn{i}("))
            .unwrap()
            .1
            .split("\nfunction ")
            .next()
            .unwrap()
    };
    assert!(!body(0).contains(".push(") && !body(0).contains("new Array"));
    assert!(body(1).contains(".push("));
    assert!(!body(2).contains(".push("));
    assert!(body(3).contains(".push("));
    assert!(body(7).contains("__inkRow"));
    assert!(!body(8).contains("__inkRow"));
    let dir = std::env::temp_dir().join(format!("ink-js-temporaries-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("program.mjs"), js).unwrap();
    fs::write(
        dir.join("test.mjs"),
        r#"
import assert from 'node:assert/strict';
import {functions as f,functionsInto,callOwned} from './program.mjs';
for (const xs of [[1,2,0xffffffff],Uint32Array.of(1,2,0xffffffff)]){
  assert.equal(f.total(xs,3),23);
  assert.equal(f.shared(xs),5);
  assert.equal(f.later(xs,1),99);
}
let seen=[];
function observed(values,tag,fail=-1){
  const list=new Array(values.length);
  values.forEach((x,i)=>Object.defineProperty(list,i,{get(){
    seen.push(tag+i);if(i===fail)throw Error('read '+tag+i);return x;
  }}));
  return list;
}
assert.equal(f.first(observed([7,9,10],'x'),observed([1],'z',0)),7);
assert.deepEqual(seen,['x0','x1','x2']);
seen=[];
assert.equal(f.first(observed([1,2],'x'),observed([3],'z')),3);
assert.deepEqual(seen,['x0','x1','z0']);
assert.throws(()=>f.first(observed([7,8],'x',1),[]),/read x1/);
const source=[[],[1,2],[3,4]];
// The trusted entry may borrow its input. Use the owning entry to
// test that a retained nested element cannot escape its capture.
assert.deepEqual(f.nested(source),[1,2]);
const output=callOwned('nested',[source]);output[0]=55;
assert.deepEqual(source,[[],[1,2],[3,4]]);
assert.deepEqual(f.nested(source),[1,2]);
assert.equal(f.read(0,1),-0);
for(const [i,want] of [[0,1.25],[2,1.25],[3,2.5],[0xffffffff,2.5]]){
  for(const array of [f.row(i),f.escape(i),f.a(),f.b()])array.fill(666);
  const dest=new Float32Array(4);
  functionsInto.row(i,dest);assert.equal(dest[0],want);dest.fill(666);
  assert.equal(f.read(i,0),want);
  assert.equal(f.read(i,20),((i+1)>>>0)<3?1.25:2.5);
}
"#,
    )
    .unwrap();
    let result = Command::new("node")
        .arg(dir.join("test.mjs"))
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(dir);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
