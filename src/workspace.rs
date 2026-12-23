use crate::roles::Role;
use anyhow::{Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn resolve_ragent_root(cwd: &Path) -> Result<PathBuf> {
    let cwd = cwd.canonicalize().context("Çalışma dizini bulunamadı")?;
    let Ok(output) = Command::new("git")
        .args(["-C"])
        .arg(&cwd)
        .args(["rev-parse", "--git-common-dir"])
        .output()
    else {
        return Ok(cwd);
    };
    if !output.status.success() {
        return Ok(cwd);
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(cwd);
    }
    let common = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        cwd.join(raw)
    };
    let common = common
        .canonicalize()
        .context("Git ortak dizini bulunamadı")?;
    if common.file_name().and_then(|name| name.to_str()) == Some(".git") {
        if let Some(root) = common.parent() {
            return Ok(root.to_path_buf());
        }
    }
    Ok(cwd)
}

pub fn ensure_layout(root: &Path) -> Result<()> {
    let base = root.join(".ragent");
    anyhow::ensure!(
        !base.is_symlink() && !base.join("agents").is_symlink(),
        "Geçersiz .ragent dizini"
    );
    std::fs::create_dir_all(&base)?;
    let config = base.join("config.json");
    anyhow::ensure!(!config.is_symlink(), "Geçersiz ayar dosyası");
    if !config.exists() {
        let roles = Role::ALL
            .iter()
            .map(|role| {
                (
                    role.as_str().to_string(),
                    json!({
                        "provider": "",
                        "base_url": "",
                        "model": "",
                        "fallback_model": "",
                        "write": "",
                        "exec": "",
                        "max_attempts": 3
                    }),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        let value = json!({
            "roles": roles,
            "index": {
                "paths": ["."],
                "exclude": [".ragent", ".git", "node_modules", "target", "dist", "build"],
                "batch_size": 8,
                "top_k": 8
            },
            "orchestrator": {
                "max_parallel": 3,
                "local_concurrency": 1,
                "max_delegation_depth": 2,
                "max_test_rounds": 3
            }
        });
        write_new(&config, serde_json::to_string_pretty(&value)?.as_bytes())?;
    }
    write_new(
        &base.join("contracts.md"),
        "# API sözleşmeleri\n\nManager contracts.md dosyasını yazar; tüm roller okur.\n".as_bytes(),
    )?;
    write_new(
        &base.join("PROJECT.md"),
        "# Proje\n\nYalnızca Manager okur ve yazar.\n".as_bytes(),
    )?;
    write_new(
        &base.join("CHANGE.md"),
        "# Değişiklikler\n\nYalnızca Manager okur ve yazar.\n".as_bytes(),
    )?;
    write_new(&base.join("DECISIONS.md"), "# Teknik kararlar\n".as_bytes())?;
    write_new(&base.join(".gitignore"), b"index.db*\n")?;
    Ok(())
}

fn write_new(path: &Path, content: &[u8]) -> Result<()> {
    anyhow::ensure!(!path.is_symlink(), "Geçersiz .ragent dosyası");
    if path.exists() {
        return Ok(());
    }
    use std::io::Write as _;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(content)?;
    if let Err(e) = file.persist_noclobber(path) {
        if e.error.kind() != std::io::ErrorKind::AlreadyExists || path.is_symlink() {
            return Err(e.error.into());
        }
    }
    Ok(())
}

pub fn is_ragent_relative(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let normalized = normalized.trim_start_matches("./");
    normalized == ".ragent" || normalized.starts_with(".ragent/")
}

pub fn resolve_path(cwd: &Path, ragent_root: &Path, path: &str) -> PathBuf {
    if is_ragent_relative(path) {
        ragent_root.join(path.replace('\\', "/").trim_start_matches("./"))
    } else {
        cwd.join(path)
    }
}

pub fn role_memory_path(root: &Path, role: Role, file: &str) -> Result<PathBuf> {
    if role.is_manager() {
        anyhow::ensure!(
            matches!(
                file,
                "PROJECT.md" | "CHANGE.md" | "contracts.md" | "DECISIONS.md"
            ),
            "Manager yalnızca ortak dosyaları yazabilir"
        );
        return Ok(root.join(".ragent").join(file));
    }
    anyhow::ensure!(
        matches!(file, "PROJECT.md" | "CHANGE.md"),
        "Rol yalnızca kendi PROJECT.md ve CHANGE.md dosyalarını yazabilir"
    );
    let dir = root.join(".ragent/agents").join(role.as_str());
    anyhow::ensure!(
        crate::permissions::path_allowed(dir.join(file), root, false),
        "Geçersiz bellek yolu"
    );
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(file))
}

pub fn record(root: &Path, role: Role, text: &str) -> Result<()> {
    use std::io::Write;
    let change = role_memory_path(root, role, "CHANGE.md")?;
    let project = role_memory_path(root, role, "PROJECT.md")?;
    for p in [&change, &project] {
        anyhow::ensure!(
            crate::permissions::path_allowed(p, root, false),
            "Geçersiz bellek yolu"
        );
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&change)?;
    file.lock()?;
    let now = rusqlite::Connection::open_in_memory()?.query_row(
        "SELECT strftime('%Y-%m-%d %H:%M:%f','now')",
        [],
        |r| r.get::<_, String>(0),
    )?;
    if file.metadata()?.len() > 128 * 1024 {
        let archive = change.with_file_name(format!("CHANGE-{}.md", now.replace(':', "-")));
        let history = std::fs::read_to_string(&change)?;
        std::fs::File::create_new(&archive)?.write_all(history.as_bytes())?;
        file.set_len(0)?;
        writeln!(
            file,
            "# Arşiv özeti: {} kayıt\n{}",
            history.matches("\n## ").count(),
            crate::tools::clip_head_tail(&history, 500, 1000)
        )?;
    }
    let text = crate::tools::clip_head_tail(text, 3500, 1500);
    writeln!(file, "\n## {now} UTC / {}\n{text}", role.as_str())?;
    let previous = std::fs::read_to_string(&project).unwrap_or_default();
    let marker = "\n<!-- ragent-latest -->";
    let notes = previous.split(marker).next().unwrap_or_default();
    std::fs::write(
        project,
        format!("{notes}{marker}\n## Son görev ({now})\n{text}\n"),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_like_git_file_resolves_common_root() {
        let dir = std::env::temp_dir().join(format!("ragent-workspace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            resolve_ragent_root(&dir).unwrap(),
            dir.canonicalize().unwrap()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layout_is_created_without_overwriting() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("ragent-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        ensure_layout(&dir)?;
        assert!(!dir.join(".ragent/index.db").exists());
        assert!(!dir.join(".ragent/agents/backend").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join(".ragent/.gitignore"))?,
            "index.db*\n"
        );
        record(&dir, Role::Backend, "test")?;
        assert!(dir.join(".ragent/agents/backend/CHANGE.md").is_file());
        assert!(!std::fs::read_to_string(dir.join(".ragent/config.json"))?.contains("api_key"));
        std::fs::write(dir.join(".ragent/PROJECT.md"), "keep")?;
        ensure_layout(&dir)?;
        assert_eq!(
            std::fs::read_to_string(dir.join(".ragent/PROJECT.md"))?,
            "keep"
        );
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn ragent_paths_resolve_to_shared_root() {
        let cwd = Path::new("/tmp/worktree");
        let root = Path::new("/tmp/main");
        assert_eq!(
            resolve_path(cwd, root, ".ragent/agents/backend/CHANGE.md"),
            root.join(".ragent/agents/backend/CHANGE.md")
        );
        assert_eq!(resolve_path(cwd, root, "src/a.rs"), cwd.join("src/a.rs"));
    }
}
