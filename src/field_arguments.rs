//! Bounded scalar-record argument expansion. A fresh record is useful here
//! only if all its uses are as arguments read exclusively through fields.
//! The producer still runs at its own lexical position, even if the chosen
//! branch never invokes a consumer.
use super::{helper_inline, Emitter, ExprUse};
use ink_core::{analysis, local_collections, recursion, syntax::*};

fn candidate(e: &Emitter<'_>, expr: &Expr, ty: &Type) -> bool {
    let Type::Named(name) = ty else { return false };
    e.inline_depth == 0
        && e.depth < 28
        && e.outlines.can_expand()
        && matches!(expr, Expr::Call(..))
        && !e.equality.elisions.contains(name)
        && e.p.records.get(name).is_some_and(|fields| {
            !fields.is_empty()
                && fields.len() <= 64
                && fields.iter().all(|(_, t)| helper_inline::scalar(t))
        })
}

/// Non-escaping, direct projections only. Keep the ordinary call for
/// shadowing, unused or whole arguments, recursive functions and owners.
fn projections(e: &Emitter<'_>, i: usize, f: &Function, pos: usize, work: &mut usize) -> bool {
    if !e.outlines.available(i)
        || recursion::recursive(f)
        || f.params
            .iter()
            .any(|(_, t)| local_collections::owned(t, e.p))
        || local_collections::owned(&f.result, e.p)
    {
        return false;
    }
    let name = &f.params[pos].0;
    let mut used = false;
    let mut pending = vec![&f.body];
    while let Some(expr) = pending.pop() {
        if *work == 0 {
            return false;
        }
        *work -= 1;
        match expr {
            Expr::Field(r, _) if matches!(r.as_ref(), Expr::Var(n) if n == name) => {
                used = true;
                continue;
            }
            Expr::Var(n) | Expr::Lambda(n, _) | Expr::Let(n, ..) if n == name => return false,
            _ => {}
        }
        pending.extend(analysis::children(expr));
        if pending.len() > *work {
            return false;
        }
    }
    used
}

pub(super) fn direct(e: &Emitter<'_>, i: usize, f: &Function, pos: usize, arg: &Expr) -> ExprUse {
    if candidate(e, arg, &f.params[pos].1) && projections(e, i, f, pos, &mut 512) {
        ExprUse::FieldArgument
    } else {
        ExprUse::Value
    }
}

/// A let-bound producer may feed several calls in alternative lazy arms.
/// Demand never moves the producer into an arm or duplicates its execution.
pub(super) fn binding(
    e: &Emitter<'_>,
    expr: &Expr,
    ty: &Type,
    name: &str,
    scope: &Expr,
) -> ExprUse {
    if !candidate(e, expr, ty) {
        return ExprUse::Value;
    }
    let mut work = 512;
    let mut used = false;
    let mut pending = vec![scope];
    while let Some(node) = pending.pop() {
        if work == 0 {
            return ExprUse::Value;
        }
        work -= 1;
        match node {
            Expr::Var(n) | Expr::Lambda(n, _) | Expr::Let(n, ..) if n == name => {
                return ExprUse::Value
            }
            Expr::Call(target, args) => {
                if args.len() > work {
                    return ExprUse::Value;
                }
                for (pos, arg) in args.iter().enumerate() {
                    if matches!(arg, Expr::Var(n) if n == name) {
                        let Some((i, f)) =
                            e.p.functions
                                .iter()
                                .enumerate()
                                .find(|(_, f)| &f.name == target)
                        else {
                            return ExprUse::Value;
                        };
                        if !projections(e, i, f, pos, &mut work) {
                            return ExprUse::Value;
                        }
                        used = true;
                    } else {
                        pending.push(arg);
                    }
                }
            }
            _ => pending.extend(analysis::children(node)),
        }
        if pending.len() > work {
            return ExprUse::Value;
        }
    }
    if used {
        ExprUse::FieldArgument
    } else {
        ExprUse::Value
    }
}

/// Charge the caller-side part of a scalar-record worker against the same
/// reservation as its body. Only leaf arithmetic is admitted: no nested
/// helper expansions, reads of borrowed composites or mutable temporaries.
pub(super) fn expand(
    e: &mut Emitter<'_>,
    index: usize,
    f: &Function,
    args: &[String],
) -> Option<String> {
    if !e.outlines.available(index)
        || recursion::recursive(f)
        || !f.params.iter().all(|(_, t)| helper_inline::scalar(t))
    {
        return None;
    }
    let mut result = &f.body;
    let mut work = 512usize;
    while let Expr::Let(_, _, _, tail) = result {
        work = work.checked_sub(1)?;
        result = tail;
    }
    let Expr::Record(name, fields) = result else {
        return None;
    };
    if !fields
        .iter()
        .map(|(k, _)| k)
        .eq(e.p.records.get(name)?.iter().map(|(k, _)| k))
    {
        return None;
    }
    let mut pending = vec![(&f.body, e.depth)];
    let mut nodes = 0;
    while let Some((node, depth)) = pending.pop() {
        if depth >= 28 || nodes >= 512 {
            return None;
        }
        nodes += 1;
        match node {
            Expr::Record(..) if std::ptr::eq(node, result) => {}
            Expr::Let(..)
            | Expr::Var(_)
            | Expr::Num(_)
            | Expr::Float(_)
            | Expr::Double(_)
            | Expr::Bool(_)
            | Expr::Unit
            | Expr::Neg(_)
            | Expr::Binary(..) => {}
            Expr::Call(n, _)
                if matches!(n.as_str(), "choose" | "quot_or" | "rem_or" | "sqrt")
                    || ink_core::word::primitive(n)
                    || ink_core::primitives::primitive(n) => {}
            _ => return None,
        }
        pending.extend(
            analysis::children(node)
                .into_iter()
                .map(|child| (child, depth + 1)),
        );
        if nodes + pending.len() > 512 {
            return None;
        }
    }
    if !e.outlines.reserve_argument(nodes) {
        return None;
    }
    helper_inline::argument(e, f, args)
}
