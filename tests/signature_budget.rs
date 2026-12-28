use ink_core::{core::CheckedModule, syntax::parse};
use std::{fmt::Write, fs, process::Command};

#[test]
fn linked_declarations_get_readers_beyond_the_shared_component_allowance() {
    // One anonymous argument and one nominal record per helper. Both the
    // reader and the component converters cross the old 4,096-helper ceiling.
    let mut source = String::from("module ManySignatures;\n");
    for i in 0..=4096 {
        writeln!(source, "record Row{i}{{value:u32,}}").unwrap();
        writeln!(source, "fn echo{i}(row:Row{i})->Row{i}{{let rows=[row].map(fn(item)=>item);return rows.at_or(0,row);}}").unwrap();
    }
    let module = CheckedModule::from_source(parse(&source).unwrap()).unwrap();
    let emission = ink_lowering_js::lower(&module).unwrap();
    assert_eq!(
        emission.manifest["functions"].as_array().unwrap().len(),
        4097
    );
    let path = std::env::temp_dir().join(format!("ink-many-signatures-{}.mjs", std::process::id()));
    let checks = r#"
import assert from 'node:assert/strict';
const lanes=metadata.prepared_compiled.functions;
assert.equal(lanes[0].factory, true);
assert.equal(lanes.at(-1).factory, false);
assert.match(lanes.at(-1).reason, /budget/);
for (const name of ['echo0','echo2048','echo4096']) {
    const input = {value: 0xffffffff};
    const output = callOwned(name, [input]);
    assert.deepEqual(output, input);
    assert.notEqual(output, input);
    const codec=compiledValues[name];
    const token=prepareCompiled(name, [[0,codec.params[0].capture(input)]]);
    assert.deepEqual(codec.result.materialize(callPreparedCompiled(token,[])), input);
    const {arguments: args, result} = valueCodecs[name];
    assert.deepEqual(result.decode(result.encode(output)), output);
    assert.deepEqual(args.decode(args.encode({row:input})), {row:input});
    assert.throws(()=>args.decode(args.encode({row:input}),{nodes:1}));
}
"#;
    fs::write(&path, emission.javascript + checks).unwrap();
    let result = Command::new("node").arg(&path).output().unwrap();
    fs::remove_file(path).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
            .chars()
            .take(2000)
            .collect::<String>()
    );
}
