pub mod edit;
pub mod grep;
pub mod info;
pub mod ls;
pub mod mem;
pub mod read;
pub mod registry;
pub mod run;
pub mod runtime;
pub mod shared;
pub mod write;

use crate::roles::{Mode, Role};
use crate::workspace;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Read,
    Write,
    Exec,
}

/// Tool cagrisi baglami.
pub struct Ctx {
    pub task_files: Vec<String>,
    pub role_files: Vec<String>,
    pub indexing: crate::config::IndexingConfig,
    pub cwd: PathBuf,
    pub ragent_root: PathBuf,
    pub cancel: CancellationToken,
    pub shell: String,
    pub role: Role,
    pub mode: Mode,
    pub depth: usize,
    pub call_stack: Vec<String>,
}

impl Ctx {
    pub fn new(
        cwd: PathBuf,
        ragent_root: PathBuf,
        role: Role,
        mode: Mode,
        shell: String,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            task_files: vec![],
            role_files: vec![],
            indexing: Default::default(),
            cwd,
            ragent_root,
            cancel,
            shell,
            role,
            mode,
            depth: 0,
            call_stack: vec![role.as_str().to_string()],
        }
    }

    pub fn resolve(&self, path: &str) -> PathBuf {
        workspace::resolve_path(&self.cwd, &self.ragent_root, path)
    }

    pub fn is_ragent_path(&self, path: &str) -> bool {
        workspace::is_ragent_relative(path)
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// Sabit sirali; oturum boyunca degismez (prefix cache).
    fn schema(&self) -> Value;
    fn kind(&self) -> Kind;
    /// Cikti zaten kirpilmis olmali.
    async fn call(&self, args: Value, ctx: &Ctx) -> Result<String>;
}

/// `run` ciktisi icin bas/son kirpma: bas 1.5k + son 2k.
pub fn clip_head_tail(s: &str, head: usize, tail: usize) -> String {
    let len = s.chars().count();
    if len <= head + tail + 40 {
        return s.to_string();
    }
    let skipped = len - head - tail;
    let head_part = &s[..s.char_indices().nth(head).unwrap().0];
    let tail_start = s.char_indices().nth(len - tail).map_or(s.len(), |(i, _)| i);
    format!(
        "{head_part}\n[... {skipped} karakter atlandı ...]\n{}",
        &s[tail_start..]
    )
}

/// `read` ciktisi icin karakter tavani.
pub fn clip_chars(s: &str, max: usize) -> (String, bool) {
    let Some((end, _)) = s.char_indices().nth(max) else {
        return (s.to_string(), false);
    };
    (s[..end].to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_head_tail_marks_skipped() {
        let s = "a".repeat(10_000);
        let out = clip_head_tail(&s, 1500, 2000);
        assert!(out.starts_with(&"a".repeat(100)));
        assert!(out.contains("[... 6500 karakter atlandı ...]"));
        assert!(out.ends_with(&"a".repeat(100)));
    }

    #[test]
    fn clip_head_tail_short_passthrough() {
        assert_eq!(clip_head_tail("kisa", 1500, 2000), "kisa");
    }

    #[test]
    fn clip_chars_utf8_safe() {
        let s = "çğışöü".repeat(1000);
        let (out, truncated) = clip_chars(&s, 100);
        assert!(truncated);
        assert!(out.chars().count() <= 100);
        // Sinirda bozuk karakter olmamali.
        assert!(std::str::from_utf8(out.as_bytes()).is_ok());
    }
}
