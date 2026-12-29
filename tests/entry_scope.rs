use ink_core::{core::CheckedModule, syntax::parse};
use std::{fs, process::Command};

#[test]
fn same_literal_in_separate_destinations_keeps_its_own_nested_field_slots() {
    let source = r#"module NestedDestinations;
record Inner { value:u32, }
record Outer { child:Inner, }
fn first(xs:List<u32>,k:u32)->List<u32>{
    let r=Outer{child:Inner{value:k}};
    return xs.map(fn(x)=>x+r.child.value);
}
fn second(xs:List<u32>,k:u32)->List<u32>{
    let adjust=k+1;
    let r=Outer{child:Inner{value:k}};
    return xs.map(fn(x)=>x+r.child.value+adjust);
}
"#;
    let module = CheckedModule::from_source(parse(source).unwrap()).unwrap();
    let source = ink_lowering_js::lower(&module).unwrap().javascript;
    let dir = std::env::temp_dir().join(format!("ink-nested-destinations-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("program.mjs"), source).unwrap();
    fs::write(
        dir.join("check.mjs"),
        r#"import assert from 'node:assert/strict';
import {functions, functionsInto} from './program.mjs';
for(const k of [1,5,13]) {
    const xs=[10,20,30];
    for(const [name,offset] of [['first',k],['second',2*k+1]]) {
        const expected=xs.map(x=>x+offset);
        assert.deepEqual(functions[name](xs,k),expected);
        const out=[null,null,null,'tail'];
        assert.equal(functionsInto[name](xs,k,out),xs.length);
        assert.deepEqual(out,[...expected,'tail'],name);
    }
}
"#,
    )
    .unwrap();
    let output = Command::new("node")
        .arg(dir.join("check.mjs"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(dir).unwrap();
}
