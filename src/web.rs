use anyhow::{Context, Result};
use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use axum::{
    extract::{
        connect_info::ConnectInfo,
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, Query, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use ragent::{
    agent::Agent,
    config::{Config, LlmConfig},
    llm::Llm,
    orchestrator,
    roles::Mode,
    session::Session,
    ui::Ui,
    workspace,
};
use ring::{rand::SecureRandom, rand::SystemRandom};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr},
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};
use tokio_util::sync::CancellationToken;

const SESSION_TTL: Duration = Duration::from_secs(8 * 60 * 60);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const RATE_MAX_FAILS: u32 = 20;
const RATE_LOCK: Duration = Duration::from_secs(15 * 60);
const DIFF_LIMIT: usize = 200_000;
const LOCAL_SHORTCUTS: &[&str] = &[
    "/index",
    "/search",
    "/search_code",
    "/browser",
    "/proje",
    "/git",
    "/dosyalar",
];

struct Rate {
    fails: u32,
    window: Instant,
    until: Option<Instant>,
}

struct App {
    cfg: Mutex<Config>,
    bind_host: String,
    port: u16,
    sessions: Mutex<HashMap<String, Instant>>,
    password_hash: RwLock<Option<String>>,
    env_hash: Option<String>,
    origins: Vec<String>,
    secure_cookie: bool,
    projects: Vec<PathBuf>,
    limits: Mutex<HashMap<IpAddr, Rate>>,
}

pub async fn serve(mut cfg: Config) -> Result<()> {
    workspace::ensure_layout(&cfg.ragent_root)?;
    let bind_host = cfg.gui.host.clone();
    let port = cfg.gui.port;
    let ip: IpAddr = bind_host.parse().context("Geçersiz GUI adresi")?;
    let listener = tokio::net::TcpListener::bind((ip, port))
        .await
        .with_context(|| {
            format!("{bind_host}:{port} açılamadı. Farklı bir --host/--port belirtin.")
        })?;
    let port = listener.local_addr()?.port();
    let (password_hash, env_hash) = load_auth(&mut cfg)?;
    let origins: Vec<String> = std::env::var("RAGENT_GUI_ORIGIN")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect();
    let secure_cookie = origins.iter().any(|origin| origin.starts_with("https://"));
    let projects = project_allowlist(&cfg);
    let app = Arc::new(App {
        cfg: Mutex::new(cfg),
        bind_host: bind_host.clone(),
        port,
        sessions: Mutex::new(HashMap::new()),
        password_hash: RwLock::new(password_hash),
        env_hash,
        origins,
        secure_cookie,
        projects,
        limits: Mutex::new(HashMap::new()),
    });
    let router = Router::new()
        .route("/", get(index))
        .route("/api/login", post(login))
        .route("/api/setup", post(setup))
        .route("/api/status", get(status))
        .route("/api/models", post(models))
        .route("/api/projects", get(project_list))
        .route("/api/sessions", get(history))
        .route("/api/sessions/:id", get(session_detail))
        .route("/api/settings", get(get_settings).post(post_settings))
        .route("/api/index", post(index_manage))
        .route("/api/diff", get(diff))
        .route("/api/chat", get(chat))
        .with_state(app);
    println!("Ragent GUI ve API: http://{bind_host}:{port}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| anyhow::anyhow!("Parola hash'i üretilemedi"))
}

fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).ok().is_some_and(|parsed| {
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
}

fn password_file() -> Result<PathBuf> {
    let home = std::env::home_dir().context("Kullanıcı dizini bulunamadı")?;
    let dir = home.join(".ragent");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join("gui-password"))
}

/// Parola kaynakları: RAGENT_GUI_PASSWORD (ortam) ve ~/.ragent/gui-password (argon2 hash).
/// Parola asla loglanmaz; kurulum yapılmadıysa arayüz formu veya ortam değişkeni önerilir.
fn load_auth(cfg: &mut Config) -> Result<(Option<String>, Option<String>)> {
    let file = password_file()?;
    let stored = std::fs::read_to_string(&file)
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| text.starts_with("$argon2"));
    let env_hash = if cfg.gui.password.is_empty() {
        None
    } else {
        Some(hash_password(&cfg.gui.password)?)
    };
    if stored.is_none() && env_hash.is_none() {
        eprintln!(
            "GUI parolası ayarlanmadı. Arayüzdeki kurulum formunu kullanın veya \
             RAGENT_GUI_PASSWORD ortam değişkenini ayarlayın."
        );
    }
    Ok((stored, env_hash))
}

fn project_allowlist(cfg: &Config) -> Vec<PathBuf> {
    let mut projects = vec![cfg.cwd.clone()];
    if let Ok(list) = std::env::var("RAGENT_PROJECTS") {
        for entry in std::env::split_paths(&list) {
            if entry.is_dir() {
                if let Ok(path) = entry.canonicalize() {
                    projects.push(path);
                }
            }
        }
    }
    projects.sort();
    projects.dedup();
    if let Some(i) = projects.iter().position(|path| path == &cfg.cwd) {
        projects.swap(0, i);
    }
    projects
}

async fn project_cfg(app: &App, project: Option<&String>) -> Result<Config> {
    let mut cfg = app.cfg.lock().await.clone();
    if let Some(value) = project {
        let path = FsPath::new(value);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cfg.cwd.join(path)
        };
        let canonical = absolute.canonicalize().context("Proje dizini bulunamadı")?;
        anyhow::ensure!(
            app.projects.iter().any(|known| known == &canonical),
            "Proje izin listesinde değil"
        );
        cfg.cwd = canonical.clone();
        cfg.ragent_root = workspace::resolve_ragent_root(&canonical)?;
        workspace::ensure_layout(&cfg.ragent_root)?;
    }
    cfg.reload_project()?;
    Ok(cfg)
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

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_owned)
}

fn random_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Oturum anahtarı üretilemedi"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

async fn verify_credential(app: &App, password: &str) -> bool {
    let candidates = [app.password_hash.read().await.clone(), app.env_hash.clone()];
    candidates
        .into_iter()
        .flatten()
        .any(|hash| verify_password(password, &hash))
}

async fn authorized(app: &App, headers: &HeaderMap) -> bool {
    let now = Instant::now();
    if let Some(token) = bearer_token(headers) {
        {
            let mut sessions = app.sessions.lock().await;
            if let Some(expiry) = sessions.get(&token) {
                if *expiry > now {
                    sessions.insert(token, now + SESSION_TTL);
                    return true;
                }
            }
        }
        return verify_credential(app, &token).await;
    }
    let Some(token) = cookie_token(headers) else {
        return false;
    };
    let mut sessions = app.sessions.lock().await;
    match sessions.get(&token) {
        Some(expiry) if *expiry > now => {
            sessions.insert(token, now + SESSION_TTL);
            true
        }
        _ => false,
    }
}

fn check_origin(headers: &HeaderMap, app: &App) -> std::result::Result<(), StatusCode> {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        let allowed = origin == format!("http://{host}")
            || origin == format!("https://{host}")
            || app.origins.iter().any(|known| known == origin);
        if !allowed {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if app.origins.is_empty()
        && is_loopback(&app.bind_host)
        && host != format!("127.0.0.1:{}", app.port)
        && host != format!("localhost:{}", app.port)
        && host != format!("[::1]:{}", app.port)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

async fn rate_locked(app: &App, ip: IpAddr) -> bool {
    let now = Instant::now();
    let mut limits = app.limits.lock().await;
    limits.retain(|_, rate| {
        rate.until.is_none_or(|until| until > now)
            && now.duration_since(rate.window) < RATE_WINDOW * 60
    });
    limits
        .get(&ip)
        .is_some_and(|rate| rate.until.is_some_and(|until| until > now))
}

async fn rate_hit(app: &App, ip: IpAddr) {
    let now = Instant::now();
    let mut limits = app.limits.lock().await;
    let rate = limits.entry(ip).or_insert(Rate {
        fails: 0,
        window: now,
        until: None,
    });
    if now.duration_since(rate.window) > RATE_WINDOW {
        rate.fails = 0;
        rate.window = now;
    }
    rate.fails += 1;
    if rate.fails >= RATE_MAX_FAILS {
        rate.until = Some(now + RATE_LOCK);
    }
}

async fn rate_reset(app: &App, ip: IpAddr) {
    app.limits.lock().await.remove(&ip);
}

async fn guard(app: &App, ip: IpAddr, headers: &HeaderMap) -> std::result::Result<(), Response> {
    if rate_locked(app, ip).await {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Çok fazla başarısız deneme. Kısa süre sonra tekrar deneyin."})),
        )
            .into_response());
    }
    check_origin(headers, app).map_err(IntoResponse::into_response)?;
    if authorized(app, headers).await {
        return Ok(());
    }
    rate_hit(app, ip).await;
    Err((
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": "Giriş gerekli"})),
    )
        .into_response())
}

fn error_response(status: StatusCode, error: anyhow::Error) -> Response {
    (status, Json(json!({"error": error.to_string()}))).into_response()
}

async fn index(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&app, &headers).await {
        let mut response = Html(include_str!("web/login.html")).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
        return response;
    }
    if let Err(response) = guard(&app, addr.ip(), &headers).await {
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

fn session_cookie(app: &App, token: &str) -> String {
    format!(
        "ragent_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{}",
        SESSION_TTL.as_secs(),
        if app.secure_cookie { "; Secure" } else { "" }
    )
}

async fn setup(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if rate_locked(&app, addr.ip()).await {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Çok fazla deneme. Kısa süre sonra tekrar deneyin."})),
        )
            .into_response();
    }
    if let Err(code) = check_origin(&headers, &app) {
        return code.into_response();
    }
    if !is_loopback(&app.bind_host) {
        return (
            StatusCode::FORBIDDEN,
            Json(
                json!({"error": "Kurulum yalnızca yerel (loopback) yayında yapılabilir. \
                              RAGENT_GUI_PASSWORD ortam değişkenini kullanın."}),
            ),
        )
            .into_response();
    }
    if app.password_hash.read().await.is_some() {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error": "Parola zaten ayarlı. Giriş yapın."})),
        )
            .into_response();
    }
    let password = input["password"].as_str().unwrap_or_default();
    if password.chars().count() < 8 {
        rate_hit(&app, addr.ip()).await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Parola en az 8 karakter olmalı"})),
        )
            .into_response();
    }
    let hash = match hash_password(password) {
        Ok(hash) => hash,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let file = match password_file() {
        Ok(file) => file,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write as _;
    if let Err(error) = options
        .open(&file)
        .and_then(|mut file| file.write_all(hash.as_bytes()))
    {
        return error_response(StatusCode::INTERNAL_SERVER_ERROR, anyhow::Error::new(error));
    }
    *app.password_hash.write().await = Some(hash);
    let token = match random_token() {
        Ok(token) => token,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    app.sessions
        .lock()
        .await
        .insert(token.clone(), Instant::now() + SESSION_TTL);
    let mut response = Json(json!({
        "ok": true,
        "advice": "Parola ~/.ragent/gui-password dosyasına hash'lendi. Sunucu başlatmada parolayı \
                   taşımak için RAGENT_GUI_PASSWORD ortam değişkenini kullanın."
    }))
    .into_response();
    if let Ok(value) = axum::http::HeaderValue::from_str(&session_cookie(&app, &token)) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

async fn login(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if rate_locked(&app, addr.ip()).await {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Çok fazla başarısız deneme. Kısa süre sonra tekrar deneyin."})),
        )
            .into_response();
    }
    if let Err(code) = check_origin(&headers, &app) {
        return code.into_response();
    }
    if app.password_hash.read().await.is_none() && app.env_hash.is_none() {
        return (
            StatusCode::PRECONDITION_FAILED,
            Json(json!({"error": "Önce parola kurulumu gerekli", "setup": true})),
        )
            .into_response();
    }
    let password = input["password"].as_str().unwrap_or_default();
    if !verify_credential(&app, password).await {
        rate_hit(&app, addr.ip()).await;
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Parola hatalı"})),
        )
            .into_response();
    }
    rate_reset(&app, addr.ip()).await;
    let token = match random_token() {
        Ok(token) => token,
        Err(error) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    {
        let mut sessions = app.sessions.lock().await;
        sessions.retain(|_, expiry| *expiry > Instant::now());
        sessions.insert(token.clone(), Instant::now() + SESSION_TTL);
    }
    let mut response = Json(json!({"ok": true})).into_response();
    if let Ok(value) = axum::http::HeaderValue::from_str(&session_cookie(&app, &token)) {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

async fn status(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> std::result::Result<Json<Value>, Response> {
    guard(&app, addr.ip(), &headers).await?;
    let cfg = app.cfg.lock().await.clone();
    Ok(Json(
        json!({"app":"ragent", "workspacePath":cfg.cwd, "provider":cfg.llm.provider, "model":cfg.llm.model,"endpoint":cfg.llm.base_url,
        "workspace":cfg.cwd.file_name().unwrap_or(cfg.cwd.as_os_str()).to_string_lossy(),"write":cfg.permissions.write,"exec":cfg.permissions.exec}),
    ))
}

async fn project_list(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> std::result::Result<Json<Value>, Response> {
    guard(&app, addr.ip(), &headers).await?;
    let projects: Vec<String> = app
        .projects
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    Ok(Json(json!({"projects": projects})))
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
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if let Err(response) = guard(&app, addr.ip(), &headers).await {
        return response;
    }
    let cfg = app.cfg.lock().await.clone();
    let result = async { Llm::new(selection(&cfg.llm, &input)?)?.models().await }.await;
    match result {
        Ok(models) => Json(json!({"models":models})).into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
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
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> std::result::Result<Json<Value>, Response> {
    guard(&app, addr.ip(), &headers).await?;
    let cfg = match project_cfg(&app, params.get("project")).await {
        Ok(cfg) => cfg,
        Err(error) => return Err(error_response(StatusCode::BAD_REQUEST, error)),
    };
    let ids = Session::list(&cfg.cwd).map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Oturumlar okunamadı"})),
        )
            .into_response()
    })?;
    let mut rows = vec![];
    for id in ids.iter().rev().take(50) {
        if let Ok(session) = Session::load(&cfg.cwd, id) {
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

async fn session_detail(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> std::result::Result<Json<Value>, Response> {
    guard(&app, addr.ip(), &headers).await?;
    let valid = !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !valid {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            anyhow::anyhow!("Geçersiz oturum kimliği"),
        ));
    }
    let cfg = match project_cfg(&app, params.get("project")).await {
        Ok(cfg) => cfg,
        Err(error) => return Err(error_response(StatusCode::BAD_REQUEST, error)),
    };
    let session = Session::load(&cfg.cwd, &id)
        .map_err(|_| error_response(StatusCode::NOT_FOUND, anyhow::anyhow!("Oturum bulunamadı")))?;
    Ok(Json(
        json!({"id": session.id, "messages": visible(&session)}),
    ))
}

async fn get_settings(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> std::result::Result<Json<Value>, Response> {
    guard(&app, addr.ip(), &headers).await?;
    let cfg = match project_cfg(&app, params.get("project")).await {
        Ok(cfg) => cfg,
        Err(error) => return Err(error_response(StatusCode::BAD_REQUEST, error)),
    };
    Ok(Json(json!({
        "roles": cfg.role_settings,
        "index": {"paths": cfg.indexing.paths, "exclude": cfg.indexing.exclude}
    })))
}

async fn post_settings(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    Json(input): Json<Value>,
) -> Response {
    if let Err(response) = guard(&app, addr.ip(), &headers).await {
        return response;
    }
    let result = async {
        let mut cfg = project_cfg(&app, params.get("project")).await?;
        let path = cfg.ragent_root.join(".ragent/config.json");
        let mut value: Value = if path.is_file() {
            serde_json::from_str(&std::fs::read_to_string(&path)?)
                .context("Geçersiz .ragent/config.json")?
        } else {
            json!({})
        };
        if let Some(roles) = input.get("roles") {
            anyhow::ensure!(roles.is_object(), "roles bir nesne olmalı");
            value["roles"] = roles.clone();
        }
        if let Some(index) = input.get("index") {
            anyhow::ensure!(index.is_object(), "index bir nesne olmalı");
            if !value.get("index").is_some_and(Value::is_object) {
                value["index"] = json!({});
            }
            if let Some(paths) = index.get("paths") {
                anyhow::ensure!(paths.is_array(), "index.paths bir dizi olmalı");
                value["index"]["paths"] = paths.clone();
            }
            if let Some(exclude) = index.get("exclude") {
                anyhow::ensure!(exclude.is_array(), "index.exclude bir dizi olmalı");
                value["index"]["exclude"] = exclude.clone();
            }
        }
        Config::validate_project(&value)?;
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().context("Geçersiz ayar dizini")?)?;
        serde_json::to_writer_pretty(&mut temp, &value)?;
        temp.as_file().sync_all()?;
        temp.persist(&path).context("config.json kaydedilemedi")?;
        cfg.reload_project()?;
        Ok::<(), anyhow::Error>(())
    }
    .await;
    match result {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn index_manage(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    Json(input): Json<Value>,
) -> Response {
    if let Err(response) = guard(&app, addr.ip(), &headers).await {
        return response;
    }
    let action = input["action"].as_str().unwrap_or_default();
    if !matches!(action, "preview" | "build" | "status" | "delete") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Geçersiz indeks işlemi"})),
        )
            .into_response();
    }
    let cfg = match project_cfg(&app, params.get("project")).await {
        Ok(cfg) => cfg,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    match ragent::tools::runtime::manage_index(&cfg, input).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn diff(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Err(response) = guard(&app, addr.ip(), &headers).await {
        return response;
    }
    let cfg = match project_cfg(&app, params.get("project")).await {
        Ok(cfg) => cfg,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let run = tokio::process::Command::new("git")
        .arg("-C")
        .arg(&cfg.cwd)
        .args(["--no-pager", "diff", "--no-color", "HEAD"])
        .output();
    let run = tokio::time::timeout(Duration::from_secs(15), run).await;
    match run {
        Ok(Ok(output)) if output.status.success() => {
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            if text.len() > DIFF_LIMIT {
                text.truncate(DIFF_LIMIT);
                text.push_str("\n... (diff sınırı aşıldı, kısaltıldı)");
            }
            Json(json!({"diff": text})).into_response()
        }
        Ok(Ok(_)) => {
            Json(json!({"diff": "", "error": "git diff başarısız (depo değil?)"})).into_response()
        }
        Ok(Err(error)) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, anyhow::Error::new(error))
        }
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({"error": "git diff zaman aşımına uğradı"})),
        )
            .into_response(),
    }
}

async fn chat(
    ws: WebSocketUpgrade,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    State(app): State<Arc<App>>,
) -> Response {
    if let Err(response) = guard(&app, addr.ip(), &headers).await {
        return response;
    }
    if !headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let project = params.get("project").cloned();
    if let Err(error) = project_cfg(&app, project.as_ref()).await {
        return error_response(StatusCode::BAD_REQUEST, error);
    }
    ws.max_message_size(65536)
        .on_upgrade(move |socket| async move {
            let _ = conversation(socket, app, project).await;
        })
}

async fn send(socket: &mut WebSocket, value: Value) -> Result<()> {
    socket.send(Message::Text(value.to_string())).await?;
    Ok(())
}

async fn conversation(mut socket: WebSocket, app: Arc<App>, project: Option<String>) -> Result<()> {
    let mut id: Option<String> = None;
    while let Some(Ok(Message::Text(input))) = socket.recv().await {
        let request: Value = serde_json::from_str(&input)?;
        if request.get("cancel").is_some() {
            continue;
        }
        let mut cfg = match project_cfg(&app, project.as_ref()).await {
            Ok(cfg) => cfg,
            Err(error) => {
                send(&mut socket, json!({"error":error.to_string()})).await?;
                continue;
            }
        };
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
        let prompt = request["prompt"]
            .as_str()
            .context("Görev gerekli")?
            .to_owned();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ui = Ui {
            stats: false,
            web: Some(tx),
            ..Default::default()
        };
        let cancel = CancellationToken::new();
        let result = {
            let turn = async {
                let command = prompt.split_whitespace().next().unwrap_or("");
                if let Some((mode, task, role)) = crate::prompted_mode(&prompt, &cfg) {
                    return orchestrator::run_session(
                        &cfg, &task, mode, role, &ui, &cancel, session,
                    )
                    .await;
                }
                if LOCAL_SHORTCUTS.contains(&command) {
                    let mut agent = Agent::new(cfg, session)?;
                    agent.turn(&prompt, &ui, &cancel).await?;
                    return Ok(agent.session.id);
                }
                orchestrator::run_session(&cfg, &prompt, Mode::Code, None, &ui, &cancel, session)
                    .await
            };
            tokio::pin!(turn);
            let mut pending: VecDeque<oneshot::Sender<bool>> = VecDeque::new();
            loop {
                tokio::select! {
                    msg = socket.recv() => {
                        let Some(Ok(Message::Text(msg))) = msg else { return Ok(()); };
                        let response: Value = serde_json::from_str(&msg)?;
                        if response["cancel"] == true {
                            cancel.cancel();
                            break Err(anyhow::anyhow!("Durduruldu"));
                        }
                        if let (Some(allow), Some(reply)) = (response["allow"].as_bool(), pending.pop_front()) {
                            let _ = reply.send(allow);
                        }
                    }
                    Some((event, reply)) = rx.recv() => {
                        if let Some(reply) = reply { pending.push_back(reply); }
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
