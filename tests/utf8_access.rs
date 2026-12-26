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
pub fn at(s:String,i:u32)->Option<u32>{return string_byte_at(s,i);}
pub fn cut(s:String,a:u32,b:u32)->Option<String>{return string_slice(s,a,b);}"#,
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
            for &j in &indices {
                add("cut", json!([s, i, j]));
            }
        }
    }
    let long = "01234567".repeat(512);
    add("at", json!([long, 4095]));
    add("cut", json!([long, 2046, 2049]));

    let mut js = ink_lowering_js::lower(&checked).unwrap().javascript;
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
