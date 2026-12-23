use super::registry::fn_schema;
use super::{Ctx, Kind, Tool};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct Edit;

#[async_trait]
impl Tool for Edit {
    fn name(&self) -> &'static str {
        "edit"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "edit",
            "old→new tam eşleşme yaması",
            json!({
                "path": {"type": "string"},
                "old": {"type": "string"},
                "new": {"type": "string"}
            }),
            &["path", "old", "new"],
        )
    }

    fn kind(&self) -> Kind {
        Kind::Write
    }

    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String> {
        let path_str = args
            .get("path")
            .and_then(|v| v.as_str())
            .context("path gerekli")?;
        let old = args
            .get("old")
            .and_then(|v| v.as_str())
            .context("old gerekli")?;
        let new = args
            .get("new")
            .and_then(|v| v.as_str())
            .context("new gerekli")?;

        let path = ctx.cwd.join(path_str);
        if !path.is_file() {
            bail!("err: dosya yok: {path_str}");
        }
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("okunamadı: {path_str}"))?;

        let (new_text, start_line, end_line) = apply_edit(&text, old, new)?;
        std::fs::write(&path, &new_text).with_context(|| format!("yazılamadı: {path_str}"))?;
        Ok(format!("ok {start_line}-{end_line}"))
    }
}

/// Tam olarak bir kez eşleşmeli. Başarıda (yeni_metin, bas_satır, son_satır).
pub fn apply_edit(text: &str, old: &str, new: &str) -> Result<(String, usize, usize)> {
    if old.is_empty() {
        bail!("err: old boş");
    }
    let count = text.matches(old).count();
    if count == 0 {
        // Yakın satır ipucu: old'un ilk satırıyla en çok örtüşen satır.
        let first = old.lines().next().unwrap_or("");
        let mut best: Option<(usize, usize)> = None; // (ortak prefix, satır no)
        for (i, line) in text.lines().enumerate() {
            let common = first
                .chars()
                .zip(line.chars())
                .take_while(|(a, b)| a == b)
                .count();
            if common >= 4 && best.map(|(b, _)| common > b).unwrap_or(true) {
                best = Some((common, i + 1));
            }
        }
        match best {
            Some((_, line)) => {
                bail!("err: old bulunamadı; en yakın satır {line}. `read` ile aralığı doğrula.")
            }
            None => bail!("err: old bulunamadı; `read` ile aralığı doğrula."),
        }
    }
    if count > 1 {
        bail!("err: old {count} kez geçiyor; daha özgün bir blok ver");
    }
    let idx = text.find(old).unwrap();
    let before = &text[..idx];
    let start_line = before.lines().count() + 1;
    let end_line = start_line + new.lines().count() - 1;
    let new_text = format!("{}{}{}", before, new, &text[idx + old.len()..]);
    Ok((new_text, start_line, end_line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_match_replaced() {
        let (out, s, e) = apply_edit("a\nb\nc\n", "b", "B").unwrap();
        assert_eq!(out, "a\nB\nc\n");
        assert_eq!(s, 2);
        assert_eq!(e, 2);
    }

    #[test]
    fn multi_line_block() {
        let (out, s, e) = apply_edit("one\ntwo\nthree", "two\nthree", "2\n3").unwrap();
        assert_eq!(out, "one\n2\n3");
        assert_eq!(s, 2);
        assert_eq!(e, 3);
    }

    #[test]
    fn zero_match_errors() {
        let err = apply_edit("aaa", "bbb", "x").unwrap_err();
        assert!(err.to_string().contains("bulunamadı"));
    }

    #[test]
    fn multi_match_errors() {
        let err = apply_edit("x\nx\nx", "x", "y").unwrap_err();
        assert!(err.to_string().contains("3 kez"));
    }

    #[test]
    fn empty_old_errors() {
        assert!(apply_edit("a", "", "b").is_err());
    }
}
