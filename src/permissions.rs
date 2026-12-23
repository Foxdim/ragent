use crate::{
    config::PermissionsConfig,
    roles::{Mode, Role},
    tools::{Ctx, Kind},
};
use anyhow::{bail, ensure, Result};
use serde_json::Value;
use std::path::{Component, Path};

pub fn safe_relative(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':', '\0'])
        && name.to_ascii_lowercase().split('/').all(|p| {
            !matches!(
                p,
                "" | "."
                    | ".."
                    | ".git"
                    | ".agent"
                    | ".ragent"
                    | ".npmrc"
                    | ".ssh"
                    | "id_rsa"
                    | "id_ed25519"
            ) && !p.starts_with(".env")
                && !p.ends_with(['.', ' '])
                && !p.ends_with(".key")
                && !p.ends_with(".pem")
                && !p.contains("credentials")
                && !p.contains("secrets")
        })
}
pub fn path_allowed(path: impl AsRef<Path>, cwd: &Path, _outside: bool) -> bool {
    let abs = cwd.join(path);
    let Ok(rel) = abs.strip_prefix(cwd) else {
        return false;
    };
    if rel.components().any(|c| matches!(c, Component::ParentDir))
        || rel.to_string_lossy().split('\\').any(|c| c == "..")
    {
        return false;
    }
    if abs
        .ancestors()
        .take_while(|p| *p != cwd)
        .any(Path::is_symlink)
    {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if abs.metadata().is_ok_and(|m| m.is_file() && m.nlink() > 1) {
            return false;
        }
    }
    let Some(parent) = abs.ancestors().find(|p| p.exists()) else {
        return false;
    };
    matches!((parent.canonicalize(),cwd.canonicalize()),(Ok(a),Ok(b)) if a.starts_with(&b))
}
pub fn can_write(role: Role, path: &str, files: &[String], scope: &[String]) -> bool {
    if !safe_relative(path)
        || (!files.is_empty() && !files.iter().any(|f| f == path))
        || (!scope.is_empty() && !scope.iter().any(|f| Path::new(path).starts_with(f)))
    {
        return false;
    }
    let p = path.to_ascii_lowercase();
    let part = |s: &str| p.split('/').any(|v| v == s);
    if part("migrations") || part("migration") || p.ends_with(".sql") || p.ends_with(".prisma") {
        return role.as_str() == "database";
    }
    match role.as_str() {
        "manager" | "planner" | "architect" | "researcher" | "reviewer" | "security" => false,
        "database" => part("schema") || part("schemas"),
        "devops" => {
            p.starts_with(".github/workflows/")
                || part("infra")
                || part("deploy")
                || p.ends_with("dockerfile")
                || p.ends_with(".tf")
                || p.starts_with("docker-compose")
                || p == ".gitlab-ci.yml"
        }
        "docs" => p.ends_with(".md") || p.ends_with(".rst") || part("docs"),
        "tester" => {
            part("tests")
                || part("test")
                || part("__tests__")
                || p.contains(".test.")
                || p.contains(".spec.")
                || p.rsplit('/')
                    .next()
                    .is_some_and(|s| s.starts_with("test_") || s.ends_with("_test.go"))
        }
        _ => true,
    }
}
pub fn kind_of(name: &str, args: &Value) -> Kind {
    match name {
        "write" | "edit" | "write_shared" => Kind::Write,
        "mem" if args["op"] == "set" => Kind::Write,
        "run" | "browser" => Kind::Exec,
        _ => Kind::Read,
    }
}
pub fn check_role_access(name: &str, args: &Value, ctx: &Ctx) -> Result<()> {
    let kind = kind_of(name, args);
    ensure!(
        !ctx.role.is_manager() || matches!(name, "ask_agent" | "delegate_task" | "write_shared"),
        "Manager kaynak koduna erişemez"
    );
    ensure!(
        ctx.mode != Mode::Ask || (kind == Kind::Read && name != "delegate_task"),
        "Ask salt okunurdur"
    );
    if name == "write_shared" {
        let p = args["path"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches(".ragent/");
        ensure!(
            ctx.role.is_manager()
                && matches!(
                    p,
                    "PROJECT.md" | "CHANGE.md" | "DECISIONS.md" | "contracts.md"
                )
                && path_allowed(format!(".ragent/{p}"), &ctx.ragent_root, false),
            "Geçersiz ortak yol"
        );
        return Ok(());
    }
    if kind != Kind::Read || name == "delegate_task" {
        ensure!(
            !matches!(
                ctx.role.as_str(),
                "planner" | "researcher" | "architect" | "reviewer" | "security"
            ),
            "Rol salt okunurdur"
        );
    }
    if name == "delegate_task" {
        ensure!(
            matches!(
                ctx.role.as_str(),
                "manager" | "general" | "backend" | "frontend"
            ),
            "Devir yetkisi yok"
        )
    }
    if let Some(path) = args["path"].as_str() {
        let resolved = ctx.resolve(path);
        if ctx.is_ragent_path(path) {
            let base = ctx.ragent_root.join(".ragent");
            ensure!(
                path_allowed(&resolved, &ctx.ragent_root, false),
                "Geçersiz bellek yolu"
            );
            let rel = resolved.strip_prefix(&base)?;
            let own = base.join("agents").join(ctx.role.as_str());
            ensure!(
                resolved == own.join("PROJECT.md")
                    || resolved == own.join("CHANGE.md")
                    || (kind == Kind::Read
                        && (matches!(rel.to_str(), Some("contracts.md" | "DECISIONS.md"))
                            || (rel.starts_with("agents")
                                && rel.components().count() == 3
                                && matches!(
                                    rel.file_name().and_then(|s| s.to_str()),
                                    Some("PROJECT.md" | "CHANGE.md")
                                )))),
                "Ortak bellek korunuyor"
            );
        } else {
            ensure!(
                path_allowed(&resolved, &ctx.cwd, false),
                "Çalışma dizini dışında işlem yapılamaz"
            );
            let rel = resolved
                .strip_prefix(&ctx.cwd)?
                .to_string_lossy()
                .replace('\\', "/");
            let rel = rel.trim_start_matches("./");
            ensure!(
                safe_relative(rel) || (kind == Kind::Read && matches!(rel, "" | ".")),
                "Korunan yol"
            );
            ensure!(
                kind != Kind::Write || can_write(ctx.role, rel, &ctx.task_files, &ctx.role_files),
                "Rol veya görev kapsamı dışında"
            );
        }
    }
    Ok(())
}
// Arbitrary shell is never delegated. Even exact allowlist entries must be
// single, unambiguous development commands without shell expansion.
pub fn dangerous_cmd(cmd: &str) -> bool {
    !cmd.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" _-./".contains(&b))
        || cmd.contains("..")
        || !matches!(
            cmd,
            "git status"
                | "git diff"
                | "cargo test"
                | "cargo check"
                | "cargo fmt --check"
                | "npm test"
                | "node --test"
                | "pytest"
                | "exit 0"
                | "exit 1"
        )
}
pub fn needs_approval_ctx(
    name: &str,
    args: &Value,
    cfg: &PermissionsConfig,
    ctx: &Ctx,
) -> Result<bool> {
    check_role_access(name, args, ctx)?;
    match kind_of(name, args) {
        Kind::Read => Ok(false),
        Kind::Write => match cfg.write.as_str() {
            "deny" => bail!("İzin yok: {name}"),
            "auto" => Ok(false),
            _ => Ok(true),
        },
        Kind::Exec => {
            ensure!(cfg.exec != "deny", "İzin yok: {name}");
            let cmd = args["cmd"].as_str().unwrap_or_default();
            Ok(name != "run"
                || cfg.mode != "delegated"
                || dangerous_cmd(cmd)
                || !cfg.allowlist.iter().any(|s| s == cmd))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn role_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_owned();
        let mut ctx = Ctx::new(
            cwd.clone(),
            cwd.clone(),
            Role::Manager,
            Mode::Code,
            "bash".into(),
            Default::default(),
        );
        for tool in ["read", "write", "grep", "ls", "run", "search_code"] {
            assert!(check_role_access(tool, &json!({"path":"a.rs"}), &ctx).is_err());
        }
        ctx.role = Role::Backend;
        for f in [
            "../outside",
            "..\\outside",
            ".env",
            ".git/config",
            "migrations/1.sql",
            ".ragent/CHANGE.md",
        ] {
            assert!(
                check_role_access("write", &json!({"path":f}), &ctx).is_err(),
                "{f}"
            )
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("..", cwd.join("escape")).unwrap();
            assert!(!path_allowed("escape/a", &cwd, true));
        }
        assert!(check_role_access("write", &json!({"path":"a.rs"}), &ctx).is_ok());
        ctx.task_files = vec!["b.rs".into()];
        assert!(check_role_access("write", &json!({"path":"a.rs"}), &ctx).is_err());
    }
    #[test]
    fn high_risk_never_automatic() {
        let ctx = Ctx::new(
            ".".into(),
            ".".into(),
            Role::General,
            Mode::Code,
            "bash".into(),
            Default::default(),
        );
        let mut cfg = PermissionsConfig {
            exec: "auto".into(),
            mode: "delegated".into(),
            ..Default::default()
        };
        for cmd in [
            "rm file",
            "git push --force",
            "cargo test; rm x",
            "deploy",
            "cat .env",
            "psql production",
        ] {
            cfg.allowlist.push(cmd.into());
            assert!(needs_approval_ctx("run", &json!({"cmd":cmd}), &cfg, &ctx).unwrap());
        }
        cfg.allowlist.push("cargo test".into());
        assert!(!needs_approval_ctx("run", &json!({"cmd":"cargo test"}), &cfg, &ctx).unwrap());
        assert!(needs_approval_ctx("browser", &json!({}), &cfg, &ctx).unwrap());
    }
}
