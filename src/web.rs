use anyhow::{Context, Result};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use fox::{
    agent::Agent,
    config::{Config, LlmConfig},
    llm::Llm,
    orchestrator,
    session::Session,
    ui::Ui,
    workspace,
};
use ring::{rand::SecureRandom, rand::SystemRandom};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, Mutex};
use tokio_util::sync::CancellationToken;

struct App {
    cfg: Config,
    port: u16,
    active: Mutex<()>,
    sessions: Arc<Mutex<HashMap<String, Instant>>>,
}

pub async fn serve(mut cfg: Config) -> Result<()> {
    workspace::ensure_layout(&cfg.ragent_root)?;
    ensure_gui_auth(&mut cfg)?;
    let host = cfg.gui.host.clone();
    let port = cfg.gui.port;
    let ip: IpAddr = host.parse().context("Geçersiz GUI adresi")?;
    let listener = tokio::net::TcpListener::bind((ip, port))
        .await
        .with_context(|| format!("{host}:{port} açılamadı. Farklı bir --host/--port belirtin."))?;
    let port = listener.local_addr()?.port();
    let sessions = Arc::new(Mutex::new(HashMap::new()));
    let app = Arc::new(App {
        cfg,
        port,
        active: Mutex::new(()),
        sessions,
    });
    let router = Router::new()
        .route("/", get(index))
        .route("/api/login", post(login))
        .route("/api/status", get(status))
        .route("/api/models", post(models))
        .route("/api/sessions", get(history))
        .route("/api/chat", get(chat))
        .with_state(app);
    println!("Fox GUI ve API: http://{host}:{port}");
    axum::serve(listener, router).await?;
    Ok(())
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn ensure_gui_auth(cfg: &mut Config) -> Result<()> {
    if is_loopback(&cfg.gui.host) && cfg.gui.password.is_empty() {
        return Ok(());
    }
    if !cfg.gui.password.is_empty() {
        return Ok(());
    }
    let home = std::env::home_dir()
        .context("Kullanıcı dizini bulunamadı")?
        .join(".ragent");
    std::fs::create_dir_all(&home)?;
    let file = home.join("gui-password");
    if file.is_file() {
        let saved = std::fs::read_to_string(&file)?;
        if !saved.trim().is_empty() {
            cfg.gui.password = saved.trim().to_owned();
            return Ok(());
        }
    }
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Güvenli rastgele sayı üretilemedi"))?;
    let password = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write as _;
    options.open(&file)?.write_all(password.as_bytes())?;
    cfg.gui.password = password;
    println!("Harici GUI parolası: {}", file.display());
    Ok(())
}

fn secret_eq(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Oturum anahtarı üretilemedi"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())?;
    cookie.split(';').find_map(|part| {
        part.trim()
            .strip_prefix("ragent_session=")
            .map(str::to_owned)
    })
}

async fn authorized_headers(headers: &HeaderMap, app: &App) -> bool {
    if app.cfg.gui.password.is_empty() {
        return true;
    }
    if let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
    {
        if secret_eq(token, &app.cfg.gui.password) {
            return true;
        }
    }
    let Some(token) = cookie_token(headers) else {
        return false;
    };
    app.sessions
        .lock()
        .await
        .get(&token)
        .is_some_and(|expiry| *expiry > Instant::now())
}

async fn authorize(headers: &HeaderMap, app: &App) -> Result<(), Response> {
    if !authorized_headers(headers, app).await {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Giriş gerekli"})),
        )
            .into_response());
    }
    check_origin(headers, app).map_err(IntoResponse::into_response)
}

fn check_origin(headers: &HeaderMap, app: &App) -> Result<(), StatusCode> {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    if origin.is_some_and(|origin| {
        origin != format!("http://{host}") && origin != format!("https://{host}")
    }) {
        return Err(StatusCode::FORBIDDEN);
    }
    if is_loopback(&app.cfg.gui.host)
        && host != format!("127.0.0.1:{}", app.port)
        && host != format!("localhost:{}", app.port)
        && host != format!("[::1]:{}", app.port)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

async fn index(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authorized_headers(&headers, &app).await {
        return Html(include_str!("web/login.html")).into_response();
    }
    if let Err(response) = authorize(&headers, &app).await {
        return response;
    }
    let mut response = Html(include_str!("web/index.html")).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        "frame-ancestors vscode-webview: https://*.vscode-cdn.net; base-uri 'none'; form-action 'none'"
            .parse()
            .unwrap(),
    );
    response
}

async fn login(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if let Err(code) = check_origin(&headers, &app) {
        return code.into_response();
    }
    let password = input["password"].as_str().unwrap_or_default();
    if app.cfg.gui.password.is_empty() || !secret_eq(password, &app.cfg.gui.password) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Parola hatalı"})),
        )
            .into_response();
    }
    let token = match random_token() {
        Ok(token) => token,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
                .into_response()
        }
    };
    let mut sessions = app.sessions.lock().await;
    sessions.retain(|_, expiry| *expiry > Instant::now());
    sessions.insert(
        token.clone(),
        Instant::now() + Duration::from_secs(8 * 60 * 60),
    );
    let secure = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        == Some("https");
    let cookie = format!(
        "ragent_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=28800{}",
        if secure { "; Secure" } else { "" }
    );
    let mut response = Json(json!({"ok": true})).into_response();
    if let Ok(value) = axum::http::HeaderValue::from_str(&cookie) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

async fn status(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> std::result::Result<Json<Value>, Response> {
    authorize(&headers, &app).await?;
    let cfg = &app.cfg;
    Ok(Json(
        json!({"app":"ragent", "workspacePath":cfg.cwd, "provider":cfg.llm.provider, "model":cfg.llm.model,"endpoint":cfg.llm.base_url,
        "workspace":cfg.cwd.file_name().unwrap_or(cfg.cwd.as_os_str()).to_string_lossy(),"write":cfg.permissions.write,"exec":cfg.permissions.exec}),
    ))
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

async fn models(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if let Err(response) = authorize(&headers, &app).await {
        return response;
    }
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

async fn history(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> std::result::Result<Json<Value>, Response> {
    authorize(&headers, &app).await?;
    let cwd = &app.cfg.cwd;
    let ids = Session::list(cwd).map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Oturumlar okunamadı"})),
        )
            .into_response()
    })?;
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
    if let Err(response) = authorize(&headers, &app).await {
        return response;
    }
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ui = Ui {
            stats: false,
            web: Some(tx),
            ..Default::default()
        };
        let cancel = CancellationToken::new();
        let result = {
            let turn = async {
                if let Some((mode, task, role)) = crate::prompted_mode(prompt) {
                    return orchestrator::run(&cfg, &task, mode, role, &ui, &cancel).await;
                }
                let mut agent = Agent::new(cfg, session)?;
                agent.turn(prompt, &ui, &cancel).await?;
                Ok(agent.session.id)
            };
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
            Ok(session_id) => {
                id = Some(session_id);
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
