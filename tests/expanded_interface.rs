use ink_core::{core::CheckedModule, syntax::parse};

fn repeated_records() -> String {
    let mut source = String::from("module Graph;record T0{x:u32,}");
    for i in 1..=27 {
        source.push_str(&format!("record T{i}{{a:T{},b:T{},}}", i - 1, i - 1));
    }
    source
}

#[test]
fn exponential_interface_fails_before_expansion_but_typed_application_is_available() {
    let mut source = repeated_records();
    source.push_str("fn echo(x:T27)->T27{return x;}query read()->u32{return 1;}");
    let module = CheckedModule::from_source(parse(&source).unwrap()).unwrap();
    let error = ink_lowering_js::lower(&module).err().unwrap();
    assert!(
        error.contains("type descriptions alone") && error.contains("build-app"),
        "{error}"
    );
    let app = ink_lowering_js::lower_application(&module).unwrap();
    assert!(app.contains("createState"));
}

#[test]
fn private_record_expansion_respects_the_target_contract() {
    let mut source = repeated_records();
    source.push_str("query read()->u32{return 1;}");
    let module = CheckedModule::from_source(parse(&source).unwrap()).unwrap();
    // Standalone JS includes private records in metadata.named_types.
    let error = ink_lowering_js::lower(&module).err().unwrap();
    assert!(error.contains("type descriptions alone"), "{error}");
    let app = ink_lowering_js::lower_application(&module).unwrap();
    assert!(app.contains("createState"));
}
