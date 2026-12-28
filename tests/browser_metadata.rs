use ink_core::{core::CheckedModule, syntax::parse};
use ink_lowering_js::{lower, lower_with_metadata, MetadataEncoding};
use std::{fs, process::Command};

#[test]
fn parsed_descriptors_match_the_literal_interface_and_executable() {
    let source = r#"module BrowserData;
record Leaf { id:u32, label:String, }
record Branch { leaf: Leaf, values: List<f32>, }
fn head(b: Branch)->Leaf {return b.leaf;}
fn size(b: Branch)->u32 {return length(b.values);}
fn passthrough(xs: List<Branch>)->List<Branch> {return xs;}
"#;
    let module = CheckedModule::from_source(parse(source).unwrap()).unwrap();
    let plain = lower(&module).unwrap();
    let mut parsed = lower_with_metadata(&module, MetadataEncoding::Parsed).unwrap();
    assert!(plain.javascript.contains("export const metadata = {"));
    assert!(parsed
        .javascript
        .contains("export const metadata = JSON.parse('"));
    assert_eq!(parsed.manifest["metadata_encoding"], "parsed");
    assert_ne!(
        plain.manifest["javascript_sha256"],
        parsed.manifest["javascript_sha256"]
    );
    parsed
        .manifest
        .as_object_mut()
        .unwrap()
        .remove("metadata_encoding");
    parsed.manifest["javascript_sha256"] = plain.manifest["javascript_sha256"].clone();
    assert_eq!(plain.manifest, parsed.manifest);

    let root = std::env::temp_dir().join(format!("ink-descriptor-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("plain.mjs"), plain.javascript).unwrap();
    fs::write(root.join("browser.mjs"), parsed.javascript).unwrap();
    let test = r#"
import * as plain from './plain.mjs';
import * as browser from './browser.mjs';
import assert from 'node:assert/strict';
assert.deepEqual(plain.metadata,browser.metadata);
assert.deepEqual(Object.keys(plain),Object.keys(browser));
assert.ok(Object.isFrozen(browser.metadata.functions[0].params[0].type));
const obj={leaf:{id:331,label:"name'\\☀"},values:[-0,1.125]};
for(const [name,args] of [['head',[obj]],['size',[obj]],['passthrough',[[obj]]]]){
  assert.deepEqual(plain.callOwned(name,args),browser.callOwned(name,args));
  assert.deepEqual(plain.call(name,args),browser.call(name,args));
  assert.deepEqual(Object.keys(plain.valueCodecs[name]),Object.keys(browser.valueCodecs[name]));
}
"#;
    let out = Command::new("node")
        .current_dir(&root)
        .args(["--input-type=module", "-e", test])
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
