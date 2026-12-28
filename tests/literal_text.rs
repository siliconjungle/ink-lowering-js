use ink_core::{core::CheckedModule,eval,syntax::{self,Expr,Type}};
use std::{fs,process::Command};

#[test]
fn repeated_literal_text_keeps_numeric_contexts_and_exact_payloads(){
    let source=r#"module literal_text;
fn contexts()->List<u32>{
 let small:u32=7;let wide:u64=7;let signed:i32=7;let single:f32=7;let double:f64=7;
 return [small,word_narrow_u64_to_u32(wide),choose(signed==7,7,0),f32_bits(single),word_narrow_u64_to_u32(f64_bits(double)),word_narrow_u64_to_u32(wrapping_shr(f64_bits(double),32))];
}
fn raw32()->List<u32>{return [f32_bits(0.0),f32_bits(0.0),f32_bits(0.0),f32_bits(0.0)];}
fn raw64()->List<u64>{return [f64_bits(0.0f64),f64_bits(0.0f64),f64_bits(0.0f64),f64_bits(0.0f64)];}
fn copies()->List<f32>{return [7.0,-0.0,7.0];}
fn reinterpreted()->List<u64>{return [word_widen_u32_to_u64(f32_bits(f32_from_bits(2141266757))),word_widen_u32_to_u64(f32_bits(f32_from_bits(4290777652))),f64_bits(f64_from_bits(9218868437227405313)),f64_bits(f64_from_bits(18444492273895871045))];}
fn count_words()->List<u32>{let output:Buffer<u32>=buffer_fill(7,7);return repeat(7,output,fn(i,out)=>out.set(i,7)).freeze();}
"#;
    let mut program=syntax::parse(source).unwrap();
    for (name,words)in [("raw32",vec![0,2147483648,1,2139095039]),("raw64",vec![0,9223372036854775808,1,9218868437227405311])]{
        let f=program.functions.iter_mut().find(|f|f.name==name).unwrap();
        let Expr::Call(_,items)=&mut f.body else{panic!("literal list shape")};
        for(item,word)in items.iter_mut().zip(words){let Expr::Call(_,args)=item else{panic!("bit projection")};args[0]=if name=="raw32"{Expr::Float(word as u32)}else{Expr::Double(word)};}
    }
    let module=CheckedModule::from_source(program).unwrap();
    let cases=["contexts","raw32","raw64","reinterpreted","count_words"].map(|name|{
        let value=eval::call(module.program(),name,vec![],&mut 1_000_000).unwrap().json();
        serde_json::json!({"name":name,"expected":value.as_array().unwrap().iter().map(|v|v.to_string()).collect::<Vec<_>>()})
    });
    let root=std::env::temp_dir().join(format!("ink-literal-text-{}",std::process::id()));fs::create_dir_all(&root).unwrap();
    fs::write(root.join("program.mjs"),ink_lowering_js::lower(&module).unwrap().javascript).unwrap();
    fs::write(root.join("cases.json"),serde_json::to_vec(&cases).unwrap()).unwrap();
    fs::write(root.join("check.mjs"),r#"import assert from 'node:assert/strict';import fs from 'node:fs';import {functions as f} from './program.mjs';
for(const c of JSON.parse(fs.readFileSync(new URL('cases.json',import.meta.url))))assert.deepEqual(f[c.name]().map(String),c.expected,c.name);
const a=f.copies();assert.equal(a[0],7);assert.ok(Object.is(a[1],-0));a[0]=99;assert.equal(f.copies()[0],7);
"#).unwrap();
    let result=Command::new("node").arg(root.join("check.mjs")).output().unwrap();fs::remove_dir_all(root).unwrap();
    assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
    // A literal cache grants no admission to non-finite core literals. Their
    // exact bit payloads enter only through the explicit reinterpretation above.
    for word in [2139095040,2141266757,4290777652]{
        let mut p=syntax::parse("module invalid_literal;fn value()->f32{return 0.0;}").unwrap();
        p.functions[0].body=Expr::Float(word);
        assert!(CheckedModule::from_source(p).err().unwrap().contains("non-finite float literal"));
    }
    for word in [9218868437227405312,9218868437227405313,18444492273895871045]{
        let mut p=syntax::parse("module invalid_literal;fn value()->f64{return 0.0f64;}").unwrap();
        p.functions[0].body=Expr::Double(word);
        assert!(CheckedModule::from_source(p).err().unwrap().contains("non-finite"));
    }
}

fn large_module(distinct:bool,variables:bool,single:bool)->CheckedModule{
    let list=std::iter::repeat_n(if variables{"x"}else{"7"},100).collect::<Vec<_>>().join(",");
    let mut program=syntax::parse(&format!("module literal_budget;fn entry(x:u32)->List<u32>{{return [{list}];}}")).unwrap();
    let template=program.functions[0].clone();
    program.functions=(0..2001).map(|i|{
        let mut f=template.clone();f.name=format!("entry{i}");
        if distinct{let Expr::Call(_,values)=&mut f.body else{panic!("literal list shape")};for(j,value)in values.iter_mut().enumerate(){*value=Expr::Num((i*100+j)as u64);}}
        f
    }).collect();
    if single {
        // The same source work concentrated in one helper must still
        // exhaust its budget unless the literal text is reusable.
        let mut values=Vec::new();
        for f in &mut program.functions {
            let Expr::Call(_,items)=&mut f.body else {panic!("literal list shape")};
            values.append(items);
        }
        program.functions.truncate(1);
        program.functions[0].body=Expr::Call("list".into(),values);
    }
    CheckedModule::from_source(program).unwrap()
}

#[test]
fn shared_literals_fit_while_distinct_literals_and_variable_work_remain_bounded(){
    let repeated=large_module(false,false,false);
    let emission=ink_lowering_js::lower(&repeated).unwrap();
    assert_eq!(emission.manifest["functions"].as_array().unwrap().len(),2001);
    assert_eq!(repeated.program().functions[0].params[0].1,Type::U32);
    // Independent function bodies each receive a fresh bounded allowance.
    ink_lowering_js::lower(&large_module(false,true,false)).unwrap();
    ink_lowering_js::lower(&large_module(false,false,true)).unwrap();
    for module in [large_module(true,false,true),large_module(false,true,true)]{
        let error=ink_lowering_js::lower(&module).err().expect("ordinary emission must retain its work limit");
        assert!(error.contains("JavaScript emission budget exceeded"),"{error}");
    }
}
