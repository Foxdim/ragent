use super::registry::fn_schema;
use super::{Ctx, Kind, Tool};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::process::Stdio;

pub struct Info;

const TOPICS: &str = "env | git | project | tools | rules";

#[async_trait]
impl Tool for Info {
    fn name(&self) -> &'static str {
        "info"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "info",
            "Bilgi çek: env|git|project|tools|rules",
            json!({
                "topic": {"type": "string"}
            }),
            &["topic"],
        )
    }

    fn kind(&self) -> Kind {
        Kind::Read
    }

    async fn call(&self, args: Value, ctx: &Ctx) -> anyhow::Result<String> {
        let topic = args.get("topic").and_then(|v| v.as_str()).unwrap_or("");
        const MAX: usize = 2000;
        let out = match topic {
            "env" => env_topic(ctx),
            "git" => git_topic(ctx).await,
            "project" => project_topic(ctx),
            "tools" => tools_topic(),
            "rules" => rules_topic(ctx),
            _ => format!("bilinmeyen konu: {topic}. Mevcut konular: {TOPICS}"),
        };
        if out.chars().count() > MAX {
            let mut s: String = out.chars().take(MAX).collect();
            s.push_str("\n[devam: ...]");
            Ok(s)
        } else {
            Ok(out)
        }
    }
}

fn env_topic(ctx: &Ctx) -> String {
    let mut s = format!(
        "OS: {}\nshell: {}\ncwd: {}\n",
        std::env::consts::OS,
        ctx.shell,
        ctx.cwd.display()
    );
    for tool in ["cargo", "rustc", "git", "node", "python"] {
        let found = which(tool).is_some();
        s.push_str(&format!("{tool}: {}\n", if found { "var" } else { "yok" }));
    }
    s
}

fn which(cmd: &str) -> Option<std::path::PathBuf> {
    let prog = if cfg!(windows) { "where" } else { "which" };
    let out = std::process::Command::new(prog)
        .arg(cmd)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .next()
        .map(|l| std::path::PathBuf::from(l.trim()))
}

async fn git_topic(ctx: &Ctx) -> String {
    async fn git(ctx: &Ctx, args: &[&str]) -> Option<String> {
        let out = tokio::process::Command::new("git")
            .args(args)
            .current_dir(&ctx.cwd)
            .stderr(Stdio::null())
            .output()
            .await
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    }

    let mut s = String::new();
    match git(ctx, &["rev-parse", "--abbrev-ref", "HEAD"]).await {
        Some(b) => s.push_str(&format!("branch: {}\n", b.trim())),
        None => s.push_str("git deposu değil\n"),
    }
    if let Some(st) = git(ctx, &["status", "--short"]).await {
        let lines: Vec<&str> = st.lines().take(20).collect();
        if lines.is_empty() {
            s.push_str("status: temiz\n");
        } else {
            s.push_str(&format!("status:\n{}\n", lines.join("\n")));
        }
    }
    if let Some(log) = git(ctx, &["log", "--oneline", "-5"]).await {
        s.push_str(&format!("son commitler:\n{}", log.trim_end()));
    }
    s
}

fn project_topic(ctx: &Ctx) -> String {
    let mut s = String::new();
    let mut exts: std::collections::BTreeMap<String, u32> = Default::default();
    let mut root_files: Vec<String> = vec![];

    if let Ok(rd) = std::fs::read_dir(&ctx.cwd) {
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            if path.is_file() {
                root_files.push(name.clone());
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    *exts.entry(ext.to_lowercase()).or_default() += 1;
                }
            }
        }
    }
    root_files.sort();
    s.push_str(&format!("kök dosyalar: {}\n", root_files.join(", ")));
    if !exts.is_empty() {
        let mut top: Vec<_> = exts.into_iter().collect();
        top.sort_by_key(|a| std::cmp::Reverse(a.1));
        let langs: Vec<String> = top
            .iter()
            .take(5)
            .map(|(e, c)| format!("{e}({c})"))
            .collect();
        s.push_str(&format!("diller: {}\n", langs.join(", ")));
    }
    for readme in ["README.md", "readme.md", "README"] {
        let p = ctx.cwd.join(readme);
        if p.is_file() && crate::permissions::path_allowed(readme, &ctx.cwd, false) {
            if let Ok(text) = std::fs::read_to_string(&p) {
                let head: String = text.lines().take(30).collect::<Vec<_>>().join("\n");
                s.push_str(&format!("\n{readme} (ilk 30 satır):\n{head}"));
            }
            break;
        }
    }
    s
}

fn tools_topic() -> String {
    r#"ls(path,depth) — dizin ağacı
read(path,start,end) — satır aralığı oku
grep(pattern,path,glob) — regex ara
edit(path,old,new) — tam eşleşme yaması
write(path,content) — yeni dosya yaz
run(cmd,timeout) — shell komutu
info(topic) — env|git|project|tools|rules
mem(op,key,value) — kalıcı not (get/set/list)
search(query) — Bekko ile anlamsal kod araması
browser(url) — Playwright ile sayfa metni"#
        .to_string()
}

fn rules_topic(ctx: &Ctx) -> String {
    let mut s = String::new();
    for rel in [".agent/rules.md", "AGENTS.md"] {
        let p = ctx.cwd.join(rel);
        if p.is_file() && crate::permissions::path_allowed(rel, &ctx.cwd, false) {
            if let Ok(text) = std::fs::read_to_string(&p) {
                s.push_str(&format!("== {rel} ==\n{text}\n\n"));
            }
        }
    }
    if s.is_empty() {
        s = "(proje özel kural dosyası yok)".into();
    }
    s
}
