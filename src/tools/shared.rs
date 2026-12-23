use super::registry::fn_schema;
use super::{Ctx, Kind, Tool};
use crate::workspace;
use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

pub struct Shared;

#[async_trait]
impl Tool for Shared {
    fn name(&self) -> &'static str {
        "write_shared"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "write_shared",
            "Manager ortak .ragent dosyasını günceller",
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
        let path = args["path"].as_str().context("path gerekli")?;
        let content = args["content"].as_str().context("content gerekli")?;
        let resolved = if workspace::is_ragent_relative(path) {
            ctx.resolve(path)
        } else {
            ctx.ragent_root.join(".ragent").join(path)
        };
        let relative = resolved
            .strip_prefix(ctx.ragent_root.join(".ragent"))
            .map_err(|_| anyhow::anyhow!("Ortak dosya .ragent dışında"))?;
        anyhow::ensure!(
            ctx.role.is_manager()
                && matches!(
                    relative.to_str(),
                    Some("PROJECT.md" | "CHANGE.md" | "contracts.md" | "DECISIONS.md")
                ),
            "Manager yalnızca ortak dosyaları yazabilir"
        );
        std::fs::write(&resolved, content)
            .with_context(|| format!("ortak dosya yazılamadı: {}", resolved.display()))?;
        Ok("ok ortak dosya".to_string())
    }
}
