//! A NaN has no payload or sign on this target: every NaN reads back as the
//! canonical one. The reference evaluator carries payloads through copies and
//! negation, so its expected values are compared after the same collapse.
use serde_json::{json, Value};
#[allow(dead_code)]
pub fn bits32(b: u32) -> u32 {
    if f32::from_bits(b).is_nan() { 0x7fc00000 } else { b }
}
#[allow(dead_code)]
pub fn bits64(b: u64) -> u64 {
    if f64::from_bits(b).is_nan() { 0x7ff8000000000000 } else { b }
}
#[allow(dead_code)]
pub fn canonical(value: Value) -> Value {
    match value {
        Value::Array(xs) => xs.into_iter().map(canonical).collect(),
        Value::Object(fields) => fields.into_iter().map(|(name, v)| {
            let v = match name.as_str() {
                "F32Bits" => v.as_u64().map_or(v, |b| json!(bits32(b as u32))),
                "F64Bits" => v.as_str().and_then(|b| b.parse().ok()).map_or(v, |b: u64| json!(bits64(b).to_string())),
                _ => canonical(v),
            };
            (name, v)
        }).collect(),
        other => other,
    }
}
