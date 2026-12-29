//! Source spelling for already constructed JSON descriptors. This has no
//! influence on which descriptors, implementations or codecs are emitted.

use std::collections::{hash_map::Entry, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataEncoding {
    /// Preserve the directly readable JSON literal in a standalone module.
    Literal,
    /// Let the engine parse data instead of compiling a large object literal.
    Parsed,
}

impl MetadataEncoding {
    pub(super) fn push(self, out: &mut String, json: &str) {
        if self == Self::Literal {
            out.push_str(json);
        } else if !push_shared_text(out, json) {
            out.push_str("JSON.parse('");
            quoted_contents(out, json);
            out.push_str("')");
        }
    }
}

// Large interfaces repeat the same type descriptions in signatures and wire
// schemas. Share only the source text. Reassemble the exact original string
// before JSON.parse, so even equal objects retain distinct identities.
fn push_shared_text(out: &mut String, json: &str) -> bool {
    const SPLIT: &str = r#"{"kind":"#;
    // Compact JSON cannot contain a raw control character. Quoted "\u0001"
    // inside a name survives both decoding steps without becoming a separator.
    // Below one MiB the extra startup work can outweigh the smaller file.
    if json.len() < 1024 * 1024 || json.contains('\x01') {
        return false;
    }
    let mut positions = HashMap::new();
    let mut dictionary = Vec::new();
    let mut indices = Vec::new();
    for fragment in json.split(SPLIT) {
        let id = match positions.entry(fragment) {
            Entry::Occupied(previous) => *previous.get(),
            Entry::Vacant(next) => {
                // Limit scratch space relative to input. Diverse descriptors
                // keep the ordinary spelling with no extra module restriction.
                if dictionary.len() >= json.len() / 128 {
                    return false;
                }
                let Ok(index) = u32::try_from(dictionary.len()) else {
                    return false;
                };
                next.insert(index);
                dictionary.push(fragment);
                index
            }
        };
        indices.push(id);
    }
    if indices.len() == dictionary.len() {
        return false;
    }
    drop(positions);
    let Ok(order) = serde_json::to_string(&indices) else {
        return false;
    };
    // Only integer references enter the order. The dictionary uses the same
    // quoting as a standalone JSON string, with no interpolation or eval.
    let start = out.len();
    out.push_str("JSON.parse((()=>{const t='");
    for (i, fragment) in dictionary.into_iter().enumerate() {
        if i != 0 {
            out.push_str("\\x01");
        }
        quoted_contents(out, fragment);
    }
    out.push_str("'.split('\\x01'),ix=JSON.parse('");
    out.push_str(&order);
    out.push_str(
        "'),s=new Array(ix.length);for(let i=0;i<ix.length;++i)s[i]=t[ix[i]];return s.join('",
    );
    out.push_str(SPLIT);
    out.push_str("');})())");
    // Pay for reconstruction only when the byte saving is substantial.
    if out.len() - start > json.len() - json.len() / 8 {
        out.truncate(start);
        return false;
    }
    true
}

// The input is compact serde_json output, so it has no unescaped CR, LF or
// control characters. Use single quotes to avoid expanding each field name.
fn quoted_contents(out: &mut String, json: &str) {
    if json.is_ascii() && !json.contains(['\\', '\'']) {
        out.push_str(json);
    } else {
        let mut from = 0;
        for (at, part) in json.match_indices(['\\', '\'', '\u{2028}', '\u{2029}']) {
            out.push_str(&json[from..at]);
            out.push_str(match part {
                "\\" => "\\\\",
                "'" => "\\'",
                "\u{2028}" => "\\u2028",
                "\u{2029}" => "\\u2029",
                _ => unreachable!(),
            });
            from = at + part.len();
        }
        out.push_str(&json[from..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::process::Command;

    #[test]
    fn descriptor_text_is_data_in_both_spellings() {
        let value = json!({
            "tricky": ["\\'", "' ); throw Error(); //", "${oops}", "`", "\n\t\r", "\u{2028}\u{2029}", "🍁", "\\u2603"],
            "quote": {"\\": ["a\"b", 3], "O'Brien": "test"}
        });
        let raw = value.to_string();
        let mut lit = String::new();
        MetadataEncoding::Literal.push(&mut lit, &raw);
        assert_eq!(lit, raw);
        let mut parsed = String::new();
        MetadataEncoding::Parsed.push(&mut parsed, &raw);
        assert!(!parsed.contains(['\n', '\r', '\u{2028}', '\u{2029}']));
        let output = Command::new("node")
            .arg("-e")
            .arg(format!("process.stdout.write(JSON.stringify({parsed}));"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, raw.as_bytes());
    }

    #[test]
    fn large_parsed_descriptors_round_trip_independent_objects_and_escaped_names() {
        use std::io::Write;
        use std::process::Stdio;

        let item = json!({
            "kind":"record",
            "names":["a'b", "\\x01", "\u{1}", "\u{2028}", "\u{2029}", "🌕", "\\' );throw Error(); //"],
            "type":{"kind":"list","element":{"kind":"f64"}},
        });
        let raw = serde_json::to_string(&vec![&item; 16_384]).unwrap();
        let mut parsed = String::new();
        MetadataEncoding::Parsed.push(&mut parsed, &raw);
        assert!(parsed.len() < raw.len() / 2);
        assert!(!parsed.contains(['\x01', '\n', '\r', '\u{2028}', '\u{2029}']));
        let mut repeated = String::new();
        MetadataEncoding::Parsed.push(&mut repeated, &raw);
        assert_eq!(parsed, repeated);
        let mut literal = String::new();
        MetadataEncoding::Literal.push(&mut literal, &raw);
        assert_eq!(literal, raw);

        let mut child = Command::new("node")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        write!(
            child.stdin.take().unwrap(),
            "const t={parsed};if(t[0]===t[1]||t[0].type===t[1].type)throw Error();process.stdout.write(JSON.stringify(t));"
        ).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, raw.as_bytes());
    }

    #[test]
    fn varied_or_unprofitable_text_keeps_the_original_spelling() {
        for raw in [
            serde_json::to_string(&vec![json!({"kind":"f64"}); 24_000]).unwrap(),
            serde_json::to_string(&"a".repeat(1_100_000)).unwrap(),
            format!(
                "[{}]",
                (0..80_000)
                    .map(|i| format!(r#"{{"kind":"x{i}"}}"#))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            format!(
                r#"[{{"kind":"a"}},{{"kind":"a"}},{{"kind":"{}"}}]"#,
                "z".repeat(1_100_000)
            ),
        ] {
            let mut script = String::from("const d = ");
            MetadataEncoding::Parsed.push(&mut script, &raw);
            assert_eq!(script, format!("const d = JSON.parse('{raw}')"));
        }
    }
}
