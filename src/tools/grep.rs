use super::registry::fn_schema;
use super::{Ctx, Kind, Tool};
use anyhow::{Context, Result};
use async_trait::async_trait;
use ignore::WalkBuilder;
use regex::Regex;
use serde_json::{json, Value};

pub struct Grep;

#[async_trait]
impl Tool for Grep {
    fn name(&self) -> &'static str {
        "grep"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "grep",
            "Regex ara (gitignore uyumlu)",
            json!({
                "pattern": {"type": "string"},
                "path": {"type": "string"},
                "glob": {"type": "string"}
            }),
            &["pattern"],
        )
    }

    fn kind(&self) -> Kind {
        Kind::Read
    }

    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String> {
        let pattern = args
            .get("pattern")
            .and_then(|v| v.as_str())
            .context("pattern gerekli")?;
        let path_str = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let glob = args.get("glob").and_then(|v| v.as_str());

        let re = Regex::new(pattern).context("geçersiz regex")?;
        let root = ctx.resolve(path_str);
        if !root.exists() {
            anyhow::bail!("err: yol yok: {path_str}");
        }

        // glob filtresi (gitignore sentaksi tek deseni olarak).
        let gi = if let Some(g) = glob {
            let mut builder = ignore::gitignore::GitignoreBuilder::new(&ctx.cwd);
            builder.add_line(None, g)?;
            Some(builder.build()?)
        } else {
            None
        };

        const MAX_MATCHES: usize = 50;
        const MAX_LINE: usize = 200;

        let mut shown: Vec<String> = vec![];
        let mut total = 0usize;

        let walker = WalkBuilder::new(&root)
            .hidden(true)
            .git_ignore(true)
            .require_git(false)
            .max_filesize(Some(4 * 1024 * 1024))
            .build();

        for entry in walker {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            let path = entry.path();
            if !path.strip_prefix(&ctx.cwd).is_ok_and(|p| {
                crate::permissions::safe_relative(&p.to_string_lossy().replace('\\', "/"))
            }) {
                continue;
            }
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            if let Some(gi) = &gi {
                let rel = path.strip_prefix(&ctx.cwd).unwrap_or(path);
                if !gi.matched(rel, false).is_ignore() {
                    continue;
                }
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                continue; // binary/utf8 olmayan atla
            };
            let rel = path
                .strip_prefix(&ctx.cwd)
                .unwrap_or(path)
                .display()
                .to_string()
                .replace('\\', "/");
            for (i, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    total += 1;
                    if shown.len() < MAX_MATCHES {
                        let mut l = line.to_string();
                        if l.len() > MAX_LINE {
                            l = l.chars().take(MAX_LINE).collect();
                        }
                        shown.push(format!("{rel}:{}:{l}", i + 1));
                    }
                }
            }
        }

        let mut out = shown.join("\n");
        if total > MAX_MATCHES {
            out.push_str(&format!(
                "\n[devam: +{} eşleşme, glob/path daralt]",
                total - MAX_MATCHES
            ));
        }
        if out.is_empty() {
            out = "(eşleşme yok)".into();
        }
        Ok(out)
    }
}
