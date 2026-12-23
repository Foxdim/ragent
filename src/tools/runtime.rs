use super::{registry::fn_schema, Ctx, Kind, Tool};
use anyhow::{ensure, Context, Result};
use async_trait::async_trait;
use ignore::WalkBuilder;
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

pub enum Runtime {
    Search,
    SearchCode,
    Browser,
}

#[async_trait]
impl Tool for Runtime {
    fn name(&self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::SearchCode => "search_code",
            Self::Browser => "browser",
        }
    }
    fn schema(&self) -> Value {
        match self {
            Self::Search | Self::SearchCode => fn_schema(
                self.name(),
                if matches!(self, Self::SearchCode) {
                    "Bekko ve FTS5 ile hibrit kod araması"
                } else {
                    "Bekko ile anlamsal arama"
                },
                json!({"query":{"type":"string"}}),
                &["query"],
            ),
            Self::Browser => fn_schema(
                self.name(),
                "Playwright ile HTTP(S) sayfa metnini oku",
                json!({"url":{"type":"string"}}),
                &["url"],
            ),
        }
    }
    fn kind(&self) -> Kind {
        match self {
            Self::Search | Self::SearchCode => Kind::Read,
            Self::Browser => Kind::Exec,
        }
    }
    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String> {
        match self {
            Self::Search | Self::SearchCode => {
                let query = args["query"].as_str().unwrap_or_default().trim();
                ensure!(!query.is_empty(), "Kullanım: /search <sorgu>");
                index(ctx, Some((self.name(), query))).await
            }
            Self::Browser => {
                let url = args["url"].as_str().context("URL gerekli")?;
                run(ctx, "browser", json!({"url":url})).await
            }
        }
    }
}

fn source_files(root: &Path) -> Result<Vec<String>> {
    let walker = WalkBuilder::new(root)
        .require_git(false)
        .max_filesize(Some(512 * 1024))
        .filter_entry(|entry| {
            entry.depth() == 0
                || !matches!(
                    entry.file_name().to_str(),
                    Some(
                        "node_modules"
                            | "target"
                            | "dist"
                            | "build"
                            | "vendor"
                            | "coverage"
                            | "__pycache__"
                            | "venv"
                            | ".ragent"
                    )
                )
        })
        .build();
    let mut files = Vec::new();
    for entry in walker {
        let entry = entry?;
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.contains("secret")
            || name.contains("credential")
            || name.contains("password")
            || name.ends_with(".min.js")
        {
            continue;
        }
        const SOURCE_TYPES: &[&str] = &[
            "rs", "py", "go", "js", "ts", "tsx", "jsx", "mjs", "cjs", "java", "cs", "rb", "php",
            "html", "vue", "svelte", "css", "scss", "swift", "kt", "c", "cpp", "h", "hpp", "sql",
            "md", "sh", "ps1", "dart", "lua", "ex", "scala",
        ];
        if name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| SOURCE_TYPES.contains(&ext))
        {
            files.push(
                entry
                    .path()
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .into_owned(),
            );
            ensure!(
                files.len() <= 20000,
                "20.000 dosya sınırı aşıldı. Daha küçük bir proje dizini seçin."
            );
        }
    }
    files.sort();
    Ok(files)
}

pub async fn index(ctx: &Ctx, query: Option<(&str, &str)>) -> Result<String> {
    let root = ctx.cwd.clone();
    let mut files = tokio::task::spawn_blocking(move || source_files(&root)).await??;
    let settings = &ctx.indexing;
    files.retain(|file| {
        let path = Path::new(file);
        settings
            .paths
            .iter()
            .any(|dir| dir == "." || path.starts_with(dir))
            && !settings.exclude.iter().any(|dir| path.starts_with(dir))
    });
    let (action, query) = query.unwrap_or(("index", ""));
    run(
        ctx,
        action,
        json!({"files":files,"query":query,"root":ctx.ragent_root,"batch":settings.batch_size.clamp(1,32),"topK":settings.top_k.clamp(1,50)}),
    )
    .await
}

async fn run(ctx: &Ctx, action: &str, payload: Value) -> Result<String> {
    let script = if action == "browser" {
        "browser.mjs"
    } else {
        "index.mjs"
    };
    // Resolve helpers from the installation, never from the target workspace.
    let mut root = crate::config::runtime_root()?;
    if !root.join("node_modules").is_dir() {
        if let Some(home) = std::env::home_dir() {
            root = home.join(".ragent");
        }
    }
    let node = std::fs::read_to_string(root.join("node-path")).unwrap_or_else(|_| "node".into());
    let path = root.join("runtime").join(script);
    ensure!(
        path.is_file() && root.join("node_modules").is_dir(),
        "Önce install.sh veya install.ps1 çalıştırın"
    );
    let mut child = Command::new(node.trim())
        .arg(path)
        .arg(action)
        .current_dir(&ctx.cwd)
        .env_remove("FOX_API_KEY")
        .env_remove("FOX_GUI_PASSWORD")
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("NODE_OPTIONS")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Node.js başlatılamadı; kurulumu denetleyin")?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&payload)?)
        .await?;
    let timeout = if action == "browser" { 50 } else { 900 };
    let output = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(timeout),child.wait_with_output()) => result.context("Araç zaman aşımına uğradı")??,
        _ = ctx.cancel.cancelled() => anyhow::bail!("İptal edildi"),
    };
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(500)
            .collect::<String>()
    );
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .chars()
        .take(6000)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn indexing_excludes_ignored_and_sensitive_files() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("ragent-sources-{}", std::process::id()));
        fs::create_dir(&dir)?;
        fs::create_dir(dir.join("node_modules"))?;
        fs::write(dir.join(".gitignore"), "ignored.rs\n")?;
        let files = [
            ".env",
            "valid.rs",
            "ignored.rs",
            "secrets.py",
            "node_modules/test.js",
            "file.pem",
            ".hidden.py",
        ];
        for file in files {
            fs::write(dir.join(file), "test")?;
        }
        assert_eq!(source_files(&dir)?, ["valid.rs"]);
        for file in files {
            fs::remove_file(dir.join(file))?;
        }
        fs::remove_file(dir.join(".gitignore"))?;
        fs::remove_dir(dir.join("node_modules"))?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
