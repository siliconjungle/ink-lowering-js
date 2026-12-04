use ink_core::{core::CheckedModule, eval, syntax};
use serde_json::json;
use std::{fs, path::Path};
fn main() {
    let output = std::env::args().nth(1).expect("output directory");
    let output = Path::new(&output);
    fs::create_dir_all(output).unwrap();
    let native=CheckedModule::from_source(syntax::parse("module Native;record Inner{key:u32,unused:f32,}record Outer{inner:Inner,}fn read(r:Outer)->u32{return r.inner.key;}").unwrap()).unwrap();
    assert_eq!(
        baseline::lower(&native).unwrap().javascript,
        candidate::lower(&native).unwrap().javascript,
        "already-native nested inputs need no new conversion machinery"
    );
    let mut manifests = Vec::new();
    for width in [2, 8, 32] {
        let fields = (0..width).map(|i| format!("f{i}:f64,")).collect::<String>();
        let source = format!(
            r#"module demand_bench;
record Payload{{key:u32,{fields}}}
record Row{{child:Payload,items:List<Payload>,spare:f64,}}
fn direct(r:Row)->u32{{return r.child.key+r.child.key;}}
fn scanned(xs:List<Row>)->u32{{return sum(xs.map(fn(r)=>r.child.key));}}
fn projected(xs:List<Row>)->List<u32>{{return xs.map(fn(r)=>r.child.key);}}
fn inner(r:Row)->u32{{return sum(r.items.map(fn(p)=>p.key));}}
fn narrow(r:Row)->f64{{return r.child.f0;}}
fn whole(r:Row)->Payload{{return r.child;}}
fn flat(p:Payload)->u32{{return p.key+p.key;}}
"#
        );
        let declarations = source.split("fn direct").next().unwrap();
        for body in [
            "fn flat(p:Payload)->u32{return p.key+p.key;}",
            "fn whole(r:Row)->Payload{return r.child;}",
        ] {
            let control = CheckedModule::from_source(
                syntax::parse(&format!("{declarations}{body}")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                baseline::lower(&control).unwrap().javascript,
                candidate::lower(&control).unwrap().javascript,
                "unaffected controls must keep their exact emitted bytes"
            );
        }
        let checked = CheckedModule::from_source(syntax::parse(&source).unwrap()).unwrap();
        let before = baseline::lower(&checked).unwrap();
        let after = candidate::lower(&checked).unwrap();
        let mut before_manifest = before.manifest.clone();
        let mut after_manifest = after.manifest.clone();
        // Emitted bytes intentionally differ; all other public claims must agree.
        before_manifest
            .as_object_mut()
            .unwrap()
            .remove("javascript_sha256");
        after_manifest
            .as_object_mut()
            .unwrap()
            .remove("javascript_sha256");
        assert_eq!(before_manifest, after_manifest, "logical manifest");
        let dir = output.join(format!("width-{width}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("source.ink"), &source).unwrap();
        fs::write(dir.join("baseline.mjs"), &before.javascript).unwrap();
        fs::write(dir.join("candidate.mjs"), &after.javascript).unwrap();
        let mut payload = serde_json::Map::new();
        payload.insert("key".into(), json!(7));
        for i in 0..width {
            payload.insert(format!("f{i}"), json!(i as f64 + 0.25));
        }
        let payload = serde_json::Value::Object(payload);
        let row = json!({"child":payload,"items":[payload.clone(),payload.clone()],"spare":0.0});
        let mut oracles = Vec::new();
        for (name, args) in [
            ("direct", json!([row])),
            ("scanned", json!([[row.clone(), row.clone()]])),
            ("projected", json!([[row.clone(), row.clone()]])),
            ("inner", json!([row])),
            ("narrow", json!([row])),
            ("whole", json!([row])),
            ("flat", json!([payload])),
        ] {
            let f = checked
                .program()
                .functions
                .iter()
                .find(|f| f.name == name)
                .unwrap();
            let values = args
                .as_array()
                .unwrap()
                .iter()
                .zip(&f.params)
                .map(|(v, (_, ty))| {
                    eval::Value::from_program_json(v, ty, checked.program()).unwrap()
                })
                .collect();
            let expected = eval::call_checked(&checked, name, values, &mut 10_000_000)
                .unwrap()
                .json();
            oracles.push(json!({"name":name,"args":args,"expected":expected}));
        }
        fs::write(
            dir.join("oracles.json"),
            serde_json::to_vec(&oracles).unwrap(),
        )
        .unwrap();
        manifests.push(json!({"width":width,"core":checked.identity().unwrap(),"baseline_bytes":before.javascript.len(),"candidate_bytes":after.javascript.len()}));
    }
    fs::write(
        output.join("emissions.json"),
        serde_json::to_vec_pretty(&manifests).unwrap(),
    )
    .unwrap();
}
