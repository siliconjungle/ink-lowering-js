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

#[test]
fn only_immediate_split_updates_merge_selected_record_fields() {
    let source = r#"module branch_updates;
record Pair { a:u32,b:u32, }
record Source { take:Bool,yes:Pair,no:Pair, }
record Collector { data:Buffer<u32>,held:u32, }
fn swapped(x:u32)->Pair {
    return repeat(3,Pair{a:x,b:x+1},fn(i)=>fn(s)=>choose(i==1,
        Pair{a:s.b,b:s.a},Pair{a:s.a+1,b:s.b+2}));
}
fn selected(p:Source)->Pair {
    return repeat_until(2,Pair{a:0,b:0},fn(s)=>s.a==7,fn(i)=>fn(s)=>
        choose(p.take,choose(i==0,p.yes,Pair{a:s.b,b:s.a}),p.no));
}
fn forward(xs:List<u32>)->Pair {
    return foldl(xs,Pair{a:1,b:2},fn(x)=>fn(s)=>choose(x==0,
        Pair{a:s.b,b:s.a},Pair{a:s.a+x,b:s.b}));
}
fn backward(xs:List<u32>)->Pair {
    return foldr(xs,Pair{a:1,b:2},fn(x)=>fn(s)=>choose(x==0,
        Pair{a:s.b,b:s.a},Pair{a:s.a+x,b:s.b}));
}
fn borrow(xs:List<u32>,seed:Pair)->u32 {
    let held=foldl(xs,seed,fn(x)=>fn(s)=>choose(x==0,s,Pair{a:s.b,b:s.a}));
    return held.a;
}
fn collected()->List<u32> {
    let out:Buffer<u32>=Buffer.empty();
    let r=repeat(4,Collector{data:out,held:0},fn(i)=>fn(s)=>choose(i==0,
        Collector{data:s.data,held:1},Collector{data:s.data.push(s.held),held:s.held+2}));
    return r.data.freeze();
}
fn until(xs:List<u32>)->Pair {
    return fold_until(xs,Pair{a:1,b:2},fn(x)=>fn(s)=>x==0,fn(x)=>fn(s)=>
        choose(x==0,Pair{a:s.b,b:s.a},Pair{a:s.a+x,b:s.b}));
}"#;
    let module = CheckedModule::from_source(parse(source).unwrap()).unwrap();
    let mut js = lower(&module).unwrap().javascript;
    for i in [0, 1, 2, 3, 5, 6] {
        let body = function(&js, i);
        let step = body
            .split_once("for(")
            .unwrap()
            .1
            .split("\nreturn ")
            .next()
            .unwrap();
        assert!(
            !step.contains("({\"a\":") && !step.contains("({\"data\":"),
            "{body}"
        );
    }
    js.push_str(
        r#"
import strict from 'node:assert/strict';
strict.deepEqual(__fn0(1),{a:5,b:4});
const reads=[];
const pair={get a(){reads.push('a');return 7},get b(){reads.push('b');return 6}};
const source={get take(){reads.push('take');return true},
              get yes(){reads.push('yes');return pair},get no(){throw Error('unselected')}};
strict.deepEqual(__fn1(source),{a:7,b:6});
strict.deepEqual(reads,['take','yes','a','b']);
strict.deepEqual(__fn1({take:true,yes:{a:2,b:5}}),{a:5,b:2});
strict.throws(()=>__fn1({take:false,get no(){throw Error('selected')}}),/selected/);
strict.deepEqual(__fn2([4,0,7]),{a:9,b:5});
strict.deepEqual(__fn3([4,0,7]),{a:6,b:8});
const seed={a:17,get b(){throw Error('unused borrowed field')}};
strict.equal(__fn4([],seed),17);
strict.equal(__fn4([0],seed),17);
strict.deepEqual(__fn5(),[1,3,5]);
strict.deepEqual(__fn6([4,0,7]),{a:2,b:5});
"#,
    );
    run(&js);
}

fn workers(js: &str) -> usize {
    js.lines()
        .filter_map(|line| line.strip_prefix("function __record"))
        .filter(|name| name.starts_with(|c: char| c.is_ascii_digit()))
        .count()
}

#[test]
fn scalar_record_arguments_keep_strict_calls_and_share_the_projecting_worker() {
    let source = r#"module field_arguments;
record Key { x:u32,y:u32, }
record Input { first:u32,second:u32,unused:u32,flag:Bool, }
record Values { left:f64,right:f64, }
fn key(a:u32,b:u32,c:u32)->Key {
    let x=a+1;
    return Key{x:x,y:rem_or(b+x,17,0)};
}
fn mix(k:Key,gain:f64)->f64 {return gain*f64_from_u32(k.x+k.y+k.x);}
fn direct(h:Input)->f64 {return mix(key(h.first,h.second,h.unused),1f64);}
fn shared(h:Input)->f64 {
    let r=key(h.first,h.second,h.unused);
    return choose(h.flag,mix(r,0.5f64),mix(r,1f64));
}
fn pass(k:Key)->Key {return k;}
fn escape(h:Input)->Key {return pass(key(h.first,h.second,h.unused));}
fn mixed(a:u32)->Key {
    let r=key(a,2,0);
    let b=mix(r,1f64);
    return choose(b>0f64,r,Key{x:7,y:9});
}
fn put(out:Buffer<u32>,k:Key)->Buffer<u32>{return out.push(k.x).push(k.y);}
fn kept(a:u32)->List<u32> {
    let out:Buffer<u32>=Buffer.empty();
    return put(out,key(a,2,0)).freeze();
}
fn values(a:f64,b:f64)->Values{return Values{left:a,right:b};}
fn project(p:Values)->f64{return p.left;}
fn copy(a:f64,b:f64)->f64{return project(values(a,b));}"#;
    let module = CheckedModule::from_source(parse(source).unwrap()).unwrap();
    let mut js = lower(&module).unwrap().javascript;
    assert_eq!(workers(&js), 2);
    for i in [2, 3, 11] {
        let body = function(&js, i);
        assert!(body.contains("__record"), "{body}");
        assert!(
            !body.contains("__fn0(") && !body.contains("__fn9("),
            "{body}"
        );
    }
    for i in [5, 6, 8] {
        let body = function(&js, i);
        assert!(body.contains("__fn0("), "{body}");
    }
    js.push_str(
        r#"
import strict from 'node:assert/strict';
const reads=[], h={
 get first(){reads.push(1);return 2},get second(){reads.push(2);return 3},
 get unused(){reads.push(3);return 9},get flag(){reads.push(4);return true}
};
strict.equal(__fn2(h),12);
strict.deepEqual(reads,[1,2,3]);reads.length=0;
strict.equal(__fn3(h),6);
strict.deepEqual(reads,[1,2,3,4]);
strict.throws(()=>__fn3({first:1,second:2,get unused(){throw Error('strict')},
 get flag(){throw Error('too late')}}),/strict/);
strict.deepEqual(__fn5(h),{x:3,y:6});
strict.deepEqual(__fn6(2),{x:3,y:5});
strict.deepEqual(__fn8(2),[3,5]);
strict.deepEqual(__fn8(4294967295),[0,2]);
const payload={F64Bits:'9218868437227409972'};
strict.deepEqual(__fn11(payload,-0),payload);
strict.ok(Object.is(__fn11(-0,payload),-0));"#,
    );
    run(&js);
}

#[test]
fn scalar_record_argument_capacity_preserves_ordinary_calls() {
    let mut source = String::from(
        "module many_fields;record Key { x:u32,y:u32, }
         fn key(v:u32)->Key{return Key{x:v,y:v+1};}",
    );
    for i in 0..35 {
        source.push_str(&format!(
            "fn read{i}(k:Key)->u32{{return k.x+k.y+{i};}}
             fn use{i}(v:u32)->u32{{return read{i}(key(v));}}"
        ));
    }
    let module = CheckedModule::from_source(parse(&source).unwrap()).unwrap();
    let mut js = lower(&module).unwrap().javascript;
    assert_eq!(workers(&js), 32);
    js.push_str("\nimport strict from 'node:assert/strict';\n");
    for i in 0..35 {
        let index = 2 * i + 2;
        let body = function(&js, index);
        assert_eq!(body.contains("__fn0("), i >= 32, "{body}");
        assert_eq!(body.contains("__record"), i < 32, "{body}");
        js.push_str(&format!("strict.equal(__fn{index}(4),{});\n", i + 9));
    }
    run(&js);
}
