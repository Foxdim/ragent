use anyhow::{bail, ensure, Result};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tokio_util::sync::CancellationToken;

fn git(dir: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut p = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    p.stdin.take().unwrap().write_all(input)?;
    let out = p.wait_with_output()?;
    ensure!(
        out.status.success(),
        "Git {}: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}

// Lock the project exclusively for jobs with unknown scope, otherwise share
// its lock and acquire sorted per-file locks across CLI and web processes.
async fn lock(path: &Path, shared: bool, cancel: &CancellationToken) -> Result<File> {
    let f = File::options()
        .read(true)
        .append(true)
        .create(true)
        .open(path)?;
    loop {
        match if shared {
            f.try_lock_shared()
        } else {
            f.try_lock()
        } {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) => {
                tokio::select! {_=cancel.cancelled()=>bail!("İptal edildi"),_=tokio::time::sleep(std::time::Duration::from_millis(50))=>{}}
            }
            Err(e) => return Err(e.into()),
        }
    }
}
pub struct Workspace {
    root: PathBuf,
    dir: Option<tempfile::TempDir>,
    base: String,
    files: Vec<String>,
    _locks: Vec<File>,
}

pub async fn acquire(
    root: &Path,
    files: &[String],
    cancel: &CancellationToken,
) -> Result<Workspace> {
    let root = root.canonicalize()?;
    let locks = std::env::home_dir()
        .ok_or_else(|| anyhow::anyhow!("Ev dizini yok"))?
        .join(".ragent/locks");
    std::fs::create_dir_all(&locks)?;
    let key = |s: &str| {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        root.hash(&mut h);
        s.hash(&mut h);
        locks.join(format!("{:016x}", h.finish()))
    };
    let git_repo =
        root.join(".git").exists() && git(&root, &["rev-parse", "--verify", "HEAD"], &[]).is_ok();
    let mut names = Vec::new();
    for file in files {
        ensure!(
            crate::permissions::safe_relative(file),
            "Geçersiz dosya kapsamı: {file}"
        );
        names.push(file.to_lowercase());
    }
    names.sort();
    names.dedup();
    let mut guards = vec![lock(&key(""), git_repo && !names.is_empty(), cancel).await?];
    if git_repo {
        for name in names {
            guards.push(lock(&key(&name), false, cancel).await?);
        }
    }
    let mut ws = Workspace {
        root,
        dir: None,
        base: String::new(),
        files: files.to_owned(),
        _locks: guards,
    };
    if !git_repo {
        return Ok(ws);
    }
    let dir = tempfile::Builder::new().prefix("ragent-work-").tempdir()?;
    let dest = dir
        .path()
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Geçersiz geçici yol"))?;
    git(
        &ws.root,
        &["worktree", "add", "--detach", "--quiet", dest, "HEAD"],
        &[],
    )?;
    ws.dir = Some(dir);
    // Reproduce the caller's staged and unstaged contents without touching its index.
    let delta = git(
        &ws.root,
        &[
            "diff",
            "--binary",
            "--no-ext-diff",
            "HEAD",
            "--",
            ".",
            ":!.ragent",
            ":!.agent",
            ":!.env*",
        ],
        &[],
    )?;
    if !delta.is_empty() {
        git(ws.cwd(), &["apply", "--binary", "-"], &delta)?;
    }
    let extra = git(
        &ws.root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        &[],
    )?;
    for raw in extra.split(|&b| b == 0).filter(|v| !v.is_empty()) {
        let name = std::str::from_utf8(raw)?;
        if !crate::permissions::safe_relative(name) {
            continue;
        }
        let from = ws.root.join(name);
        let to = ws.cwd().join(name);
        if from.is_symlink() || !from.is_file() {
            continue;
        }
        ensure!(
            crate::permissions::path_allowed(&to, ws.cwd(), false) && !to.exists(),
            "Güvensiz kopya yolu"
        );
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::copy(from, to)?;
    }
    ws.stage()?;
    ws.base = String::from_utf8(git(ws.cwd(), &["write-tree"], &[])?)?
        .trim()
        .to_owned();
    Ok(ws)
}
impl Workspace {
    pub fn cwd(&self) -> &Path {
        self.dir.as_ref().map_or(&self.root, |d| d.path())
    }
    fn stage(&self) -> Result<()> {
        git(
            self.cwd(),
            &["add", "-A", "--", ".", ":!.ragent", ":!.agent", ":!.env*"],
            &[],
        )?;
        Ok(())
    }
    pub fn merge(&self, role: crate::roles::Role, scope: &[String]) -> Result<Vec<String>> {
        if self.dir.is_none() {
            return Ok(vec![]);
        }
        self.stage()?;
        let changes = git(
            self.cwd(),
            &[
                "diff",
                "--cached",
                "--no-renames",
                "--name-only",
                "-z",
                &self.base,
            ],
            &[],
        )?;
        let mut files = vec![];
        for raw in changes.split(|&b| b == 0).filter(|v| !v.is_empty()) {
            let name = std::str::from_utf8(raw)?;
            ensure!(
                crate::permissions::can_write(role, name, &self.files, scope)
                    && crate::permissions::path_allowed(name, &self.root, false)
                    && !self.cwd().join(name).is_symlink(),
                "Kapsam dışı değişiklik: {name}"
            );
            files.push(name.to_owned());
        }
        if !files.is_empty() {
            let patch = git(
                self.cwd(),
                &[
                    "diff",
                    "--cached",
                    "--binary",
                    "--no-ext-diff",
                    "--no-renames",
                    &self.base,
                ],
                &[],
            )?;
            git(&self.root, &["apply", "--check", "--binary", "-"], &patch)?;
            git(&self.root, &["apply", "--binary", "-"], &patch)?;
        }
        Ok(files)
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        if let Some(dir) = &self.dir {
            if let Some(path) = dir.path().to_str() {
                let _ = git(&self.root, &["worktree", "remove", "--force", path], &[]);
            }
        }
    }
}
