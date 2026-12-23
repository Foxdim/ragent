use super::registry::fn_schema;
use super::{Ctx, Kind, Tool};
use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub struct Mem;

const MAX_VALUE: usize = 500;

fn load(path: &PathBuf) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(path: &PathBuf, map: &BTreeMap<String, String>) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(map)?).context("notes.json yazılamadı")?;
    Ok(())
}

#[async_trait]
impl Tool for Mem {
    fn name(&self) -> &'static str {
        "mem"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "mem",
            "Kalıcı not: get|set|list",
            json!({
                "op": {"type": "string"},
                "key": {"type": "string"},
                "value": {"type": "string"}
            }),
            &["op"],
        )
    }

    fn kind(&self) -> Kind {
        // set -> Write (permissions::kind_of bunu argümana göre ele alır).
        Kind::Read
    }

    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String> {
        let op = args
            .get("op")
            .and_then(|v| v.as_str())
            .context("op gerekli")?;
        let path = crate::workspace::role_memory_path(&ctx.ragent_root, ctx.role, "PROJECT.md")?
            .with_file_name("notes.json");
        anyhow::ensure!(
            crate::permissions::path_allowed(&path, &ctx.ragent_root, false),
            "Geçersiz bellek yolu"
        );
        match op {
            "get" => {
                let key = args
                    .get("key")
                    .and_then(|v| v.as_str())
                    .context("key gerekli")?;
                let map = load(&path);
                match map.get(key) {
                    Some(v) => Ok(v.clone()),
                    None => Ok(format!("(yok: {key})")),
                }
            }
            "set" => {
                let key = args
                    .get("key")
                    .and_then(|v| v.as_str())
                    .context("key gerekli")?;
                let value = args
                    .get("value")
                    .and_then(|v| v.as_str())
                    .context("value gerekli")?;
                if value.len() > MAX_VALUE {
                    anyhow::bail!("err: değer {MAX_VALUE} karakteri aşmalı");
                }
                let mut map = load(&path);
                map.insert(key.to_string(), value.to_string());
                save(&path, &map)?;
                Ok("ok".into())
            }
            "list" => {
                let map = load(&path);
                if map.is_empty() {
                    return Ok("(boş)".into());
                }
                let lines: Vec<String> = map.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                Ok(lines.join("\n"))
            }
            _ => anyhow::bail!("err: bilinmeyen op: {op} (get|set|list)"),
        }
    }
}
