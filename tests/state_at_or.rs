use ink_core::{core::CheckedModule, syntax};
use std::{fs,process::Command};

#[test]
fn selected_list_rows_keep_prepared_ingress_and_public_results_detached() {
    let source=r#"module selected_rows;
record Row{tag:u32,values:List<u32>,}
state Saved:Row=Row{tag:0,values:[]};
change hold(rows:List<Row>,index:u32,fallback:Row)->Row writes(Saved){
 let selected=rows.at_or(index,fallback);Saved=selected;return selected;
}
query read()->Row reads(Saved){return Saved;}
"#;
    let module=CheckedModule::from_source(syntax::parse(source).unwrap()).unwrap();
    let root=std::env::temp_dir().join(format!("ink-state-at-or-{}",std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("program.mjs"),ink_lowering_js::lower(&module).unwrap().javascript).unwrap();
    fs::write(root.join("check.mjs"),r#"import assert from 'node:assert/strict';
import * as m from './program.mjs';
for(const prepared of [false,true])for(const index of [0,1,4294967295]){
 const state=m.createState(),row={tag:7,values:[3,4]},fallback={tag:8,values:[5,6]};
 const args=[[row],index,fallback],want=index===0?{tag:7,values:[3,4]}:{tag:8,values:[5,6]};
 let handle,reply;
 if(prepared){
  handle=state.prepare('hold',args);row.values[0]=99;fallback.values[0]=98;args[0].length=0;
  reply=state.invokePrepared(handle);
 }else reply=state.invoke('hold',args);
 assert.deepEqual(reply.result,want);
 const snapshot=[...await state.checkpoint()];
 row.values[0]=97;fallback.values[0]=96;reply.result.values[0]=95;reply.result.tag=94;
 assert.deepEqual(state.invoke('read',[]).result,want);
 assert.deepEqual([...await state.checkpoint()],snapshot);
 if(prepared)assert.deepEqual(state.invokePrepared(handle).result,want);
 const before=[...await state.checkpoint()];
 assert.throws(()=>state.invoke('hold',[[{tag:7,values:[3]}],0,{tag:8,values:[-1]}]));
 assert.deepEqual([...await state.checkpoint()],before);
}
"#).unwrap();
    let result=Command::new("node").arg(root.join("check.mjs")).output().unwrap();
    assert!(result.status.success(),"{}{}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
    fs::remove_dir_all(root).unwrap();
}
