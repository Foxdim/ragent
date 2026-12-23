use crate::agent::Agent;
use crate::config::Config;
use crate::roles::{Mode, Role};
use crate::session::Session;
use crate::ui::Ui;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

pub async fn run(
    cfg: &Config,
    prompt: &str,
    mode: Mode,
    role: Option<Role>,
    ui: &Ui,
    cancel: &CancellationToken,
) -> Result<String> {
    let prompt = prompt.trim();
    ensure!(!prompt.is_empty(), "Boş görev gönderilemez");
    match mode {
        Mode::Ask => {
            let session = Session::new(&cfg.cwd)?;
            let mut agent = Agent::new_role(cfg.clone(), session, Role::Manager, Mode::Ask)?;
            agent.turn(prompt, ui, cancel).await?;
            Ok(agent.session.id)
        }
        Mode::Code => {
            let role = role.unwrap_or_else(|| infer_role(prompt));
            let session = Session::new(&cfg.cwd)?;
            let mut agent = Agent::new_role(cfg.clone(), session, role, Mode::Code)?;
            agent.turn(prompt, ui, cancel).await?;
            if !role.is_manager() {
                record_role(&cfg.ragent_root, role, agent.answer()?)?;
            }
            record_shared(&cfg.ragent_root, agent.answer()?)?;
            Ok(agent.session.id)
        }
        Mode::Goal => run_goal(cfg, prompt, ui, cancel).await,
    }
}

fn infer_role(prompt: &str) -> Role {
    let text = prompt.to_ascii_lowercase();
    if text.contains("frontend") || text.contains("arayüz") || text.contains("gui") {
        Role::Frontend
    } else if text.contains("test") || text.contains("playwright") {
        Role::Tester
    } else if text.contains("docs") || text.contains("doküman") {
        Role::Docs
    } else if text.contains("planner") || text.contains("planla") {
        Role::Planner
    } else if text.contains("backend") || text.contains("api") || text.contains("sunucu") {
        Role::Backend
    } else {
        Role::General
    }
}

#[derive(Deserialize)]
struct Task {
    role: Role,
    task: String,
}

#[derive(Deserialize)]
struct Plan {
    contracts: String,
    tasks: Vec<Task>,
}

fn parse_plan(text: &str) -> Result<Plan> {
    let text = text.trim();
    let plan: Plan =
        serde_json::from_str(text.trim_start_matches("```json").trim_matches('`').trim())
            .context("Planner geçerli JSON planı döndürmedi")?;
    ensure!(
        (1..=3).contains(&plan.tasks.len()),
        "Planner 1-3 görev vermeli"
    );
    for (i, task) in plan.tasks.iter().enumerate() {
        ensure!(
            matches!(task.role, Role::Backend | Role::Frontend | Role::General)
                && !task.task.trim().is_empty()
                && !plan.tasks[..i].iter().any(|other| other.role == task.role),
            "Geçersiz veya tekrarlanan uygulama rolü"
        );
    }
    Ok(plan)
}

async fn run_goal(
    cfg: &Config,
    prompt: &str,
    ui: &Ui,
    cancel: &CancellationToken,
) -> Result<String> {
    let planner_session = Session::new(&cfg.cwd)?;
    let mut planner = Agent::new_role(cfg.clone(), planner_session, Role::Planner, Mode::Ask)?;
    planner
        .turn(&format!(r#"Planla. Birbirinden bağımsız 1-3 görev seç. backend, frontend, general rollerini en fazla birer kez kullan. Yalnızca şu biçimde JSON döndür: {{"contracts":"API sözleşmesi","tasks":[{{"role":"general","task":"iş"}}]}}. Hedef: {prompt}"#), ui, cancel)
        .await?;
    let plan = parse_plan(planner.answer()?)?;
    record_role(&cfg.ragent_root, Role::Planner, planner.answer()?)?;
    if !plan.contracts.trim().is_empty() {
        append_report(
            &cfg.ragent_root.join(".ragent/contracts.md"),
            "Goal",
            &plan.contracts,
        )?;
    }

    let maximum_rounds = cfg.orchestrator.max_test_rounds.clamp(1, 3);
    let mut next_prompt = format!("Hedef: {prompt}\nSözleşme: {}", plan.contracts);
    for round in 0..maximum_rounds {
        let reports = run_implementation(cfg, &plan.tasks, &next_prompt, ui, cancel).await?;
        let tester_session = Session::new(&cfg.cwd)?;
        let mut tester = Agent::new_role(cfg.clone(), tester_session, Role::Tester, Mode::Code)?;
        tester
            .turn(
                &format!("Uygulamayı run ile test et, gerekiyorsa Playwright kullan. Yalnızca başarılı testte ilk satıra PASS, aksi halde FAIL yaz. Sonraki satırlarda kanıt ve hataları bildir. {next_prompt}\nRaporlar: {reports}"),
                ui,
                cancel,
            )
            .await?;
        let verdict = tester.answer()?;
        record_role(&cfg.ragent_root, Role::Tester, verdict)?;
        if verdict.lines().next().map(str::trim) == Some("PASS") && tester.last_run_succeeded {
            let docs_session = Session::new(&cfg.cwd)?;
            let mut docs = Agent::new_role(cfg.clone(), docs_session, Role::Docs, Mode::Code)?;
            docs.turn(
                    &format!("Goal sonucunu dokümante et: {next_prompt}\nRaporlar: {reports}\nTest: {verdict}"),
                    ui,
                    cancel,
                )
                .await?;
            record_role(&cfg.ragent_root, Role::Docs, docs.answer()?)?;
            let summary = format!("{reports}\nTest: {verdict}\n{}", docs.answer()?);
            record_shared(&cfg.ragent_root, &summary)?;
            let session = Session::new(&cfg.cwd)?;
            session.append(&crate::llm::Message::user(prompt))?;
            session.append(&crate::llm::Message::assistant(Some(summary), None))?;
            ui.assistant_delta("Goal tamamlandı: Planner, uygulama, Tester ve Docs tamamlandı.");
            ui.newline();
            return Ok(session.id);
        }
        ensure!(
            round + 1 < maximum_rounds,
            "Tester {maximum_rounds} turda başarıyı doğrulamadı: {verdict}"
        );
        next_prompt = format!(
            "Hedef: {prompt}\nSözleşme: {}\nTester raporuna göre düzelt: {verdict}",
            plan.contracts
        );
    }
    bail!("Tester döngüsü en fazla 3 turda tamamlanamadı")
}

async fn run_implementation(
    cfg: &Config,
    assignments: &[Task],
    prompt: &str,
    ui: &Ui,
    cancel: &CancellationToken,
) -> Result<String> {
    let mut reports = Vec::new();
    for batch in assignments.chunks(cfg.orchestrator.max_parallel.clamp(1, 3)) {
        let mut tasks = JoinSet::new();
        for assignment in batch {
            let role = assignment.role;
            let cfg = cfg.clone();
            let ui = ui.clone();
            let cancel = cancel.clone();
            let prompt = format!(
                "{prompt}\nSadece kendi görevini uygula: {}",
                assignment.task
            );
            tasks.spawn(async move {
                let session = Session::new(&cfg.cwd)?;
                let mut agent = Agent::new_role(cfg.clone(), session, role, Mode::Code)?;
                agent.turn(&prompt, &ui, &cancel).await?;
                record_role(&cfg.ragent_root, role, agent.answer()?)?;
                Ok::<_, anyhow::Error>(format!("{}: {}", role.as_str(), agent.answer()?))
            });
        }
        while let Some(result) = tasks.join_next().await {
            reports.push(result??);
        }
    }
    Ok(reports.join("\n"))
}

fn record_role(root: &std::path::Path, role: Role, prompt: &str) -> Result<()> {
    append_report(
        &crate::workspace::role_memory_path(root, role, "CHANGE.md")?,
        role.as_str(),
        prompt,
    )
}

fn record_shared(root: &std::path::Path, prompt: &str) -> Result<()> {
    append_report(&root.join(".ragent/CHANGE.md"), "Manager raporu", prompt)
}

fn append_report(path: &std::path::Path, title: &str, text: &str) -> Result<()> {
    ensure!(!path.is_symlink(), "Geçersiz rapor yolu");
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .context("Rapor dosyası açılamadı")?;
    use std::io::Write as _;
    writeln!(file, "\n## {title}\n{text}\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_inference_and_plan_validation() {
        assert_eq!(infer_role("frontend arayüz"), Role::Frontend);
        assert!(parse_plan(r#"{"contracts":"","tasks":[]}"#).is_err());
        assert!(parse_plan(r#"{"contracts":"","tasks":[{"role":"manager","task":"x"}]}"#).is_err());
    }
}
