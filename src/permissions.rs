use crate::config::PermissionsConfig;
use crate::roles::Mode;
use crate::tools::{Ctx, Kind};
use crate::workspace;
use anyhow::{bail, Result};
use regex::Regex;
use serde_json::Value;
use std::path::{Component, Path};

/// `run` icin tehlikeli kalipler: auto modda bile onay ister.
pub fn dangerous_cmd(cmd: &str) -> bool {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?i)(\brm\s+(-[a-z]*\s+)*-[a-z]*[rf]|format\s+[a-z]:|del\s+/[sq]|rd\s+/[sq]|erase\s+/[sq]|Remove-Item\s+.*-(recurse|fo)|mkfs|dd\s+if=|>\s*/dev/sd)",
        )
        .unwrap()
    });
    re.is_match(cmd)
}

/// Yazma/islem yolu calisma dizini icinde mi?
pub fn path_allowed(path: impl AsRef<Path>, cwd: &Path, allow_outside: bool) -> bool {
    if allow_outside {
        return true;
    }
    let p = path.as_ref();
    let path_str = p.to_string_lossy();
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    if abs.components().any(|c| c == Component::ParentDir)
        || path_str.split('\\').any(|part| part == "..")
    {
        return false;
    }
    // Check the closest existing ancestor, including dangling symlinks.
    let Some(existing) = abs.ancestors().find(|p| p.symlink_metadata().is_ok()) else {
        return false;
    };
    matches!((existing.canonicalize(), cwd.canonicalize()), (Ok(path), Ok(root)) if path.starts_with(&root))
}

pub fn needs_approval_ctx(
    name: &str,
    args: &Value,
    cfg: &PermissionsConfig,
    ctx: &Ctx,
) -> Result<bool> {
    check_role_access(name, args, ctx)?;
    let kind = kind_of(name, args);
    if ctx.mode == Mode::Ask && matches!(kind, Kind::Write | Kind::Exec) {
        bail!("Ask modu salt-okunurdur");
    }
    let (mode, outside) = match kind {
        Kind::Read => ("auto", cfg.read_outside),
        Kind::Write => (cfg.write.as_str(), cfg.allow_outside),
        Kind::Exec => (cfg.exec.as_str(), true),
    };
    let path = match name {
        "mem" => Some(".agent/notes.json"),
        "ask_agent" | "delegate_task" => None,
        _ => args["path"].as_str(),
    };
    if let Some(path) = path {
        let shared_root = ctx.ragent_root.join(".ragent");
        let resolved = if name == "write_shared" && !ctx.is_ragent_path(path) {
            shared_root.join(path)
        } else {
            ctx.resolve(path)
        };
        let shared = resolved.starts_with(&shared_root);
        let root = if shared { &shared_root } else { &ctx.cwd };
        if !path_allowed(&resolved, root, outside && !shared) {
            bail!("Çalışma dizini dışında işlem yapılamaz");
        }
        if let Ok(canonical) = resolved.canonicalize() {
            anyhow::ensure!(
                canonical == resolved || !canonical.starts_with(&shared_root),
                "Dolaylı .ragent yolu engellendi"
            );
        }
    }
    match mode {
        "deny" => bail!("İzin yok: {name}"),
        "auto" => Ok(name == "browser"
            || (kind == Kind::Exec && dangerous_cmd(args["cmd"].as_str().unwrap_or_default()))),
        _ => Ok(true),
    }
}

pub fn check_role_access(name: &str, args: &Value, ctx: &Ctx) -> Result<()> {
    let kind = kind_of(name, args);
    if ctx.role.is_manager() && matches!(name, "edit" | "write" | "run" | "browser" | "mem") {
        bail!("Manager kod yazma ve terminal araçlarını kullanamaz");
    }
    if ctx.mode == Mode::Ask && matches!(kind, Kind::Write | Kind::Exec) {
        bail!("Ask modu salt-okunurdur");
    }
    if name == "write_shared" {
        let path = args["path"].as_str().unwrap_or_default();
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
                    Some("PROJECT.md" | "CHANGE.md" | "contracts.md")
                ),
            "Manager yalnızca ortak dosyaları yazabilir"
        );
        return Ok(());
    }
    if let Some(path) = args["path"].as_str() {
        let resolved = ctx.resolve(path);
        let base = ctx.ragent_root.join(".ragent");
        if resolved.starts_with(&base) && !ctx.role.is_manager() {
            let own = base.join("agents").join(ctx.role.as_str());
            let allowed = resolved == own.join("PROJECT.md")
                || resolved == own.join("CHANGE.md")
                || (kind == Kind::Read
                    && (resolved == own || resolved == base.join("contracts.md")));
            anyhow::ensure!(
                allowed,
                "Rol yalnızca kendi belleğine ve ortak sözleşmeye erişebilir"
            );
        }
    }
    Ok(())
}
pub fn needs_approval(
    name: &str,
    args: &Value,
    cfg: &PermissionsConfig,
    cwd: &Path,
) -> Result<bool> {
    let kind = kind_of(name, args);
    let (mode, outside) = match kind {
        Kind::Read => ("auto", cfg.read_outside),
        Kind::Write => (cfg.write.as_str(), cfg.allow_outside),
        Kind::Exec => (cfg.exec.as_str(), true),
    };
    let path = match name {
        "mem" => Some(".agent/notes.json"),
        _ => args["path"].as_str(),
    };
    if path.is_some_and(|p| !path_allowed(p, cwd, outside)) {
        bail!("Çalışma dizini dışında işlem yapılamaz");
    }
    match mode {
        "deny" => bail!("İzin yok: {name}"),
        "auto" => Ok(name == "browser"
            || (kind == Kind::Exec && dangerous_cmd(args["cmd"].as_str().unwrap_or_default()))),
        _ => Ok(true),
    }
}

/// Tool + argümanlara göre gereken izin türü (mem(set) -> Write).
pub fn kind_of(name: &str, args: &Value) -> Kind {
    if name == "mem" {
        if args.get("op").and_then(|v| v.as_str()) == Some("set") {
            return Kind::Write;
        }
        return Kind::Read;
    }
    match name {
        "edit" | "write" | "write_shared" => Kind::Write,
        "run" | "browser" | "delegate_task" => Kind::Exec,
        _ => Kind::Read,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dangerous_patterns() {
        assert!(dangerous_cmd("rm -rf /"));
        assert!(dangerous_cmd("Remove-Item C:\\x -Recurse"));
        assert!(dangerous_cmd("del /s foo"));
        assert!(!dangerous_cmd("cargo build"));
        assert!(!dangerous_cmd("git status"));
    }

    #[test]
    fn mem_set_is_write() {
        assert_eq!(kind_of("mem", &json!({"op":"set"})), Kind::Write);
        assert_eq!(kind_of("mem", &json!({"op":"get"})), Kind::Read);
        assert_eq!(kind_of("edit", &json!({})), Kind::Write);
        assert_eq!(kind_of("run", &json!({})), Kind::Exec);
        assert_eq!(kind_of("read", &json!({})), Kind::Read);
    }

    #[test]
    fn browser_requires_explicit_approval() {
        let mut cfg = PermissionsConfig {
            exec: "auto".into(),
            ..Default::default()
        };
        let cwd = std::env::current_dir().unwrap();
        assert!(needs_approval("browser", &json!({}), &cfg, &cwd).unwrap());
        cfg.exec = "deny".into();
        assert!(needs_approval("browser", &json!({}), &cfg, &cwd).is_err());
    }

    #[test]
    fn path_boundary() {
        let cwd = std::env::current_dir().unwrap();
        assert!(path_allowed("src/a.rs", &cwd, false));
        assert!(!path_allowed("..\\outside.rs", &cwd, false));
        assert!(!path_allowed("new/../../outside.rs", &cwd, false));
        assert!(path_allowed("..\\outside.rs", &cwd, true));
    }

    #[test]
    fn role_memory_is_private_even_for_absolute_paths() {
        let cwd = std::env::current_dir().unwrap();
        let ctx = Ctx::new(
            cwd.clone(),
            cwd.clone(),
            crate::roles::Role::Backend,
            Mode::Code,
            "bash".into(),
            Default::default(),
        );
        for path in [".ragent/CHANGE.md", "./.ragent/agents/docs/PROJECT.md"] {
            assert!(check_role_access("read", &json!({"path":path}), &ctx).is_err());
            assert!(check_role_access("edit", &json!({"path":cwd.join(path)}), &ctx).is_err());
        }
        let contract = json!({"path":".ragent/contracts.md"});
        assert!(check_role_access("read", &contract, &ctx).is_ok());
        assert!(check_role_access("edit", &contract, &ctx).is_err());
    }
}
