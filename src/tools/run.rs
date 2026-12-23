use super::registry::fn_schema;
use super::{clip_head_tail, Ctx, Kind, Tool};
use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::process::Stdio;

pub struct Run;

#[async_trait]
impl Tool for Run {
    fn name(&self) -> &'static str {
        "run"
    }

    fn schema(&self) -> Value {
        fn_schema(
            "run",
            "Shell komutu çalıştır",
            json!({
                "cmd": {"type": "string"},
                "timeout": {"type": "integer"}
            }),
            &["cmd"],
        )
    }

    fn kind(&self) -> Kind {
        Kind::Exec
    }

    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String> {
        let cmd = args
            .get("cmd")
            .and_then(|v| v.as_str())
            .context("cmd gerekli")?;
        let timeout_s = args.get("timeout").and_then(|v| v.as_u64()).unwrap_or(60);

        let mut command = tokio::process::Command::new(shell_program(&ctx.shell));
        for a in shell_args(&ctx.shell, cmd) {
            command.arg(a);
        }
        command
            .current_dir(&ctx.cwd)
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| {
                matches!(
                    k.to_string_lossy().to_ascii_uppercase().as_str(),
                    "PATH"
                        | "HOME"
                        | "LANG"
                        | "TMPDIR"
                        | "TEMP"
                        | "TMP"
                        | "SYSTEMROOT"
                        | "USERPROFILE"
                        | "APPDATA"
                        | "LOCALAPPDATA"
                        | "PATHEXT"
                        | "CARGO_HOME"
                        | "RUSTUP_HOME"
                )
            }))
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let output = tokio::select! {
            r = tokio::time::timeout(std::time::Duration::from_secs(timeout_s), command.output()) => {
                r.context("Komut zaman aşımına uğradı")?.context("Komut başlatılamadı")?
            }
            _ = ctx.cancel.cancelled() => anyhow::bail!("İptal edildi"),
        };
        let (out, err, code) = (output.stdout, output.stderr, output.status.code());
        let mut text = String::from_utf8_lossy(&out).to_string();
        if !err.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&String::from_utf8_lossy(&err));
        }
        text = clip_head_tail(&text, 1500, 2000);
        match code {
            Some(c) => Ok(format!("{text}\nexit: {c}")),
            None => Ok(format!("{text}\nexit: (öldrüldü)")),
        }
    }
}

pub fn shell_program(shell: &str) -> &'static str {
    match shell {
        "cmd" => "cmd",
        "bash" => "bash",
        _ => "powershell",
    }
}

pub fn shell_args(shell: &str, cmd: &str) -> Vec<String> {
    match shell {
        "cmd" => vec!["/C".into(), cmd.into()],
        "bash" => vec!["-c".into(), cmd.into()],
        _ => vec!["-NoProfile".into(), "-Command".into(), cmd.into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_mapping() {
        assert_eq!(shell_program("powershell"), "powershell");
        assert_eq!(shell_args("cmd", "dir"), vec!["/C", "dir"]);
        assert_eq!(shell_args("bash", "ls"), vec!["-c", "ls"]);
        assert_eq!(
            shell_args("powershell", "dir"),
            vec!["-NoProfile", "-Command", "dir"]
        );
    }
}
