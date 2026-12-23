use super::registry::fn_schema;
use super::{Ctx, Kind, Tool};
use anyhow::{Context, Result};
use async_trait::async_trait;
use ignore::WalkBuilder;
use serde_json::{json, Value};

pub struct Ls;

#[async_trait]
impl Tool for Ls {
    fn name(&self) -> &'static str {
        "ls"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "ls",
            "Dizin ağacı",
            json!({
                "path": {"type": "string"},
                "depth": {"type": "integer"}
            }),
            &["path"],
        )
    }

    fn kind(&self) -> Kind {
        Kind::Read
    }

    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String> {
        let path_str = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let depth = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
        let root = ctx.cwd.join(path_str);
        if !root.is_dir() {
            anyhow::bail!("err: dizin değil: {path_str}");
        }

        let mut entries: Vec<String> = vec![];
        let mut dir_counts: Vec<(String, u64)> = vec![];

        let walker = WalkBuilder::new(&root)
            .max_depth(Some(depth))
            .hidden(true)
            .git_ignore(true)
            .require_git(false)
            .build();

        for entry in walker {
            let entry = entry.context("yürütme hatası")?;
            if entry.depth() == 0 {
                continue;
            }
            let path = entry.path();
            let rel = path.strip_prefix(&ctx.cwd).unwrap_or(path);
            let rel = rel.display().to_string().replace('\\', "/");
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                // Buyuk klasorleri ozetlemek icin dogrudan cocuk say.
                let child_count = std::fs::read_dir(path)
                    .map(|rd| rd.count() as u64)
                    .unwrap_or(0);
                if child_count > 30 {
                    dir_counts.push((rel, child_count));
                    continue;
                }
                entries.push(format!("{rel}/"));
            } else {
                entries.push(rel);
            }
        }

        for (rel, count) in dir_counts {
            entries.push(format!("{rel}/ ({count} dosya)"));
        }

        entries.sort();
        const MAX_LINES: usize = 200;
        let truncated = entries.len() > MAX_LINES;
        let shown: Vec<String> = entries.into_iter().take(MAX_LINES).collect();
        let mut out = shown.join("\n");
        if truncated {
            out.push_str("\n[devam: ...]");
        }
        if out.is_empty() {
            out = "(boş)".into();
        }
        Ok(out)
    }
}
