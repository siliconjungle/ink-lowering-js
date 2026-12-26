use ink_core::{core::CheckedModule, syntax::parse};
use ink_lowering_js::{lower, lower_application};
use serde_json::Value;
use std::{fs, process::Command};

fn check(source: &str) -> CheckedModule {
    CheckedModule::from_source(parse(source).unwrap()).unwrap()
}

fn table(source: &str) -> Value {
    let line = source
        .lines()
        .find_map(|line| line.strip_prefix("const __namedTypes="))
        .unwrap();
    serde_json::from_str(line.strip_suffix(';').unwrap()).unwrap()
}

#[test]
fn applications_do_not_expand_private_types_into_a_second_manifest() {
    let module = check(
        r#"module game;
record Position { x:u32, y:u32, }
record Inventory { point:Position, trail:List<Position>, }
record Internal { active:Inventory, backup:Inventory, }
fn privateStep(q:Internal)->Internal{return q;}
query at(point:Position)->Position{return point;}"#,
    );
    let app = lower_application(&module).unwrap();
    assert_eq!(table(&app), serde_json::json!({}));
    let plain = lower(&module).unwrap();
    let named = table(&plain.javascript);
    assert!(named.get("Internal").is_some());
    assert_eq!(named, plain.manifest["named_types"]);
}

#[test]
fn recursive_state_references_round_trip_without_private_entries() {
    let module = check(
        r#"module game;
enum Tree { Leaf(u32), Node(List<Tree>), }
record Hidden { backup:Tree, }
fn leaf(n:u32)->Tree{return Tree.Leaf(n);}
fn branch(t:Tree)->Tree{return Tree.Node(list(t));}
state Trees:Table<u32,Tree> = Table.empty();
enum Error { Failed, }
change put(t:Tree)->Result<Unit,Error> writes(Trees) {Trees.put(0,t);return Ok(());}
query get()->Option<Tree> reads(Trees) {return Trees.get(0);}"#,
    );
    let app = lower_application(&module).unwrap();
    let named = table(&app);
    assert!(!named.as_object().unwrap().is_empty());
    assert!(named.get("Hidden").is_none());
    let plain = lower(&module).unwrap();
    let dir = std::env::temp_dir().join(format!("ink-state-names-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plain.mjs"), plain.javascript).unwrap();
    fs::write(dir.join("app.mjs"), app).unwrap();
    fs::write(
        dir.join("check.mjs"),
        r#"
import assert from 'node:assert/strict';
import * as plain from './plain.mjs';
import * as app from './app.mjs';
const control=plain.createState(), state=app.createState();
const branch=t=>plain.call('branch',[t]);
const t=branch(branch(plain.call('leaf',[7])));
assert.deepEqual(state.invoke_json('put',[t]),control.invoke_json('put',[t]));
const expected=control.invoke_json('get',[]).result;
assert.deepEqual(expected.Some,t);
assert.deepEqual(state.invoke_json('get',[]).result,expected);
"#,
    )
    .unwrap();
    let output = Command::new("node")
        .arg("check.mjs")
        .current_dir(&dir)
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
