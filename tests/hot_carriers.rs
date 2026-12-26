use ink_core::{core::CheckedModule, eval, syntax::parse};
use ink_lowering_js::{lower, lower_application};
use serde_json::json;
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(source: &str) {
    let mut child = Command::new("node")
        .args(["--input-type=module", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

fn function(source: &str, index: usize) -> &str {
    source
        .split_once(&format!("function __fn{index}("))
        .unwrap()
        .1
        .split("\nfunction ")
        .next()
        .unwrap()
}

const NUMBERS: &str = r#"module double_carriers;
fn curve(a:f64,b:f64)->List<f64>{
    let x=(a+2f64)*3f64;
    let y=(x-b)/2f64;
    let z=sqrt(y*y);
    return [y,z,choose(z<1f64,y,round_ties_even(z))];
}
fn carriers(a:f64,b:f64)->List<f64>{
    let choice=choose(a<2f64,a,b);
    let held=repeat(2,choice,fn(i)=>fn(q)=>choose(i==0,-q,b));
    let raw=f64_from_bits(f64_bits(a));
    return [a,-a,choice,held,held+1f64,raw,raw/2f64,(-a)*2f64,-(a-b)];
}
fn edited(a:f64,b:f64)->List<f64>{
    let xs:Buffer<f64>=Buffer.empty();
    let ys=xs.push(a).push(b).set(0,b).set(9,a).push(a);
    return ys.pop().truncate(1).push(a).freeze();
}"#;

#[test]
fn immutable_numbers_skip_only_redundant_unboxing() {
    let module = CheckedModule::from_source(parse(NUMBERS).unwrap()).unwrap();
    let mut js = lower(&module).unwrap().javascript;
    // The only unknown operands in curve are its two parameters.
    let curve = function(&js, 0);
    assert_eq!(curve.matches("__dfNumber(").count(), 2, "{curve}");
    assert!(function(&js, 1).contains("__dfNeg("));
    let program = module.program();
    let bits = [
        0u64,
        1 << 63,
        1,
        0x3ff0000000000001,
        0x7fefffffffffffff,
        0x7ff0000000000000,
        0xfff0000000000000,
        0x7ff0000000001234,
        0xfff8000000005678,
    ];
    let mut cases = Vec::new();
    for (i, a) in bits.iter().enumerate() {
        let b = bits[(i + 3) % bits.len()];
        let args = json!([{"F64Bits":a.to_string()},{"F64Bits":b.to_string()}]);
        for f in &program.functions {
            let inputs = args
                .as_array()
                .unwrap()
                .iter()
                .zip(&f.params)
                .map(|(arg, (_, ty))| eval::Value::from_program_json(arg, ty, program).unwrap())
                .collect();
            let expected = eval::call_checked(&module, &f.name, inputs, &mut 100_000)
                .unwrap()
                .json();
            cases.push(json!([f.name, args, expected]));
        }
    }
    js.push_str("\nimport strict from 'node:assert/strict';\nconst cases=");
    js.push_str(&serde_json::to_string(&cases).unwrap());
    js.push_str(
        r#";
for (const [name,args,expected] of cases) {
  const entry=compiledValues[name], actual=args.map((x,i)=>entry.params[i].capture(x));
  const bytes=valueCodecs[name].result.encode(expected);
  strict.deepEqual(entry.result.encode(callCompiled(name,actual)),bytes,name);
  const token=prepareCompiled(name,[[0,actual[0]]]);
  strict.deepEqual(entry.result.encode(callPreparedCompiled(token,[actual[1]])),bytes,name);
}"#,
    );
    run(&js);
}

#[test]
fn private_buffer_edits_preserve_split_owners_promotion_and_map_results() {
    let source = format!(
        r#"{NUMBERS}
fn ranges(a:f32)->List<f32>{{
    return buffer_fill(4,2.0).split_at(2,fn(l)=>fn(r)=>
        l.set(0,a).push(-0.0).append(r.set(1,7.0))).freeze();
}}
fn keys()->List<u32>{{
    let m:Map<u32,u32>=Map.empty();
    return m.set(7,1).set(5,2).remove(7).keys();
}}
query probe(a:f64,b:f64)->List<f64>{{return edited(a,b).concat(curve(a,b));}}
query packed(a:f32)->List<f32>{{return ranges(a);}}
query remaining()->List<u32>{{return keys();}}"#
    );
    let module = CheckedModule::from_source(parse(&source).unwrap()).unwrap();
    for mut js in [
        lower(&module).unwrap().javascript,
        lower_application(&module).unwrap(),
    ] {
        let edit = function(&js, 2);
        for op in [".set(", ".push(", ".truncate(", ".pop()"] {
            assert!(edit.contains(op), "{edit}");
        }
        assert!(!edit.contains("__tempEdit(") && !edit.contains("__tempSet("));
        js.push_str(
            r#"
import strict from 'node:assert/strict';
const instance=createState();
strict.deepEqual(instance.invoke_json('probe',[3,7]).result,[7,3,4,4,4]);
const tag={F32Bits:0x7fc12345};
strict.deepEqual(instance.invoke_json('packed',[tag]).result,[tag,2,-0,2,7]);
strict.deepEqual(instance.invoke_json('remaining',[]).result,[5]);"#,
        );
        run(&js);
    }
}
