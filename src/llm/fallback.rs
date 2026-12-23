use serde_json::Value;

/// Yanit metnindeki ilk dengeli `{...}` blogunu bul ve coz.
/// String icindeki suslu parantezler ve escape'ler dikkate alinir.
pub fn extract_json(text: &str) -> Option<Value> {
    let bytes = text.as_bytes();
    let start = bytes.iter().position(|b| *b == b'{')?;
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    for (i, b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            if escaped {
                escaped = false;
            } else if *b == b'\\' {
                escaped = true;
            } else if *b == b'"' {
                in_str = false;
            }
            continue;
        }
        match *b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&text[start..=i]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

/// JSON fallback modunda araci coz: {"t":"name","a":{...}}
#[derive(Debug, Clone, PartialEq)]
pub struct JsonToolCall {
    pub name: String,
    pub args: Value,
}

pub fn parse_tool_call(text: &str) -> Option<JsonToolCall> {
    let v = extract_json(text)?;
    let name = v.get("t").and_then(|t| t.as_str())?.to_string();
    let args = v
        .get("a")
        .cloned()
        .unwrap_or_else(|| Value::Object(Default::default()));
    Some(JsonToolCall { name, args })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn simple_object() {
        let v = extract_json(r#"blabla {"a": 1} blabla"#).unwrap();
        assert_eq!(v, json!({"a": 1}));
    }

    #[test]
    fn nested_and_strings() {
        let v = extract_json(r#"x {"a": {"b": "c}d"}, "e": 2} y"#).unwrap();
        assert_eq!(v, json!({"a": {"b": "c}d"}, "e": 2}));
    }

    #[test]
    fn escaped_quotes() {
        let v = extract_json(r#"{"s": "he said \"hi\""}"#).unwrap();
        assert_eq!(v, json!({"s": "he said \"hi\""}));
    }

    #[test]
    fn unbalanced_is_none() {
        assert!(extract_json(r#"{"a": 1"#).is_none());
        assert!(extract_json("no braces").is_none());
    }

    #[test]
    fn tool_call_parse() {
        let tc = parse_tool_call(r#"{"t":"read","a":{"path":"x.rs","start":1,"end":50}}"#).unwrap();
        assert_eq!(tc.name, "read");
        assert_eq!(tc.args["path"], "x.rs");
    }

    #[test]
    fn tool_call_missing_t() {
        assert!(parse_tool_call(r#"{"a":1}"#).is_none());
    }

    #[test]
    fn fenced_json() {
        let text = "```json\n{\"t\":\"ls\",\"a\":{\"path\":\".\"}}\n```";
        let tc = parse_tool_call(text).unwrap();
        assert_eq!(tc.name, "ls");
    }
}
