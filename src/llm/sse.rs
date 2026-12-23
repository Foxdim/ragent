/// Basit SSE olay ayristirici: "data: ..." payloads dondurur.
#[derive(Debug, Default)]
pub struct SseParser {
    line: Vec<u8>,
    event: String,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parca ekle; tamamlanan olaylarin `data:` payload'larini dondur.
    /// "[DONE]" aynen payload olarak doner.
    pub fn push(&mut self, chunk: impl AsRef<[u8]>) -> Vec<String> {
        let mut out = vec![];
        for &byte in chunk.as_ref() {
            if byte != b'\n' {
                self.line.push(byte);
                continue;
            }
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            if self.line.is_empty() {
                if let Some(data) = extract_data(&self.event) {
                    out.push(data);
                }
                self.event.clear();
            } else {
                self.event.push_str(&String::from_utf8_lossy(&self.line));
                self.event.push('\n');
                self.line.clear();
            }
        }
        out
    }
}

fn extract_data(event: &str) -> Option<String> {
    let mut data: Vec<&str> = vec![];
    for line in event.lines() {
        if line.starts_with(':') {
            continue; // yorum
        }
        if let Some(d) = line.strip_prefix("data:") {
            data.push(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    if data.is_empty() {
        None
    } else {
        Some(data.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_event() {
        let mut p = SseParser::new();
        let evs = p.push("data: {\"a\":1}\n\n");
        assert_eq!(evs, vec![r#"{"a":1}"#.to_string()]);
    }

    #[test]
    fn split_across_chunks() {
        let mut p = SseParser::new();
        assert!(p.push("data: {\"a\":").is_empty());
        let evs = p.push("1}\n\ndata: [DONE]\n\n");
        assert_eq!(evs, vec![r#"{"a":1}"#.to_string(), "[DONE]".to_string()]);
    }

    #[test]
    fn partial_tool_call_deltas() {
        // Parcalanmis tool_call delta olaylari: her biri tek olay olmali.
        let mut p = SseParser::new();
        let c1 = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"re"#;
        let c2 = r#"ad","arguments":"{\"pa"}}]}}]}"#;
        assert!(p.push(c1).is_empty());
        let evs = p.push(format!("{c2}\n\n"));
        assert_eq!(evs.len(), 1);
        let v: serde_json::Value = serde_json::from_str(&evs[0]).unwrap();
        let tc = &v["choices"][0]["delta"]["tool_calls"][0];
        assert_eq!(tc["id"], "call_1");
        assert_eq!(tc["function"]["name"], "read");
        assert_eq!(tc["function"]["arguments"], r#"{"pa"#);
    }

    #[test]
    fn unicode_and_crlf_split_at_every_byte() {
        let mut p = SseParser::new();
        let data: Vec<_> = "data: Türkçe\r\n\r\n"
            .bytes()
            .flat_map(|b| p.push([b]))
            .collect();
        assert_eq!(data, ["Türkçe"]);
    }

    #[test]
    fn multi_line_data() {
        let mut p = SseParser::new();
        let evs = p.push("data: part1\ndata: part2\n\n");
        assert_eq!(evs, vec!["part1\npart2".to_string()]);
    }

    #[test]
    fn comment_lines_ignored() {
        let mut p = SseParser::new();
        let evs = p.push(": ping\n\ndata: x\n\n");
        assert_eq!(evs, vec!["x".to_string()]);
    }
}
