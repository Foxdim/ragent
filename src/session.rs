use crate::llm::Message;
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub path: PathBuf,
    pub messages: Vec<Message>,
}

fn agent_dir(cwd: &Path) -> PathBuf {
    cwd.join(".agent")
}

fn sessions_dir(cwd: &Path) -> PathBuf {
    agent_dir(cwd).join("sessions")
}

impl Session {
    pub fn new(cwd: &Path) -> Result<Session> {
        let dir = sessions_dir(cwd);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("dizin olusturulamadi: {}", dir.display()))?;
        // Keep local transcripts and notes out of a new workspace's Git history.
        let ignore = agent_dir(cwd).join(".gitignore");
        match File::create_new(ignore) {
            Ok(mut file) => file.write_all(b"*\n")?,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(err) => return Err(err.into()),
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let id = ts.to_string();
        let path = dir.join(format!("{id}.jsonl"));
        Ok(Session {
            id,
            path,
            messages: Vec::new(),
        })
    }

    pub fn append(&self, msg: &Message) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        anyhow::ensure!(!self.path.is_symlink(), "Geçersiz oturum yolu");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("session yazilamadi: {}", self.path.display()))?;
        let line = serde_json::to_string(msg)?;
        writeln!(file, "{line}")?;
        Ok(())
    }

    /// Belirli bir oturumu yukle.
    pub fn load(cwd: &Path, id: &str) -> Result<Session> {
        anyhow::ensure!(
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()),
            "Geçersiz oturum"
        );
        let path = sessions_dir(cwd).join(format!("{id}.jsonl"));
        Self::load_path(&path, id)
    }

    /// En son oturumu bul (varsa).
    pub fn load_latest(cwd: &Path) -> Result<Option<Session>> {
        let dir = sessions_dir(cwd);
        if !dir.is_dir() {
            return Ok(None);
        }
        let mut best: Option<(SystemTime, PathBuf, String)> = None;
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let mtime = entry.metadata()?.modified().unwrap_or(UNIX_EPOCH);
            if best.as_ref().is_none_or(|(t, _, _)| mtime > *t) {
                best = Some((mtime, path, id));
            }
        }
        match best {
            Some((_, path, id)) => Ok(Some(Self::load_path(&path, &id)?)),
            None => Ok(None),
        }
    }

    fn load_path(path: &Path, id: &str) -> Result<Session> {
        anyhow::ensure!(!path.is_symlink(), "Geçersiz oturum yolu");
        let file =
            File::open(path).with_context(|| format!("session acilamadi: {}", path.display()))?;
        let reader = BufReader::new(file);
        let mut messages = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let msg: Message = serde_json::from_str(&line)
                .with_context(|| format!("satir cozulemedi: {}", path.display()))?;
            messages.push(msg);
        }
        Ok(Session {
            id: id.to_string(),
            path: path.to_path_buf(),
            messages,
        })
    }

    pub fn list(cwd: &Path) -> Result<Vec<String>> {
        let dir = sessions_dir(cwd);
        if !dir.is_dir() {
            return Ok(vec![]);
        }
        let mut ids = vec![];
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.path().extension().and_then(|e| e.to_str()) == Some("jsonl") {
                if let Some(s) = entry.path().file_stem().and_then(|s| s.to_str()) {
                    ids.push(s.to_string());
                }
            }
        }
        ids.sort();
        Ok(ids)
    }
}
