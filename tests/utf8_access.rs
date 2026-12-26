use ink_core::{core::CheckedModule, eval, syntax::parse};
use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn byte_access_and_slices_follow_the_interpreter_without_encoding_ascii() {
    let program = parse(
        r#"module bytes;
record Probe { text:String, index:u32, hit:u32, miss:u32, }
pub fn at(s:String,i:u32)->Option<u32>{return string_byte_at(s,i);}
pub fn cut(s:String,a:u32,b:u32)->Option<String>{return string_slice(s,a,b);}
pub fn folded(s:String,i:u32)->u32{return string_byte_at(s,i).fold(fn(n)=>n,fn(unit)=>999);}
pub fn stored(s:String,i:u32)->u32{
    let b=string_byte_at(s,i);
    return b.fold(fn(n)=>n,fn(unit)=>999);
}
pub fn observe(p:Probe)->u32{
    return string_byte_at(p.text,p.index).fold(fn(n)=>n+p.hit,fn(unit)=>p.miss);
}"#,
    )
    .unwrap();
    let checked = CheckedModule::from_source(program.clone()).unwrap();
    let mut cases = Vec::new();
    let mut add = |name: &str, args: Value| {
        let f = program.functions.iter().find(|f| f.name == name).unwrap();
        let values = args
            .as_array()
            .unwrap()
            .iter()
            .zip(&f.params)
            .map(|(x, (_, t))| eval::Value::from_program_json(x, t, &program).unwrap())
            .collect();
        let expected = eval::call(&program, name, values, &mut 100_000)
            .unwrap()
            .json();
        cases.push(json!([name, args, expected]));
    };
    for s in ["", "a\0Z\u{7f}", "\u{feff}x", "xé世🖋z", "e\u{301}"] {
        let indices = (0..=s.len() as u32 + 1)
            .chain([u32::MAX])
            .collect::<Vec<_>>();
        for &i in &indices {
            add("at", json!([s, i]));
            add("folded", json!([s, i]));
            add("stored", json!([s, i]));
            for &j in &indices {
                add("cut", json!([s, i, j]));
            }
        }
    }
    let long = "01234567".repeat(512);
    add("at", json!([long, 4095]));
    add("cut", json!([long, 2046, 2049]));

    let mut js = ink_lowering_js::lower(&checked).unwrap().javascript;
    for (id, direct) in [(0, false), (2, true), (3, false), (4, true)] {
        let body = js
            .split_once(&format!("function __fn{id}("))
            .unwrap()
            .1
            .split("\nfunction ")
            .next()
            .unwrap();
        assert_eq!(body.contains("__ink_byte_value("), direct, "{body}");
        assert_eq!(body.contains("__ink_byte_at("), !direct, "{body}");
    }
    js.push_str("\nimport strict from 'node:assert/strict';\n");
    js.push_str("const cases=");
    js.push_str(&serde_json::to_string(&cases).unwrap());
    js.push_str(
        r#";
const encode=TextEncoder.prototype.encode,decode=TextDecoder.prototype.decode;
let encodes=0,decodes=0;
TextEncoder.prototype.encode=function(...a){encodes++;return encode.apply(this,a);};
TextDecoder.prototype.decode=function(...a){decodes++;return decode.apply(this,a);};
for(const [name,args,expected] of cases){
  const ascii=/^[\x00-\x7f]*$/.test(args[0]);
  const before=[encodes,decodes];
  strict.deepEqual(call(name,args),expected);
  if(ascii)strict.deepEqual([encodes,decodes],before);
}
// Trusted entry points may see malformed indices. The same payload and
// fallback must be observed whether or not the Option escapes its call.
for(const s of ["a\0","é","🖋",String.fromCharCode(0xd800)]){
  const bytes=new TextEncoder().encode(s);
  const ascii=/^[\x00-\x7f]*$/.test(s);
  for(const i of [-1,-0,0.5,1.5,NaN,Infinity,4294967296]){
    const boxed=__fn0(s,i);
    strict.deepEqual(boxed,i<bytes.length?{Some:ascii?s.charCodeAt(i):bytes[i]}:{None:null});
    const expected=Object.hasOwn(boxed,'Some')?boxed.Some:999;
    strict.equal(__fn2(s,i),expected);
    strict.equal(__fn3(s,i),expected);
  }
}
for(const [i,answer,arm] of [[1,170,'hit'],[2,9,'miss']]){
  const reads=[];
  const p=new Proxy({text:'é',index:i,hit:1,miss:9},{
    get(o,k){reads.push(k);return o[k];}
  });
  strict.equal(__fn4(p),answer);
  strict.deepEqual(reads,['text','index',arm]);
}
"#,
    );
    let mut child = Command::new("node")
        .args(["--input-type=module", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(js.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn source_literals_share_storage_and_skip_the_scan_through_helper_calls() {
    let text = "0!sP3Q89".repeat(2048);
    let source = format!(
        r#"module table;
fn get(s:String,i:u32)->u32{{return string_byte_at(s,i).fold(fn(n)=>n,fn(unit)=>999);}}
pub fn lookup(i:u32)->u32{{return get("{text}",i);}}
pub fn alias(i:u32)->u32{{return get("{text}",i);}}
pub fn varying(s:String,i:u32)->u32{{return get(s,i);}}"#
    );
    let module = CheckedModule::from_source(parse(&source).unwrap()).unwrap();
    let mut js = ink_lowering_js::lower(&module).unwrap().javascript;
    assert_eq!(js.matches(&text).count(), 1);
    js.push_str(
        r#"
import strict from 'node:assert/strict';
const tableText="0!sP3Q89".repeat(2048);
const test=RegExp.prototype.test,encode=TextEncoder.prototype.encode;
let scans=0,encodes=0;
RegExp.prototype.test=function(s){if(s===tableText)scans++;return test.call(this,s);};
TextEncoder.prototype.encode=function(s){if(s===tableText)encodes++;return encode.call(this,s);};
for(let k=0;k<tableText.length;k+=17){
  strict.equal(call('lookup',[k]),tableText.charCodeAt(k));
  strict.equal(call('alias',[k]),tableText.charCodeAt(k));
}
strict.equal(call('lookup',[tableText.length]),999);
strict.equal(scans,0);
strict.equal(encodes,0);
const suffix=tableText.slice(1);
strict.equal(call('varying',["é"+suffix,0]),195);
strict.equal(call('varying',["é"+suffix,1]),169);
strict.equal(call('varying',["b"+suffix,0]),98);
"#,
    );
    let mut child = Command::new("node")
        .args(["--input-type=module", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(js.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}
