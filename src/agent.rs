use crate::config::{is_local_endpoint, Config};
use crate::llm::{fallback, Llm, Message, ToolCall};
use crate::permissions::needs_approval_ctx;
use crate::roles::{validate_delegation, Mode, Role};
use crate::session::Session;
use crate::tools::{registry, runtime::index, Ctx, Tool};
use crate::ui::Ui;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

// Hold the permit only during inference, never while waiting for a child agent.
static LOCAL_MODEL: Semaphore = Semaphore::const_new(1);

pub struct Agent {
    cfg: Config,
    llm: Llm,
    local_model: bool,
    tools: Vec<Arc<dyn Tool>>,
    schemas: Vec<Value>,
    pub session: Session,
    pub role: Role,
    pub mode: Mode,
    pub ragent_root: PathBuf,
    pub depth: usize,
    pub call_stack: Vec<String>,
    pub last_run_succeeded: bool,
}

impl Agent {
    pub fn new(cfg: Config, session: Session) -> Result<Self> {
        Self::new_role(cfg, session, Role::General, Mode::Code)
    }

    pub fn new_role(cfg: Config, session: Session, role: Role, mode: Mode) -> Result<Self> {
        let role_llm = cfg.role_llm(role)?;
        let tools = registry::all_for_role(role, mode);
        let mut schemas = registry::schemas(&tools);
        if cfg.orchestrator.max_delegation_depth > 0 {
            schemas.push(registry::delegation_schema("ask_agent"));
            if mode != Mode::Ask {
                schemas.push(registry::delegation_schema("delegate_task"));
            }
        }
        let local_model = is_local_endpoint(&role_llm.base_url);
        let llm = Llm::new(role_llm)?;
        Ok(Self {
            cfg: cfg.clone(),
            local_model,
            llm,
            tools,
            schemas,
            session,
            role,
            mode,
            ragent_root: cfg.ragent_root.clone(),
            depth: 0,
            call_stack: vec![role.as_str().to_string()],
            last_run_succeeded: false,
        })
    }

    pub fn delegated(&self, role: Role, mode: Mode, session: Session) -> Result<Agent> {
        validate_delegation(self.depth, &self.call_stack, role)?;
        ensure!(
            self.depth < self.cfg.orchestrator.max_delegation_depth,
            "Delegasyon sınırı doldu"
        );
        ensure!(!role.is_manager(), "Manager alt ajan olamaz");
        ensure!(
            self.mode != Mode::Ask || mode == Mode::Ask,
            "Ask modu salt-okunurdur"
        );
        let mut agent = Agent::new_role(self.cfg.clone(), session, role, mode)?;
        agent.depth = self.depth + 1;
        if agent.depth >= self.cfg.orchestrator.max_delegation_depth.min(2) {
            agent.schemas.truncate(agent.tools.len());
        }
        agent.call_stack = self
            .call_stack
            .iter()
            .cloned()
            .chain(std::iter::once(role.as_str().to_string()))
            .collect();
        Ok(agent)
    }

    fn system(&self) -> Message {
        let mut text = match self.role {
            Role::Manager => format!(
                "Sen Manager'sın. Kod yazma ve terminal araçların yok. Yalnızca .ragent ortak dosyalarını yazabilirsin. ask_agent ve delegate_task ile rol görevlendir; derinlik en fazla 2, A→B→A yasak. Dizin: {}. OS: {}.",
                self.cfg.cwd.display(),
                std::env::consts::OS
            ),
            Role::Planner => format!(
                "Sen Planner'sın. İşi parçalara ayır ve API sözleşmesi öner. Dizin: {}. OS: {}.",
                self.cfg.cwd.display(),
                std::env::consts::OS
            ),
            Role::Backend => format!(
                "Sen Backend ajanısın. Sunucu tarafını gerçekleştir. Dizin: {}. OS: {}.",
                self.cfg.cwd.display(),
                std::env::consts::OS
            ),
            Role::Frontend => format!(
                "Sen Frontend ajanısın. Arayüzü gerçekleştir. Dizin: {}. OS: {}.",
                self.cfg.cwd.display(),
                std::env::consts::OS
            ),
            Role::Tester => format!(
                "Sen Tester'sın. Test ve Playwright doğrulaması yap. Dizin: {}. OS: {}.",
                self.cfg.cwd.display(),
                std::env::consts::OS
            ),
            Role::Docs => format!(
                "Sen Docs ajanısın. Dokümantasyonu güncelle. Dizin: {}. OS: {}.",
                self.cfg.cwd.display(),
                std::env::consts::OS
            ),
            Role::General => format!(
                "Sen General ajanısın. Küçük düzeltmeleri gerçekleştir. Dizin: {}. OS: {}.",
                self.cfg.cwd.display(),
                std::env::consts::OS
            ),
        };
        if self.mode == Mode::Ask {
            text.push_str(" Salt-okunur mod: yazma ve terminal araçlarını kullanma.");
        }
        if self.cfg.llm.tool_mode == "json" {
            let names = self
                .schemas
                .iter()
                .filter_map(|schema| schema["function"]["name"].as_str())
                .collect::<Vec<_>>()
                .join(",");
            text.push_str(&format!(
                " Araç için sadece {{\"t\":\"read\",\"a\":{{\"path\":\"x\"}}}} biçiminde JSON, aksi halde düz metin yaz. Araçlar: {names}. Sonuçlar <r> içinde."
            ));
        }
        Message::system(text)
    }

    async fn call(&self, name: &str, args: Value, ctx: &Ctx, ui: &Ui) -> Result<String> {
        ensure!(
            self.schemas.iter().any(|s| s["function"]["name"] == name),
            "Bilinmeyen araç"
        );
        ensure!(args.is_object(), "Geçersiz araç parametreleri");
        if needs_approval_ctx(name, &args, &self.cfg.role_permissions(self.role), ctx)? {
            ensure!(ui.confirm(name, &args).await, "Kullanıcı reddetti");
        }
        ui.tool_line(name);
        if matches!(name, "ask_agent" | "delegate_task") {
            let role = Role::parse(args["role"].as_str().context("role gerekli")?)?;
            let task = args["task"].as_str().context("task gerekli")?;
            let mode = if name == "ask_agent" {
                Mode::Ask
            } else {
                Mode::Code
            };
            let mut child = self.delegated(role, mode, Session::new(&self.cfg.cwd)?)?;
            Box::pin(child.turn(task, ui, &ctx.cancel)).await?;
            return Ok(child.answer()?.chars().take(6000).collect());
        }
        let tool = registry::find(&self.tools, name).context("Bilinmeyen araç")?;
        tool.call(args, ctx).await
    }

    pub fn answer(&self) -> Result<&str> {
        self.session
            .messages
            .last()
            .and_then(|m| m.content.as_deref())
            .context("Ajan yanıtı yok")
    }

    pub async fn turn(&mut self, prompt: &str, ui: &Ui, cancel: &CancellationToken) -> Result<()> {
        let prompt = prompt.trim();
        ensure!(!prompt.is_empty(), "Boş mesaj gönderilemez");
        let mut ctx = Ctx::new(
            self.cfg.cwd.clone(),
            self.ragent_root.clone(),
            self.role,
            self.mode,
            if cfg!(windows) {
                self.cfg.shell.windows.clone()
            } else {
                "bash".into()
            },
            cancel.clone(),
        );
        ctx.depth = self.depth;
        ctx.indexing = self.cfg.indexing.clone();
        ctx.call_stack = self.call_stack.clone();
        let mut messages = self.session.messages.clone();
        let mut start = messages.len();
        if messages.is_empty() {
            messages.push(self.system());
        } else if messages[0].role == "system" {
            messages[0] = self.system();
        } else {
            messages.insert(0, self.system());
            start += 1;
        }
        messages.push(Message::user(prompt));
        let (command, argument) = prompt
            .split_once(char::is_whitespace)
            .unwrap_or((prompt, ""));
        let shortcut = match command {
            "/index" => Some(("index", json!({}))),
            "/search" => Some(("search", json!({"query":argument.trim()}))),
            "/search_code" => Some(("search_code", json!({"query":argument.trim()}))),
            "/browser" => Some(("browser", json!({"url":argument.trim()}))),
            "/proje" => Some(("info", json!({"topic":"project"}))),
            "/git" => Some(("info", json!({"topic":"git"}))),
            "/dosyalar" => Some(("ls", json!({"path":".","depth":2}))),
            _ => None,
        };
        if let Some((name, args)) = shortcut {
            let result = if name == "index" {
                ensure!(
                    self.mode != Mode::Ask && !self.role.is_manager(),
                    "İndeksleme bu modda kapalı"
                );
                ui.tool_line("index");
                index(&ctx, None).await?
            } else {
                self.call(name, args, &ctx, ui).await?
            };
            ui.assistant_delta(&result);
            ui.newline();
            messages.push(Message::assistant(Some(result), None));
        } else {
            self.complete(&mut messages, &ctx, ui).await?;
        }
        for message in &messages[start..] {
            self.session.append(message)?;
        }
        self.session.messages = messages;
        Ok(())
    }

    async fn complete(&mut self, messages: &mut Vec<Message>, ctx: &Ctx, ui: &Ui) -> Result<()> {
        self.last_run_succeeded = false;
        let fallback_mode = self.cfg.llm.tool_mode == "json";
        let schemas = (!fallback_mode).then_some(self.schemas.as_slice());
        let mut previous = None;
        let mut repeats = 0;
        for _ in 0..self.cfg.agent.max_steps {
            let permit = if self.local_model {
                Some(tokio::select! {
                    permit = LOCAL_MODEL.acquire() => permit?,
                    _ = ctx.cancel.cancelled() => bail!("İptal edildi"),
                })
            } else {
                None
            };
            let mut response = self
                .llm
                .chat(
                    messages,
                    schemas,
                    |s| {
                        if !fallback_mode {
                            ui.assistant_delta(s);
                        }
                    },
                    &ctx.cancel,
                )
                .await?;
            drop(permit);
            if let Some(usage) = response.usage {
                ui.metrics(&format!(
                    "Girdi: {} | Çıktı: {} token",
                    usage.prompt_tokens, usage.completion_tokens
                ));
            }
            if fallback_mode {
                if let Some(call) = fallback::parse_tool_call(&response.content) {
                    response.tool_calls =
                        vec![ToolCall::new("json", call.name, call.args.to_string())];
                } else {
                    ui.assistant_delta(&response.content);
                }
            }
            let calls = response.tool_calls;
            ensure!(
                !calls.is_empty() || !response.content.trim().is_empty(),
                "Model boş yanıt verdi"
            );
            if !response.content.is_empty() {
                ui.newline();
            }
            messages.push(Message::assistant(
                Some(response.content),
                (!fallback_mode && !calls.is_empty()).then(|| calls.clone()),
            ));
            if calls.is_empty() {
                return Ok(());
            }
            for call in calls {
                let name = &call.function.name;
                if previous.as_ref() == Some(&call.function) {
                    repeats += 1;
                } else {
                    repeats = 0;
                }
                ensure!(repeats < 2, "Aynı araç çağrısı üç kez tekrarlandı");
                let result = match serde_json::from_str(&call.function.arguments) {
                    Ok(args) => self
                        .call(name, args, ctx, ui)
                        .await
                        .unwrap_or_else(|e| format!("err: {e}")),
                    Err(_) => "err: geçersiz JSON".into(),
                };
                if name == "run" {
                    self.last_run_succeeded =
                        !result.starts_with("err:") && result.ends_with("\nexit: 0");
                }
                messages.push(if fallback_mode {
                    Message::user(format!("<r>{result}</r>"))
                } else {
                    Message::tool(call.id, name, result)
                });
                previous = Some(call.function);
            }
        }
        bail!("Adım sınırına ulaşıldı")
    }
}
