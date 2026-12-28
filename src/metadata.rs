//! Source spelling for already constructed JSON descriptors. This has no
//! influence on which descriptors, implementations or codecs are emitted.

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
            return;
        }
        // The input is compact serde_json output, so it has no unescaped CR,
        // LF or control characters. Use single quotes to avoid expanding each
        // field name. Quoting must preserve JSON escapes as data, including
        // backslashes before a quote. Use no template interpolation or eval.
        out.push_str("JSON.parse('");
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
        out.push_str("')");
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
}
