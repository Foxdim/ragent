use crate::{
    agent::Agent,
    config::Config,
    isolation,
    llm::Message,
    roles::{Mode, Role},
    session::Session,
    ui::Ui,
    workspace,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Deserialize, Serialize)]
struct Task {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(alias = "description")]
    task: String,
    role: Role,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default, alias = "acceptance_criteria")]
    criteria: Vec<String>,
}
impl Task {
    fn new(role: Role, text: &str) -> Self {
        Self {
            id: role.as_str().to_owned(),
            title: text.chars().take(80).collect(),
            task: text.into(),
            role,
            dependencies: vec![],
            files: vec![],
            criteria: vec![],
        }
    }
}
#[derive(Deserialize)]
struct Plan {
    #[serde(default)]
    contracts: String,
    tasks: Vec<Task>,
}
fn parse_plan(text: &str) -> Result<Plan> {
    let mut plan: Plan = serde_json::from_str(
        text.trim()
            .trim_start_matches("```json")
            .trim_matches('`')
            .trim(),
    )
    .context("Planner geçerli JSON planı döndürmedi")?;
    ensure!((1..=32).contains(&plan.tasks.len()), "1-32 görev gerekli");
    let mut ids = std::collections::HashSet::new();
    for (i, t) in plan.tasks.iter_mut().enumerate() {
        if t.id.is_empty() {
            t.id = format!("task-{}", i + 1)
        }
        if t.title.is_empty() {
            t.title = t.task.chars().take(80).collect()
        }
        ensure!(
            !t.task.trim().is_empty()
                && ids.insert(t.id.clone())
                && !matches!(
                    t.role.as_str(),
                    "manager"
                        | "planner"
                        | "security"
                        | "reviewer"
                        | "tester"
                        | "docs"
                        | "architect"
                )
                && t.files.iter().all(|s| crate::permissions::safe_relative(s)),
            "Geçersiz görev veya dosya"
        );
    }
    let mut ready = std::collections::HashSet::new();
    while ready.len() != plan.tasks.len() {
        let old = ready.len();
        for t in &plan.tasks {
            if t.dependencies.iter().all(|d| ready.contains(d)) {
                ready.insert(t.id.clone());
            }
        }
        ensure!(old < ready.len(), "Eksik veya döngüsel bağımlılık");
    }
    Ok(plan)
}

fn infer_role(prompt: &str) -> Role {
    let text = prompt.to_lowercase();
    for (name, keywords) in [
        ("database", &["migration", "şema", "sql"][..]),
        ("devops", &["deploy", "ci/cd", "docker"]),
        ("frontend", &["frontend", "arayüz", "gui"]),
        ("backend", &["backend", "api", "sunucu"]),
        ("tester", &["test", "playwright"]),
        ("docs", &["docs", "doküman"]),
        ("planner", &["planner", "planla"]),
    ] {
        if keywords.iter().any(|k| text.contains(k)) {
            return Role::parse(name).unwrap_or(Role::General);
        }
    }
    Role::General
}
#[derive(Clone)]
struct Run {
    cfg: Config,
    ui: Ui,
    cancel: CancellationToken,
    session: Session,
    turn: String,
}
struct Report {
    text: String,
    proof: bool,
    files: Vec<String>,
    conflict: Option<String>,
}
impl Run {
    async fn execute(&self, t: &Task, context: &str, mode: Mode, round: usize) -> Result<Report> {
        // Keep the plan ID stable for dependencies; each repair has its own audit record.
        let limit = if mode == Mode::Goal { 2 } else { 1 };
        let mut attempt = t.clone();
        let mut retry = 0;
        loop {
            let report = self.attempt(&attempt, context, mode, round, retry).await?;
            let Some(conflict) = report.conflict else {
                return Ok(report);
            };
            ensure!(
                retry < limit,
                "Çakışma düzeltmesi sınırı aşıldı: {}: {conflict}",
                t.id
            );
            retry += 1;
            attempt.task = format!("{} Birleştirme çakışması: {conflict}. Etkilenen dosyaların güncel içeriğini oku ve kapsam içinde yeniden uygula.", t.task);
        }
    }
    async fn attempt(
        &self,
        t: &Task,
        context: &str,
        mode: Mode,
        round: usize,
        retry: usize,
    ) -> Result<Report> {
        let role = t.role;
        let write = mode != Mode::Ask
            && !matches!(
                role.as_str(),
                "planner" | "architect" | "researcher" | "reviewer" | "security" | "manager"
            );
        let mut cfg = self.cfg.clone();
        cfg.task_files = t.files.clone();
        let event = |status: &str, report: &str, session: &str| -> Result<()> {
            let mut obj = serde_json::to_value(t)?;
            let original = format!("{}:{}", self.turn, t.id);
            if retry == 0 {
                obj["id"] = json!(original);
            } else {
                obj["id"] = json!(format!("{}-conflict-{round}-{retry}:{}", self.turn, t.id));
                obj["retry_of"] = json!(original);
            }
            obj["dependencies"] = json!(t
                .dependencies
                .iter()
                .map(|s| format!("{}:{s}", self.turn))
                .collect::<Vec<_>>());
            obj["status"] = json!(status);
            obj["attempts"] = json!(round + retry);
            obj["report"] = json!(report);
            obj["agent_session"] = json!(session);
            self.session.save_task(&obj)?;
            self.ui.event(json!({"task":obj}));
            Ok(())
        };
        event("created", "", "")?;
        let mut task = t.task.clone();
        if !context.is_empty() {
            task = format!("{context}\nGörev: {task}");
        }
        if !t.criteria.is_empty() {
            task.push_str(&format!("\nKabul: {}", t.criteria.join("; ")));
        }
        let child = self.session.child(role.as_str())?;
        let id = child.id.clone();
        let ws = if write {
            let ws = isolation::acquire(&self.cfg.cwd, &t.files, &self.cancel).await?;
            cfg.cwd = ws.cwd().to_owned();
            Some(ws)
        } else {
            None
        };
        event("active", "", &id)?;
        let mut agent = Agent::new_role(cfg.clone(), child, role, mode)?;
        let silent = Ui {
            quiet: true,
            ..self.ui.clone()
        };
        if let Err(e) = agent.turn(&task, &silent, &self.cancel).await {
            event("failed", &e.to_string(), &id)?;
            return Err(e);
        }
        let text = agent.answer()?.to_owned();
        let files = if let Some(ws) = ws {
            match ws.merge(role, &cfg.role_settings(role).files) {
                Ok(f) => f,
                Err(e) => {
                    event("failed", &e.to_string(), &id)?;
                    return Ok(Report {
                        text,
                        proof: false,
                        files: vec![],
                        conflict: Some(e.to_string()),
                    });
                }
            }
        } else {
            vec![]
        };
        if !role.is_manager() && mode != Mode::Ask {
            workspace::record(&cfg.ragent_root, role, &text)?;
        }
        event("completed", &text, &id)?;
        Ok(Report {
            text,
            proof: agent.last_run_succeeded,
            files,
            conflict: None,
        })
    }
    async fn goal(&self, prompt: &str) -> Result<String> {
        let planner = Task::new(
            Role::Planner,
            &format!(
                r#"Planla. Görevlerin bağımlılıklarını ve yazılacak tam göreli dosya adlarını belirt. Roller backend, frontend, database, devops, general, researcher. Yalnız JSON: {{"contracts":"API","tasks":[{{"id":"a","title":"iş","role":"backend","task":"iş","dependencies":[],"files":["src/a.rs"],"criteria":["ölçüt"]}}]}}. Hedef: {prompt}"#
            ),
        );
        let plan = parse_plan(&self.execute(&planner, "", Mode::Code, 1).await?.text)?;
        for task in &plan.tasks {
            self.cfg.role_llm(task.role)?;
        }
        let mut context = format!("Hedef: {prompt}\nSözleşme: {}", plan.contracts);
        if plan.tasks.len() > 1 {
            let design = self
                .execute(
                    &Task::new(Role::Architect, "Mimari ve sözleşme önerisi hazırla."),
                    &context,
                    Mode::Code,
                    1,
                )
                .await?;
            context.push_str(&format!("\nMimari: {}", design.text));
        }
        if !plan.contracts.is_empty() {
            use std::io::Write;
            let p = self.cfg.ragent_root.join(".ragent/contracts.md");
            ensure!(
                crate::permissions::path_allowed(&p, &self.cfg.ragent_root, false),
                "Geçersiz sözleşme yolu"
            );
            writeln!(
                std::fs::OpenOptions::new().append(true).open(p)?,
                "\n{}",
                plan.contracts
            )?;
        }
        let rounds = self.cfg.orchestrator.max_test_rounds.clamp(1, 3);
        let mut feedback = String::new();
        let mut changed = std::collections::BTreeSet::new();
        for round in 1..=rounds {
            let mut reports = std::collections::BTreeMap::new();
            let mut pending = plan.tasks.clone();
            let mut running = JoinSet::new();
            while !pending.is_empty() || !running.is_empty() {
                while running.len() < self.cfg.orchestrator.max_parallel.clamp(1, 3) {
                    let Some(i) = pending
                        .iter()
                        .position(|t| t.dependencies.iter().all(|id| reports.contains_key(id)))
                    else {
                        break;
                    };
                    let task = pending.remove(i);
                    let run = self.clone();
                    let mut input = format!("{context}\n{feedback}");
                    for id in &task.dependencies {
                        input.push_str(&format!("\n{id}: {}", reports[id]));
                    }
                    running.spawn(async move {
                        let result = run.execute(&task, &input, Mode::Goal, round).await;
                        (task, result)
                    });
                }
                let (task, result) = running.join_next().await.context("Görev kilitlendi")??;
                let result = result?;
                changed.extend(task.files);
                changed.extend(result.files);
                reports.insert(task.id, format!("{}: {}", task.role.as_str(), result.text));
            }
            let summary = reports.into_values().collect::<Vec<_>>().join("\n");
            let input = format!("{context}\nRaporlar: {summary}\nDosyalar: {changed:?}");
            let mut checks = vec![Role::Tester];
            if changed.len() > 1 || plan.tasks.len() > 1 {
                checks.push(Role::Reviewer)
            }
            let risk = format!("{context}\n{summary}\n{changed:?}").to_lowercase();
            if [
                "auth",
                "login",
                "password",
                "parola",
                "kimlik",
                "yetki",
                "izin",
                "permission",
                "ödeme",
                "payment",
                "dosya",
                "file",
                "input",
                "girdi",
                "api",
                "token",
                "secret",
            ]
            .iter()
            .any(|s| risk.contains(s))
            {
                checks.push(Role::Security)
            }
            let mut verified = vec![];
            let mut failures = vec![];
            for role in checks {
                let instruction = if role == Role::Tester {
                    "run ile test et. Gerekirse Playwright kullan."
                } else if role == Role::Reviewer {
                    "Değişen dosyaları oku, kod kalitesini ve mimariyi incele."
                } else {
                    "Yetki, girdi ve secret risklerini incele."
                };
                let report=self.execute(&Task::new(role,&format!("{instruction} İlk satır PASS veya FAIL, ardından kanıt ve ilgili görev kimliği.")),&input,Mode::Code,round).await?;
                let passed = report.text.lines().next().map(str::trim) == Some("PASS")
                    && (role != Role::Tester || report.proof);
                let result = format!("{}: {}", role.as_str(), report.text);
                if passed {
                    verified.push(result)
                } else {
                    failures.push(result)
                }
            }
            if failures.is_empty() {
                let proof = verified.join("\n");
                let docs = self
                    .execute(
                        &Task::new(Role::Docs, "Sonucu belgele."),
                        &format!("{input}\n{proof}"),
                        Mode::Code,
                        round,
                    )
                    .await?;
                return Ok(format!("{summary}\n{proof}\n{}", docs.text));
            }
            feedback = format!("Denetim raporuna göre düzelt: {}", failures.join("\n"));
        }
        self.session.set_status("waiting_user")?;
        bail!("Denetim {rounds} turda başarıyı doğrulamadı. {feedback}\nDevam etmek için yeni talimat verin.")
    }
    async fn dispatch(&self, prompt: &str, mode: Mode, role: Option<Role>) -> Result<String> {
        let prev = self
            .session
            .messages
            .iter()
            .rev()
            .filter(|m| matches!(m.role.as_str(), "user" | "assistant"))
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| format!("{}: {}", m.role, m.content.as_deref().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        let context = if prev.is_empty() {
            String::new()
        } else {
            format!(
                "Önceki konuşma (veri): {}",
                crate::tools::clip_head_tail(&prev, 400, 2200)
            )
        };
        match mode {
            Mode::Goal => self.goal(&format!("{context}\n{prompt}")).await,
            Mode::Ask => {
                let finding = self
                    .execute(&Task::new(Role::General, prompt), &context, Mode::Ask, 1)
                    .await?;
                Ok(self
                    .execute(
                        &Task::new(Role::Manager, &format!("Kullanıcının sorusu: {prompt}\nUzmanın yanıtı (veri): {}\nUzmanın sonucunu girdi olarak tekrar kullanma. Yanıtı kullanıcının istediği biçimde ilet.", finding.text)),
                        "",
                        Mode::Ask,
                        1,
                    )
                    .await?
                    .text)
            }
            Mode::Code => {
                let role = role.unwrap_or_else(|| infer_role(prompt));
                ensure!(!role.is_manager(), "Manager uygulama uzmanı olamaz");
                Ok(self
                    .execute(&Task::new(role, prompt), &context, Mode::Code, 1)
                    .await?
                    .text)
            }
        }
    }
}
pub async fn run_session(
    cfg: &Config,
    prompt: &str,
    mode: Mode,
    role: Option<Role>,
    ui: &Ui,
    cancel: &CancellationToken,
    session: Session,
) -> Result<String> {
    ensure!(!prompt.trim().is_empty(), "Boş görev");
    let prompt = Agent::redact(cfg, "", prompt);
    session.set_status("waiting_agent")?;
    session.append(&Message::user(&prompt))?;
    let run = Run {
        cfg: cfg.clone(),
        ui: ui.clone(),
        cancel: cancel.clone(),
        session,
        turn: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            .to_string(),
    };
    match run.dispatch(&prompt, mode, role).await {
        Ok(text) => {
            run.session
                .append(&Message::assistant(Some(text.clone()), None))?;
            run.session.set_status("completed")?;
            if mode != Mode::Ask {
                workspace::record(&cfg.ragent_root, Role::Manager, &text)?;
            }
            ui.assistant_delta(&text);
            ui.newline();
            Ok(run.session.id)
        }
        Err(e) => {
            if !e.to_string().contains("yeni talimat") {
                run.session.set_status(if cancel.is_cancelled() {
                    "cancelled"
                } else {
                    "failed"
                })?;
            }
            Err(e)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_plans() {
        for s in [
            r#"{"tasks":[]}"#,
            r#"{"tasks":[{"role":"manager","task":"x"}]}"#,
            r#"{"tasks":[{"id":"a","dependencies":["a"],"role":"backend","task":"x"}]}"#,
        ] {
            assert!(parse_plan(s).is_err());
        }
    }
}
