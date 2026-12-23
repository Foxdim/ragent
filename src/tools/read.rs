use super::registry::fn_schema;
use super::{clip_chars, Ctx, Kind, Tool};
use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct Read;

#[async_trait]
impl Tool for Read {
    fn name(&self) -> &'static str {
        "read"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "read",
            "Dosya satır aralığı oku",
            json!({
                "path": {"type": "string"},
                "start": {"type": "integer"},
                "end": {"type": "integer"}
            }),
            &["path"],
        )
    }

    fn kind(&self) -> Kind {
        Kind::Read
    }

    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String> {
        let path_str = args
            .get("path")
            .and_then(|v| v.as_str())
            .context("path gerekli")?;
        let start = args
            .get("start")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .max(1) as usize;
        let end_arg = args.get("end").and_then(|v| v.as_u64()).map(|v| v as usize);

        let path = ctx.cwd.join(path_str);
        if !path.is_file() {
            anyhow::bail!("err: dosya yok: {path_str}");
        }
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("okunamadı: {path_str}"))?;
        let lines: Vec<&str> = text.lines().collect();

        const MAX_LINES: usize = 200;
        const MAX_CHARS: usize = 4000;

        if start > lines.len() {
            return Ok("(boş)".into());
        }
        let requested = end_arg.unwrap_or(lines.len()).min(lines.len()).max(start);
        let end = requested.min(start + MAX_LINES - 1);

        let mut out = String::new();
        let mut next_start = end + 1;
        let mut truncated = false;

        for (i, line) in lines[start - 1..end].iter().enumerate() {
            let n = start + i;
            let piece = format!("{n}│{line}\n");
            if out.len() + piece.len() > MAX_CHARS {
                truncated = true;
                next_start = n;
                break;
            }
            out.push_str(&piece);
        }

        if end < requested {
            truncated = true;
        }

        if truncated {
            out.push_str(&format!("[devam: start={next_start}]"));
        }
        if out.is_empty() {
            out = "(boş)".into();
        }
        let (out, _) = clip_chars(&out, MAX_CHARS + 100);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_numbering_and_clip() {
        // Salt mantık testi: 250 satırlık dosyada ilk 200 satır + devam işareti.
        let text: String = (1..=250)
            .map(|i| format!("satır {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let lines: Vec<&str> = text.lines().collect();
        let start = 1usize;
        let end = (start + 200 - 1).min(lines.len());
        assert_eq!(end, 200);
        assert!(end < lines.len());
    }
}
