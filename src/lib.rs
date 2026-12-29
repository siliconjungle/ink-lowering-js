//! Literal JavaScript emission for checked pure Ink, with no optimisation laws.
use ink_core::{check, core::CheckedModule, syntax::*, LangResult};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub struct Emission {
    pub javascript: String,
    pub manifest: Value,
}
mod metadata;
pub use metadata::MetadataEncoding;
mod data_images;
mod literal_tables;
pub use data_images::{DataEmission, lower_with_data_images, lower_data_images_with_metadata};
mod value_links;
pub use value_links::{LibraryEmission, LinkInput, lower_library};
pub mod definition;
pub mod portable_definition;
mod state;
mod named_types;
mod record_constructors;
mod state_capture;
mod state_float;
mod value_layout;
mod sum_layout;
mod owned_values;
mod wire_values;
mod compiled_values;
mod call_boundaries;
mod input_projection;
mod constructors;
mod value_capture;
mod value_reduce;
mod primitives;
mod count_carrier;
mod prepared;
mod helper_inline;
mod field_arguments;
mod scalar_records;
mod float_islands;
type Env = BTreeMap<String, (String, Type)>;
// Core depth counts edges. The emitter counts frames, including the root.
const EXPRESSION_DEPTH: usize = ink_core::core::MAX_EXPRESSION_DEPTH + 1;
/// Fixed word operations with JavaScript's own 32-bit operators. u32 values
/// are Numbers in [0, 2^32) and i32 values Numbers in [-2^31, 2^31); the
/// operators work on exactly those 32 bits, and shift counts are taken modulo
/// 32 just as the source semantics require. u64 values are BigInts in
/// [0, 2^64): and/or/xor stay in range and other results wrap explicitly.
/// Operands may be evaluated only once, so rotations call shared helpers.
pub(crate) fn word_expression(name: &str, a: &str, b: &str, t: &Type) -> String {
    // Width conversions cross Number/BigInt carriers; bind the operand once
    // at the call site and preserve the exact unsigned low bits.
    if name == "word_widen_u32_to_u64" { return format!("BigInt({a})"); }
    if name == "word_narrow_u64_to_u32" { return format!("Number(BigInt.asUintN(32,{a}))"); }
    match t {
        Type::U32 | Type::I32 => {
            let signed = *t == Type::I32;
            let fit = |e: String| if signed { format!("(({e})|0)") } else { format!("(({e})>>>0)") };
            match name {
                "word_not" => fit(format!("~({a})")),
                "word_and" => fit(format!("({a})&({b})")),
                "word_or" => fit(format!("({a})|({b})")),
                "word_xor" => fit(format!("({a})^({b})")),
                "wrapping_shl" => fit(format!("({a})<<({b})")),
                "wrapping_shr" => if signed { format!("(({a})>>({b}))") } else { format!("(({a})>>>({b}))") },
                "rotate_left" => fit(format!("__rotl32({a},{b})")),
                _ => fit(format!("__rotr32({a},{b})")),
            }
        }
        _ => match name {
            "word_not" => format!("BigInt.asUintN(64,~({a}))"),
            "word_and" => format!("(({a})&({b}))"),
            "word_or" => format!("(({a})|({b}))"),
            "word_xor" => format!("(({a})^({b}))"),
            "wrapping_shl" => format!("BigInt.asUintN(64,({a})<<BigInt(({b})&63))"),
            "wrapping_shr" => format!("(({a})>>BigInt(({b})&63))"),
            "rotate_left" => format!("__rotl64({a},{b})"),
            _ => format!("__rotr64({a},{b})"),
        },
    }
}
fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}
// Known field names can be part of the literal's static shape. Only
// "__proto__": value has special syntax (a prototype setter). Keep that
// key computed to create the ordinary own data property Ink requires.
fn record_key(name: &str) -> String {
    if name == "__proto__" {
        r#"["__proto__"]"#.to_owned()
    } else {
        quote(name)
    }
}
// Decimal literals round-trip finite binary64 values, including signed zero.
pub(crate) fn double_literal(bits: u64) -> String {
    let value = f64::from_bits(bits);
    if value.is_finite() { format!("{value:?}") } else { nonfinite(value) }
}
fn nonfinite(value: f64) -> String {
    if value.is_nan() { "NaN" } else if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
}
// Every finite binary32 value embeds exactly in binary64. Spell that binary64
// value directly; formatting the f32 itself could instead round to a different
// JS Number (for example 0.1).
fn float_literal(bits: u32) -> String {
    let value = f32::from_bits(bits);
    if value.is_finite() { format!("{:?}", f64::from(value)) } else { nonfinite(f64::from(value)) }
}
// Describing a type serializes the program's declarations. One emission
// describes thousands of types of one program, so `lower_with_layout`
// serializes that program's declarations once and leaves them here while it
// holds the program borrowed. The address identifies the program only for
// that borrow; any other program takes the ordinary path below.
thread_local! {
    static DECLARED: std::cell::RefCell<Option<(usize, [Value; 3])>> = const { std::cell::RefCell::new(None) };
}
struct DeclaredScope(Option<(usize, [Value; 3])>);
impl DeclaredScope {
    fn enter(p: &Program) -> Self {
        let declared = (|| Some([
            serde_json::to_value(&p.records).ok()?,
            serde_json::to_value(&p.enums).ok()?,
            serde_json::to_value(&p.ids).ok()?,
        ]))();
        let current = declared.map(|values| (p as *const Program as usize, values));
        Self(DECLARED.with(|slot| slot.replace(current)))
    }
}
impl Drop for DeclaredScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        DECLARED.with(|slot| *slot.borrow_mut() = previous);
    }
}
// A full export embeds all logical signatures in one JavaScript module.
// Even a very small checked program can describe a tree with billions of
// fields. Reject only when the type JSON alone exceeds V8's 64-bit string
// limit (v8::String::kMaxLength), before expanding that tree.
fn check_module_size(p: &Program) -> LangResult<()> {
    const V8_MAX_STRING_LENGTH: usize = (1 << 29) - 24;
    DECLARED.with(|slot| {
        let declared = slot.borrow();
        let Some((program, [records, enums, ids])) = declared.as_ref() else {return Ok(());};
        if *program != p as *const Program as usize {return Ok(());}
        let types = p.functions.iter().flat_map(|f|
            f.params.iter().map(|(_,ty)|ty).chain(std::iter::once(&f.result)));
        let bounds = ink_abi::descriptor_size::estimate(types, records, enums, ids)?;
        let size = bounds.signatures.saturating_add(bounds.named);
        if size > V8_MAX_STRING_LENGTH {
            return Err(format!(
                "full JavaScript export needs at least {size} code units for type descriptions alone, exceeding V8's {V8_MAX_STRING_LENGTH} limit. Use build-app for an application or split the exported interface"
            ));
        }
        Ok(())
    })
}

// Inspect the same kinds as the representation bridge without printing the
// entire interface (potentially many MiB) to search for a descriptor tag.
fn has_carrier(value: &Value, kinds: &[&str]) -> bool {
    match value {
        Value::Object(object) => object.get("kind").and_then(Value::as_str)
            .is_some_and(|kind| kinds.contains(&kind))
            || object.values().any(|item| has_carrier(item, kinds)),
        Value::Array(items) => items.iter().any(|item| has_carrier(item, kinds)),
        _ => false,
    }
}

fn descriptor(t: &Type, p: &Program, _seen: &mut BTreeSet<String>) -> LangResult<Value> {
    DECLARED.with(|slot| match slot.borrow().as_ref() {
        Some((program, [records, enums, ids])) if *program == p as *const Program as usize => {
            ink_abi::describe(t, records, enums, ids)
        }
        _ => ink_abi::describe(t, &p.records, &p.enums, &p.ids),
    })
}
fn arithmetic(op: &str, a: &str, b: &str, t: &Type) -> String {
    match t {
        Type::U64 => format!("__u64(({a}) {op} ({b}))"),
        Type::Int => format!("(({a}) {op} ({b}))"),
        Type::U32 => {
            if op == "*" {
                format!("(Math.imul({a},{b}) >>> 0)")
            } else {
                format!("((({a}) {op} ({b})) >>> 0)")
            }
        }
        Type::I32 => {
            if op == "*" {
                format!("Math.imul({a},{b})")
            } else {
                format!("((({a}) {op} ({b})) | 0)")
            }
        }
        Type::F32 => format!("__bits(__float({a}) {op} __float({b}))"),
        Type::F64 => format!("(({a}) {op} ({b}))"),
        _ => unreachable!("checked arithmetic type"),
    }
}
fn zero(t: &Type) -> &'static str {
    if matches!(t, Type::U64 | Type::Int) {
        "0n"
    } else {
        "0"
    }
}

// Reassert checked word types at collection loads. This is an identity on
// admitted values, including ordinary Array inputs; it lets the JS engine keep
// word arithmetic in integer registers without changing storage or loop order.
fn word_load(value: &str, t: &Type) -> String {
    match t {
        Type::U32 => format!("({value}>>>0)"),
        Type::I32 => format!("({value}|0)"),
        _ => value.into(),
    }
}

/// A list pipeline: a source list (or two lists zipped by a callback) and the
/// map/filter stages applied to it, innermost first. Emitted as one loop, it
/// allocates no intermediate lists and traverses its input once.
struct Pipeline<'a> {
    source: &'a Expr,
    zip: Option<(&'a Expr, &'a Expr)>,
    stages: Vec<(&'a str, &'a Expr, &'a Expr)>,
}
fn pipeline(e: &Expr) -> Pipeline<'_> {
    let mut stages = vec![];
    let mut current = e;
    let mut zip = None;
    loop {
        match current {
            Expr::Method(xs, m, args)
                if (m == "map" || m == "filter") && args.len() == 1 && matches!(args[0], Expr::Lambda(..)) =>
            {
                stages.push((m.as_str(), &args[0], current));
                current = xs;
            }
            Expr::Method(xs, m, args) if m == "zip" && args.len() == 2 && matches!(args[1], Expr::Lambda(..)) => {
                zip = Some((&args[0], &args[1]));
                stages.push(("zip", &args[1], current));
                current = xs;
                break;
            }
            _ => break,
        }
    }
    stages.reverse();
    Pipeline { source: current, zip, stages }
}
enum Sink {
    Collect,
    Sum,
    Count,
    // Keep presence separate from the value (e.g. unit or an empty option).
    First(String),
}

/// Mark each public entry that directly or transitively requires the
/// parallel runtime. Propagate from primitive calls to their callers once
/// per function, including through cycles and shared helpers.
fn parallel_entries(p: &Program) -> Vec<bool> {
    let mut needs = vec![false; p.functions.len()];
    let mut work = Vec::new();
    for (i, f) in p.functions.iter().enumerate() {
        ink_core::analysis::walk(&f.body, |node| match node {
            Expr::Call(name, _) if name == "parallel_map" => needs[i] = true,
            Expr::Method(_, name, _) if name == "map_parallel" => needs[i] = true,
            _ => {}
        });
        if needs[i] {
            work.push(i);
        }
    }
    // Most programs contain no parallel operations. In that case no call
    // graph is required and we need no temporary edges or name lookups.
    if work.is_empty() {
        return needs;
    }
    let mut callers = vec![Vec::new(); p.functions.len()];
    for (caller, f) in p.functions.iter().enumerate() {
        if needs[caller] {
            continue;
        }
        ink_core::analysis::walk(&f.body, |node| {
            if let Expr::Call(name, _) = node {
                if let Some((callee, _)) = ink_core::declarations::resolve(p, name) {
                    callers[callee].push(caller);
                }
            }
        });
    }
    while let Some(callee) = work.pop() {
        for &caller in &callers[callee] {
            if !needs[caller] {
                needs[caller] = true;
                work.push(caller);
            }
        }
    }
    needs
}

#[test]
fn parallel_flags_propagate_through_deep_calls_and_cycles_in_one_direction() {
    let mut p = ink_core::syntax::parse("module flags;fn leaf()->u32{return 0;}").unwrap();
    let template = p.functions[0].clone();
    let call = |i: usize| Expr::Call(format!("helper_{i}"), vec![]);
    // Exercise the graph pass alone. The checked frontend separately
    // enforces recursion and call-depth limits.
    p.functions.clear();
    for i in 0..4096 {
        let mut f = template.clone();
        f.name = format!("helper_{i}");
        f.body = match i {
            0 => call(1),
            1 => call(0),
            2 => Expr::Call("parallel_map".into(), vec![call(0)]),
            3 => call(4),
            4 => Expr::Call("unresolved".into(), vec![call(3), call(2)]),
            5 => Expr::Method(Box::new(call(1)), "map_parallel".into(), vec![]),
            6 => Expr::Call("unresolved".into(), vec![call(4), call(4), call(5)]),
            _ => call(i - 1),
        };
        p.functions.push(f);
    }
    ink_core::declarations::indexed(&p, || {
        let flags = parallel_entries(&p);
        assert_eq!(flags.len(), p.functions.len());
        assert_eq!(&flags[..2], [false, false]);
        assert!(flags[2..].iter().all(|v| *v));
    });
}

#[derive(Clone)]
struct TypedEquality<'a> {
    p: &'a Program,
    prefix: &'static str,
    native_f32: bool,
    elisions: BTreeSet<String>,
    sums:sum_layout::Sums,
    equalities: BTreeMap<String, (String, String)>,
}
impl<'a> TypedEquality<'a> {
    fn new(p: &'a Program, prefix: &'static str) -> Self {
        Self { p, prefix, native_f32: false, elisions: BTreeSet::new(), sums:Default::default(), equalities: BTreeMap::new() }
    }
    fn source(&self) -> String {
        self.equalities.values().map(|(_, source)| source.as_str()).collect()
    }
    // Fixed structural equality compares contained F32 bits in either carrier;
    // top-level scalar F32 equality alone uses IEEE comparison.
    fn expr(&mut self, t: &Type, a: &str, b: &str) -> LangResult<String> {
        // Stored-value identity: a NaN equals itself and the zeros differ.
        if *t==Type::F64{return Ok(format!("Object.is({a},{b})"));}
        if self.native_f32 && *t == Type::F32 {
            return Ok(format!("Object.is({a},{b})"));
        }
        let key = serde_json::to_string(t).map_err(|e| e.to_string())?;
        if let Some((name, _)) = self.equalities.get(&key) {
            return Ok(format!("{name}({a},{b})"));
        }
        let composite = matches!(
            t,
            Type::List(_) | Type::Vector(..) | Type::Option(_) | Type::Result(..)
        ) || matches!(t, Type::Named(n) if self.p.records.contains_key(n));
        if !composite {
            return Ok(format!("({a}==={b})"));
        }
        let name = format!("{}{}", self.prefix, self.equalities.len());
        self.equalities
            .insert(key.clone(), (name.clone(), String::new()));
        let body = match t {
            Type::List(inner) | Type::Vector(inner, _) => {
                let item = self.expr(inner, "a[i]", "b[i]")?;
                format!("if(a.length!==b.length)return false;for(let i=0;i<a.length;i++)if(!({item}))return false;return true;")
            }
            Type::Option(inner) => {
                let item = self.expr(inner, "a.Some", "b.Some")?;
                format!("const x=Object.hasOwn(a,'Some');return x===Object.hasOwn(b,'Some')&&(!x||{item});")
            }
            Type::Result(ok, err) => {
                let yes = self.expr(ok, "xv.Ok", "yv.Ok")?;
                let no = self.expr(err, "xv.Err", "yv.Err")?;
                let av=self.sums.view_type(self.p,t,"a")?;let bv=self.sums.view_type(self.p,t,"b")?;
                format!("const xv={av},yv={bv},x=Object.hasOwn(xv,'Ok');return x===Object.hasOwn(yv,'Ok')&&(x?{yes}:{no});")
            }
            Type::Named(n) => {
                let fields = self.p.records[n].clone();
                if self.elisions.contains(n) {
                    let child=self.expr(&fields[0].1,"a","b")?;
                    self.equalities.insert(key,(name.clone(),format!("function {name}(a,b){{return {child};}}\n")));
                    return Ok(format!("{name}({a},{b})"));
                }
                let checks = fields
                    .iter()
                    .map(|(field, ty)| {
                        self.expr(
                            ty,
                            &format!("a[{}]", quote(field)),
                            &format!("b[{}]", quote(field)),
                        )
                    })
                    .collect::<LangResult<Vec<_>>>()?;
                format!(
                    "return {};",
                    if checks.is_empty() {
                        "true".into()
                    } else {
                        checks.join("&&")
                    }
                )
            }
            _ => unreachable!(),
        };
        self.equalities.insert(
            key,
            (
                name.clone(),
                format!("function {name}(a,b){{if(a===b)return true;{body}}}\n"),
            ),
        );
        Ok(format!("{name}({a},{b})"))
    }
}
/// The `(field, local)` pairs of one split record.
type Fields = std::rc::Rc<[(String, String)]>;
// Keep one copy of each long ASCII literal. Private function calls still
// pass ordinary strings. Membership only establishes UTF-8 byte addressing,
// never a trusted host value. Encounter order fixes reproducible indices.
#[derive(Default)]
struct AsciiLiterals<'a> {
    slots: std::collections::HashMap<&'a str, usize>,
    values: Vec<&'a str>,
    bytes: usize,
}

impl<'a> AsciiLiterals<'a> {
    fn admit(&mut self, s: &'a str) {
        const MAX_BYTES: usize = 32 * 1024 * 1024;
        if s.len() < 64 || s.len() > MAX_BYTES - self.bytes || self.values.len() == 32_768 {
            return;
        }
        if s.is_ascii() && !self.slots.contains_key(s) {
            self.slots.insert(s, self.values.len());
            self.values.push(s);
            self.bytes += s.len();
        }
    }

    fn value(&self, s: &str) -> String {
        if s.len() >= 64 {
            if let Some(index) = self.slots.get(s) {
                return format!("__ink_text[{index}]");
            }
        }
        quote(s)
    }

    fn emit(&self, out: &mut String) {
        out.push_str("const __ink_text=[");
        for text in &self.values {
            out.push_str(&quote(text));
            out.push(',');
        }
        out.push_str("];\n");
    }
}

/// Every expression node inside a function body of `p`, by address.
fn program_nodes<'a>(p: &'a Program, literals: &mut AsciiLiterals<'a>) -> std::collections::HashSet<usize> {
    let mut nodes = std::collections::HashSet::new();
    let mut byte_access = false;
    let mut pending: Vec<&Expr> = p.functions.iter().map(|f| &f.body).collect();
    while let Some(e) = pending.pop() {
        if nodes.insert(e as *const Expr as usize) {
            match e {
                Expr::String(s) => literals.admit(s),
                Expr::Call(name, _) if name == "string_byte_at" || name == "string_slice" => {
                    byte_access = true;
                }
                _ => {}
            }
            pending.extend(ink_core::analysis::children(e));
        }
    }
    if !byte_access {
        *literals = AsciiLiterals::default();
    }
    nodes
}
/// Only an immediate split loop update can consume branch components
/// directly. Keep ordinary values (including host results) materialized.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExprUse {
    Value,
    Count,
    SplitUpdate,
    FieldArgument,
    FoldInteger,
}
impl ExprUse {
    fn update(split: bool) -> Self {
        if split { Self::SplitUpdate } else { Self::Value }
    }
}
struct Emitter<'a> {
    tables: ink_core::collection_facts::tables::LiteralTables<'a>,
    ascii_literals: AsciiLiterals<'a>,
    data_images: BTreeMap<usize, String>,
    inferred_types: std::cell::RefCell<check::Env>,
    /// Addresses of the expression nodes owned by `p`. They are borrowed for
    /// the emitter's whole life, so an address names one unchanging source
    /// expression. Temporary expressions built during emission never appear.
    program_nodes: std::collections::HashSet<usize>,
    /// The type already inferred for a program node under each expected
    /// context. A node's free variables have the same types wherever it is
    /// emitted, so the answer is the same on every later visit. Debug builds
    /// recompute and compare on each reuse.
    inferred: std::cell::RefCell<std::collections::HashMap<usize, Vec<(Option<Type>, Type)>>>,
    p: &'a Program,
    next: usize,
    budget: usize,
    diagnostic_context: String,
    // Repeated scalar literal text is context-free after its exact numeric type
    // and carrier mode are known. This caches emitted text, never runtime values
    // or generated locals. Every new entry still spends the ordinary budget.
    literal_text: BTreeMap<(u8,u64,bool,bool),String>,
    depth: usize,
    lines: String,
    callbacks: Vec<(String, String)>,
    equality: TypedEquality<'a>,
    native_f32: bool,
    // Every public/compiled/state ingress captures normalized F32 descendants.
    // Pure-only modules retain borrowed host containers and lazy typed reads.
    captured_f32: bool,
    /// Unique-ownership facts of the function being emitted (see
    /// `ink_core::in_place`). Empty for recursive functions.
    in_place: ink_core::in_place::InPlace,
    /// Immutable lexical records and loop-carried records held as one
    /// local per field. Maps each fresh logical binding to its components.
    /// Field lists are shared: optional emission snapshots this map before
    /// every attempt, and a snapshot must not copy each list.
    split: BTreeMap<String, Fields>,
    /// Immutable emitted locals known to hold rounded native Numbers, rather
    /// than the tagged F32 carrier. Never applied to mutable loop/call slots.
    f32_numbers: BTreeSet<String>,
    /// Values already in the internal F32 carrier: rounded Numbers or exact
    /// NaN tags. This is a representation invariant, not a Number/range fact.
    /// Mutable scalar slots enter only when every emitted store preserves it.
    normalized_f32: BTreeSet<String>,
    /// Fresh immutable arithmetic locals in otherwise bit-carrier modules.
    /// Ordinary observations encode their exact F32 bits before leaving scope.
    bit_f32_numbers: BTreeSet<String>,
    float_scan_work: usize,
    /// Fresh const bindings can be renamed without copying. Mutable loop,
    /// branch and recursive-call slots must still be snapshotted by bind().
    immutable_locals: BTreeSet<String>,
    /// Checked source sum-method sites for the bounded preparation opportunity
    /// scan. Keys use the core visitor's borrowed-expression identity convention.
    prepared_sums: BTreeMap<usize, bool>,
    local_values: scalar_records::LocalValues,
    outlines: scalar_records::Outlines,
    inline_depth: usize,
    inline_nodes: usize,
    inline_source: usize,
    record_constructors: record_constructors::Constructors,
}
/// Fields of an emitted record literal whose values are all plain locals.
fn record_literal_fields(value: &str, fields: &[String]) -> Option<Vec<String>> {
    let mut rest = value.strip_prefix("({")?.strip_suffix("})")?;
    let mut locals = Vec::with_capacity(fields.len());
    for (i, field) in fields.iter().enumerate() {
        if i != 0 {
            rest = rest.strip_prefix(',')?;
        }
        // Consume the exact quoted name before looking for a separator.
        rest = rest.strip_prefix(&record_key(field))?.strip_prefix(':')?;
        let (local, tail) = rest.split_at(rest.find(',').unwrap_or(rest.len()));
        if local.len() < 2 || !local.starts_with('v') || !local[1..].bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        locals.push(local.to_owned());
        rest = tail;
    }
    rest.is_empty().then_some(locals)
}
impl Emitter<'_> {
    /// Checked records can keep one local per field, including affine buffer
    /// fields. This only changes the wrapper: each owner is still the same
    /// checked private handle, and simultaneous updates retain field snapshots.
    fn split_fields(&self, t: &Type) -> Option<Vec<String>> {
        let Type::Named(name) = t else { return None };
        if self.equality.elisions.contains(name) {
            return None;
        }
        let fields=self.p.records.get(name)?;
        if !name.starts_with("__ink_loop") && fields.len()>64 {return None;}
        Some(fields.iter().map(|(f, _)| f.clone()).collect())
    }
    /// Keep already-evaluated record literals in locals. This is only
    /// invocation-local storage: whole-value uses reconstruct the ordinary record.
    fn lexical_value(&mut self, value: &str, ty: &Type) -> String {
        if let Type::Named(name) = ty {
            if !self.equality.elisions.contains(name) {
                if let Some(fields) = self.p.records.get(name).filter(|fields| fields.len()<=64) {
                    if let Some(slots) = self.local_values.slots(value) {
                        let logical=self.fresh();
                        self.split.insert(logical.clone(),slots);
                        return logical;
                    }
                    let names = fields.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
                    if let Some(locals) = record_literal_fields(value, &names) {
                        let logical = self.fresh();
                        self.split.insert(logical.clone(), names.into_iter().zip(locals).collect());
                        return logical;
                    }
                }
            }
        }
        self.bind(value)
    }
    fn snapshot_record(&mut self, logical: &str) -> String {
        let mut slots=self.split[logical].to_vec();
        let mut changed=false;
        for (_,value) in &mut slots {
            let captured=if self.split.contains_key(value) {self.snapshot_record(value)} else {self.bind(value)};
            changed |= captured != *value;
            *value=captured;
        }
        if !changed {return logical.to_owned();}
        let snapshot=self.fresh();
        self.split.insert(snapshot.clone(),slots.into());
        snapshot
    }
    fn record_value(&mut self, logical: &str) -> String {
        // A nested immutable constructor must capture today's loop/merge
        // fields, before any later simultaneous update of their mutable slots.
        let snapshot=self.snapshot_record(logical);
        let value=self.rebuild(&snapshot);
        self.local_values.record(&value,self.split[&snapshot].clone());
        value
    }
    // A projected field may itself be a split record. Its logical name is
    // an emitter handle, not a declared JavaScript local. Both direct and
    // helper-return projections must snapshot the fields before exposing it.
    fn projected_value(&mut self, value: String) -> String {
        if self.split.contains_key(&value) {
            self.record_value(&value)
        } else {
            value
        }
    }
    fn rebuild(&self, logical: &str) -> String {
        let components = &self.split[logical];
        format!(
            "({{{}}})",
            components.iter().map(|(f, c)| format!("{}:{}", record_key(f), if self.split.contains_key(c) {self.rebuild(c)} else {c.clone()})).collect::<Vec<_>>().join(",")
        )
    }
    /// Start a loop over a split state: one mutable local per field.
    fn split_state(&mut self, initial: &str, fields: &[String]) -> String {
        // A literal constructor's fields have already executed into snapshots.
        // Do not allocate its wrapper just to read those same private slots.
        let initial_fields = match record_literal_fields(initial,fields) {
            Some(values) => values,
            None => {
                let init=self.bind(initial);
                fields.iter().map(|f|format!("{init}[{}]",quote(f))).collect()
            }
        };
        let components: Vec<(String, String)> = fields
            .iter()
            .zip(initial_fields)
            .map(|(f,value)| {
                let c = self.fresh();
                self.line(format!("let {c}={value};"));
                (f.clone(), c)
            })
            .collect();
        let logical = self.fresh();
        self.split.insert(logical.clone(), components.into());
        logical
    }
    /// Assign the next state. Every component value is computed before any
    /// assignment, so the update is simultaneous.
    fn split_update(&mut self, logical: &str, value: &str) {
        let components = self.split[logical].clone();
        let fields: Vec<String> = components.iter().map(|(f, _)| f.clone()).collect();
        let locals = match record_literal_fields(value, &fields) {
            Some(locals) => locals,
            None => {
                let tmp = self.bind(value);
                fields.iter().map(|f| format!("{tmp}[{}]", quote(f))).collect()
            }
        };
        for ((_, c), local) in components.iter().zip(locals) {
            self.line(format!("{c}={local};"));
        }
    }
    fn arithmetic(&self, op: &str, a: &str, b: &str, t: &Type) -> String {
        if *t == Type::F64 {
            format!("({a} {op} {b})")
        } else if self.native_f32 && *t == Type::F32 {
            format!("Math.fround({a} {op} {b})")
        } else { arithmetic(op,a,b,t) }
    }
    /// One element read by an ordered sum over a whole list. A pure-only
    /// function borrows host lists, so a native F32 element is normalised
    /// where it is read, exactly as a callback's parameter is: the list may
    /// be a borrowed record field or a helper's argument that no boundary
    /// has rounded. Such a sum starts at 0 and is only ever assigned
    /// Math.fround results, so the accumulator is a Number.
    fn sum_element(&mut self, element: &str, accumulator: &str, t: &Type) -> String {
        let value = self.bind(&word_load(element, t));
        if !self.native_f32 || *t != Type::F32 {
            return value;
        }
        self.f32_numbers.insert(accumulator.to_owned());
        if self.captured_f32 {
            return value;
        }
        let value = self.bind(&format!("__nfValue({value})"));
        self.normalized_f32.insert(value.clone());
        value
    }
    fn value_equal(&mut self, t: &Type, a: &str, b: &str) -> LangResult<String> {
        self.equality.expr(t, a, b)
    }
    // These facts describe fresh locals in one emitted function. Nested
    // callbacks and inlining inherit the current scope, but an independent
    // entry cannot reference it.
    fn clear_local_facts(&mut self) {
        self.immutable_locals.clear();
        self.split.clear();
        self.f32_numbers.clear();
        self.normalized_f32.clear();
        self.bit_f32_numbers.clear();
    }
    // Independent functions have disjoint local scopes. Keep their generated
    // identifiers short even when a module has thousands of earlier entries.
    // Clearing facts alone (e.g. within a prepared entry) must not reuse names.
    fn begin_entry(&mut self, allowance: usize, locals: scalar_records::LocalValues) {
        self.clear_local_facts();
        // A literal's text can be identical in two functions while the
        // logical slots of its nested records have different local names.
        self.local_values = locals;
        self.next = 0;
        self.budget = allowance;
    }
    fn fresh(&mut self) -> String {
        let n = format!("v{}", self.next);
        self.next += 1;
        n
    }
    fn line(&mut self, s: impl AsRef<str>) {
        self.lines.push_str(s.as_ref());
        self.lines.push('\n');
    }
    fn bind(&mut self, value: &str) -> String {
        if self.immutable_locals.contains(value) { return value.to_owned(); }
        if let Some(local) = self.local_values.reuse(value) { return local; }
        let name = self.fresh();
        self.line(format!("const {name}={value};"));
        self.immutable_locals.insert(name.clone());
        self.local_values.bound(value, &name);
        if self.f32_numbers.contains(value) { self.f32_numbers.insert(name.clone()); }
        if self.normalized_f32.contains(value) { self.normalized_f32.insert(name.clone()); }
        name
    }
    fn normalized_scalar_slot(&mut self, value:&str, ty:&Type) {
        if self.native_f32 && *ty==Type::F32 {self.normalized_f32.insert(value.to_owned());}
    }
    fn normalize_parameters(&mut self, f:&Function, vars:&[String]) {
        if !self.native_f32 || !f.params.iter().any(|(_, ty)| *ty == Type::F32) {
            return;
        }
        let used=ink_core::analysis::free_variables(&f.body);
        for ((name,ty),value) in f.params.iter().zip(vars) {
            if *ty==Type::F32 && used.contains(name) {
                // Borrowed pure-only ingress still needs this typed read.
                // Stateful-module ingress and bridges already normalized it.
                if !self.captured_f32 {self.line(format!("{value}=__nfValue({value});"));}
                self.normalized_scalar_slot(value,ty);
            }
        }
    }
    fn parallel(
        &mut self,
        input: String,
        grain: String,
        callback: &Expr,
        env: &Env,
        inner: &Type,
        result: &Type,
    ) -> LangResult<String> {
        let captures: Vec<_> = env
            .iter()
            .filter(|(n, (_, t))| {
                ink_core::analysis::references_free(callback, n)
                    && !ink_core::local_collections::owned(t, self.p)
            })
            .collect();
        let saved = std::mem::take(&mut self.lines);
        let mut local = Env::new();
        for (i, (n, (_, t))) in captures.iter().enumerate() {
            local.insert((*n).clone(), (format!("captures[{i}]"), t.clone()));
        }
        let (body, local) = Self::callback(
            callback,
            &local,
            &[("index".into(), Type::U32), ("item".into(), inner.clone())],
        )?;
        let value = self.expr(body, &local, Some(result))?;
        let lines = std::mem::replace(&mut self.lines, saved);
        // Worker keys, unlike locals, must be unique across the module. A
        // nested parallel expression can append its own callback in expr().
        let name = format!("c{}", self.callbacks.len());
        self.callbacks.push((
            name.clone(),
            format!("function(captures,index,item){{{lines}return {value};}}"),
        ));
        Ok(format!(
            "__parallel({}, {input}, {grain}, [{}])",
            quote(&name),
            captures
                .iter()
                .map(|(_, (v, _))| if self.split.contains_key(v) { self.rebuild(v) }
                    else if self.bit_f32_numbers.contains(v) { format!("__bits({v})") } else { v.clone() })
                .collect::<Vec<_>>()
                .join(",")
        ))
    }
    fn types(env: &Env) -> check::Env {
        env.iter()
            .map(|(n, (_, t))| (n.clone(), t.clone()))
            .collect()
    }
    fn infer(&self, e: &Expr, env: &Env, want: Option<&Type>) -> LangResult<Type> {
        let node = e as *const Expr as usize;
        if !self.program_nodes.contains(&node) {
            return self.infer_fresh(e, env, want);
        }
        let known = self.inferred.borrow().get(&node).and_then(|seen| {
            seen.iter().find(|(context, _)| context.as_ref() == want).map(|(_, ty)| ty.clone())
        });
        if let Some(ty) = known {
            debug_assert!(
                matches!(self.infer_fresh(e, env, want), Ok(fresh) if fresh == ty),
                "a program expression changed type between visits"
            );
            return Ok(ty);
        }
        let result = self.infer_fresh(e, env, want);
        if let Ok(ty) = &result {
            self.inferred.borrow_mut().entry(node).or_default().push((want.cloned(), ty.clone()));
        }
        result
    }
    fn infer_fresh(&self, e: &Expr, env: &Env, want: Option<&Type>) -> LangResult<Type> {
        // Consecutive inferences usually share an environment. Keep its typed
        // form while the names and types still match; rebuild it otherwise.
        let mut types = self.inferred_types.borrow_mut();
        let current = types.len() == env.len()
            && types.iter().zip(env).all(|((name, ty), (n, (_, t)))| name == n && ty == t);
        if !current {
            *types = Self::types(env);
        }
        check::infer_context(e, &types, self.p, want)
    }

    // Bind callback arguments into a lexical environment at compile time. The
    // target loop executes the checked body directly, not a callback closure.
    fn callback<'a>(
        e: &'a Expr,
        env: &Env,
        params: &[(String, Type)],
    ) -> LangResult<(&'a Expr, Env)> {
        let mut local = env.clone();
        let mut body = e;
        for (value, ty) in params {
            let Expr::Lambda(name, rest) = body else {
                return Err("expected collection lambda".into());
            };
            local.insert(name.clone(), (value.clone(), ty.clone()));
            body = rest;
        }
        Ok((body, local))
    }
    fn destination_store(&mut self, destination: &str, index: &str, value: &str, conversion: &str) {
        let value = if conversion.is_empty() {
            value.to_owned()
        } else {
            format!("{conversion}({value})")
        };
        self.line(format!("{destination}[{index}]={value};"));
    }
    // Explicit caller storage applies to the terminal stage only. The return
    // expression is the logical length, independent of destination capacity.
    fn list_into(
        &mut self,
        e: &Expr,
        env: &Env,
        ty: &Type,
        destination: &str,
        conversion: &str,
    ) -> LangResult<String> {
        if self.budget == 0 {
            return Err(format!("JavaScript emission budget exceeded at {}",self.diagnostic_context));
        }
        self.budget -= 1;
        let Type::List(output) = ty else {
            return Err("destination requires list result".into());
        };
        if let Some(call) = self.data_images.get(&(e as *const Expr as usize)).cloned() {
            let result = self.bind(&call);
            let count = self.bind(&format!("{result}.length"));
            let i = self.fresh();
            self.line(format!("for(let {i}=0;{i}<{count};{i}++){{"));
            self.destination_store(destination, &i, &format!("{result}[{i}]"), conversion);
            self.line("}");
            return Ok(count);
        }
        match e {
            Expr::Let(n, annotation, a, b) => {
                let at = self.infer(a, env, annotation.as_deref())?;
                if at == *ty && ink_core::collection_facts::returned_alias(b, n) {
                    // Only alias binders remain: place the initializer directly
                    // in caller storage and retain its logical count. Capacity
                    // is never used as the source collection's extent.
                    return self.list_into(a, env, ty, destination, conversion);
                }
                let value = self.expr(a, env, Some(&at))?;
                let value = self.bind(&value);
                let mut local = env.clone();
                local.insert(n.clone(), (value, at));
                self.list_into(b, &local, ty, destination, conversion)
            }
            Expr::Call(n, args) if n == "choose" => {
                let condition = self.expr(&args[0], env, Some(&Type::Bool))?;
                let count = self.fresh();
                self.line(format!("let {count};if({condition}){{"));
                let left = self.list_into(&args[1], env, ty, destination, conversion)?;
                self.line(format!("{count}={left};}}else{{"));
                let right = self.list_into(&args[2], env, ty, destination, conversion)?;
                self.line(format!("{count}={right};}}"));
                Ok(count)
            }
            Expr::Call(n, args) if ink_core::declarations::function(self.p, n).is_some() => {
                let (index, f) = ink_core::declarations::resolve(self.p, n)
                    .unwrap();
                let mut values = Vec::new();
                for (arg, (_, ty)) in args.iter().zip(&f.params) {
                    let value = self.expr(arg, env, Some(ty))?;
                    values.push(self.bind(&value));
                }
                values.push(destination.to_owned());
                Ok(self.bind(&format!("__into{index}({})", values.join(","))))
            }
            Expr::Method(receiver, method, args)
                if ["concat", "scan", "map", "filter", "map_indexed", "zip"]
                    .contains(&method.as_str()) =>
            {
                let context = check::method_receiver_context(method, Some(ty));
                let Type::List(inner) = self.infer(receiver, env, context)? else {
                    return Err("list receiver required".into());
                };
                let value = self.expr(receiver, env, context)?;
                let xs = self.bind(&value);
                let logical_len: Option<String> = None;
                if method == "concat" {
                    let ys = self.expr(&args[0], env, Some(ty))?;
                    let ys = self.bind(&ys);
                    let left = self.bind(&format!("{xs}.length"));
                    let right = self.bind(&format!("{ys}.length"));
                    for (source, offset, length) in [
                        (&xs, "0".to_owned(), left.clone()),
                        (&ys, left.clone(), right.clone()),
                    ] {
                        let i = self.fresh();
                        self.line(format!("for(let {i}=0;{i}<{length};{i}++){{"));
                        self.destination_store(
                            destination,
                            &format!("{offset}+{i}"),
                            &format!("{source}[{i}]"),
                            conversion,
                        );
                        self.line("}");
                    }
                    return Ok(self.bind(&format!("{left}+{right}")));
                }
                let mut second = None;
                let len = if method == "zip" {
                    let Type::List(other) = self.infer(&args[0], env, None)? else {
                        return Err("zip receiver required".into());
                    };
                    let ys = self.expr(&args[0], env, None)?;
                    let ys = self.bind(&ys);
                    let len = self.bind(&format!("Math.min({xs}.length,{ys}.length)"));
                    second = Some((ys, *other));
                    len
                } else {
                    logical_len.unwrap_or_else(|| self.bind(&format!("{xs}.length")))
                };
                if method == "scan" {
                    let acc = self.fresh();
                    self.line(format!("let {acc}={};", zero(&inner)));
                    let i = self.fresh();
                    self.line(format!("for(let {i}=0;{i}<{len};{i}++){{"));
                    let element = self.bind(&word_load(&format!("{xs}[{i}]"), &inner));
                    self.line(format!(
                        "{acc}={};",
                        self.arithmetic("+", &acc, &element, &inner)
                    ));
                    self.destination_store(destination, &i, &acc, conversion);
                    self.line("}");
                    return Ok(len);
                }
                if !["map", "filter", "map_indexed", "zip"].contains(&method.as_str()) {
                    return Err(format!("unsupported destination method {method}"));
                }
                let count = self.fresh();
                if method == "filter" {
                    self.line(format!("let {count}=0;"));
                }
                let i = self.fresh();
                self.line(format!("for(let {i}=0;{i}<{len};{i}++){{"));
                let element = self.bind(&word_load(&format!("{xs}[{i}]"), &inner));
                let (callback, params, result) = if let Some((ys, other)) = second {
                    let right = self.bind(&word_load(&format!("{ys}[{i}]"), &other));
                    (
                        &args[1],
                        vec![(element.clone(), *inner), (right, other)],
                        output.as_ref(),
                    )
                } else if method == "map_indexed" {
                    let idx = self.bind(&format!("({i}>>>0)"));
                    (
                        &args[0],
                        vec![(idx, Type::U32), (element.clone(), *inner)],
                        output.as_ref(),
                    )
                } else {
                    (
                        &args[0],
                        vec![(element.clone(), *inner)],
                        if method == "filter" {
                            &Type::Bool
                        } else {
                            output.as_ref()
                        },
                    )
                };
                let (body, local) = Self::callback(callback, env, &params)?;
                let value = self.expr(body, &local, Some(result))?;
                if method == "filter" {
                    self.line(format!("if({value}){{"));
                    self.destination_store(
                        destination,
                        &format!("{count}++"),
                        &element,
                        conversion,
                    );
                    self.line("}");
                } else {
                    self.destination_store(destination, &i, &value, conversion);
                }
                self.line("}");
                Ok(if method == "filter" { count } else { len })
            }
            _ => {
                // Ordinary result fallback (including sort): evaluate once,
                // then copy/convert once. It never aliases caller inputs.
                let result = self.expr(e, env, Some(ty))?;
                let result = self.bind(&result);
                let count = self.bind(&format!("{result}.length"));
                let i = self.fresh();
                self.line(format!("for(let {i}=0;{i}<{count};{i}++){{"));
                self.destination_store(destination, &i, &format!("{result}[{i}]"), conversion);
                self.line("}");
                Ok(count)
            }
        }
    }
    /// Emit a pipeline as one loop into a sink, or None when it does not
    /// apply (a non-list source). `t` is the sink's result type: the list
    /// type for Collect, the element type for Sum. Callbacks are pure, so
    /// evaluating each element through every stage in turn, rather than each
    /// stage over every element, gives the same results in the same order.
    fn fused(&mut self, p: &Pipeline, env: &Env, sink: Sink, t: &Type) -> LangResult<Option<String>> {
        let Type::List(inner) = self.infer(p.source, env, None)? else { return Ok(None) };
        // Each stage's result list type, from its own expression.
        let mut types = vec![];
        for (_, _, stage) in &p.stages {
            let Type::List(element) = self.infer(stage, env, None)? else { return Ok(None) };
            types.push(*element);
        }
        // The last stage produces the sink's element type, as the unfused
        // code's expected type would give it.
        match (&sink, types.last_mut(), t) {
            (Sink::Sum | Sink::First(_), Some(last), _) => *last = t.clone(),
            (Sink::Collect, Some(last), Type::List(element)) => *last = *element.clone(),
            _ => {}
        }
        let context = match p.stages.first() {
            Some(("filter", _, stage)) => Some(self.infer(stage, env, None)?),
            _ => None,
        };
        self.typed_pipeline(p, env, sink, t, &inner, &types, context.as_ref())
    }

    #[allow(clippy::too_many_arguments)]
    fn typed_pipeline(
        &mut self,
        p: &Pipeline,
        env: &Env,
        sink: Sink,
        t: &Type,
        inner: &Type,
        types: &[Type],
        context: Option<&Type>,
    ) -> LangResult<Option<String>> {
        let xs = self.expr(p.source, env, context)?;
        let xs = self.bind(&xs);
        let mut second = None;
        let len = if let Some((ys, _)) = p.zip {
            let Type::List(other) = self.infer(ys, env, None)? else { return Ok(None) };
            let ys = self.expr(ys, env, None)?;
            let ys = self.bind(&ys);
            let len = self.bind(&format!("Math.min({xs}.length,{ys}.length)"));
            second = Some((ys, *other));
            len
        } else {
            self.bind(&format!("{xs}.length"))
        };
        let filtered = p.stages.iter().any(|(m, ..)| *m == "filter");
        let out = self.fresh();
        match sink {
            Sink::Collect if filtered => self.line(format!("const {out}=[];")),
            Sink::Collect => self.line(format!("const {out}=new Array({len});")),
            Sink::Sum => self.line(format!("let {out}={};", zero(t))),
            Sink::Count => self.line(format!("let {out}=0;")),
            Sink::First(ref found) => self.line(format!("let {out},{found}=false;")),
        }
        // An F32 sum starts at 0 and is only assigned Math.fround results.
        if self.native_f32 && matches!(sink, Sink::Sum) && *t == Type::F32 {
            self.f32_numbers.insert(out.clone());
        }
        // A borrowed host F32 list may hold Numbers or public {F32Bits} values,
        // so each read decodes its element. When every source is plain numbers
        // (one scan, or a Float32Array) a second copy of the loop reads
        // Math.fround(x) instead. Both copies compute the same values. Captured
        // inputs were decoded at the boundary and need only the plain loop.
        let mut plain = vec![];
        // A standalone filter previously loaded each input exactly once.
        // Do not introduce a preliminary plain-number scan for that case.
        if self.native_f32 && !(matches!(sink, Sink::First(_)) && p.stages.len() == 1) {
            if *inner == Type::F32 { plain.push(xs.clone()); }
            if let Some((ys, Type::F32)) = &second { plain.push(ys.clone()); }
        }
        if plain.is_empty() {
            self.fused_loop(p, env, types, &xs, &second, &len, inner, &out, &sink, t, filtered, &[])?;
            return Ok(Some(out));
        }
        if self.captured_f32 {
            self.fused_loop(p, env, types, &xs, &second, &len, inner, &out, &sink, t, filtered, &plain)?;
            return Ok(Some(out));
        }
        let guard = plain.iter().map(|xs| format!("__nfPlain({xs})")).collect::<Vec<_>>().join("&&");
        // No binding made inside one copy may be reused by the other.
        let shared = std::mem::replace(&mut self.local_values.enabled, false);
        let saved = (self.f32_numbers.clone(), self.normalized_f32.clone());
        self.line(format!("if({guard}){{"));
        self.fused_loop(p, env, types, &xs, &second, &len, inner, &out, &sink, t, filtered, &plain)?;
        (self.f32_numbers, self.normalized_f32) = saved;
        self.line("}else{");
        self.fused_loop(p, env, types, &xs, &second, &len, inner, &out, &sink, t, filtered, &[])?;
        self.line("}");
        self.local_values.enabled = shared;
        Ok(Some(out))
    }
    #[allow(clippy::too_many_arguments)]
    fn fused_loop(&mut self, p: &Pipeline, env: &Env, types: &[Type], xs: &str, second: &Option<(String, Type)>, len: &str,
        inner: &Type, out: &str, sink: &Sink, t: &Type, filtered: bool, plain: &[String]) -> LangResult<()> {
        let load = |me: &mut Self, list: &str, index: &str, ty: &Type| -> String {
            if plain.iter().any(|l| l == list) {
                let value = me.bind(&format!("Math.fround({list}[{index}])"));
                me.f32_numbers.insert(value.clone());
                me.normalized_f32.insert(value.clone());
                value
            } else {
                me.bind(&word_load(&format!("{list}[{index}]"), ty))
            }
        };
        let i = self.fresh();
        self.line(format!("for(let {i}=0;{i}<{len};{i}++){{"));
        let mut value = load(self, xs, &i, inner);
        let mut ty = inner.clone();
        // Every stage runs for each element that reaches it, as unfused stages
        // do, even when the sink only counts: borrowed host inputs can observe
        // their reads.
        for (k, (method, callback, _)) in p.stages.iter().enumerate() {
            match *method {
                "zip" => {
                    let (ys, other) = second.clone().expect("zip source");
                    let right = load(self, &ys, &i, &other);
                    let (body, local) = Self::callback(callback, env, &[(value.clone(), ty.clone()), (right, other)])?;
                    let next = self.expr(body, &local, Some(&types[k]))?;
                    value = self.bind(&next);
                    ty = types[k].clone();
                }
                "map" => {
                    let (body, local) = Self::callback(callback, env, &[(value.clone(), ty.clone())])?;
                    let next = self.expr(body, &local, Some(&types[k]))?;
                    value = self.bind(&next);
                    ty = types[k].clone();
                }
                _ => {
                    let (body, local) = Self::callback(callback, env, &[(value.clone(), ty.clone())])?;
                    let keep = self.expr(body, &local, Some(&Type::Bool))?;
                    self.line(format!("if(!({keep}))continue;"));
                }
            }
        }
        match sink {
            Sink::Collect if filtered => self.line(format!("{out}.push({value});")),
            Sink::Collect => self.line(format!("{out}[{i}]={value};")),
            Sink::Sum => {
                let add = self.arithmetic("+", out, &value, t);
                self.line(format!("{out}={add};"));
            }
            Sink::Count => self.line(format!("{out}++;")),
            Sink::First(found) => self.line(format!("if(!{found}){{{out}={value};{found}=true;}}")),
        }
        self.line("}");
        Ok(())
    }
    // Keep collection emission off the recursive scalar emitter's stack frame.
    fn collection_expr(
        &mut self,
        _e: &Expr,
        xs: &Expr,
        method: &String,
        args: &[Expr],
        env: &Env,
        t: &Type,
    ) -> LangResult<String> {
        let context = check::method_receiver_context(method, Some(t));
        let Type::List(inner) = self.infer(xs, env, context)? else {
            unreachable!()
        };
        if (method == "map" || method == "filter") && matches!(args.first(), Some(Expr::Lambda(..))) {
            let p = pipeline(_e);
            if p.stages.len() >= 2 {
                if let Some(out) = self.fused(&p, env, Sink::Collect, t)? {
                    return Ok(out);
                }
            }
        }
        // Keep only slot zero of a temporary filtered list. The full loop
        // (including later callback evaluations and borrowed input reads)
        // still finishes before the missing-value branch can run.
        if method == "at_or" && matches!(args.first(), Some(Expr::Num(0))) {
            let p = pipeline(xs);
            if p.stages.iter().any(|(method, ..)| *method == "filter") {
                let found = self.fresh();
                if let Some(out) = self.fused(&p, env, Sink::First(found.clone()), t)? {
                    self.line(format!("if(!{found}){{"));
                    let fallback = self.expr(&args[1], env, Some(t))?;
                    self.line(format!("{out}={fallback};}}"));
                    return Ok(out);
                }
            }
        }
        // The receiver's storage is unique and dead after this use.
        let in_place = method == "concat" && self.in_place.contains(xs);
        // xs.drop(a).take(b) copies only the b elements it keeps: one slice
        // instead of a copy of everything after a and then a second slice.
        if method == "take" {
            if let Expr::Method(base, inner_method, drop_args) = xs {
                if inner_method == "drop" && drop_args.len() == 1 {
                    let base = self.expr(base, env, None)?;
                    let base = self.bind(&base);
                    let start = self.expr(&drop_args[0], env, Some(&Type::U32))?;
                    let start = self.bind(&start);
                    let count = self.expr(&args[0], env, Some(&Type::U32))?;
                    let count = self.bind(&count);
                    let end = format!("{start}+{count}");
                    return Ok(format!(
                        "(ArrayBuffer.isView({base})?Array.prototype.slice.call({base},{start},{end}):{base}.slice({start},{end}))"
                    ));
                }
            }
        }
        let xs = self.expr(xs, env, context)?;
        let xs = self.bind(&xs);
        Ok(match method.as_str() {
            "concat" if in_place => {
                let ys = self.expr(&args[0], env, Some(t))?;
                let ys = self.bind(&ys);
                let right = self.bind(&format!("{ys}.length"));
                let j = self.fresh();
                self.line(format!("for(let {j}=0;{j}<{right};{j}++){{{xs}.push({ys}[{j}]);}}"));
                xs
            }
            "at_or" => {
                let idx = self.expr(&args[0], env, Some(&Type::U32))?;
                let idx = self.bind(&idx);
                let out = self.fresh();
                self.line(format!(
                    "let {out};if({idx}<{xs}.length){{{out}={xs}[{idx}];}}else{{"
                ));
                let fallback = self.expr(&args[1], env, Some(t))?;
                self.line(format!("{out}={fallback};}}"));
                out
            }
            "drop" | "take" => {
                let count = self.expr(&args[0], env, Some(&Type::U32))?;
                // Captured scalar lists may use dense private storage. A
                // slice is a fresh logical List and may subsequently grow by
                // an admitted final-use concat, so materialize ordinary slots.
                // Borrowed ordinary receivers keep their original method.
                let slice = if method == "drop" {
                    format!("Array.prototype.slice.call({xs},{count})")
                } else {
                    format!("Array.prototype.slice.call({xs},0,{count})")
                };
                if method == "drop" {
                    format!("(ArrayBuffer.isView({xs})?{slice}:{xs}.slice({count}))")
                } else {
                    format!("(ArrayBuffer.isView({xs})?{slice}:{xs}.slice(0,{count}))")
                }
            }
            "sort" => match *inner {
                // The fixed sort primitive orders integers numerically. Keep
                // its temporary private and return an ordinary owned List so
                // subsequent literal concatenation can still grow it.
                Type::U32 => format!("__wordSort({xs},Uint32Array)"),
                Type::I32 => format!("__wordSort({xs},Int32Array)"),
                Type::U64 => format!("__wordSort({xs},BigUint64Array)"),
                _ => format!("__sort({xs})"),
            },
            "concat" => {
                let ys = self.expr(&args[0], env, Some(t))?;
                let ys = self.bind(&ys);
                let left = self.bind(&format!("{xs}.length"));
                let right = self.bind(&format!("{ys}.length"));
                let out = self.bind(&format!("new Array({left}+{right})"));
                let i = self.fresh();
                self.line(format!(
                    "for(let {i}=0;{i}<{left};{i}++){{{out}[{i}]={xs}[{i}];}}"
                ));
                let j = self.fresh();
                self.line(format!(
                    "for(let {j}=0;{j}<{right};{j}++){{{out}[{left}+{j}]={ys}[{j}];}}"
                ));
                out
            }
            "scan" => {
                let len = self.bind(&format!("{xs}.length"));
                let out = self.bind(&format!("new Array({len})"));
                let acc = self.fresh();
                self.line(format!("let {acc}={};", zero(&inner)));
                let i = self.fresh();
                self.line(format!("for(let {i}=0;{i}<{len};{i}++){{"));
                let element = self.bind(&word_load(&format!("{xs}[{i}]"), &inner));
                self.line(format!(
                    "{acc}={};{out}[{i}]={acc};}}",
                    self.arithmetic("+", &acc, &element, &inner)
                ));
                out
            }
            "map" | "filter" | "map_indexed" | "zip" => {
                let Type::List(output) = t else {
                    unreachable!()
                };
                let mut second = None;
                let len = if method == "zip" {
                    let Type::List(other) = self.infer(&args[0], env, None)? else {
                        unreachable!()
                    };
                    let ys = self.expr(&args[0], env, None)?;
                    let ys = self.bind(&ys);
                    let len = self.bind(&format!("Math.min({xs}.length,{ys}.length)"));
                    second = Some((ys, *other));
                    len
                } else {
                    self.bind(&format!("{xs}.length"))
                };
                let out = self.bind(&if method == "filter" {
                    "[]".into()
                } else {
                    format!("new Array({len})")
                });
                let i = self.fresh();
                self.line(format!("for(let {i}=0;{i}<{len};{i}++){{"));
                let element = self.bind(&word_load(&format!("{xs}[{i}]"), &inner));
                let (callback, params, result) = if let Some((ys, other)) = second {
                    let right = self.bind(&word_load(&format!("{ys}[{i}]"), &other));
                    (
                        &args[1],
                        vec![(element.clone(), *inner), (right, other)],
                        output.as_ref(),
                    )
                } else if method == "map_indexed" {
                    let idx = self.bind(&format!("({i}>>>0)"));
                    (
                        &args[0],
                        vec![(idx, Type::U32), (element.clone(), *inner)],
                        output.as_ref(),
                    )
                } else {
                    (
                        &args[0],
                        vec![(element.clone(), *inner)],
                        if method == "filter" {
                            &Type::Bool
                        } else {
                            output.as_ref()
                        },
                    )
                };
                let (body, local) = Self::callback(callback, env, &params)?;
                let value = self.expr(body, &local, Some(result))?;
                if method == "filter" {
                    self.line(format!("if({value}){{{out}.push({element});}}"));
                } else {
                    self.line(format!("{out}[{i}]={value};"));
                }
                self.line("}");
                out
            }
            _ => return Err(format!("unsupported JavaScript method {method}")),
        })
    }
    // Emit prerequisite statements and return the final value expression. Each
    // caller materializes a value before emitting later operands or mutating an
    // accumulator. Lazy subexpressions are emitted inside their actual branch.
    fn tail(&mut self, e: &Expr, env: &Env, f: &Function, targets: &Env) -> LangResult<()> {
        match e {
            Expr::Let(n, annotation, a, b) => {
                let t = self.infer(a, env, annotation.as_deref())?;
                let value = self.expr(a, env, Some(&t))?;
                let mut local = env.clone();
                local.insert(n.clone(), (value, t));
                self.tail(b, &local, f, targets)?;
            }
            Expr::Call(n, a) if n == "choose" => {
                let value = self.expr(&a[0], env, Some(&Type::Bool))?;
                self.line(format!("if({value}){{"));
                self.tail(&a[1], env, f, targets)?;
                self.line("}else{");
                self.tail(&a[2], env, f, targets)?;
                self.line("}");
            }
            Expr::Call(n, a) if n == &f.name => {
                let mut values = vec![];
                for (a, (_, t)) in a.iter().zip(&f.params) {
                    let v = self.expr(a, env, Some(t))?;
                    let v = self.bind(&v);
                    values.push(v);
                }
                for ((n, _), v) in f.params.iter().zip(values) {
                    let target = &targets[n].0;
                    self.line(format!("{target}={v};"));
                }
                self.line("continue;");
            }
            _ => {
                let v = self.expr(e, env, Some(&f.result))?;
                self.line(format!("return {v};"));
            }
        }
        Ok(())
    }
    fn expr(&mut self, e: &Expr, env: &Env, want: Option<&Type>) -> LangResult<String> {
        self.expr_carrier(e, env, want, ExprUse::Value)
    }
    fn expr_carrier(&mut self, e: &Expr, env: &Env, want: Option<&Type>, usage: ExprUse) -> LangResult<String> {
        // Optional rewrites must also stay within the checked depth bound.
        if self.depth >= ink_core::nesting::limit(EXPRESSION_DEPTH) {
            return Err("JavaScript expression emission depth budget exceeded".into());
        }
        self.depth += 1;
        let result = self.expr_inner(e, env, want, usage).and_then(|mut value| {
            // Pure-only functions borrow host containers and normalize reads
            // at demand. Captured stateful helpers already have typed carriers.
            // Every other F32 constructor/arithmetic/call already produces the
            // internal carrier. Re-rounding each computed subtree is redundant.
            if self.native_f32 && self.infer(e,env,want)? == Type::F32 {
                let number = match e {
                    Expr::Float(bits) => !f32::from_bits(*bits).is_nan(),
                    Expr::Num(_) => usage != ExprUse::Count,
                    Expr::Binary(op,_,_) => matches!(op.as_str(), "+" | "-" | "*"),
                    Expr::Call(n,_) => matches!(n.as_str(), "sqrt" | "f32_div") && !ink_core::declarations::function(self.p, n).is_some(),
                    _ => false,
                };
                if number { self.f32_numbers.insert(value.clone()); }
                if !self.captured_f32 && matches!(e,Expr::Var(_)|Expr::Field(..)|Expr::Method(..)) && !self.f32_numbers.contains(&value)
                    && !self.normalized_f32.contains(&value) {
                    value=format!("__nfValue({value})");
                }
                self.normalized_f32.insert(value.clone());
            }
            self.local_values.expression(e, &value, self.captured_f32, self.infer(e,env,want)?);
            Ok(value)
        });
        self.depth -= 1;
        result
    }
    fn expr_inner(&mut self, e: &Expr, env: &Env, want: Option<&Type>, usage: ExprUse) -> LangResult<String> {
        let count_number = usage == ExprUse::Count;
        if self.budget==0 && !matches!(e,Expr::Num(_)|Expr::Float(_)|Expr::Double(_)|Expr::Bool(_)|Expr::Unit){
            return Err(format!("JavaScript emission budget exceeded at {}",self.diagnostic_context));
        }
        let t = self.infer(e, env, want)?;
        if let Some(call) = self.data_images.get(&(e as *const Expr as usize)) {
            if t != Type::List(Box::new(Type::U32)) { return Err("data image carrier mismatch".into()); }
            return Ok(call.clone());
        }
        let literal=match e{
            Expr::Num(n)=>match t{Type::U32=>Some((0,*n)),Type::U64=>Some((1,*n)),Type::I32=>Some((2,*n)),Type::F32=>Some((3,*n)),Type::F64=>Some((4,*n)),Type::Int=>Some((5,*n)),_=>None},
            Expr::Float(b)=>Some((6,u64::from(*b))),Expr::Double(b)=>Some((7,*b)),
            Expr::Bool(b)=>Some((8,u64::from(*b))),Expr::Unit=>Some((9,0)),_=>None,
        }.map(|(kind,bits)|(kind,bits,self.native_f32,count_number));
        if let Some(key)=literal{
            if let Some(value)=self.literal_text.get(&key){return Ok(value.clone());}
            if self.budget==0{return Err(format!("JavaScript emission budget exceeded at {}",self.diagnostic_context));}
            self.budget-=1;
            let value=match e{
                Expr::Num(n)if count_number=>n.to_string(),
                Expr::Num(n)=>match t{
                    Type::U64|Type::Int=>format!("{n}n"),
                    Type::F32 if self.native_f32=>float_literal((*n as f32).to_bits()),
                    Type::F32=>format!("{}",(*n as f32).to_bits()),
                    Type::F64=>double_literal((*n as f64).to_bits()),_=>n.to_string(),
                },
                Expr::Float(b)if self.native_f32=>float_literal(*b),Expr::Float(b)=>b.to_string(),
                Expr::Double(b)=>double_literal(*b),Expr::Bool(b)=>b.to_string(),Expr::Unit=>"null".into(),
                _=>unreachable!(),
            };
            if self.literal_text.len()<200_000{self.literal_text.insert(key,value.clone());}
            return Ok(value);
        }
        if self.budget == 0 {
            return Err(format!("JavaScript emission budget exceeded at {}",self.diagnostic_context));
        }
        self.budget -= 1;
        Ok(match e {
            Expr::Num(n) if count_number => n.to_string(),
            Expr::Num(n) => match t {
                Type::U64 | Type::Int => format!("{n}n"),
                Type::F32 if self.native_f32 => float_literal((*n as f32).to_bits()),
                Type::F32 => format!("{}", (*n as f32).to_bits()),
                Type::F64 => double_literal((*n as f64).to_bits()),
                _ => n.to_string(),
            },
            Expr::Float(b) if self.native_f32 => float_literal(*b),
            Expr::Float(b) => b.to_string(),
            Expr::Double(b) => double_literal(*b),
            Expr::Bool(b) => b.to_string(),
            Expr::String(s) => self.ascii_literals.value(s),
            Expr::Unit => "null".into(),
            Expr::Try(a) => {
                let value = self.expr(a, env, None)?;
                format!("__try({})",self.equality.sums.view_type(self.p,&self.infer(a,env,None)?,&value)?)
            }
            Expr::Var(n) if n == "None" => "({None:null})".into(),
            Expr::Var(n) => {
                let bound = &env.get(n).ok_or("unbound JavaScript variable")?.0;
                if self.split.contains_key(bound) { self.record_value(bound) }
                else if self.bit_f32_numbers.contains(bound) { format!("__bits({bound})") }
                else { bound.clone() }
            }
            Expr::Neg(a) => {
                if t == Type::I32 {
                    if let Expr::Num(n) = a.as_ref() {
                        return Ok(format!("{}", (*n as i32).wrapping_neg()));
                    }
                }
                let value = self.expr(a, env, Some(&t))?;
                let value = self.bind(&value);
                if t == Type::F32 && self.native_f32 {
                    format!("(-{value})")
                } else if t == Type::F32 {
                    format!("(({value} ^ 2147483648) >>> 0)")
                } else if t == Type::F64 {
                    format!("(-{value})")
                } else {
                    self.arithmetic("-", zero(&t), &value, &t)
                }
            }
            Expr::Let(..) => {
                // Consecutive outer bindings emit sequential statements. They
                // share one emitter frame, with one charge per source node.
                // Initializers still use ordinary depth, type and carrier
                // handling. Preserve nested and optional helper budgets.
                let mut local = env.clone();
                let mut rest = e;
                while let Expr::Let(n, annotation, a, b) = rest {
                    if !std::ptr::eq(rest, e) {
                        if self.depth != 1 || self.inline_depth != 0
                            || self.data_images.contains_key(&(rest as *const Expr as usize)) {
                            break;
                        }
                        self.budget = self.budget.checked_sub(1).ok_or_else(|| {
                            format!("JavaScript emission budget exceeded at {}", self.diagnostic_context)
                        })?;
                    }
                    let env = &local;
                    // A linear reduction may cross single-use bindings. Its
                    // methods still point at the original sites, so use the
                    // checked lane type instead of looking up a removed list.
                    if self.data_images.is_empty() && self.inline_depth == 0 {
                        if let Some(chain) = ink_core::collection_facts::word_sum(rest, &t, |name| {
                            env.get(name).map(|(_, ty)| ty)
                        }) {
                            let pipeline = Pipeline {
                                source: chain.source,
                                zip: None,
                                stages: chain.stages,
                            };
                            let types = vec![t.clone(); pipeline.stages.len()];
                            if let Some(out) = self.typed_pipeline(
                                &pipeline, env, Sink::Sum, &t, &t, &types, None,
                            )? {
                                return Ok(out);
                            }
                        }
                    }
                    let at = self.infer(a, env, annotation.as_deref())?;
                    if let Some((index, key)) = self.tables.read(rest) {
                        self.budget = self.budget.checked_sub(1).ok_or_else(|| {
                            format!("JavaScript emission budget exceeded at {}", self.diagnostic_context)
                        })?;
                        let arg = match key {
                            Some(key) => self.expr(key, env, Some(&Type::U32))?,
                            None => String::new(),
                        };
                        let row = self.bind(&format!("__inkRow{index}({arg})"));
                        local.insert(n.clone(), (row, at));
                        rest = b;
                        continue;
                    }
                    // Renaming a split loop state keeps it split.
                    let aliased = match a.as_ref() {
                        Expr::Var(m) => env.get(m).map(|(v, _)| v.clone()).filter(|v| self.split.contains_key(v)),
                        _ => None,
                    };
                    let native_number = !self.native_f32 && at == Type::F32
                        && self.float_operand(a, env) && self.float_consumer(b, n);
                    let value = if native_number {
                        let value = self.float_number(a, env)?;
                        let value = self.bind(&value);
                        self.bit_f32_numbers.insert(value.clone());
                        value
                    } else { match aliased {
                        Some(v) => v,
                        None => {
                            let usage = field_arguments::binding(self, a, &at, n, b);
                            let value = self.expr_carrier(a, env, Some(&at), usage)?;
                            let local = self.lexical_value(&value, &at);
                            if usage == ExprUse::FieldArgument && self.local_values.argument(&value) {
                                self.local_values.mark_argument(&local);
                            }
                            local
                        }
                    }};
                    local.insert(n.clone(), (value, at));
                    rest = b;
                }
                // Initializers have their own consumers. Only the body
                // returns to the same split update as the entire let.
                self.expr_carrier(rest, &local, Some(&t), ExprUse::update(usage == ExprUse::SplitUpdate))?
            }
            Expr::Record(n, fields) if self.equality.elisions.contains(n) => {
                self.expr(&fields[0].1,env,Some(&self.p.records[n][0].1))?
            }
            Expr::Record(n, fields) => {
                if let Some(value)=record_constructors::construct(self,n,fields,env,&t)? {return Ok(value);}
                let mut values = Vec::new();
                let mut slots = Vec::new();
                for (field, expr) in fields {
                    let ft = &self.p.records[n]
                        .iter()
                        .find(|(f, _)| f == field)
                        .unwrap()
                        .1;
                    let value = self.expr(expr, env, Some(ft))?;
                    let value = self.lexical_value(&value,ft);
                    slots.push((field.clone(),value.clone()));
                    values.push(format!("{}:{}", record_key(field), if self.split.contains_key(&value) {self.rebuild(&value)} else {value}));
                }
                let value = format!("({{{}}})", values.join(","));
                self.local_values.record(&value, slots.into());
                value
            }
            Expr::Field(a, n) if matches!(a.as_ref(),Expr::Var(root) if !env.contains_key(root) && (self.p.enums.contains_key(root)||root=="ArithmeticError")) =>
            {
                let Expr::Var(root) = a.as_ref() else {
                    unreachable!()
                };
                quote(&format!("{root}.{n}"))
            }
            Expr::Field(..) if scalar_records::projection(self,e,env).is_some() => {
                let value=scalar_records::projection(self,e,env).unwrap();
                self.projected_value(value)
            }
            Expr::Field(a, n) => {
                let at = self.infer(a, env, None)?;
                let av = self.expr(a, env, None)?;
                let av = self.bind(&av);
                if matches!(&at,Type::Named(n) if self.equality.elisions.contains(n)) {return Ok(av);}
                if let Some(value) = self.local_values.field(&av, n) {
                    return Ok(self.projected_value(value));
                }
                let field = if matches!(at, Type::Vector(..)) {
                    ["x", "y", "z", "w"]
                        .iter()
                        .position(|f| f == n)
                        .unwrap()
                        .to_string()
                } else {
                    quote(n)
                };
                format!("{av}[{field}]")
            }
            Expr::Binary(op, a, b) => {
                let ts = Self::types(env);
                let context = if check::is_numeric_value(&t) {
                    Some(t.clone())
                } else {
                    check::hint(a, &ts, self.p).or_else(|| check::hint(b, &ts, self.p))
                };
                let at = self.infer(a, env, context.as_ref())?;
                if !self.native_f32 && at == Type::F32 && float_islands::arithmetic(op)
                    && (self.float_operand(a, env) || self.float_operand(b, env)) {
                    let av = self.float_number(a, env)?;
                    let av = self.float_hold(a, av);
                    let bv = self.float_number(b, env)?;
                    let bv = self.float_hold(b, bv);
                    // __bits supplies this outer operation's rounding and
                    // canonical NaN; inner operations round in float_number.
                    return Ok(format!("__bits({av} {op} {bv})"));
                }
                if count_carrier::comparison(op, &at, a, b) {
                    // Both operands have exact finite Number carriers. Use the
                    // ordinary emitter entry to retain node/depth accounting and
                    // evaluate each collection, left then right, exactly once.
                    let av = self.expr_carrier(a, env, Some(&at), ExprUse::Count)?;
                    let av = self.bind(&av);
                    let bv = self.expr_carrier(b, env, Some(&at), ExprUse::Count)?;
                    let bv = self.bind(&bv);
                    return Ok(count_carrier::emit(op, &av, &bv));
                }
                // Literal record equality evaluates every field in source order,
                // then compares stored values without allocating either wrapper.
                if op == "==" || op == "!=" {
                    // Literal sequences have known extents. Evaluate both full
                    // operands before comparing their stored elements, including
                    // when the extents differ. Contained floats use structural
                    // bit identity rather than scalar IEEE equality.
                    if let (Expr::Call(an, aa), Expr::Call(bn, ba)) = (a.as_ref(), b.as_ref()) {
                        if an == "list" && bn == "list" && aa.len() + ba.len() <= 64 {
                            if let Type::List(inner) = &at {
                                let mut values = Vec::new();
                                for args in [aa, ba] {
                                    let mut row = Vec::new();
                                    for expr in args {
                                        let value = self.expr(expr, env, Some(inner))?;
                                        row.push(self.bind(&value));
                                    }
                                    values.push(row);
                                }
                                let eq = if aa.len() != ba.len() {
                                    "false".into()
                                } else if aa.is_empty() {
                                    "true".into()
                                } else {
                                    values[0].iter().zip(&values[1])
                                        .map(|(a,b)| self.value_equal(inner,a,b))
                                        .collect::<LangResult<Vec<_>>>()?.join("&&")
                                };
                                return Ok(format!("{}({eq})", if op == "!=" { "!" } else { "" }));
                            }
                        }
                    }
                    if let (Expr::Record(an, aa), Expr::Record(bn, ba)) = (a.as_ref(), b.as_ref()) {
                        if an == bn {
                            let fields = self.p.records[an].clone();
                            let mut values = Vec::new();
                            for args in [aa, ba] {
                                let mut row = BTreeMap::new();
                                for (field, expr) in args {
                                    let ft = &fields.iter().find(|(n, _)| n == field).unwrap().1;
                                    let v = self.expr(expr, env, Some(ft))?;
                                    row.insert(field.clone(), self.bind(&v));
                                }
                                values.push(row);
                            }
                            let checks = fields
                                .iter()
                                .map(|(n, ft)| self.value_equal(ft, &values[0][n], &values[1][n]))
                                .collect::<LangResult<Vec<_>>>()?;
                            let eq = if checks.is_empty() {
                                "true".into()
                            } else {
                                checks.join("&&")
                            };
                            return Ok(format!("{}({eq})", if op == "!=" { "!" } else { "" }));
                        }
                    }
                }
                let av = self.expr(a, env, Some(&at))?;
                let av = self.bind(&av);
                if op == "&&" || op == "||" {
                    let out = self.fresh();
                    self.line(format!(
                        "let {out}={av};if({}{out}){{",
                        if op == "||" { "!" } else { "" }
                    ));
                    let bv = self.expr(b, env, Some(&at))?;
                    self.line(format!("{out}={bv};}}"));
                    return Ok(out);
                }
                let bv = self.expr(b, env, Some(&at))?;
                let bv = self.bind(&bv);
                if ["+", "-", "*"].contains(&op.as_str()) {
                    self.arithmetic(op, &av, &bv, &at)
                } else if (op == "==" || op == "!=") && !matches!(at,Type::F32|Type::F64) {
                    format!(
                        "{}{}",
                        if op == "!=" { "!" } else { "" },
                        self.value_equal(&at, &av, &bv)?
                    )
                } else {
                    let (av, bv) = if at == Type::F32 {
                        if self.native_f32 { (av, bv) } else { (format!("__float({av})"), format!("__float({bv})")) }
                    } else {
                        (av, bv)
                    };
                    let op = match op.as_str() {
                        "==" => "===",
                        "!=" => "!==",
                        _ => op,
                    };
                    format!("(({av}) {op} ({bv}))")
                }
            }
            Expr::Call(n,args) if ink_core::primitives::primitive(n) => {
                let first=ink_core::primitives::input_type(n,args.first(),|a|self.infer(a,env,None))?;
                let (params,_)=ink_core::primitives::signature(n,first.as_ref())?;
                let values=args.iter().zip(params).map(|(a,t)|self.expr(a,env,Some(&t))).collect::<LangResult<Vec<_>>>()?;
                crate::primitives::expression_with_carrier(n, &values, first.as_ref(), self.native_f32,
                    usage == ExprUse::FoldInteger)?
            }
            Expr::Call(n, args) if ["vec2", "vec3", "vec4"].contains(&n.as_str()) => {
                let Type::Vector(inner, _) = &t else {
                    unreachable!()
                };
                let mut values = Vec::new();
                for expr in args {
                    let value = self.expr(expr, env, Some(inner))?;
                    values.push(self.bind(&value));
                }
                format!("[{}]", values.join(","))
            }
            Expr::Call(n, args) if n == "choose" => {
                if let Some(value)=helper_inline::choose_record(self,args,env,&t,usage) {return value;}
                let c = self.expr(&args[0], env, Some(&Type::Bool))?;
                let out = self.fresh();
                self.line(format!("let {out};if({c}){{"));
                let a = self.expr(&args[1], env, Some(&t))?;
                self.line(format!("{out}={a};}}else{{"));
                let b = self.expr(&args[2], env, Some(&t))?;
                self.line(format!("{out}={b};}}"));
                out
            }
            Expr::Call(n, args) if n == "quot_or" || n == "rem_or" => {
                let a = self.expr(&args[0], env, Some(&t))?;
                let a = self.bind(&a);
                let b = self.expr(&args[1], env, Some(&t))?;
                let b = self.bind(&b);
                let out = self.fresh();
                let overflow = if t == Type::I32 {
                    format!("||({a}===-2147483648&&{b}===-1)")
                } else {
                    String::new()
                };
                self.line(format!("let {out};if({b}==={} {overflow}){{", zero(&t)));
                let fallback = self.expr(&args[2], env, Some(&t))?;
                self.line(format!("{out}={fallback};}}else{{"));
                let op = if n == "rem_or" { "%" } else { "/" };
                let value = if t == Type::U64 {
                    format!("({a}{op}{b})")
                } else if n == "rem_or" {
                    format!("(({a}%{b})+0)")
                } else {
                    format!("(Math.trunc({a}/{b})+0)")
                };
                self.line(format!("{out}={value};}}"));
                out
            }
            Expr::Call(n, args) if n == "length" && !pipeline(&args[0]).stages.is_empty() => {
                let p = pipeline(&args[0]);
                match self.fused(&p, env, Sink::Count, &Type::U32)? {
                    Some(out) => out,
                    None => format!("({}).length", self.expr(&args[0], env, None)?),
                }
            }
            Expr::Call(n, args) if n == "length" => {
                format!("({}).length", self.expr(&args[0], env, None)?)
            }
            Expr::Call(n, args) if n == "parallel_map" => {
                let input = self.expr(&args[0], env, None)?;
                let input = self.bind(&input);
                let grain = self.expr(&args[1], env, Some(&Type::U32))?;
                let grain = self.bind(&grain);
                let Type::List(inner) = self.infer(&args[0], env, None)? else {
                    unreachable!()
                };
                let Type::List(result) = &t else {
                    unreachable!()
                };
                self.parallel(input, grain, &args[2], env, &inner, result)?
            }
            Expr::Call(n, args) if n == "repeat_until" => {
                let limit = self.expr(&args[0], env, Some(&Type::U32))?;
                let limit = self.bind(&limit);
                let initial = self.expr(&args[1], env, Some(&t))?;
                let split = self.split_fields(&t);
                let out = match &split {
                    Some(fields) => self.split_state(&initial, fields),
                    None => {
                        let out = self.fresh();
                        self.line(format!("let {out}={initial};"));
                        out
                    }
                };
                let index = self.fresh();
                self.normalized_scalar_slot(&out,&t);
                self.line(format!("for(let {index}=0;{index}<{limit};{index}++){{"));
                let (stop, local) = Self::callback(&args[2], env, &[(out.clone(), t.clone())])?;
                let stop = self.expr(stop, &local, Some(&Type::Bool))?;
                self.line(format!("if({stop}){{break;}}"));
                let idx = self.bind(&format!("({index}>>>0)"));
                let (body, local) =
                    Self::callback(&args[3], env, &[(idx, Type::U32), (out.clone(), t.clone())])?;
                let value = self.expr_carrier(body, &local, Some(&t), ExprUse::update(split.is_some()))?;
                if split.is_some() {
                    self.split_update(&out, &value);
                    self.line("}");
                    let result = self.rebuild(&out);
                    self.split.remove(&out);
                    result
                } else {
                    self.line(format!("{out}={value};}}"));
                    out
                }
            }
            Expr::Call(n, args) if n == "buffer" || n == "buffer_fill" => {
                let Type::Buffer(inner) = &t else {
                    unreachable!()
                };
                if n == "buffer" {
                    format!(
                        "new __InkBuffer(Array.from({}))",
                        self.expr(&args[0], env, Some(&Type::List(inner.clone())))?
                    )
                } else {
                    format!(
                        "{}({},{})",
                        if self.native_f32 && **inner==Type::F32 {"__bufferFillF32"} else {"__bufferFill"},
                        self.expr(&args[0], env, Some(&Type::U32))?,
                        self.expr(&args[1], env, Some(inner))?
                    )
                }
            }
            Expr::Method(x, _, _) if matches!(x.as_ref(),Expr::Var(v) if v=="Buffer" || v=="Map") => {
                if matches!(t, Type::Buffer(_)) {
                    "new __InkBuffer([])".into()
                } else {
                    "new Map()".into()
                }
            }
            Expr::Method(x, n, args)
                if matches!(self.infer(x, env, check::method_receiver_context(n, Some(&t)))?, Type::Buffer(_) | Type::Map(..)) =>
            {
                let context = check::method_receiver_context(n, Some(&t));
                let xt = self.infer(x, env, context)?;
                let xv = self.expr(x, env, context)?;
                let xv = self.bind(&xv);
                if n == "filter" {
                    let Type::Buffer(inner) = &xt else {
                        unreachable!()
                    };
                    let i = self.fresh();
                    let kept = self.fresh();
                    self.line(format!(
                        "let {kept}=0;for(let {i}=0;{i}<{xv}.length;{i}++){{"
                    ));
                    let element = self.bind(&format!("{xv}.item({i})"));
                    let (body, local) =
                        Self::callback(&args[0], env, &[(element.clone(), *inner.clone())])?;
                    let pred = self.expr(body, &local, Some(&Type::Bool))?;
                    self.line(format!(
                        "if({pred}){{{xv}.set({kept}++,{element});}}}}{xv}.length={kept};"
                    ));
                    return Ok(xv);
                }
                if ["map", "map_indexed", "scan"].contains(&n.as_str()) {
                    let Type::Buffer(inner) = &xt else {
                        unreachable!()
                    };
                    let i = self.fresh();
                    let acc = self.fresh();
                    if n == "scan" {
                        self.line(format!("let {acc}={};", zero(inner)));
                    }
                    let data=self.fresh();let start=self.fresh();let length=self.fresh();
                    self.line(format!("let {data}={xv}.data,{start}={xv}.start;const {length}={xv}.length;for(let {i}=0;{i}<{length};{i}++){{"));
                    // This literal map traverses the owner's logical range.
                    // Its callback cannot acquire that affine owner. Refresh
                    // cached fields only when a tagged write detaches it.
                    let element = self.bind(&format!("{data}[{start}+{i}]"));
                    let value = if n == "scan" {
                        let add = self.arithmetic("+", &acc, &element, inner);
                        self.line(format!("{acc}={add};"));
                        acc
                    } else {
                        let params = if n == "map" {
                            vec![(element, *inner.clone())]
                        } else {
                            vec![(format!("({i}>>>0)"), Type::U32), (element, *inner.clone())]
                        };
                        let (body, local) = Self::callback(&args[0], env, &params)?;
                        self.expr(body, &local, Some(inner))?
                    };
                    let value=self.bind(&value);
                    self.line(format!("if(typeof {value}!=='number'&&!Array.isArray({data})){{{xv}.detach();{data}={xv}.data;{start}={xv}.start;}}{data}[{start}+{i}]={value};}}"));
                    return Ok(xv);
                }
                if n == "map_parallel" {
                    let Type::Buffer(inner) = &xt else {
                        unreachable!()
                    };
                    let grain = self.expr(&args[0], env, Some(&Type::U32))?;
                    let grain = self.bind(&grain);
                    return Ok(format!(
                        "new __InkBuffer({})",
                        self.parallel(xv, grain, &args[1], env, inner, inner)?
                    ));
                }
                if n=="borrow_range" {
                    let start=self.expr(&args[0],env,Some(&Type::U32))?;let start=self.bind(&start);
                    let count=self.expr(&args[1],env,Some(&Type::U32))?;let count=self.bind(&count);
                    let view=self.bind(&format!("{xv}.range({start},{count})"));
                    let (body,local)=Self::callback(&args[2],env,&[(view,xt.clone())])?;
                    return self.expr(body,&local,Some(&t));
                }
                if n == "split_at" {
                    let at = self.expr(&args[0], env, Some(&Type::U32))?;
                    let at = self.bind(&at);
                    let parts = self.bind(&format!("__bufferSplit({xv},{at})"));
                    let (body, local) = Self::callback(
                        &args[1],
                        env,
                        &[
                            (format!("{parts}[0]"), xt.clone()),
                            (format!("{parts}[1]"), xt.clone()),
                        ],
                    )?;
                    return self.expr(body, &local, Some(&xt));
                }
                if n == "append" {
                    let other = self.expr(&args[0], env, Some(&xt))?;
                    let other = self.bind(&other);
                    return Ok(format!("__bufferAppend({xv},{other})"));
                }
                if n == "fill_range" || n == "copy_within" {
                    let Type::Buffer(inner) = &xt else {
                        unreachable!()
                    };
                    let a = self.expr(&args[0], env, Some(&Type::U32))?;
                    let a = self.bind(&a);
                    let b = self.expr(&args[1], env, Some(&Type::U32))?;
                    let b = self.bind(&b);
                    let c = self.expr(
                        &args[2],
                        env,
                        Some(if n == "fill_range" { inner } else { &Type::U32 }),
                    )?;
                    let c = self.bind(&c);
                    return Ok(format!("{xv}.{n}({a},{b},{c})"));
                }
                let (key, value) = match &xt {
                    Type::Buffer(inner) => (Type::U32, inner.as_ref()),
                    Type::Map(k, v) => (*k.clone(), v.as_ref()),
                    _ => unreachable!(),
                };
                let kv = if args.is_empty() {
                    String::new()
                } else {
                    let v =
                        self.expr(&args[0], env, Some(if n == "push" { value } else { &key }))?;
                    self.bind(&v)
                };
                match n.as_str() {
                    "len" => format!(
                        "({xv}).{}",
                        if matches!(xt, Type::Buffer(_)) {
                            "length"
                        } else {
                            "size"
                        }
                    ),
                    "at_or" | "get_or" => {
                        let out = self.fresh();
                        let condition = if n == "at_or" {
                            format!("{kv}<{xv}.length")
                        } else {
                            format!("{xv}.has({kv})")
                        };
                        let access = if n == "at_or" {
                            format!("{xv}.item({kv})")
                        } else {
                            format!("{xv}.get({kv})")
                        };
                        self.line(format!(
                            "let {out};if({condition}){{{out}={access};}}else{{"
                        ));
                        let fallback = self.expr(&args[1], env, Some(value))?;
                        self.line(format!("{out}={fallback};}}"));
                        out
                    }
                    "contains" => format!("({xv}).has({kv})"),
                    "keys" | "values" => format!("__mapEntries({xv}, {})", n == "keys"),
                    "freeze" => format!("{xv}.freeze()"),
                    // The private Buffer methods return the same receiver and
                    // retain their bounds, range detach and float promotion.
                    // Map.remove still needs the wrapper to return the owner.
                    "set" if matches!(xt, Type::Buffer(_)) => {
                        let v = self.expr(&args[1], env, Some(value))?;
                        format!("{xv}.set({kv},{v})")
                    }
                    "push" | "pop" | "truncate" if matches!(xt, Type::Buffer(_)) => {
                        format!("{xv}.{n}({kv})")
                    }
                    "set" => format!(
                        "__tempSet({xv},{kv},{},{})",
                        self.expr(&args[1], env, Some(value))?,
                        matches!(xt, Type::Map(..))
                    ),
                    "swap" => format!(
                        "__bufferSwap({xv},{kv},{})",
                        self.expr(&args[1], env, Some(&Type::U32))?
                    ),
                    "push" | "pop" | "truncate" | "remove" => {
                        format!("__tempEdit({xv},{},{kv})", quote(n))
                    }
                    _ => return Err("temporary method".into()),
                }
            }
            Expr::Call(n, args) if n == "repeat" => {
                let Expr::Num(bound) = args[0] else {
                    unreachable!()
                };
                let initial = self.expr(&args[1], env, Some(&t))?;
                let split = self.split_fields(&t);
                let out = match &split {
                    Some(fields) => self.split_state(&initial, fields),
                    None => {
                        let out = self.fresh();
                        self.line(format!("let {out}={initial};"));
                        out
                    }
                };
                let index = self.fresh();
                self.normalized_scalar_slot(&out,&t);
                self.line(format!("for(let {index}=0;{index}<{bound};{index}++){{"));
                let idx = self.bind(&format!("({index}>>>0)"));
                let (body, local) =
                    Self::callback(&args[2], env, &[(idx, Type::U32), (out.clone(), t.clone())])?;
                let value = self.expr_carrier(body, &local, Some(&t), ExprUse::update(split.is_some()))?;
                if split.is_some() {
                    self.split_update(&out, &value);
                    self.line("}");
                    let result = self.rebuild(&out);
                    self.split.remove(&out);
                    result
                } else {
                    self.line(format!("{out}={value};}}"));
                    out
                }
            }
            Expr::Call(n, args) if n == "foldr" || n == "foldl" || n == "fold_until" => {
                let Type::List(inner) = self.infer(&args[0], env, None)? else {
                    unreachable!()
                };
                let xs = self.expr(&args[0], env, None)?;
                let xs = self.bind(&xs);
                let initial = self.expr(&args[1], env, Some(&t))?;
                // Affine record wrappers are private source values. A readonly
                // record is split only when its constructor is already local:
                // do not eagerly read arbitrary borrowed host record fields on
                // an empty fold or before the callback's source position.
                let split = self.split_fields(&t).filter(|fields|
                    ink_core::local_collections::owned(&t,self.p)
                    || record_literal_fields(&initial,fields).is_some());
                let out = match &split {
                    Some(fields) => self.split_state(&initial,fields),
                    None => {
                        let out=self.fresh();self.line(format!("let {out}={initial};"));out
                    }
                };
                let index = self.fresh();
                self.normalized_scalar_slot(&out,&t);
                self.line(if n == "foldr" {
                    format!("for(let {index}={xs}.length-1;{index}>=0;{index}--){{")
                } else {
                    format!("for(let {index}=0;{index}<{xs}.length;{index}++){{")
                });
                let element = self.bind(&word_load(&format!("{xs}[{index}]"), &inner));
                let values = [(element, *inner), (out.clone(), t.clone())];
                let stop = if n == "fold_until" {
                    let (body, local) = Self::callback(&args[2], env, &values)?;
                    let condition = self.expr(body, &local, Some(&Type::Bool))?;
                    Some(self.bind(&condition))
                } else {
                    None
                };
                let (body, local) =
                    Self::callback(&args[if n == "fold_until" { 3 } else { 2 }], env, &values)?;
                let value = self.expr_carrier(body, &local, Some(&t), ExprUse::update(split.is_some()))?;
                if split.is_some(){self.split_update(&out,&value);}else{self.line(format!("{out}={value};"));}
                if let Some(flag) = stop {
                    self.line(format!("if({flag})break;"));
                }
                self.line("}");
                if split.is_some(){let result=self.rebuild(&out);self.split.remove(&out);result}else{out}
            }
            Expr::Call(n, args)
                if (n == "sum" || n == "count") && !pipeline(&args[0]).stages.is_empty() =>
            {
                let p = pipeline(&args[0]);
                let sink = if n == "sum" { Sink::Sum } else { Sink::Count };
                match self.fused(&p, env, sink, &t)? {
                    Some(out) if n == "count" && !count_number => format!("BigInt({out})"),
                    Some(out) => out,
                    None => {
                        let context = if n == "sum" { Some(Type::List(Box::new(t.clone()))) } else { None };
                        let xs = self.expr(&args[0], env, context.as_ref())?;
                        let xs = self.bind(&xs);
                        if n == "count" {
                            if count_number { format!("{xs}.length") } else { format!("BigInt({xs}.length)") }
                        } else {
                            let out = self.fresh();
                            let index = self.fresh();
                            self.line(format!("let {out}={};for(let {index}=0;{index}<{xs}.length;{index}++){{", zero(&t)));
                            let value = self.sum_element(&format!("{xs}[{index}]"), &out, &t);
                            self.line(format!("{out}={};}}", self.arithmetic("+", &out, &value, &t)));
                            out
                        }
                    }
                }
            }
            Expr::Call(n, args) if n == "sum" || n == "count" => {
                let context = if n == "sum" {
                    Some(Type::List(Box::new(t.clone())))
                } else {
                    None
                };
                let xs = self.expr(&args[0], env, context.as_ref())?;
                let xs = self.bind(&xs);
                if n == "count" {
                    if count_number { format!("{xs}.length") } else { format!("BigInt({xs}.length)") }
                } else {
                    let out = self.fresh();
                    let index = self.fresh();
                    self.line(format!(
                        "let {out}={};for(let {index}=0;{index}<{xs}.length;{index}++){{",
                        zero(&t)
                    ));
                    let value = self.sum_element(&format!("{xs}[{index}]"), &out, &t);
                    self.line(format!("{out}={};}}", self.arithmetic("+", &out, &value, &t)));
                    out
                }
            }
            Expr::Call(n, args) if n == "list" => {
                let Type::List(inner) = &t else {
                    return Err("list type".into());
                };
                let mut values = Vec::new();
                for e in args {
                    let value = self.expr(e, env, Some(inner))?;
                    values.push(self.bind(&value));
                }
                format!("[{}]", values.join(","))
            }
            Expr::Call(n, args) if ink_core::word::primitive(n) => {
                let ts = ink_core::word::arguments(n, &t);
                let mut vals = vec![];
                for (a, t) in args.iter().zip(ts) {
                    let v = self.expr(a, env, Some(&t))?;
                    vals.push(self.bind(&v));
                }
                word_expression(n, &vals[0], vals.get(1).map(String::as_str).unwrap_or("0"), &t)
            }
            Expr::Call(n, args) if ["Some", "Ok", "Err"].contains(&n.as_str()) => {
                let inner = match (&t, n.as_str()) {
                    (Type::Option(a), "Some") | (Type::Result(a, _), "Ok") => a.as_ref(),
                    (Type::Result(_, b), "Err") => b.as_ref(),
                    _ => return Err("variant type".into()),
                };
                let value = self.expr(&args[0], env, Some(inner))?;
                self.equality.sums.make_type(self.p,&t,n,&value)?
            }
            Expr::Call(n, args) if n == "Int" => {
                let value = self.expr(&args[0], env, None)?;
                format!("BigInt({value})")
            }
            Expr::Call(n, args)
                if ["checked_add", "checked_sub", "checked_mul"].contains(&n.as_str()) =>
            {
                let Type::Result(at, _) = &t else {
                    return Err("checked arithmetic type".into());
                };
                let at = *at.clone();
                let a = self.expr(&args[0], env, Some(&at))?;
                let a = self.bind(&a);
                let b = self.expr(&args[1], env, Some(&at))?;
                let b = self.bind(&b);
                format!(
                    "__checked({},{a},{b},{})",
                    quote(n),
                    if at == Type::I32 {
                        -32
                    } else if at == Type::U32 {
                        32
                    } else {
                        64
                    }
                )
            }
            Expr::Call(n, args) => {
                let (index, f) = ink_core::declarations::resolve(self.p, n)
                    .ok_or("unknown JavaScript function")?;
                // Keep the checked body identity for lexical facts and cached
                // types. Inlining borrows it and supplies its own local bindings.
                let inline = helper_inline::eligible(self,f);
                let mut values = Vec::new();
                // Every argument executes once, left to right, before entering
                // an expanded body. Keep local record fields when possible;
                // a failed or unhelpful expansion rebuilds the ordinary value.
                for (pos, (expr, (_, ty))) in args.iter().zip(&f.params).enumerate() {
                    let demand = field_arguments::direct(self, index, f, pos, expr);
                    let value = self.expr_carrier(expr, env, Some(ty), demand)?;
                    // Worker-only arguments already have strict local fields.
                    // They do not enable extra ordinary inline expansions.
                    let expanded = demand == ExprUse::FieldArgument
                        || matches!(expr, Expr::Var(n) if env.get(n).is_some_and(|(v,_)| self.local_values.argument(v)));
                    values.push(if expanded && self.local_values.argument(&value) { value }
                        else { self.lexical_value(&value,ty) });
                }
                if inline {
                    if let Some(value)=helper_inline::call(self,f,&values) {return Ok(value);}
                }
                if let Some(value)=scalar_records::call(self,index,f,&values) {return Ok(value);}
                if usage == ExprUse::FieldArgument {
                    if let Some(value) = field_arguments::expand(self,index,f,&values) {
                        return Ok(value);
                    }
                }
                let values=values.iter().map(|v|if self.split.contains_key(v){self.rebuild(v)}else{v.clone()}).collect::<Vec<_>>();
                Ok::<_, String>(format!("__fn{index}({})", values.join(",")))?
            }
            Expr::Method(xs, method, args)
                if matches!(
                    self.infer(xs, env, check::method_receiver_context(method, Some(&t)))?,
                    Type::Option(_) | Type::Result(..)
                ) =>
            {
                let xt = self.infer(xs, env, check::method_receiver_context(method, Some(&t)))?;
                // Only an immediate fold can consume the private integer
                // payload. Keep the receiver's evaluation in place and charge
                // it normally. An escaping Option still needs its regular ABI.
                let absent = match xs.as_ref() {
                    Expr::Call(n, _) if method == "fold" && primitives::checked_integer(n) => {
                        Some("undefined")
                    }
                    Expr::Call(n, _) if method == "fold" && n == "string_byte_at" => Some("null"),
                    _ => None,
                };
                let direct = if absent.is_some() && self.equality.sums.contains_type(self.p, &xt)? {
                    None
                } else {
                    absent
                };
                let usage = if direct.is_some() {
                    ExprUse::FoldInteger
                } else {
                    ExprUse::Value
                };
                let value = self.expr_carrier(xs, env, None, usage)?;
                let value=self.equality.sums.view_type(self.p,&xt,&value)?;
                let value = self.bind(&value);
                if method == "fold" {
                    let (a, b, tag_a, tag_b) = match &xt {
                        Type::Option(a) => (a.as_ref().clone(), Type::Unit, "Some", "None"),
                        Type::Result(a, b) => (a.as_ref().clone(), b.as_ref().clone(), "Ok", "Err"),
                        _ => unreachable!(),
                    };
                    let out = self.fresh();
                    let item = if let Some(missing) = direct {
                        self.line(format!("let {out};if({value}!=={missing}){{"));
                        value.clone()
                    } else {
                        self.line(format!(
                            "let {out};if(Object.hasOwn({value},{})){{",
                            quote(tag_a)
                        ));
                        self.bind(&format!("{value}[{}]", quote(tag_a)))
                    };
                    let (body, local) = Self::callback(&args[0], env, &[(item, a)])?;
                    let body = self.expr(body, &local, Some(&t))?;
                    self.line(format!("{out}={body};}}else{{"));
                    let item = self.bind(&if tag_b == "None" {
                        "null".into()
                    } else {
                        format!("{value}[{}]", quote(tag_b))
                    });
                    let (body, local) = Self::callback(&args[1], env, &[(item, b)])?;
                    let body = self.expr(body, &local, Some(&t))?;
                    self.line(format!("{out}={body};}}"));
                    return Ok(out);
                }
                let (tag, inner) = match (&xt, method.as_str()) {
                    (Type::Option(a), _) => ("Some", a.as_ref()),
                    (Type::Result(a, _), "map") => ("Ok", a.as_ref()),
                    (Type::Result(_, b), "map_err") => ("Err", b.as_ref()),
                    _ => return Err("unsupported variant method".into()),
                };
                if method == "ok_or" {
                    let error = self.expr(&args[0], env, None)?;
                    let result=format!("__okOr({value},{error})");
                    if self.equality.sums.selected(&descriptor(&t,self.p,&mut BTreeSet::new())?){format!("((r)=>Object.hasOwn(r,'Ok')?{}:{})({result})",self.equality.sums.make_type(self.p,&t,"Ok","r.Ok")?,self.equality.sums.make_type(self.p,&t,"Err","r.Err")?)}else{result}
                } else {
                    let out = self.fresh();
                    self.line(format!(
                        "let {out};if(Object.hasOwn({value},{})){{",
                        quote(tag)
                    ));
                    let item = self.bind(&format!("{value}[{}]", quote(tag)));
                    let result = match (&t, method.as_str()) {
                        (Type::Option(a), _) | (Type::Result(a, _), "map") => a.as_ref(),
                        (Type::Result(_, b), "map_err") => b.as_ref(),
                        _ => return Err("variant map result".into()),
                    };
                    let (body, local) = Self::callback(&args[0], env, &[(item, inner.clone())])?;
                    let mapped = self.expr(body, &local, Some(result))?;
                    let mapped=self.equality.sums.make_type(self.p,&t,tag,&mapped)?;
                    let other=if tag=="Ok"{"Err"}else if tag=="Err"{"Ok"}else{"None"};
                    let passthrough=if other=="None"{value.clone()}else{self.equality.sums.make_type(self.p,&t,other,&format!("{value}.{other}"))?};
                    self.line(format!("{out}={mapped};}}else{{{out}={passthrough};}}"));
                    out
                }
            }
            Expr::Method(xs, method, args) => self.collection_expr(e, xs, method, args, env, &t)?,
            _ => return Err(
                "JavaScript lowering supports pure function expressions, not stateful operations"
                    .into(),
            ),
        })
    }
}
/// Emit an ES module. Backend implementation and the JavaScript engine are
/// trusted; checked source/rewrite evidence does not certify emitted machine code.
pub fn lower(module: &CheckedModule) -> LangResult<Emission> {
    lower_with_metadata(module, MetadataEncoding::Literal)
}

pub fn lower_with_metadata(module: &CheckedModule, encoding: MetadataEncoding) -> LangResult<Emission> {
    lower_with_layout(module, None, &BTreeSet::new(),&[],&[],None,&[],&BTreeMap::new(), Exports::module(encoding))
}
/// Emit only the state API used by a packaged application. Private helpers
/// still run through the ordinary checked emitter, including state float
/// bridges and snapshot support. They have no host callers, so do not build
/// per-helper public argument descriptors, destinations, or wire codecs.
pub fn lower_application(module: &CheckedModule) -> LangResult<String> {
    if module.program().actions.is_empty() {
        return Err("an application requires a state action or query".into());
    }
    let emit = |shared| lower_with_layout_inner(
        module, None, &BTreeSet::new(), &[], &[], None, &[], shared,
        &BTreeMap::new(), Exports::Application,
    );
    let emitted = match emit(false) {
        Err(error) if error.starts_with("JavaScript emission budget exceeded") => emit(true),
        result => result,
    }?;
    Ok(emitted.javascript)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exports {
    Module {
        encoding: MetadataEncoding,
        exact_words: bool,
    },
    Application,
}
impl Exports {
    fn module(encoding: MetadataEncoding) -> Self {
        Self::Module {
            encoding,
            exact_words: false,
        }
    }
    fn transformed(
        encoding: MetadataEncoding,
        input: &CheckedModule,
        output: &CheckedModule,
    ) -> Self {
        // A checked rewrite can move a sign change across f32_bits, or
        // eliminate a bit round trip. Normalizing a NaN between the two
        // operations would make an integer result depend on the rewrite.
        let exact_words = state_float::observes_word(input.program())
            || state_float::observes_word(output.program());
        Self::Module {
            encoding,
            exact_words,
        }
    }
}

// A linked module can contain thousands of independently small helpers.
// Share the existing application graph allowance with ordinary modules,
// retaining the per-body cap and a separate destination pass.
const JS_BODY_WORK: usize = 200_000;
const JS_GRAPH_WORK: usize = 8_192_000;

// Each nominal declaration may require its own code in every converter
// family. Keep the original allowance for anonymous components. Core bounds
// the total declarations, and public byte, node and depth checks still apply.
fn schema_allowance(p: &Program) -> usize {
    4096 + p.records.len() + p.enums.len() + p.ids.len()
}

fn body_allowance(remaining: usize) -> usize {
    remaining.min(JS_BODY_WORK)
}

#[test]
fn contextual_list_dispatch_does_not_reinfer_inner_literals_as_u64() {
    let code = r#"module Typed;
        fn value(x:u32)->List<u32>{return [x];}
        fn frame(x:u32)->List<u32>{
            return [91].concat(value(x)).concat([44]).concat(value(x)).concat([93]).filter(fn(n)=>n!=0);
        }"#;
    let module = CheckedModule::from_source(parse(code).unwrap()).unwrap();
    lower(&module).unwrap();
}

#[test]
fn emit_deep_checked_integer_and_float_chains() {
    // Build left-associative expressions without extra parser nesting.
    let code = format!(
        "module Deep; fn words(x:u32)->u32{{return x{};}} fn floats(x:f32)->f32{{return x{};}}",
        "+x".repeat(ink_core::core::MAX_EXPRESSION_DEPTH),
        "+x".repeat(ink_core::core::MAX_EXPRESSION_DEPTH),
    );
    let module = CheckedModule::from_source(parse(&code).unwrap()).unwrap();
    let result = lower(&module).unwrap();
    assert!(result.javascript.contains("function __fn0("));
    assert!(result.javascript.contains("function __fn1("));
}

#[test]
fn graph_work_spans_many_individually_bounded_helpers() {
    let mut remaining = JS_GRAPH_WORK;
    // Spend the former aggregate budget on 20,000 small helpers.
    for _ in 0..20_000 {
        assert_eq!(body_allowance(remaining), 200_000);
        remaining -= 80;
    }
    assert_eq!(body_allowance(remaining), 200_000);
    for _ in 0..32 {
        assert_eq!(body_allowance(remaining), 200_000);
        remaining -= 200_000;
    }
    assert_eq!(body_allowance(remaining), 192_000);
    remaining -= body_allowance(remaining);
    assert_eq!(body_allowance(remaining), 0);
}

pub fn lower_planned(plan: &ink_core::planning::CheckedPlan) -> LangResult<Emission> {
    lower_planned_with_metadata(plan, MetadataEncoding::Literal)
}

pub fn lower_planned_with_metadata(plan: &ink_core::planning::CheckedPlan, encoding: MetadataEncoding) -> LangResult<Emission> {
    plan.require_source_layout_and_boundary_capabilities(true,true,true)?;
    plan.require_source_storage_capabilities_with_relations(true,true,true,true)?;
    let layout=ink_core::snapshot::layout(plan.original().program())?;
    let elisions=plan.physical().map(|p|p.plan().record_elisions.iter().map(|l|l.record.clone()).collect()).unwrap_or_default();
    let sums=plan.physical().map(|p|p.plan().sum_spines.iter().map(|l|l.sum_type.clone()).collect::<Vec<_>>()).unwrap_or_default();
    let support=plan.maintained().map(|views|representation_program::maintained_support(plan.module(),views,&elisions,&sum_layout::Sums::new(plan.module().program(),&sums)?,plan.protocol().is_some_and(|p|p.plan().inline_maintenance))).transpose()?;
    let mut emission=lower_with_layout(plan.module(),Some(&layout),&elisions,&sums,plan.physical().map(|p|p.plan().boundary_readers.as_slice()).unwrap_or(&[]),plan.protocol(),support.as_ref().map(|s|s.kernels.as_slice()).unwrap_or(&[]),&BTreeMap::new(),Exports::transformed(encoding, plan.original(), plan.module()))?;
    if let Some(physical)=plan.physical(){
        if !physical.plan().dictionary_tables.is_empty(){
            let selected=plan.module().program().states.iter().map(|s|physical.plan().dictionary_tables.binary_search(&s.name).is_ok()).collect::<Vec<_>>();
            emission.javascript=emission.javascript.replace("const t=prefixes[i]?new __DenseTable(prefixes[i]):new Map();", "const t=__dictionaryTables[i]?new __StringTable():prefixes[i]?new __DenseTable(prefixes[i]):new Map();");
            emission.javascript=format!("const __dictionaryTables={};\n{}{}",serde_json::to_string(&selected).map_err(|e|e.to_string())?,include_str!("string_table.mjs"),emission.javascript);
        }
    }
    if let Some(physical)=plan.physical(){
        if !physical.plan().dense_prefixes.is_empty(){
            let prefixes=plan.module().program().states.iter().map(|s|physical.plan().dense_prefixes.iter().find(|p|p.table==s.name).map(|p|p.capacity).unwrap_or(0)).collect::<Vec<_>>();
            emission.javascript=emission.javascript.replace("const __stateMetadata=",&format!("const __densePrefixes={};\nconst __stateMetadata=",serde_json::to_string(&prefixes).map_err(|e|e.to_string())?));
            emission.javascript=emission.javascript.replace("__createState(__stateMetadata,__actions,__stateInputCaptures)","__createState(__stateMetadata,__actions,__stateInputCaptures,[],__densePrefixes)");
        }
    }
    if let Some(views)=plan.maintained(){
        let support=&support.as_ref().expect("maintained support").source;
        emission.javascript=format!("{support}{}",emission.javascript);
        emission.javascript=emission.javascript.replace("__createState(__stateMetadata,__actions,__stateInputCaptures)","__createState(__stateMetadata,__actions,__stateInputCaptures,__compiledMaintained)");
        emission.javascript=emission.javascript.replace("__createState(__stateMetadata,__actions,__stateInputCaptures,[],__densePrefixes)","__createState(__stateMetadata,__actions,__stateInputCaptures,__compiledMaintained,__densePrefixes)");
        emission.manifest["maintained"]=json!({"source":views.package().input_core_sha256,"keeps":views.package().views.iter().map(|v|&v.keep).collect::<Vec<_>>(),"knowledge_snapshot":views.package().knowledge.snapshot.root});
    }
    if let Some(r)=plan.relations(){relational::install(plan.module(),r,&mut emission.javascript)?;emission.manifest["relational_indexes"]=json!({"source":r.package().input_core_sha256,"joins":r.package().joins.iter().map(|j|&j.name).collect::<Vec<_>>()});}
    emission.manifest["compiled_plan"]=json!({"source":plan.original().identity()?,"plan":ink_core::planning::identity(plan.package())?});
    Ok(emission)
}
/// Emit selected code with the snapshot origin authenticated by the core.
pub fn lower_selected(selected: &ink_core::optimisation::CheckedSelection) -> LangResult<Emission> {
    lower_selected_with_metadata(selected, MetadataEncoding::Literal)
}

pub fn lower_selected_with_metadata(selected: &ink_core::optimisation::CheckedSelection, encoding: MetadataEncoding) -> LangResult<Emission> {
    let layout = ink_core::snapshot::selected_layout(selected)?;
    let mut emission = lower_with_layout(selected.module(), Some(&layout), &BTreeSet::new(),&[],&[],None,&[],&BTreeMap::new(),Exports::transformed(encoding, selected.input_module(), selected.module()))?;
    emission.manifest["selection"] =
        serde_json::to_value(selected.evidence()).map_err(|e| e.to_string())?;
    Ok(emission)
}
fn lower_with_layout(
    module: &CheckedModule,
    layout: Option<&ink_core::snapshot_wire::Layout>,
    elisions: &BTreeSet<String>,
    sum_types:&[Type],
    boundary_readers:&[ink_core::physical::BoundaryReader],
    protocol:Option<&ink_core::protocol::CheckedProtocol>,
    kernels:&[Option<String>],
    data_images:&BTreeMap<usize,String>,
    exports: Exports,
) -> LangResult<Emission> {
    match lower_with_layout_inner(module,layout,elisions,sum_types,boundary_readers,protocol,kernels,false,data_images,exports) {
        Err(error) if error.starts_with("JavaScript emission budget exceeded") =>
            lower_with_layout_inner(module,layout,elisions,sum_types,boundary_readers,protocol,kernels,true,data_images,exports),
        result => result,
    }
}
fn lower_with_layout_inner(
    module: &CheckedModule,
    layout: Option<&ink_core::snapshot_wire::Layout>,
    elisions: &BTreeSet<String>,
    sum_types:&[Type],
    boundary_readers:&[ink_core::physical::BoundaryReader],
    protocol:Option<&ink_core::protocol::CheckedProtocol>,
    kernels:&[Option<String>],
    record_copies:bool,
    data_images:&BTreeMap<usize,String>,
    exports: Exports,
) -> LangResult<Emission> {
    let emit = || ink_core::declarations::indexed(module.program(), || {
        emit_indexed(module, layout, elisions, sum_types, boundary_readers, protocol, kernels, record_copies, data_images, exports)
    });
    // Deep functions used to be rejected at 48 frames regardless of the
    // checked language limit. Allow for the emitter and type visitors on
    // small-stack callers. Keep shallow modules on their calling thread.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut pending = Vec::new();
        for function in &module.program().functions {
            pending.push((&function.body, 0));
            while let Some((expr, depth)) = pending.pop() {
                if depth >= 47 {
                    return ink_core::nesting::with_headroom(32 << 20, emit)
                        .map_err(|e| format!("cannot start JavaScript emitter: {e}"))?;
                }
                pending.extend(ink_core::analysis::children(expr).into_iter().map(|child| (child, depth + 1)));
            }
        }
    }
    emit()
}

fn emit_indexed(
    module: &CheckedModule,
    layout: Option<&ink_core::snapshot_wire::Layout>,
    elisions: &BTreeSet<String>,
    sum_types:&[Type],
    boundary_readers:&[ink_core::physical::BoundaryReader],
    protocol:Option<&ink_core::protocol::CheckedProtocol>,
    kernels:&[Option<String>],
    record_copies:bool,
    data_images:&BTreeMap<usize,String>,
    exports: Exports,
) -> LangResult<Emission> {
    let p = module.program();
    let _declared = DeclaredScope::enter(p);
    if matches!(exports, Exports::Module { .. }) {
        check_module_size(p)?;
    }
    let has_state = !p.actions.is_empty() || !p.states.is_empty() || !p.keeps.is_empty();
    let sums=sum_layout::Sums::new(p,sum_types)?;
    // Pure helpers compute in native carriers; state/actions retain exact bits.
    // Unsupported bridge shapes preserve the previous whole-module bit lane.
    let exact_values = matches!(exports, Exports::Module { exact_words: true, .. })
        || state_float::requires_exact_values(p);
    let state_floats = (has_state && !exact_values)
        .then(|| state_float::Bridges::prepare(p, elisions, &sums)).flatten();
    let native_f32 = !exact_values && (!has_state || state_floats.is_some());
    let mut equality=TypedEquality::new(p,"__valueEqual");
    equality.native_f32=native_f32;
    equality.elisions=elisions.clone();
    equality.sums=sums.clone();
    let mut ascii_literals = AsciiLiterals::default();
    let program_nodes = program_nodes(p, &mut ascii_literals);
    // Large modules used to reach the compact-constructor retry at the
    // old pass cap. Keep that code-size benefit without emitting the graph
    // twice. Each individual helper still obeys its own work budget.
    let record_copies = record_copies
        || (matches!(exports, Exports::Module { .. }) && program_nodes.len() > JS_BODY_WORK);
    let mut emitter = Emitter {
        tables: if data_images.is_empty() {
            ink_core::collection_facts::tables::LiteralTables::analyse(p)
        } else {
            Default::default()
        },
        data_images: data_images.clone(),
        inferred_types: Default::default(),
        program_nodes,
        ascii_literals,
        inferred: Default::default(),
        p,
        next: 0,
        budget: JS_BODY_WORK,
        diagnostic_context: "initialization".into(),
        literal_text: BTreeMap::new(),
        depth: 0,
        lines: String::new(),
        callbacks: Vec::new(),
        equality,
        native_f32,
        captured_f32: state_floats.is_some(),
        in_place: Default::default(),
        split: BTreeMap::new(),
        f32_numbers: BTreeSet::new(),
        normalized_f32: BTreeSet::new(),
        bit_f32_numbers: BTreeSet::new(),
        float_scan_work: 512,
        immutable_locals: BTreeSet::new(),
        prepared_sums: BTreeMap::new(),
        local_values: Default::default(),
        outlines: scalar_records::Outlines::new(p),
        record_constructors: record_constructors::Constructors::new(record_copies && elisions.is_empty() && sum_types.is_empty()),
        inline_depth: 0,
        inline_nodes: 16_384,
        inline_source: 262_144,
    };
    let mut javascript = String::new();
    let mut functions = vec![];
    let mut input_types = vec![];
    let mut nested_inputs = false;
    let mut input_origins = input_projection::Origins::default();
    literal_tables::emit(&emitter.tables, &mut javascript);
    let parallel = if exports == Exports::Application {
        Vec::new()
    } else {
        parallel_entries(p)
    };
    let mut remaining = JS_GRAPH_WORK;
    for (i, f) in p.functions.iter().enumerate() {
        let allowance = body_allowance(remaining);
        emitter.begin_entry(allowance, scalar_records::LocalValues::for_function(f, p));
        emitter.diagnostic_context=format!("function {i}: {}",f.name);
        emitter.float_scan_work = 512;
        let mut env = Env::new();
        let mut vars = vec![];
        for (n, t) in &f.params {
            let v = emitter.fresh();
            if !ink_core::recursion::recursive(f) { emitter.immutable_locals.insert(v.clone()); }
            env.insert(n.clone(), (v.clone(), t.clone()));
            vars.push(v);
        }
        emitter.lines.clear();
        emitter.normalize_parameters(f,&vars);
        emitter.in_place = if ink_core::recursion::recursive(f) {
            Default::default()
        } else {
            ink_core::in_place::analyse_with_result(&f.body, &f.params, Some(&f.result), p)
        };
        let body = if ink_core::recursion::recursive(f) {
            emitter.line("while(true){");
            emitter.tail(&f.body, &env, f, &env)?;
            emitter.line("}");
            "undefined".into()
        } else {
            emitter.expr(&f.body, &env, Some(&f.result))?
        };
        javascript.push_str(&format!(
            "function __fn{i}({}){{\n{}return {body};}}\n",
            if vars.is_empty() {
                String::new()
            } else {
                vars.join(",")
            },
            emitter.lines
        ));
        remaining -= allowance - emitter.budget;
        if exports == Exports::Application {
            continue;
        }
        let params = f
            .params
            .iter()
            .map(|(n, t)| {
                let mut param = json!({"name":n});
                param["type"] = descriptor(t, p, &mut BTreeSet::new())?;
                Ok(param)
            })
            .collect::<LangResult<Vec<_>>>()?;
        let result = descriptor(&f.result, p, &mut BTreeSet::new())?;
        // Conversion follows actual lexical field demand in the checked body.
        // Unknown calls/whole values retain the complete declared representation.
        // Contract predicates execute at the public boundary and therefore keep
        // full inputs as well. Exported logical type metadata never narrows.
        let demand = ink_core::input_demand::fields(f,p);
        let guarded = p.contracts.precondition_checks.contains_key(&f.name);
        let mut projected = params.iter().zip(&demand).map(|(param,fields)| {
            let ty = &param["type"];
            let fields = fields.as_ref().filter(|_| !guarded);
            input_projection::select(ty, fields)
        }).collect::<Vec<_>>();
        // Whole-value escape/equality keeps eager capture semantics, including
        // single reads of accessor-backed fields. Field-only consumers borrow.
        let captures = if has_state && native_f32 {
            // The stateful native bridge eagerly captures every input,
            // including unused scalars. No lexical queries are needed.
            vec![true; demand.len()]
        } else if native_f32 && f.params.iter().any(|(_, ty)| *ty == Type::F32) {
            // Unobserved scalars retain their lazy boundary. A precondition
            // may still need the same captured value, even under another name.
            let used = ink_core::analysis::free_variables(&f.body);
            let predicate = p.contracts.precondition_checks.get(&f.name)
                .and_then(|name| ink_core::declarations::function(p, name))
                .map(|g| (g, ink_core::analysis::free_variables(&g.body)));
            demand.iter().enumerate().map(|(i, fields)| {
                if f.params[i].1 == Type::F32 {
                    used.contains(&f.params[i].0) || predicate.as_ref()
                        .is_some_and(|(g, names)| names.contains(&g.params[i].0))
                } else {
                    fields.is_none()
                }
            }).collect()
        } else {
            demand.iter().map(Option::is_none).collect()
        };
        if !has_state && elisions.is_empty() && sum_types.is_empty()
            && !guarded
            && projected.iter().zip(&captures).any(|(ty,capture)| !capture && input_projection::eligible(ty,native_f32)) {
            let paths=ink_core::input_demand::paths(f,p);
            let original = projected.into_iter().map(std::borrow::Cow::into_owned).collect::<Vec<_>>();
            let mut narrowed = original.clone();
            for ((ty,demand),capture) in narrowed.iter_mut().zip(&paths).zip(&captures) {
                if !capture {input_projection::project(ty,demand);}
            }
            let selected = input_projection::preserve(&original,&narrowed,&captures,native_f32,&mut input_origins);
            nested_inputs |= selected.as_ref().is_some_and(|types| *types != original);
            projected = selected.unwrap_or(original).into_iter().map(std::borrow::Cow::Owned).collect();
        }
        input_types.push(input_projection::Row::new(captures, projected));
        let destination = if matches!(f.result, Type::List(_)) {
            json!({"abi":"ink-javascript-into-v1","count_unit":"elements","ownership":"caller-owned"})
        } else {
            Value::Null
        };
        let precondition = p.contracts.precondition_checks.get(&f.name)
            .and_then(|n| ink_core::declarations::resolve(p, n).map(|(i, _)| i));
        let mut entry = json!({
            "index":i, "name":f.name, "precondition":precondition,
            "parallel":parallel[i],
            "destination":destination, "internal":ink_core::local_collections::owned(&f.result,p)
                || f.params.iter().any(|(_,t)|ink_core::local_collections::owned(t,p))
        });
        entry["params"] = Value::Array(params);
        entry["result"] = result;
        functions.push(entry);
    }
    emitter.local_values = Default::default();
    drop(input_origins);
    // A separate budget ensures adding the destination capability does not
    // change the ordinary entrypoints' emission resource limits.
    let mut destination_work = JS_GRAPH_WORK;
    let destinations = if exports == Exports::Application { &[][..] } else { &p.functions[..] };
    for (i, f) in destinations.iter().enumerate() {
        emitter.diagnostic_context=format!("function {i}: {}",f.name);
        if !matches!(f.result, Type::List(_)) {
            continue;
        }
        let allowance = body_allowance(destination_work);
        emitter.begin_entry(allowance, Default::default());
        let mut env = Env::new();
        let mut vars = Vec::new();
        for (n, t) in &f.params {
            let v = emitter.fresh();
            if !ink_core::recursion::recursive(f) { emitter.immutable_locals.insert(v.clone()); }
            env.insert(n.clone(), (v.clone(), t.clone()));
            vars.push(v);
        }
        let destination = emitter.fresh();
        vars.push(destination.clone());
        emitter.lines.clear();
        emitter.normalize_parameters(f,&vars);
        emitter.in_place = if ink_core::recursion::recursive(f) {
            Default::default()
        } else {
            ink_core::in_place::analyse_with_result(&f.body, &f.params, Some(&f.result), p)
        };
        let conversion = if !elisions.is_empty() || !sum_types.is_empty()
            || has_carrier(&functions[i]["result"]["element"], &["f32", "int", "f64"])
        {
            format!("__intoOutput{i}")
        } else {
            String::new()
        };
        let count = emitter.list_into(&f.body, &env, &f.result, &destination, &conversion)?;
        destination_work -= allowance - emitter.budget;
        javascript.push_str(&format!(
            "function __into{i}({}){{\n{}return {count};}}\n",
            vars.join(","),
            emitter.lines
        ));
    }
    emitter.budget = if exports == Exports::Application { remaining } else { body_allowance(destination_work) };
    let (prepared_source, prepared_metadata) = match exports {
        Exports::Module { .. } => prepared::emit(&mut emitter),
        Exports::Application => (String::new(), Vec::new()),
    };
    scalar_records::emit(&mut emitter, &mut javascript);
    javascript.push_str(&emitter.equality.source());
    javascript.push_str(&emitter.record_constructors.source());
    let mut interface = json!({"schema":1,"backend":"javascript","abi":"ink-javascript-trusted-values-v2","destination_abi":{"name":"ink-javascript-into-v1","count_unit":"elements","ownership":"caller-owned","capacity":"trusted","aliasing":"destination-disjoint-from-all-reachable-inputs","tail":"unwritten"},"core_semantics":module.semantics(),"core_sha256":module.identity()?});
    // Move the expanded signatures. Serializing them back to Value here would
    // retain a second copy of every nested record until the end of emission.
    interface["functions"] = Value::Array(functions);
    interface["prepared_compiled"] = json!({"semantics":"sealed-value-residual-v1","functions":prepared_metadata,"lifetime":"prepared token","evaluation":"lazy source-order; successful bindings only"});
    interface["prepared_compiled"]["destination"]=json!({"call":"callPreparedCompiledInto","inputs":"sealed compiled values","ownership":"caller-owned","capacity":"trusted","tail":"unwritten","structured_elements":"detached","float_values":"trusted public representation","failure":"destination may be partially written"});
    let needs_conversion = !elisions.is_empty() || !sum_types.is_empty()
        || has_carrier(&interface, &["f32", "f64", "int", "id"]);
    if !emitter.callbacks.is_empty() {
        javascript.push_str(&format!(
            "const __parallelCallbacks=Object.freeze({{{}}});\n",
            emitter
                .callbacks
                .iter()
                .map(|(n, b)| format!("{}:{b}", quote(n)))
                .collect::<Vec<_>>()
                .join(",")
        ));
    }
    // Optional prepared declarations follow ordinary bindings. Reachability
    // still includes both lanes when selecting fixed support helpers.
    let uses = |name: &str| javascript.contains(name) || prepared_source.contains(name);
    let mut helpers = String::new();
    for section in include_str!("values.mjs").split("// @helper ").skip(1) {
        let (name, source) = section.split_once('\n').unwrap();
        let used = if name == "state-validation" {
            !p.actions.is_empty() || !p.states.is_empty() || !p.keeps.is_empty()
        } else if name == "representation" {
            needs_conversion
                || !p.actions.is_empty()
                || !p.states.is_empty()
                || !p.keeps.is_empty()
                || uses("__bits(")
                || uses("__float(")
                || uses("__nf") || uses("__df") || uses("__ink_")
        } else {
            uses(name)
                || !p.actions.is_empty()
                || !p.states.is_empty()
                || !p.keeps.is_empty()
        };
        if used {
            helpers.push_str(source);
        }
    }
    if !nested_inputs {
        helpers=helpers.replacen("type.input_snapshot!==true&&","",1)
            .replace("+(type.input_shape===true?'|projected':'')","");
    }
    if uses("__ink_") || module.semantics()==ink_core::core::PRIMITIVE_SEMANTICS {
        emitter.ascii_literals.emit(&mut helpers);
        helpers.push_str(include_str!("primitives.mjs"));
    }
    let temporary = include_str!("temporary.mjs");
    if [
        "__InkBuffer",
        "__bufferSplit",
        "__bufferAppend",
        "__tempCopy",
        "__mapGet",
        "__mapEntries",
        "__tempSet",
        "__bufferSwap",
        "__tempEdit",
        "__bufferFill",
    ]
    .iter()
    .any(|name| uses(name))
    {
        helpers.push_str(temporary);
    }
    let support = include_str!("state.mjs");
    if !has_state
        && ["__try", "__checked", "__okOr", "__mapValue", "__equal"]
            .iter()
            .any(|name| uses(name))
    {
        let pure = support
            .split("const __encoder=")
            .next()
            .unwrap()
            .split_once('\n')
            .unwrap()
            .1;
        helpers.push_str(pure);
    }
    if has_state || uses("__word(") || uses("__rot") {
        helpers.push_str(include_str!("word.mjs"));
    }
    // Function bodies, prepared calls and support helpers are final. Retain
    // only the sum descriptors and the parallel flag while building the
    // state, wire and value interfaces. Their scratch space need not overlap
    // the per-expression type cache and code generation tables.
    let sums = std::mem::take(&mut emitter.equality.sums);
    let has_callbacks = !emitter.callbacks.is_empty();
    drop(emitter);
    let signatures = interface["functions"].as_array().expect("signature array");
    let shapes = if helpers.contains("function __representationRaw") {
        record_shapes(p, elisions, if nested_inputs { &input_types } else { &[] }, signatures)?
    } else {
        String::new()
    };
    javascript = sums.source()+&format!("const __recordElisions=new Set({});\nconst __nativeF32={native_f32};\n",serde_json::to_string(elisions).map_err(|e|e.to_string())?) + &shapes + &helpers + &javascript;
    drop(shapes);
    drop(helpers);
    let (state_code, state) = if !p.actions.is_empty() || !p.states.is_empty() || !p.keeps.is_empty() {
        let (code, metadata) = if let Some(layout) = layout {
            state::emit_with_sums(module, layout, elisions,&sums,protocol,kernels,state_floats.as_ref().map(|b|b.functions()).unwrap_or_default())?
        } else {
            state::emit_with_sums(module, &ink_core::snapshot::layout(p)?, elisions,&sums,protocol,kernels,state_floats.as_ref().map(|b|b.functions()).unwrap_or_default())?
        };
        (code, Some(metadata))
    } else {
        (String::new(), None)
    };
    let named = named_types::collect(p, exports, state.as_ref())?;
    javascript.push_str(&format!(
        "const __namedTypes={};\n",
        serde_json::to_string(&named).map_err(|e| e.to_string())?
    ));
    if state.is_some() {
        if let Some(bridge)=&state_floats {javascript.push_str(&bridge.source());}
        javascript.push_str(include_str!("snapshot.mjs"));
        javascript.push_str(&state_code);
    }
    drop(state_code);
    drop(state_floats);
    if exports == Exports::Application {
        if has_callbacks {
            javascript.push_str(include_str!("parallel.mjs"));
        }
        // The application host owns the bundle manifest. Its only model
        // entry is createState, which already includes its state metadata.
        return Ok(Emission { javascript, manifest: Value::Null });
    }
    // The projection is now final. Keep its compact spelling instead of
    // retaining a second tree during wire and codec construction.
    let inputs = if needs_conversion {
        input_projection::encode(&input_types, signatures)?
    } else {
        String::new()
    };
    drop(input_types);
    interface["private_record_elisions"]=json!(elisions);
    interface["private_sum_spines"]=json!(sum_types);
    interface["f32_storage"] = json!(if has_state || !native_f32 {"exact-u32-bits"} else {"native-number"});
    interface["f32_computation"] = json!(if native_f32 {"native-number"} else {"exact-u32-bits"});
    // These are the complete logical declarations. Projected carrier
    // descriptors live separately in input_types and cannot define the ABI.
    interface["wire"] = ink_abi::wire_contract::described_contract(
        interface["functions"].as_array().expect("signature array"), &named,
    )?;
    use compiled_values::F32Output;
    let public_float = if native_f32 { F32Output::Native } else { F32Output::CanonicalBits };
    let compiled_float = if exact_values { F32Output::CheckedBits } else { public_float };
    let compiled = compiled_values::emit(
        p, elisions, compiled_float, &sums, boundary_readers,
        &interface["wire"], &named,
    )?;
    interface["state"] = state.unwrap_or(Value::Null);
    interface["named_types"] = Value::Object(named.into_iter().collect());
    let functions = interface["functions"].as_array().expect("signature array");
    let Exports::Module { encoding, .. } = exports else { unreachable!() };
    javascript.push_str("export const metadata = ");
    encoding.push(&mut javascript, &interface.to_string());
    javascript.push_str(&format!(
        ";\nconst __implementations=[{}];\n",
        (0..p.functions.len())
            .map(|i| format!("__fn{i}"))
            .collect::<Vec<_>>()
            .join(",")
    ));
    javascript.push_str(r#"
function __freeze(v) { if(v && typeof v==='object') {Object.values(v).forEach(__freeze);Object.freeze(v);} return v; }
__freeze(metadata);
"#);
    if needs_conversion {
        javascript.push_str("const __inputTypes=");
        encoding.push(&mut javascript, &inputs);
        javascript.push_str(";\n");
    }
    drop(inputs);
    if !needs_conversion && p.contracts.precondition_checks.is_empty() {
        javascript.push_str("export const functions=Object.freeze(Object.fromEntries(metadata.functions.filter(f=>!f.internal).map(f=>[f.name,__implementations[f.index]])));\n");
    }else{
        javascript.push_str(&format!("export const functions={};\n",call_boundaries::emit(functions,needs_conversion,call_boundaries::Boundary::Public)));
    }
    // Owned temporaries are an internal capability, not a caller-value check.
    // Public trusted numeric entries remain direct functions without guards.
    let internal_cases = functions
        .iter()
        .filter(|f| f["internal"] == json!(true))
        .map(|f| format!("case {}:", f["name"]))
        .collect::<Vec<_>>()
        .join("");
    if internal_cases.is_empty() {
        javascript
            .push_str("export function call(name,args) { return functions[name](...args); }\n");
    } else {
        javascript.push_str(&format!("export function call(name,args) {{switch(name){{{internal_cases}throw new Error('temporary storage is internal to a pure invocation');}}return functions[name](...args);}}\n"));
    }
    javascript.push_str(ink_abi::VALUE_WIRE_JS_SOURCE);
    javascript.push_str(ink_abi::JSON_VALUE_JS_SOURCE);
    let mut owned = owned_values::OwnedValues::private(p,elisions,public_float).with_sums(&sums);
    let mut owned_entries = Vec::new();
    let mut unsupported_owned = Vec::new();
    for (i, function) in p.functions.iter().enumerate() {
        if interface["functions"][i]["internal"] == json!(true)
            || !interface["wire"]["functions"][&function.name]["unsupported"].is_null() { continue; }
        match owned.for_type(&function.result) {
            Ok(copy) => owned_entries.push(format!("[{},{}]", quote(&function.name), copy)),
            Err(reason) => unsupported_owned.push(json!({"function":function.name,"reason":reason})),
        }
    }
    javascript.push_str(&owned.source());
    javascript.push_str(&format!("const __ownedFunctions=Object.freeze(Object.fromEntries([{}]));\n", owned_entries.join(",")));
    let mut wire = wire_values::WireValues::new(p);
    let mut wire_entries = Vec::new();
    for (name, schema) in interface["wire"]["functions"].as_object().ok_or("wire functions")? {
        if !schema["unsupported"].is_null() { continue; }
        if let (Ok(arguments), Ok(result)) = (wire.for_schema(&schema["arguments"]), wire.for_schema(&schema["result"])) {
            wire_entries.push(format!("[{},[{},{}]]",quote(name),arguments,result));
        }
    }
    javascript.push_str(&wire.source());
    javascript.push_str(&format!("const __wireReaders=Object.freeze(Object.fromEntries([{}]));\n",wire_entries.join(",")));
    if needs_conversion {
        javascript.push_str(&format!("const __ownedImplementations={};\n",call_boundaries::emit(functions,true,call_boundaries::Boundary::Owned)));
    }else{javascript.push_str("const __ownedImplementations=functions;\n");}
    javascript.push_str(r#"
export const valueCodecs=(()=>{const codecs={};for(const [name,s] of Object.entries(metadata.wire.functions)){if(s.unsupported)continue;let value;Object.defineProperty(codecs,name,{enumerable:true,get:()=>value??=(Object.freeze(Object.hasOwn(__wireReaders,name)?{arguments:createCompiledValueCodec(s.arguments,__wireReaders[name][0]),result:createCompiledValueCodec(s.result,__wireReaders[name][1])}:{arguments:new ValueCodec(s.arguments),result:new ValueCodec(s.result)}))});}return Object.freeze(codecs);})();
function __callEncoded(name,bytes,limits,compact){
 const f=metadata.functions.find(f=>f.name===name&&!f.internal),codecs=valueCodecs[name];
 if(!f||!codecs)throw Error('unsupported binary function');
 const input=compact?codecs.arguments.compact():codecs.arguments,output=compact?codecs.result.compact():codecs.result;
 const entry=__compiledEntries.get(name);
 if(entry){
  const slot=compact?1:0;
  entry.argumentCodecs[slot]??=(entry.boundaryReaders[slot]?createFusedValueCodec:createCompiledValueCodec)(metadata.wire.functions[name].arguments,entry.arguments);
  const decoder=entry.argumentCodecs[slot];
  const values=(compact?decoder.compact():decoder).decode(bytes,limits),args=f.params.map(p=>values[p.name]);
  if(entry.precondition!==null&&__implementations[entry.precondition](...args)!==true)throw Error('contract precondition failed');
  return __compiledEncodeResult(entry,__implementations[entry.index](...args),limits,compact);
 }
 const values=input.decode(bytes,limits);
 const result=call(name,f.params.map(p=>values[p.name]));
 return output.encode(result,limits);
}
export function callBinary(name,bytes,limits={}){return __callEncoded(name,bytes,limits,false);}
export function callCompact(name,bytes,limits={}){return __callEncoded(name,bytes,limits,true);}
// Same stable, well-typed caller inputs as call; the result owns every container.
// The checked source return type justifies trusted copying, not arbitrary input.
export function callOwned(name,args,limits={}){
 if(!Object.hasOwn(__ownedFunctions,name)||!Object.hasOwn(functions,name))throw Error('unsupported owned function');
 const result=__ownedImplementations[name](...args);return __ownedFunctions[name](result,createValueCaptureBudget(limits),0);
}
"#);
    javascript.push_str(&compiled);
    drop(compiled);
    for (i, f) in p.functions.iter().enumerate() {
        if matches!(f.result, Type::List(_))
            && (!elisions.is_empty() || !sum_types.is_empty()
                || has_carrier(&interface["functions"][i]["result"]["element"], &["f32", "int", "f64"]))
        {
            javascript.push_str(&format!("const __intoOutput{i}=__representation(metadata.functions[{i}].result.element,true);\n"));
        }
    }
    javascript.push_str(&format!(
        "const __intoImplementations=[{}];\n",
        p.functions
            .iter()
            .enumerate()
            .map(|(i, f)| if matches!(f.result, Type::List(_)) {
                format!("__into{i}")
            } else {
                "null".into()
            })
            .collect::<Vec<_>>()
            .join(",")
    ));
    javascript.push_str(&format!("export const functionsInto={};\n",call_boundaries::emit(functions,needs_conversion,call_boundaries::Boundary::Destination)));
    if internal_cases.is_empty() {
        javascript.push_str("export function callInto(name,args,destination){return functionsInto[name](...args,destination);}\n");
    } else {
        javascript.push_str(&format!("export function callInto(name,args,destination){{switch(name){{{internal_cases}throw new Error('temporary storage is internal to a pure invocation');}}return functionsInto[name](...args,destination);}}\n"));
    }

    if has_callbacks {
        javascript.push_str(include_str!("parallel.mjs"));
    }
    javascript.push_str(&prepared_source);
    let compiled_tasks = tasks::emit(module)?;
    if let Some(source) = &compiled_tasks {
        javascript.push_str(source);
    }
    let mut manifest = interface;
    if encoding == MetadataEncoding::Parsed {
        manifest["metadata_encoding"] = json!("parsed");
    }
    manifest["javascript_sha256"] = json!(format!("{:x}", Sha256::digest(javascript.as_bytes())));
    manifest["trusted"] = json!([
        "Ink checker and source correspondence",
        "JavaScript emitter and representation conversion",
        "JavaScript engine and host"
    ]);
    manifest["caller_contract"]=json!("trusted, well-typed target-native values; no input validation, snapshot capture or host resource budgets");
    manifest["owned_result_contract"] = json!({"functions":owned_entries.len(),"unsupported":unsupported_owned,"inputs":"same trusted caller contract","results":"canonical detached values with ABI byte/node/depth limits"});
    manifest["scope"]=json!("trusted pure functions and temporary collections; state/actions with portable snapshots and ordered transaction events");
    if compiled_tasks.is_some() {
        manifest["tasks"]=json!({"semantics":"ink-tasks-v1 compiled from ink-mir-v1","trace":"ink-task-trace-v1","names":module.program().contracts.tasks.tasks.iter().map(|t|&t.name).collect::<Vec<_>>()});
    }
    Ok(Emission {
        javascript,
        manifest,
    })
}

mod definition_literal;
mod definition_native;
pub mod representation_program;
pub mod mir;
pub mod tasks;

/// Boundary converters for the record shapes of this program, written out as
/// object literals. The generic converter walks a field list with computed
/// keys, which an engine cannot specialise; a literal reads and writes the
/// same own properties in the same order through ordinary property accesses.
/// Shapes are keyed by their field names, so a record the table does not hold
/// simply keeps the generic converter.
fn record_shapes(p: &Program, elisions: &BTreeSet<String>, inputs: &[input_projection::Row], functions: &[Value]) -> LangResult<String> {
    let quote = |name: &str| serde_json::to_string(name).map_err(|e| e.to_string());
    let mut shapes = BTreeMap::new();
    let mut candidates=p.records.iter().map(|(name,fields)|(name.as_str(),std::borrow::Cow::Borrowed(fields.as_slice()),false)).collect::<Vec<_>>();
    // A projected schema needs its own literal converter, otherwise a tiny
    // requested subset regresses to the generic field walk. These are private
    // conversion shapes of the same declared record, not new source layouts.
    let mut pending = inputs.iter().zip(functions)
        .flat_map(|(input, signature)| input.types(signature))
        .take(8192)
        .collect::<Vec<_>>();
    let mut work=8192usize;
    let mut extra=0;
    while let Some(ty)=pending.pop() {
        if work==0 || extra>=128 {break;}work-=1;
        if ty["kind"]=="list" {pending.push(&ty["element"]);}
        if ty["kind"]!="record" {continue;}
        let Some(fields)=ty["fields"].as_array()else{continue;};
        pending.extend(fields.iter().map(|field|&field["type"]));
        if ty["input_shape"]!=true {continue;}
        let Some(name)=ty["name"].as_str()else{continue;};
        let Some(original)=p.records.get(name)else{continue;};
        let selected=original.iter().filter(|(name,_)|fields.iter().any(|field|field["name"].as_str()==Some(name))).cloned().collect::<Vec<_>>();
        candidates.push((name,std::borrow::Cow::Owned(selected),true));extra+=1;
    }
    for (record, fields, projected) in candidates {
        if elisions.contains(record) || fields.is_empty() || fields.len() > 64 {
            continue;
        }
        let names = fields.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();
        let mut key = serde_json::to_string(&names).map_err(|e| e.to_string())?;
        if projected {key.push_str("|projected");}
        let mut locals = String::new();
        let mut body = String::new();
        let mut reads = String::new();
        let mut same = String::new();
        let mut kept = String::new();
        for (i, name) in names.iter().enumerate() {
            let text = quote(name)?;
            let comma = if i == 0 { "" } else { "," };
            locals.push_str(&format!("{}c{i}=c[{i}]", if i == 0 { "const " } else { "," }));
            let property = record_key(name);
            body.push_str(&format!("{comma}{property}:c{i}(value[{text}],context)"));
            reads.push_str(&format!("{}v{i}=value[{text}],r{i}=c{i}(v{i},context)", if i == 0 { "const " } else { "," }));
            same.push_str(&format!("{}r{i}===v{i}", if i == 0 { "" } else { "&&" }));
            kept.push_str(&format!("{comma}{property}:r{i}"));
        }
        // A result record is the kernel's own object unless a field has to
        // change; an argument record is always rebuilt.
        shapes.insert(key.clone(), format!("(c,result)=>{{{locals};return result?(value,context)=>{{{reads};return {same}?value:{{{kept}}};}}:(value,context)=>({{{body}}});}}"));
        // A result record whose F32 fields are native and whose other fields
        // need no conversion is almost always finite binary32 throughout.
        // That is tested in place, without a converter call per field; any
        // other value takes the general path above. The table is keyed by the
        // field names and which of them are F32, and the runtime only asks for
        // an entry when its own converters agree with that.
        let mask = fields.iter().map(|(_, ty)| if matches!(ty, Type::F32) { 'f' } else { '-' }).collect::<String>();
        if mask.contains('f') {
            let mut values = String::new();
            let mut finite = String::new();
            for (i, name) in names.iter().enumerate() {
                values.push_str(&format!("{}v{i}=value[{}]", if i == 0 { "const " } else { "," }, quote(name)?));
                if mask.as_bytes()[i] == b'f' {
                    finite.push_str(&format!("{}typeof v{i}==='number'&&Math.fround(v{i})-v{i}===0", if finite.is_empty() { "" } else { "&&" }));
                }
            }
            let rest = names.iter().enumerate().map(|(i, _)| format!("r{i}=c{i}(v{i},context)")).collect::<Vec<_>>().join(",");
            shapes.insert(
                format!("{key}|{mask}"),
                format!("c=>{{{locals};return (value,context)=>{{{values};if({finite})return value;const {rest};return {same}?value:{{{kept}}};}};}}"),
            );
        }
    }
    let entries = shapes
        .iter()
        .map(|(key, converter)| Ok(format!("[{},{converter}]", quote(key)?)))
        .collect::<LangResult<Vec<_>>>()?;
    Ok(format!("const __recordShapes=new Map([{}]);\n", entries.join(",\n")))
}

mod relational;
