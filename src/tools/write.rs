use super::registry::fn_schema;
use super::{Ctx, Kind, Tool};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct Write;

#[async_trait]
impl Tool for Write {
    fn name(&self) -> &'static str {
        "write"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "write",
            "Yeni dosya yaz",
            json!({
                "path": {"type": "string"},
                "content": {"type": "string"}
            }),
            &["path", "content"],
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
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .context("content gerekli")?;

        let path = ctx.cwd.join(path_str);
        if path.exists() {
            bail!("err: dosya var: {path_str}; değiştirmek için edit kullan");
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("dizin oluşturulamadı: {}", parent.display()))?;
        }
        use std::io::Write as _;
        std::fs::File::create_new(&path)?
            .write_all(content.as_bytes())
            .with_context(|| format!("yazılamadı: {path_str}"))?;
        let lines = content.lines().count();
        Ok(format!("ok {lines} satır"))
    }
}
