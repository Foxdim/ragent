use crate::llm::Message;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection};
use std::{path::Path, time::Duration};

#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub messages: Vec<Message>,
    project: String,
}

fn project(root: &Path) -> Result<String> {
    Ok(root
        .canonicalize()?
        .to_str()
        .context("Geçersiz proje yolu")?
        .to_owned())
}

fn db() -> Result<Connection> {
    let dir = std::env::home_dir()
        .context("Kullanıcı dizini yok")?
        .join(".ragent");
    let path = dir.join("ragent.db");
    ensure!(
        !dir.is_symlink() && !path.is_symlink(),
        "Geçersiz veritabanı yolu"
    );
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(10))?;
    conn.execute_batch("PRAGMA foreign_keys=ON;
    CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY,project TEXT NOT NULL,role TEXT,parent TEXT REFERENCES sessions(id),status TEXT NOT NULL DEFAULT 'created');
    CREATE TABLE IF NOT EXISTS messages(seq INTEGER PRIMARY KEY,session TEXT REFERENCES sessions(id),body TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS transcript ON messages(session,seq);
    CREATE TABLE IF NOT EXISTS tasks(session TEXT REFERENCES sessions(id),id TEXT,body TEXT NOT NULL,PRIMARY KEY(session,id));
    CREATE TABLE IF NOT EXISTS approvals(session TEXT REFERENCES sessions(id),tool TEXT,decision TEXT,at TEXT DEFAULT CURRENT_TIMESTAMP);")?;
    Ok(conn)
}

impl Session {
    pub fn new(root: &Path) -> Result<Self> {
        Self::create(project(root)?, None, None)
    }
    pub fn child(&self, role: &str) -> Result<Self> {
        Self::create(self.project.clone(), Some(role), Some(&self.id))
    }
    pub fn active_by_role(&self, role: &str) -> Result<Option<String>> {
        Ok(db()?.query_row("SELECT id FROM sessions WHERE project=? AND role=? AND status IN('active','waiting_agent','waiting_approval') LIMIT 1",params![self.project,role],|r|r.get(0)).ok())
    }
    fn create(project: String, role: Option<&str>, parent: Option<&str>) -> Result<Self> {
        let id=db()?.query_row("INSERT INTO sessions(id,project,role,parent) VALUES(lower(hex(randomblob(16))),?1,?2,?3) RETURNING id",params![project,role,parent],|r|r.get(0))?;
        Ok(Self {
            id,
            project,
            messages: vec![],
        })
    }
    pub fn set_status(&self, status: &str) -> Result<()> {
        ensure!(
            matches!(
                status,
                "created"
                    | "active"
                    | "waiting_user"
                    | "waiting_approval"
                    | "waiting_agent"
                    | "paused"
                    | "completed"
                    | "failed"
                    | "cancelled"
                    | "archived"
            ),
            "Geçersiz durum"
        );
        db()?.execute(
            "UPDATE sessions SET status=? WHERE id=?",
            params![status, self.id],
        )?;
        Ok(())
    }
    pub fn audit(&self, tool: &str, decision: &str) -> Result<()> {
        db()?.execute(
            "INSERT INTO approvals(session,tool,decision) VALUES(?,?,?)",
            params![self.id, tool, decision],
        )?;
        Ok(())
    }
    pub fn save_task(&self, task: &serde_json::Value) -> Result<()> {
        db()?.execute(
            "INSERT OR REPLACE INTO tasks VALUES(?,?,?)",
            params![
                self.id,
                task["id"].as_str().context("Görev kimliği yok")?,
                task.to_string()
            ],
        )?;
        Ok(())
    }
    pub fn append(&self, msg: &Message) -> Result<()> {
        db()?.execute(
            "INSERT INTO messages(session,body) VALUES(?,?)",
            params![self.id, serde_json::to_string(msg)?],
        )?;
        Ok(())
    }
    fn import(root: &Path, conn: &mut Connection) -> Result<()> {
        let dir = root.join(".agent/sessions");
        if !dir.is_dir() || root.join(".agent").is_symlink() || dir.is_symlink() {
            return Ok(());
        }
        let mut entries = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        let project = project(root)?;
        for entry in entries {
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !entry.file_type()?.is_file()
                || !id.bytes().all(|c| c.is_ascii_digit())
                || path.extension().is_none_or(|e| e != "jsonl")
            {
                continue;
            }
            let tx = conn.transaction()?;
            if tx.execute(
                "INSERT OR IGNORE INTO sessions(id,project,status) VALUES(?,?,'completed')",
                params![id, project],
            )? == 0
            {
                continue;
            }
            for line in std::fs::read_to_string(path.clone())?.lines() {
                if serde_json::from_str::<Message>(line).is_ok() {
                    tx.execute(
                        "INSERT INTO messages(session,body) VALUES(?,?)",
                        params![id, line],
                    )?;
                }
            }
            tx.commit()?;
        }
        Ok(())
    }
    pub fn load(root: &Path, id: &str) -> Result<Self> {
        let project = project(root)?;
        let mut conn = db()?;
        if id.bytes().all(|b| b.is_ascii_digit()) {
            Self::import(root, &mut conn)?;
        }
        conn.query_row(
            "SELECT id FROM sessions WHERE id=? AND project=? AND role IS NULL",
            params![id, project],
            |_| Ok(()),
        )
        .context("Oturum bulunamadı")?;
        let mut stmt = conn.prepare("SELECT body FROM messages WHERE session=? ORDER BY seq")?;
        let mut messages = vec![];
        for row in stmt.query_map([id], |r| r.get::<_, String>(0))? {
            messages.push(serde_json::from_str(&row?)?);
        }
        Ok(Self {
            id: id.to_owned(),
            project,
            messages,
        })
    }
    pub fn list(root: &Path) -> Result<Vec<String>> {
        let mut conn = db()?;
        Self::import(root, &mut conn)?;
        let mut stmt=conn.prepare("SELECT id FROM sessions JOIN messages ON session=id WHERE project=? AND role IS NULL AND status!='archived' GROUP BY id ORDER BY max(seq)")?;
        let ids = stmt
            .query_map([project(root)?], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }
    pub fn load_latest(root: &Path) -> Result<Option<Self>> {
        Self::list(root)?
            .pop()
            .map(|id| Self::load(root, &id))
            .transpose()
    }
}
