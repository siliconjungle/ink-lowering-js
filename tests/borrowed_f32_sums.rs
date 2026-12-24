//! An ordered sum over a whole native F32 list rounds each element where it
//! reads it. A pure-only function borrows host lists: one reached through a
//! record field, a helper's parameter, a binding, a branch or a copy has not
//! been rounded by any boundary, so the sum cannot assume that it has.
use ink_core::{core::CheckedModule, syntax};
use std::{fs, process::Command};
#[test]
fn whole_list_sums_round_borrowed_elements_like_every_other_read() {
    let source = r#"module Sums;
record R{xs:List<f32>,key:u32,}
fn direct(xs:List<f32>)->f32{return sum(xs);}
pub fn field(r:R)->f32{return sum(r.xs);}
pub fn helper(r:R)->f32{return direct(r.xs);}
pub fn joined(r:R,t:R)->f32{return sum(r.xs.concat(t.xs));}
pub fn taken(r:R)->f32{return sum(r.xs.take(2));}
pub fn dropped(r:R)->f32{return sum(r.xs.drop(0));}
pub fn chosen(r:R,t:R,flag:Bool)->f32{return sum(choose(flag,r.xs,t.xs));}
pub fn bound(r:R)->f32{let ys=r.xs;return sum(ys);}
pub fn frozen(r:R)->f32{let b:Buffer<f32> =buffer(r.xs);return sum(b.freeze());}
pub fn folded(r:R)->f32{return foldl(r.xs,0.0,fn(x)=>fn(acc)=>acc+x);}
pub fn parameter(xs:List<f32>)->f32{return sum(xs);}
pub fn computed(r:R)->f32{return sum(r.xs.map(fn(x)=>x+0.0));}
"#;
    let m = CheckedModule::from_source(syntax::parse(source).unwrap()).unwrap();
    let emission = ink_lowering_js::lower(&m).unwrap();
    let root = std::env::temp_dir().join(format!("ink-borrowed-f32-sums-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("module.mjs"), emission.javascript).unwrap();
    fs::write(root.join("test.mjs"),r#"
import assert from 'node:assert/strict';import{functions as f}from'./module.mjs';
// 16777217 is not a binary32 value: it rounds to 16777216. Added unrounded to
// 1 it gives 16777218, which is one; rounded first, the sum is 16777217 and
// rounds back to 16777216. Only the second is the program's value.
const raw=()=>({xs:[1,16777217,0.1],key:1});
const rounded=()=>({xs:[1,Math.fround(16777217),Math.fround(0.1)],key:1});
const expected=Math.fround(Math.fround(Math.fround(0+1)+Math.fround(16777217))+Math.fround(0.1));
assert.equal(expected,16777216);
for(const name of ['field','helper','taken','dropped','bound','frozen','folded','computed']){
  const want=name==='taken'?Math.fround(1+Math.fround(16777217)):expected;
  assert.equal(f[name](rounded()),want,name+' rounded');
  assert.equal(f[name](raw()),want,name+' raw');
}
const twice=[1,16777217,0.1,1,16777217,0.1].reduce((acc,x)=>Math.fround(acc+Math.fround(x)),0);
assert.equal(f.joined(raw(),raw()),twice);assert.equal(f.joined(rounded(),rounded()),twice);
for(const flag of [true,false]){assert.equal(f.chosen(raw(),raw(),flag),expected);assert.equal(f.chosen(rounded(),raw(),flag),expected);}
assert.equal(f.parameter([1,16777217,0.1]),expected);
// Exceptional values keep their meaning: a tagged NaN payload is a NaN
// operand, an infinity is read from its exact bits, and -0 stays -0.
const nan=f.field({xs:[1,{F32Bits:0x7fa12345}],key:1});
assert.deepStrictEqual(nan,{F32Bits:0x7fc00000});
assert.deepStrictEqual(f.field({xs:[1,{F32Bits:0x7f800000}],key:1}),{F32Bits:0x7f800000});
assert.ok(Object.is(f.field({xs:[],key:1}),0));
assert.equal(f.field({xs:[-0,2.5],key:1}),2.5);
// The sum reads each element once, in order.
const reads=[];
const watched=new Proxy([1,2,3],{get(target,key,receiver){if(typeof key==='string'&&/^[0-9]+$/.test(key))reads.push(key);return Reflect.get(target,key,receiver);}});
assert.equal(f.field({xs:watched,key:1}),6);assert.deepStrictEqual(reads,['0','1','2']);
"#).unwrap();
    let output = Command::new("node").arg(root.join("test.mjs")).output().unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
