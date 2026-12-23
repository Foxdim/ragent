mod web;

use anyhow::{ensure, Context, Result};
use clap::Parser;
use fox::{agent::Agent, config::Config, permissions::path_allowed, session::Session, ui::Ui};
use std::{io::Write, path::PathBuf};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    version,
    about = "Fox | Yerel kodlama ajanı. Argümansız başlatıldığında web arayüzünü açar."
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
    #[arg(long)]
    config: Option<PathBuf>,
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
    #[arg(long)]
    json_mode: bool,
    #[arg(long)]
    stats: bool,
    /// Terminalde son oturumu veya belirtilen oturumu sürdür
    #[arg(long, num_args = 0..=1, default_missing_value = "latest")]
    resume: Option<String>,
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
        &std::env::var("FOX_API_KEY").unwrap_or_default(),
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
    cfg.cwd = cfg
        .cwd
        .canonicalize()
        .context("Çalışma dizini bulunamadı")?;
    ensure!(
        cfg.cwd.is_dir() && path_allowed(".agent/sessions", &cfg.cwd, false),
        "Geçersiz çalışma dizini"
    );
    if !args.cli && args.prompt.is_none() && args.resume.is_none() {
        cfg.gui.port = args.port.unwrap_or(cfg.gui.port);
        return web::serve(cfg).await;
    }
    let session = match args.resume.as_deref() {
        Some("latest") => Session::load_latest(&cfg.cwd)?.context("Kayıtlı oturum yok")?,
        Some(id) => Session::load(&cfg.cwd, id)?,
        None => Session::new(&cfg.cwd)?,
    };
    let mut agent = Agent::new(cfg, session)?;
    let ui = Ui {
        stats: args.stats,
        web: None,
    };
    loop {
        let mut line = String::new();
        let prompt = if let Some(prompt) = &args.prompt {
            prompt
        } else {
            print!("fox > ");
            std::io::stdout().flush()?;
            if std::io::stdin().read_line(&mut line)? == 0 || line.trim() == "/exit" {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            &line
        };
        let cancel = CancellationToken::new();
        let result = tokio::select! {
            result = agent.turn(prompt, &ui, &cancel) => result,
            _ = tokio::signal::ctrl_c() => { cancel.cancel(); Err(anyhow::anyhow!("İptal edildi")) }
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
