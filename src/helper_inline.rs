//! Bounded literal helper expansion. This changes local storage and call
//! boundaries, not source arithmetic, contracts, or implementation selection.
use super::{Emitter, Env, ExprUse};
use ink_core::{analysis, recursion, syntax::*};

pub(super) fn scalar(t: &Type) -> bool {
    matches!(t, Type::Unit | Type::Bool | Type::U32 | Type::I32 | Type::U64 | Type::F32 | Type::F64)
}

/// Small floating-result helpers can retain evaluated immutable arguments in
/// caller locals, just like expanded record helpers. No list is made unique.
fn scalar_helper(e: &Emitter<'_>, f: &Function) -> bool {
    (f.result == Type::F64 || (e.native_f32 && f.result == Type::F32))
        && f.params.iter().all(|(_, t)| scalar(t) || matches!(t, Type::List(inner) if scalar(inner)))
}

/// A split update and an expanded helper can merge a record's fields in
/// fresh locals. Each selected arm computes all fields before any receiver
/// slot changes. Whole-value users still see the ordinary record literal.
pub(super) fn choose_record(
    e: &mut Emitter<'_>,
    args: &[Expr],
    env: &Env,
    ty: &Type,
    usage: ExprUse,
) -> Option<ink_core::LangResult<String>> {
    let Type::Named(name) = ty else {
        return None;
    };
    if (e.inline_depth == 0 && usage != ExprUse::SplitUpdate)
        || e.equality.elisions.contains(name)
    {
        return None;
    }
    let fields = e.p.records.get(name)?;
    if fields.len() > 64 {
        return None;
    }
    let fields = fields
        .iter()
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    Some((|| {
        let condition = e.expr(&args[0], env, Some(&Type::Bool))?;
        let locals = fields.iter().map(|_| e.fresh()).collect::<Vec<_>>();
        for local in &locals {
            e.line(format!("let {local};"));
        }
        e.line(format!("if({condition}){{"));
        for (index, branch) in args[1..].iter().enumerate() {
            let value = e.expr_carrier(branch, env, Some(ty), usage)?;
            let values = match super::record_literal_fields(&value, &fields) {
                Some(values) => values,
                None => {
                    let value = e.bind(&value);
                    fields
                        .iter()
                        .map(|field| format!("{value}[{}]", super::quote(field)))
                        .collect()
                }
            };
            for (local, value) in locals.iter().zip(values) {
                e.line(format!("{local}={value};"));
            }
            e.line(if index == 0 { "}else{" } else { "}" });
        }
        Ok(format!(
            "({{{}}})",
            fields
                .iter()
                .zip(locals)
                .map(|(field, value)| format!("{}:{value}", super::record_key(field)))
                .collect::<Vec<_>>()
                .join(",")
        ))
    })())
}

pub(super) fn eligible(e: &Emitter<'_>, f: &Function) -> bool {
    if e.inline_depth >= 4
        || e.inline_nodes == 0
        || recursion::recursive(f)
        || (!scalar_helper(e, f) && !f
            .params
            .iter()
            .any(|(_, t)| matches!(t,Type::Named(n) if e.p.records.contains_key(n)) || ink_core::local_collections::owned(t,e.p)))
    {
        return false;
    }
    // Leave stack headroom for the core's type/loan visitors as well as target
    // emission. The ordinary depth limit alone cannot protect analysis invoked
    // while an expanded caller's emission frames are still live.
    let mut pending = vec![(&f.body, e.depth)];
    let mut work = e.inline_nodes.min(512);
    while let Some((body, depth)) = pending.pop() {
        if depth >= 28 || work == 0 {
            return false;
        }
        work -= 1;
        pending.extend(
            analysis::children(body)
                .into_iter()
                .map(|child| (child, depth + 1)),
        );
    }
    true
}

pub(super) fn call(e: &mut Emitter<'_>, f: &Function, actuals: &[String]) -> Option<String> {
    // Direct affine parameters already have checked moves/readonly loans.
    // Expanding them keeps the same private handle; it grants no new List
    // uniqueness, public owner capability, or retention across invocations.
    if !actuals.iter().any(|v| e.split.contains_key(v))
        && !f.params.iter().any(|(_,t)|ink_core::local_collections::owned(t,e.p))
        && !scalar_helper(e, f) {
        return None;
    }
    let nodes = analysis::node_count(&f.body, e.inline_nodes.min(512))?;
    e.inline_nodes -= nodes;
    expand(e, f, actuals, false)
}

/// Scalar-record workers can receive the evaluated fields of a private
/// constructor. Its expansion shares their work and source limits, leaving
/// the independent ordinary helper quotas unchanged.
pub(super) fn argument(e: &mut Emitter<'_>, f: &Function, actuals: &[String]) -> Option<String> {
    expand(e, f, actuals, true)
}

fn expand(e: &mut Emitter<'_>, f: &Function, actuals: &[String], argument: bool) -> Option<String> {
    let start = e.lines.len();
    let callbacks = e.callbacks.len();
    let equality = e.equality.clone();
    let split = e.split.clone();
    let local_values = e.local_values.clone();
    let outlines = e.outlines.clone();
    let record_constructors = e.record_constructors.clone();
    e.local_values.enabled &= super::scalar_records::straight(f,e.p);
    let immutable = e.immutable_locals.clone();
    let floats = e.f32_numbers.clone();
    let normalized = e.normalized_f32.clone();
    let bit_floats = e.bit_f32_numbers.clone();
    let float_scan = e.float_scan_work;
    let next = e.next;
    let budget = e.budget;
    // Parameter storage remains shared in the callee's own List analysis.
    // Affine Buffer/Map handles are neither cloned nor promoted by expansion;
    // source admission already checks their moves and readonly loans.
    let in_place = std::mem::replace(
        &mut e.in_place,
        ink_core::in_place::analyse_with_result(&f.body, &f.params, Some(&f.result), e.p),
    );
    let local: Env = f
        .params
        .iter()
        .zip(actuals)
        .map(|((n, t), v)| (n.clone(), (v.clone(), t.clone())))
        .collect();
    e.inline_depth += 1;
    let result = e.expr(&f.body, &local, Some(&f.result));
    e.inline_depth -= 1;
    e.in_place = in_place;
    // Optional expansion has its own work budget; it cannot consume the
    // ordinary source's admission budget or reject a supported original call.
    e.budget = budget;
    let bytes = e.lines.len() - start + result.as_ref().map_or(0, |value| value.len());
    if let Ok(value) = result {
        let accepted = bytes <= 65_536 && if argument {
            e.local_values.slots(&value).is_some() && e.outlines.charge_argument(bytes)
        } else {
            bytes <= e.inline_source
        };
        if accepted {
            if argument {
                e.local_values.mark_argument(&value);
            } else {
                e.inline_source -= bytes;
            }
            e.local_values.enabled = local_values.enabled;
            return Some(value);
        }
    }
    e.lines.truncate(start);
    e.callbacks.truncate(callbacks);
    e.equality = equality;
    e.split = split;
    e.local_values = local_values;
    e.outlines = outlines;
    e.record_constructors = record_constructors;
    e.immutable_locals = immutable;
    e.f32_numbers = floats;
    e.normalized_f32 = normalized;
    e.bit_f32_numbers = bit_floats;
    e.float_scan_work = float_scan;
    e.next = next;
    None
}
