mod web;

use anyhow::{ensure, Context, Result};
use clap::Parser;
use ragent::{
    agent::Agent,
    config::Config,
    orchestrator,
    roles::{Mode, Role},
    session::Session,
    ui::Ui,
};
use std::io::Write;
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    version,
    about = "Ragent | Yerel kodlama ajanı. Argümansız başlatıldığında web arayüzünü açar."
)]
struct Args {
    /// Görev, /proje, /dosyalar, /git, /index, /search <sorgu> veya /browser <url>
    prompt: Option<String>,
    /// Web arayüzü yerine terminalde sohbet et
    #[arg(long, conflicts_with = "prompt")]
    cli: bool,
    /// Yerel GUI ve API portu (varsayılan: 4321)
    #[arg(long)]
    port: Option<u16>,
    /// GUI dinleme adresi (ör. 127.0.0.1 veya 0.0.0.0)
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    config: Option<std::path::PathBuf>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long, value_parser = ["openai", "anthropic"])]
    provider: Option<String>,
    #[arg(long)]
    base_url: Option<String>,
    #[arg(long, value_parser = ["ask", "auto", "deny"])]
    write: Option<String>,
    #[arg(long, value_parser = ["ask", "auto", "deny"])]
    exec: Option<String>,
    #[arg(long, value_parser = ["ask", "code", "goal"])]
    mode: Option<String>,
    #[arg(long)]
    role: Option<String>,
    #[arg(long)]
    json_mode: bool,
    #[arg(long)]
    stats: bool,
    /// Terminalde son oturumu veya belirtilen oturumu sürdür
    #[arg(long, num_args = 0..=1, default_missing_value = "latest")]
    resume: Option<String>,
}

fn prompted_mode(prompt: &str, cfg: &Config) -> Option<(Mode, String, Option<Role>)> {
    let prompt = prompt.trim();
    let (command, rest) = prompt
        .split_once(char::is_whitespace)
        .unwrap_or((prompt, ""));
    match command {
        "/ask" => Some((Mode::Ask, rest.trim().to_owned(), None)),
        "/goal" => Some((Mode::Goal, rest.trim().to_owned(), None)),
        "/code" => {
            let rest = rest.trim();
            let mut parts = rest.splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or_default();
            if let Some(role) = Role::parse(first)
                .ok()
                .filter(|r| Role::ALL.contains(r) || cfg.role_settings.contains_key(r.as_str()))
            {
                Some((
                    Mode::Code,
                    parts.next().unwrap_or_default().trim().to_owned(),
                    Some(role),
                ))
            } else {
                Some((Mode::Code, rest.to_owned(), None))
            }
        }
        _ => None,
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let mut cfg = Config::load(args.config.as_deref())?;
    let provider = args.provider.as_deref().unwrap_or(&cfg.llm.provider);
    let base = if provider == cfg.llm.provider {
        &cfg.llm.base_url
    } else {
        ""
    };
    cfg.llm = cfg.llm.select(
        provider,
        args.base_url.as_deref().unwrap_or(base),
        args.model.as_deref().unwrap_or(&cfg.llm.model),
        "",
    )?;
    if let Some(write) = args.write {
        cfg.permissions.write = write;
    }
    if let Some(exec) = args.exec {
        cfg.permissions.exec = exec;
    }
    if args.json_mode {
        cfg.llm.tool_mode = "json".into();
    }
    if let Some(host) = args.host {
        cfg.gui.host = host;
    }
    cfg.cwd = cfg
        .cwd
        .canonicalize()
        .context("Çalışma dizini bulunamadı")?;
    ensure!(cfg.cwd.is_dir(), "Geçersiz çalışma dizini");
    if !args.cli && args.prompt.is_none() && args.resume.is_none() {
        cfg.gui.port = args.port.unwrap_or(cfg.gui.port);
        return web::serve(cfg).await;
    }
    let session = match args.resume.as_deref() {
        Some("latest") => Session::load_latest(&cfg.cwd)?.context("Kayıtlı oturum yok")?,
        Some(id) => Session::load(&cfg.cwd, id)?,
        None => Session::new(&cfg.cwd)?,
    };
    let id = session.id;
    let ui = Ui {
        stats: args.stats,
        web: None,
        ..Default::default()
    };
    let cli_mode = args.mode.as_deref().map(Mode::parse).transpose()?;
    let cli_role = args.role.as_deref().map(Role::parse).transpose()?;
    loop {
        let mut line = String::new();
        let prompt = if let Some(prompt) = &args.prompt {
            prompt.clone()
        } else {
            print!("ragent > ");
            std::io::stdout().flush()?;
            if std::io::stdin().read_line(&mut line)? == 0 || line.trim() == "/exit" {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            line.trim().to_owned()
        };
        cfg.reload_project()?;
        let session = Session::load(&cfg.cwd, &id)?;
        let prompted = prompted_mode(&prompt, &cfg);
        let cancel = CancellationToken::new();
        let result = if let Some((mode, task, role)) = prompted.or_else(|| {
            (cli_mode.is_some() || cli_role.is_some() || !prompt.starts_with('/'))
                .then(|| (cli_mode.unwrap_or(Mode::Code), prompt.clone(), cli_role))
        }) {
            tokio::select! {
                result = orchestrator::run_session(&cfg, &task, mode, role, &ui, &cancel,session) => result.map(|_| ()),
                _ = tokio::signal::ctrl_c() => { cancel.cancel(); Err(anyhow::anyhow!("İptal edildi")) }
            }
        } else {
            let mut agent = Agent::new(cfg.clone(), session)?;
            tokio::select! {
                result = agent.turn(&prompt, &ui, &cancel) => result,
                _ = tokio::signal::ctrl_c() => { cancel.cancel(); Err(anyhow::anyhow!("İptal edildi")) }
            }
        };
        if args.prompt.is_some() {
            return result;
        }
        if let Err(e) = result {
            ui.err(&e.to_string());
        }
    }
    Ok(())
}
