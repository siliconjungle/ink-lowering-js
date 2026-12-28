use ink_core::{core::Type, LangResult};
pub fn expression(n: &str, a: &[String], first: Option<&Type>, native: bool) -> LangResult<String> {
    expression_with_carrier(n, a, first, native, false)
}

pub(super) fn checked_integer(n: &str) -> bool {
    matches!(n, "u32_from_f64" | "u64_from_f64" | "i32_from_f64"
        | "u32_from_f32" | "u64_from_f32" | "i32_from_f32")
}
pub fn expression_with_carrier(
    n: &str,
    a: &[String],
    first: Option<&Type>,
    native: bool,
    folded_integer: bool,
) -> LangResult<String> {
    let x = &a[0];
    if first==Some(&Type::F64)&&ink_core::primitives::floating_operation(n){
        return Ok(match n{
            "is_nan"=>format!("Number.isNaN({x})"),
            "is_finite"=>format!("Number.isFinite({x})"),
            "round_ties_even"=>format!("__ink_round_even_f64({x})"),
            _=>format!("Math.{n}({x})"),
        });
    }
    // Binary64 and native binary32 operands are Numbers already.
    let number = |x: &str| if native { x.to_owned() } else { format!("__float({x})") };
    let float = |x: String| format!("{}({x})", if native { "Math.fround" } else { "__bits" });
    if checked_integer(n) {
        let value = if n.ends_with("_f64") { x.clone() } else { number(x) };
        let helper = if folded_integer { "__ink_checked_integer" } else { "__ink_from_float" };
        return Ok(format!("{helper}({value},{:?})", &n[..3]));
    }
    Ok(match n {
        "f64_div"=>format!("(({x})/({}))",a[1]),
        "f64_bits"=>format!("__dfBits({x})"),
        "f64_from_bits"=>format!("__dfFromBits({x})"),
        "f64_from_f32"=>number(x),
        "f32_from_f64"=>float(x.clone()),
        "f64_from_u32"|"f64_from_i32"=>x.clone(),
        "f64_from_u64"|"f64_from_int"=>format!("Number({x})"),
        "f64_from_decimal"=>format!("__ink_f64_from_decimal({x})"),
        "int_from_f64"=>format!("__ink_int_from_float({x})"),
        "sqrt" | "floor" | "ceil" | "trunc" => float(format!("Math.{n}({})", number(x))),
        "round_ties_even" => float(format!("__ink_round_even({})", number(x))),
        "f32_div" => float(format!("({})/({})", number(x), number(&a[1]))),
        "is_nan" => format!("Number.isNaN({})", number(x)),
        "is_finite" => format!("Number.isFinite({})", number(x)),
        "f32_bits" => {
            if native {
                format!("__nfBits({x})")
            } else {
                x.clone()
            }
        }
        "f32_from_bits" => {
            if native {
                format!("__nfFromBits({x})")
            } else {
                x.clone()
            }
        }
        "f32_from_u32" | "f32_from_i32" => float(x.clone()),
        "f32_from_u64" | "f32_from_int" => float(format!("__ink_big_float({x})")),
        "int_from_f32" => format!("__ink_int_from_float({})", number(x)),
        "popcount" | "leading_zeros" | "trailing_zeros" => format!(
            "__ink_count({x},{:?},{})",
            n,
            if first == Some(&Type::U64) { 64 } else { 32 }
        ),
        "string_byte_len" => format!("__ink_byte_len({x})"),
        "string_byte_at" if folded_integer => format!("__ink_byte_value({x},{})", a[1]),
        "string_byte_at" => format!("__ink_byte_at({x},{})", a[1]),
        "string_slice" => format!("__ink_slice({x},{},{})", a[1], a[2]),
        "string_concat" => format!("__ink_concat({x},{})", a[1]),
        "string_find" => format!("__ink_find({x},{},{})", a[1], a[2]),
        _ => return Err("unsupported primitive in JavaScript lowering".into()),
    })
}
