use anyhow::{Context, Result};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use fox::{
    agent::Agent,
    config::{Config, LlmConfig},
    llm::Llm,
    session::Session,
    ui::Ui,
};
use serde_json::{json, Value};
use std::{net::Ipv4Addr, sync::Arc};
use tokio::sync::{mpsc, Mutex};
use tokio_util::sync::CancellationToken;

struct App {
    cfg: Config,
    active: Mutex<()>,
}

pub async fn serve(cfg: Config) -> Result<()> {
    let port = cfg.gui.port;
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .with_context(|| format!("127.0.0.1:{port} açılamadı. Farklı bir --port belirtin."))?;
    let port = listener.local_addr()?.port();
    let app = Arc::new(App {
        cfg,
        active: Mutex::new(()),
    });
    let router = Router::new()
        .route("/", get(|| async { Html(include_str!("web/index.html")) }))
        .route("/api/status", get(status))
        .route("/api/models", post(models))
        .route("/api/sessions", get(history))
        .route("/api/chat", get(chat))
        .layer(middleware::from_fn_with_state(port, local_only))
        .with_state(app);
    println!("Fox GUI ve API: http://127.0.0.1:{port}");
    axum::serve(listener, router).await?;
    Ok(())
}

// Reject foreign browser origins and DNS rebinding, including WebSocket upgrades.
async fn local_only(State(port): State<u16>, req: axum::extract::Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    if (host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}"))
        || headers
            .get(header::ORIGIN)
            .is_some_and(|v| v != format!("http://{host}").as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut res = next.run(req).await;
    res.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, "frame-ancestors vscode-webview: https://*.vscode-cdn.net; base-uri 'none'; form-action 'none'".parse().unwrap());
    res
}

async fn status(State(app): State<Arc<App>>) -> Json<Value> {
    let cfg = &app.cfg;
    Json(
        json!({"app":"ragent", "workspacePath":cfg.cwd, "provider":cfg.llm.provider, "model":cfg.llm.model,"endpoint":cfg.llm.base_url,
        "workspace":cfg.cwd.file_name().unwrap_or(cfg.cwd.as_os_str()).to_string_lossy(),"write":cfg.permissions.write,"exec":cfg.permissions.exec}),
    )
}

fn selection(cfg: &LlmConfig, input: &Value) -> Result<LlmConfig> {
    let provider = input["provider"].as_str().unwrap_or(&cfg.provider);
    let default_url = if provider == cfg.provider {
        &cfg.base_url
    } else {
        ""
    };
    cfg.select(
        provider,
        input["endpoint"].as_str().unwrap_or(default_url),
        input["model"].as_str().unwrap_or(&cfg.model),
        input["key"].as_str().unwrap_or_default(),
    )
}

async fn models(State(app): State<Arc<App>>, Json(input): Json<Value>) -> Response {
    let result = async { Llm::new(selection(&app.cfg.llm, &input)?)?.models().await }.await;
    match result {
        Ok(models) => Json(json!({"models":models})).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":error.to_string()})),
        )
            .into_response(),
    }
}

fn visible(session: &Session) -> Vec<Value> {
    session
        .messages
        .iter()
        .filter_map(|msg| {
            let text = msg.content.as_deref()?;
            if text.is_empty()
                || !matches!(msg.role.as_str(), "assistant" | "user")
                || text.starts_with("<r>")
            {
                return None;
            }
            Some(json!({"role":msg.role,"text":text}))
        })
        .collect()
}

async fn history(State(app): State<Arc<App>>) -> Result<Json<Value>, StatusCode> {
    let cwd = &app.cfg.cwd;
    let ids = Session::list(cwd).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut rows = vec![];
    for id in ids.iter().rev().take(50) {
        if let Ok(session) = Session::load(cwd, id) {
            if let Some(text) = session
                .messages
                .iter()
                .find(|m| m.role == "user")
                .and_then(|m| m.content.as_ref())
            {
                rows.push(json!({"id":id, "title":text.chars().take(90).collect::<String>()}));
            }
        }
    }
    Ok(Json(json!(rows)))
}

async fn chat(ws: WebSocketUpgrade, headers: HeaderMap, State(app): State<Arc<App>>) -> Response {
    if !headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(65536)
        .on_upgrade(move |socket| async move {
            let _ = conversation(socket, app).await;
        })
}

async fn send(socket: &mut WebSocket, value: Value) -> Result<()> {
    socket.send(Message::Text(value.to_string())).await?;
    Ok(())
}

async fn conversation(mut socket: WebSocket, app: Arc<App>) -> Result<()> {
    let mut id: Option<String> = None;
    while let Some(Ok(Message::Text(input))) = socket.recv().await {
        let request: Value = serde_json::from_str(&input)?;
        if request.get("cancel").is_some() {
            continue;
        }
        let Ok(_guard) = app.active.try_lock() else {
            send(
                &mut socket,
                json!({"error":"Başka bir görev çalışıyor. Bitince yeniden deneyin."}),
            )
            .await?;
            continue;
        };
        let mut cfg = app.cfg.clone();
        cfg.llm = match selection(&cfg.llm, &request) {
            Ok(selection) => selection,
            Err(error) => {
                send(&mut socket, json!({"error":error.to_string()})).await?;
                continue;
            }
        };
        let selected = request["resume"].as_str().or(id.as_deref());
        let session = match selected {
            Some(id) => Session::load(&cfg.cwd, id),
            None => Session::new(&cfg.cwd),
        };
        let Ok(session) = session else {
            send(
                &mut socket,
                json!({"error":"Oturum açılamadı. Yeni sohbet başlatın."}),
            )
            .await?;
            continue;
        };
        if request["resume"].is_string() {
            id = Some(session.id.clone());
            send(&mut socket, json!({"history":visible(&session)})).await?;
            continue;
        }
        let prompt = request["prompt"].as_str().context("Görev gerekli")?;
        let mut agent = Agent::new(cfg, session)?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ui = Ui {
            stats: false,
            web: Some(tx),
        };
        let cancel = CancellationToken::new();
        let result = {
            let turn = agent.turn(prompt, &ui, &cancel);
            tokio::pin!(turn);
            let mut pending: Option<tokio::sync::oneshot::Sender<bool>> = None;
            loop {
                tokio::select! {
                    msg = socket.recv() => {
                        let Some(Ok(Message::Text(msg))) = msg else { return Ok(()); };
                        let response: Value = serde_json::from_str(&msg)?;
                        if response["cancel"] == true {
                            cancel.cancel();
                            break Err(anyhow::anyhow!("Durduruldu"));
                        }
                        if let (Some(allow), Some(reply)) = (response["allow"].as_bool(), pending.take()) {
                            let _ = reply.send(allow);
                        }
                    }
                    Some((event, reply)) = rx.recv() => {
                        if reply.is_some() { pending = reply; }
                        send(&mut socket, event).await?;
                    }
                    result = &mut turn => break result,
                }
            }
        };
        while let Ok((event, _)) = rx.try_recv() {
            send(&mut socket, event).await?;
        }
        match result {
            Ok(()) => {
                id = Some(agent.session.id);
                send(&mut socket, json!({"done":true})).await?;
            }
            Err(error) => {
                let message = match error.to_string().as_str() {
                    "baglanti hatasi" => {
                        "Sağlayıcıya bağlanılamadı. API adresini ve bağlantını kontrol et."
                            .to_owned()
                    }
                    _ => error.to_string(),
                };
                send(&mut socket, json!({"error":message})).await?;
            }
        }
    }
    Ok(())
}
