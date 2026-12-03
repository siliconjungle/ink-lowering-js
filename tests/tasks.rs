use ink_core::{core::CheckedModule, syntax::parse};
use std::{fs, process::Command};

#[test]
fn compiled_tasks_capture_effect_replies_before_acceptance_and_external_calls() {
    let source = r#"module CapturedTasks;
record Reply { value:u32, nested:List<u32>, zero:f32, wide:u64, bits:f32, }
effect fetch() -> Reply;
ordered effect observe(value:Reply) -> Unit;
task capture(fallback:Reply) -> Reply {
  let reply = fetch() ensures reply.value == 1 else fallback;
  observe(reply);
  return reply;
}
"#;
    let module = CheckedModule::from_source(parse(source).unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("ink-task-reply-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("program.mjs"),
        ink_lowering_js::lower(&module).unwrap().javascript,
    )
    .unwrap();
    let accepts: Vec<_> = module.program().contracts.tasks.tasks[0]
        .steps
        .iter()
        .filter_map(|s| s.accept.as_ref())
        .collect();
    fs::write(
        dir.join("accepts.json"),
        serde_json::to_vec(&accepts).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("test.mjs"), r#"
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createState,tasks} from './program.mjs';
const accepts=JSON.parse(await readFile(new URL('./accepts.json',import.meta.url)));
let original, originalValue, reads, checked;
function reply(value=1){reads=0;originalValue=value;const nested=new Uint32Array(new SharedArrayBuffer(4));nested[0]=1;return {get value(){reads++;return originalValue;},nested,zero:-0,wide:18446744073709551615n,bits:{F32Bits:0x7fc12345}};}
async function run({value=1,replay,bad=false}={}){
 const state=await createState();original=reply(value);checked=0;
 const call=(name,args)=>{
  const result=state.invoke(name,args).result;
  if(name===accepts[0]){checked++;queueMicrotask(()=>{
   originalValue=9;original.nested[0]=9;original.bits.F32Bits=0;
   if(replay)replay.effects[0].reply.nested[0]=9;
  });}
  return result;
 };
 return tasks.capture(call,[{value:0,nested:[],zero:0,wide:0,bits:0}],{
  fetch:()=>bad?{value:()=>1}:original,
  observe:r=>{r.value=99;r.nested[0]=8;return null;},
 },replay?{replay}:{});
}
const live=await run();
assert.equal(reads,1);assert.equal(checked,1);
assert.equal(live.result.value,1);assert.deepEqual(live.result.nested,[1]);
assert(Object.is(live.result.zero,-0));assert.equal(BigInt(live.result.wide),18446744073709551615n);
assert.equal(live.result.bits.F32Bits,0x7fc12345);
assert.equal(live.trace.effects[0].reply.nested[0],1);
assert.equal(live.trace.effects[0].reply.bits.F32Bits,0x7fc12345);
assert.equal(live.trace.effects[1].args[0].value,1);
assert.deepEqual(live.trace.effects[1].args[0].nested,[1]);
const trace=structuredClone(live.trace),replayed=await run({replay:trace});
assert.deepEqual(replayed.result,live.result);
assert.deepEqual(replayed.trace.effects[0].reply.nested,[1]);
const rejected=await run({value:2});
assert.equal(rejected.result.value,0);assert.equal(rejected.trace.effects[0].outcome,'fallback');
const failed=await run({bad:true});
assert.equal(checked,0);assert.equal(failed.result.value,0);
assert.equal(failed.trace.effects[0].outcome,'fallback');
assert.equal(typeof failed.trace.effects[0].error,'string');
console.log('compiled tasks: owned replies, getter capture, handler isolation, exact bits, replay and fallback passed');
"#).unwrap();
    let output = Command::new("node")
        .arg(dir.join("test.mjs"))
        .output()
        .unwrap();
    // Successful validation needs no retained generated module; source is the
    // reproduction input. Preserve a failed module for diagnosis.
    if output.status.success() {
        fs::remove_dir_all(&dir).unwrap();
    }
    assert!(
        output.status.success(),
        "{}\n{}\nfixture: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        dir.display()
    );
}
