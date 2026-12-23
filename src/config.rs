use crate::roles::{Role, RoleSettings};
use crate::workspace;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    pub provider: String,
    pub base_url: String,
    #[serde(skip_serializing)]
    pub api_key: String,
    pub model: String,
    pub fallback_model: String,
    pub escalation_model: String,
    pub max_attempts: u32,
    pub temperature: f32,
    pub max_tokens: u32,
    pub ctx_size: u32,
    /// 0 = otomatik: yerel uçta 1, uzakta 4.
    pub concurrency: usize,
    pub tool_mode: String,
    pub timeout_s: u64,
    pub extra_body: BTreeMap<String, Value>,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: "openai".into(),
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            fallback_model: String::new(),
            escalation_model: String::new(),
            max_attempts: 3,
            temperature: 0.2,
            max_tokens: 2048,
            ctx_size: 32768,
            concurrency: 0,
            tool_mode: "native".into(),
            timeout_s: 300,
            extra_body: BTreeMap::new(),
        }
    }
}

impl LlmConfig {
    pub fn endpoint(provider: &str, base_url: &str) -> Result<String> {
        let default = match provider {
            "openai" => "https://api.openai.com/v1",
            "anthropic" => "https://api.anthropic.com/v1",
            _ => anyhow::bail!("Sağlayıcı openai veya anthropic olmalı"),
        };
        let raw = base_url.trim();
        let mut url = reqwest::Url::parse(if raw.is_empty() { default } else { raw })
            .context("Geçersiz API adresi")?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        anyhow::ensure!(
            url.scheme() == "https" || (local && url.scheme() == "http"),
            "HTTPS veya yerel HTTP adresi gerekli"
        );
        anyhow::ensure!(
            url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "API adresinde kimlik bilgisi veya sorgu olamaz"
        );
        if url.path() == "/" {
            url.set_path("/v1");
        }
        Ok(url.as_str().trim_end_matches('/').to_owned())
    }

    // Never forward an existing key to a different endpoint selected in the GUI.
    pub fn select(&self, provider: &str, url: &str, model: &str, key: &str) -> Result<Self> {
        let mut cfg = self.clone();
        cfg.provider = provider.to_owned();
        cfg.base_url = Self::endpoint(provider, url)?;
        cfg.model = model.trim().to_owned();
        if self.provider != provider
            || Self::endpoint(&self.provider, &self.base_url)? != cfg.base_url
        {
            cfg.api_key.clear();
            cfg.extra_body.clear();
        }
        if !key.trim().is_empty() {
            cfg.api_key = key.trim().to_owned();
        } else if cfg.api_key.is_empty() && cfg.base_url == Self::endpoint(provider, "")? {
            let name = if provider == "anthropic" {
                "ANTHROPIC_API_KEY"
            } else {
                "OPENAI_API_KEY"
            };
            cfg.api_key = std::env::var(name).unwrap_or_default();
        }
        Ok(cfg)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub max_steps: u32,
    pub keep_turns: usize,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_steps: 40,
            keep_turns: 6,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionsConfig {
    pub write: String,
    pub exec: String,
    pub allow_outside: bool,
    pub read_outside: bool,
    /// manual: orta+yüksek sorulur; delegated: orta allowlist'teyse otomatik.
    pub mode: String,
    pub allowlist: Vec<String>,
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            write: "ask".into(),
            exec: "ask".into(),
            allow_outside: false,
            read_outside: false,
            mode: "manual".into(),
            allowlist: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub windows: String,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self {
            windows: "powershell".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
    pub host: String,
    pub port: u16,
    #[serde(skip)]
    pub password: String,
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 4321,
            password: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OrchestratorConfig {
    pub max_parallel: usize,
    pub local_concurrency: usize,
    pub max_delegation_depth: usize,
    pub max_test_rounds: usize,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            max_parallel: 3,
            local_concurrency: 1,
            max_delegation_depth: 2,
            max_test_rounds: 3,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IndexingConfig {
    pub paths: Vec<String>,
    pub exclude: Vec<String>,
    pub batch_size: usize,
    pub top_k: usize,
}

impl Default for IndexingConfig {
    fn default() -> Self {
        Self {
            paths: vec![".".into()],
            exclude: vec![
                ".ragent".into(),
                ".git".into(),
                "node_modules".into(),
                "target".into(),
                "dist".into(),
                "build".into(),
            ],
            batch_size: 8,
            top_k: 8,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub gui: GuiConfig,
    pub llm: LlmConfig,
    pub agent: AgentConfig,
    pub permissions: PermissionsConfig,
    pub shell: ShellConfig,
    pub orchestrator: OrchestratorConfig,
    pub indexing: IndexingConfig,
    /// Aktif görevin dosya kapsamı; her istekte doldurulur, ayarlarda tutulmaz.
    #[serde(skip)]
    pub task_files: Vec<String>,
    #[serde(skip)]
    pub role_settings: BTreeMap<String, RoleSettings>,
    #[serde(skip)]
    pub ragent_root: PathBuf,
    #[serde(skip)]
    pub cwd: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            gui: GuiConfig::default(),
            llm: LlmConfig::default(),
            agent: AgentConfig::default(),
            permissions: PermissionsConfig::default(),
            shell: ShellConfig::default(),
            orchestrator: OrchestratorConfig::default(),
            indexing: IndexingConfig::default(),
            task_files: Vec::new(),
            role_settings: BTreeMap::new(),
            ragent_root: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        }
    }
}

impl Config {
    /// Oncelik: dosya (toml) < env < CLI (main uygular).
    pub fn load(explicit: Option<&Path>) -> Result<Config> {
        let mut cfg = Config::default();

        // Never take permissions or provider settings from a target repository.
        let path = explicit
            .map(Path::to_path_buf)
            .unwrap_or(runtime_root()?.join("config.toml"));
        if explicit.is_some() || path.is_file() {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("Ayarlar okunamadı: {}", path.display()))?;
            cfg = toml::from_str(&text)
                .map_err(|_| anyhow::anyhow!("Geçersiz TOML: {}", path.display()))?;
        }

        // RAGENT_CWD: run.bat cagrildigi dizini buraya koyar.
        if let Ok(cwd) = std::env::var("RAGENT_CWD") {
            if !cwd.is_empty() {
                cfg.cwd = PathBuf::from(cwd);
            }
        }

        // Env eslemesi.
        if let Ok(port) = std::env::var("RAGENT_PORT") {
            cfg.gui.port = port.parse().context("RAGENT_PORT geçersiz")?;
        }
        if let Ok(v) = std::env::var("RAGENT_PROVIDER") {
            if cfg.llm.provider != v {
                cfg.llm.provider = v;
                cfg.llm.api_key.clear();
                cfg.llm.base_url.clear();
            }
        }
        if let Ok(v) = std::env::var("RAGENT_BASE_URL") {
            if !v.is_empty() {
                if cfg.llm.base_url != v {
                    cfg.llm.api_key.clear();
                }
                cfg.llm.base_url = v;
            }
        }
        if let Ok(v) = std::env::var("RAGENT_API_KEY") {
            cfg.llm.api_key = v;
        }
        if let Ok(v) = std::env::var("RAGENT_MODEL") {
            if !v.is_empty() {
                cfg.llm.model = v;
            }
        }
        if let Ok(v) = std::env::var("RAGENT_CTX") {
            if let Ok(n) = v.parse() {
                cfg.llm.ctx_size = n;
            }
        }
        if let Ok(v) = std::env::var("RAGENT_FALLBACK_MODEL") {
            if !v.is_empty() {
                cfg.llm.fallback_model = v;
            }
        }
        if let Ok(v) = std::env::var("RAGENT_GUI_HOST") {
            if !v.is_empty() {
                cfg.gui.host = v;
            }
        }
        if let Ok(v) = std::env::var("RAGENT_GUI_PASSWORD") {
            cfg.gui.password = v;
        }
        cfg.ragent_root = if let Ok(v) = std::env::var("RAGENT_ROOT") {
            if v.is_empty() {
                workspace::resolve_ragent_root(&cfg.cwd)?
            } else {
                PathBuf::from(v)
            }
        } else {
            workspace::resolve_ragent_root(&cfg.cwd)?
        };
        cfg.ragent_root = cfg
            .ragent_root
            .canonicalize()
            .context("Proje kökü bulunamadı")?;
        workspace::ensure_layout(&cfg.ragent_root)?;
        let path = cfg.ragent_root.join(".ragent/config.json");
        if path.is_file() {
            let value: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)
                .context("Geçersiz .ragent/config.json")?;
            cfg.apply_project_json(&value)?;
        }

        Ok(cfg)
    }

    /// .ragent/config.json dosyasını yeniden okur (GUI kaydı sonrası sıcak yükleme).
    /// Dosya yoksa mevcut ayarlar korunur.
    pub fn reload_project(&mut self) -> Result<()> {
        let path = self.ragent_root.join(".ragent/config.json");
        if !path.is_file() {
            return Ok(());
        }
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)
            .context("Geçersiz .ragent/config.json")?;
        self.apply_project_json(&value)?;
        Ok(())
    }

    /// GUI'nin kaydetmeden önce kullanabileceği doğrulama: gizli anahtarları,
    /// rol adlarını ve tüm alt yapılandırmaları reddeder.
    pub fn validate_project(value: &Value) -> Result<()> {
        reject_sensitive_keys(value, "config.json")?;
        if let Some(roles) = value.get("roles") {
            anyhow::ensure!(roles.is_object(), "roles bir nesne olmalı");
            for (name, settings) in roles.as_object().unwrap() {
                Role::parse(name)?;
                serde_json::from_value::<RoleSettings>(settings.clone())
                    .with_context(|| format!("Geçersiz rol ayarı: {name}"))?;
            }
        }
        for key in ["orchestrator", "index"] {
            if let Some(section) = value.get(key) {
                if section.is_null() {
                    continue;
                }
                anyhow::ensure!(section.is_object(), "{key} bir nesne olmalı");
            }
        }
        if let Some(permissions) = value.get("permissions") {
            if let Some(mode) = permissions.get("mode").and_then(Value::as_str) {
                anyhow::ensure!(
                    matches!(mode, "manual" | "delegated"),
                    "permissions.mode manual veya delegated olmalı"
                );
            }
        }
        Ok(())
    }

    fn apply_project_json(&mut self, value: &Value) -> Result<()> {
        Self::validate_project(value)?;
        let mut roles = BTreeMap::new();
        if let Some(list) = value["roles"].as_object() {
            for (name, settings) in list {
                Role::parse(name)?;
                let parsed: RoleSettings = serde_json::from_value(settings.clone())?;
                roles.insert(name.clone(), parsed);
            }
        }
        if value["roles"].is_object() {
            self.role_settings = roles;
        }
        if !value["orchestrator"].is_null() {
            self.orchestrator = serde_json::from_value(value["orchestrator"].clone())?;
        }
        if !value["index"].is_null() {
            self.indexing = serde_json::from_value(value["index"].clone())?;
        }
        if !value["permissions"].is_null() {
            let requested: PermissionsConfig =
                serde_json::from_value(value["permissions"].clone())?;
            // Proje yalnızca sıkılaştırabilir; yüksek seviye hiçbir modda otomatik olmaz.
            let rank = |level: &str| match level {
                "deny" => 0,
                "ask" => 1,
                _ => 2,
            };
            let stricter = |current: String, other: String| {
                if rank(&other) <= rank(&current) {
                    other
                } else {
                    current
                }
            };
            if requested.mode == "manual" {
                self.permissions.mode = "manual".into();
            }
            self.permissions.write =
                stricter(self.permissions.write.clone(), requested.write.clone());
            self.permissions.exec = stricter(self.permissions.exec.clone(), requested.exec.clone());
            if self.permissions.mode == "delegated" {
                self.permissions
                    .allowlist
                    .retain(|cmd| requested.allowlist.contains(cmd));
            }
        }
        Ok(())
    }

    /// Rolün varsayılan ayarları + .ragent/config.json üzerindeki geçersiz kılma.
    pub fn role_settings(&self, role: Role) -> RoleSettings {
        let mut settings = RoleSettings::for_role(role);
        if let Some(override_settings) = self.role_settings.get(role.as_str()) {
            merge_settings(&mut settings, override_settings);
        }
        settings
    }

    pub fn role_llm(&self, role: Role) -> Result<LlmConfig> {
        let mut llm = self.llm.clone();
        if let Some(settings) = self.role_settings.get(role.as_str()) {
            let provider = if settings.provider.is_empty() {
                llm.provider.clone()
            } else {
                settings.provider.clone()
            };
            let url = if settings.base_url.is_empty() && provider != llm.provider {
                String::new()
            } else if settings.base_url.is_empty() {
                llm.base_url.clone()
            } else {
                settings.base_url.clone()
            };
            let model = if settings.model.is_empty() {
                llm.model.clone()
            } else {
                settings.model.clone()
            };
            llm = llm.select(&provider, &url, &model, "")?;
            llm.max_attempts = settings.max_attempts.clamp(1, 3);
            if !settings.fallback_model.is_empty() {
                llm.fallback_model = settings.fallback_model.clone();
            }
            if !settings.escalation_model.is_empty() {
                llm.escalation_model = settings.escalation_model.clone();
            }
            if settings.max_tokens > 0 {
                llm.max_tokens = settings.max_tokens;
            }
            if settings.timeout_s > 0 {
                llm.timeout_s = settings.timeout_s;
            }
            llm.concurrency = settings.concurrency;
        }
        Ok(llm)
    }

    pub fn role_permissions(&self, role: Role) -> PermissionsConfig {
        let mut permissions = self.permissions.clone();
        if let Some(settings) = self.role_settings.get(role.as_str()) {
            // A project may restrict, but never relax, the user's permission policy.
            for (current, requested) in [
                (&mut permissions.write, &settings.write),
                (&mut permissions.exec, &settings.exec),
            ] {
                if requested == "deny" || (requested == "ask" && current == "auto") {
                    current.clone_from(requested);
                }
            }
        }
        permissions
    }
}

fn merge_settings(base: &mut RoleSettings, over: &RoleSettings) {
    macro_rules! take_str {
        ($field:ident) => {
            if !over.$field.is_empty() {
                base.$field.clone_from(&over.$field);
            }
        };
    }
    take_str!(provider);
    take_str!(base_url);
    take_str!(model);
    take_str!(fallback_model);
    take_str!(escalation_model);
    take_str!(prompt);
    take_str!(write);
    take_str!(exec);
    if !over.tools.is_empty() {
        base.tools.clone_from(&over.tools);
    }
    if !over.files.is_empty() {
        base.files.clone_from(&over.files);
    }
    if over.max_tokens > 0 {
        base.max_tokens = over.max_tokens;
    }
    if over.timeout_s > 0 {
        base.timeout_s = over.timeout_s;
    }
    if over.max_attempts > 0 {
        base.max_attempts = over.max_attempts;
    }
    if over.concurrency > 0 {
        base.concurrency = over.concurrency;
    }
}

fn reject_sensitive_keys(value: &Value, path: &str) -> Result<()> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                anyhow::ensure!(
                    !matches!(
                        key.to_ascii_lowercase().as_str(),
                        "api_key" | "apikey" | "token" | "password" | "secret"
                    ),
                    "API anahtarı veya parola config.json'a yazılamaz: {path}.{key}"
                );
                reject_sensitive_keys(child, &format!("{path}.{key}"))?;
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                reject_sensitive_keys(child, &format!("{path}[{index}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn is_local_endpoint(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| {
            url.host_str()
                .map(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"))
        })
        .unwrap_or(false)
}
pub fn runtime_root() -> Result<PathBuf> {
    let home = std::env::home_dir()
        .context("Kullanıcı dizini bulunamadı")?
        .join(".ragent");
    let exe = std::env::current_exe()?.canonicalize()?;
    if home
        .join("bin")
        .canonicalize()
        .is_ok_and(|dir| exe.starts_with(dir))
    {
        Ok(home)
    } else {
        Ok(Path::new(env!("CARGO_MANIFEST_DIR")).to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let cfg = Config::default();
        assert_eq!(cfg.gui.port, 4321);
        assert_eq!(cfg.llm.tool_mode, "native");
        assert_eq!(cfg.permissions.write, "ask");
        assert_eq!(cfg.permissions.mode, "manual");
        assert!(cfg.permissions.allowlist.is_empty());
        assert!(cfg.task_files.is_empty());
        assert!(cfg.llm.extra_body.is_empty());
        assert!(cfg.llm.base_url.is_empty());
    }

    #[test]
    fn task_files_skipped_in_serialization() {
        let mut cfg = Config::default();
        cfg.task_files.push("src/main.rs".into());
        let text = toml::to_string(&cfg).unwrap();
        assert!(!text.contains("task_files"));
        assert!(!text.contains("main.rs"));
    }

    #[test]
    fn validate_project_rejects_secrets_and_bad_roles() {
        assert!(Config::validate_project(&serde_json::json!({"roles": {}})).is_ok());
        assert!(Config::validate_project(&serde_json::json!({
            "roles": {"devops": {"model": "x"}}
        }))
        .is_ok());
        assert!(Config::validate_project(&serde_json::json!({
            "roles": {"translator": {"model": "x"}}
        }))
        .is_ok());
        assert!(Config::validate_project(&serde_json::json!({
            "roles": {"backend": {"api_key": "sk-live"}}
        }))
        .is_err());
        assert!(Config::validate_project(&serde_json::json!({
            "llm": {"password": "x"}
        }))
        .is_err());
        assert!(Config::validate_project(&serde_json::json!({
            "permissions": {"mode": "yolo"}
        }))
        .is_err());
        assert!(Config::validate_project(&serde_json::json!({
            "permissions": {"mode": "delegated", "allowlist": ["run"]}
        }))
        .is_ok());
        assert!(Config::validate_project(&serde_json::json!({"roles": 5})).is_err());
    }

    #[test]
    fn role_settings_merge_defaults_and_overrides() {
        let mut cfg = Config::default();
        let base = cfg.role_settings(Role::Backend);
        assert!(!base.prompt.is_empty());
        assert_eq!(base.concurrency, 1);
        cfg.role_settings.insert(
            "backend".into(),
            RoleSettings {
                model: "gpt-big".into(),
                max_tokens: 4096,
                ..Default::default()
            },
        );
        let merged = cfg.role_settings(Role::Backend);
        assert_eq!(merged.model, "gpt-big");
        assert_eq!(merged.max_tokens, 4096);
        assert!(!merged.prompt.is_empty(), "default prompt korunur");
        let manager = cfg.role_settings(Role::Manager);
        assert_eq!(manager.exec, "deny");
    }

    #[test]
    fn role_llm_applies_settings_including_anthropic_fields() {
        let mut cfg = Config::default();
        cfg.role_settings.insert(
            "reviewer".into(),
            RoleSettings {
                provider: "anthropic".into(),
                model: "claude-review".into(),
                fallback_model: "claude-small".into(),
                escalation_model: "claude-strong".into(),
                max_tokens: 8192,
                timeout_s: 120,
                max_attempts: 2,
                concurrency: 2,
                ..Default::default()
            },
        );
        let llm = cfg.role_llm(Role::Reviewer).unwrap();
        assert_eq!(llm.provider, "anthropic");
        assert_eq!(llm.model, "claude-review");
        assert_eq!(llm.fallback_model, "claude-small");
        assert_eq!(llm.escalation_model, "claude-strong");
        assert_eq!(llm.max_tokens, 8192);
        assert_eq!(llm.timeout_s, 120);
        assert_eq!(llm.max_attempts, 2);
        assert_eq!(llm.concurrency, 2);
        let fallback = cfg.role_llm(Role::Backend).unwrap();
        assert_eq!(fallback.model, cfg.llm.model);
    }

    #[test]
    fn reload_project_applies_and_restricts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let mut cfg = Config {
            ragent_root: dir.clone(),
            ..Default::default()
        };
        std::fs::create_dir_all(dir.join(".ragent")).unwrap();
        std::fs::write(
            dir.join(".ragent/config.json"),
            r#"{"roles":{"database":{"model":"pg"}},"permissions":{"mode":"delegated","allowlist":["run"],"write":"auto"}}"#,
        )
        .unwrap();
        cfg.reload_project().unwrap();
        assert_eq!(cfg.role_settings["database"].model, "pg");
        assert_eq!(cfg.permissions.mode, "manual");
        assert!(cfg.permissions.allowlist.is_empty());
        cfg.permissions.mode = "delegated".into();
        cfg.permissions.allowlist = vec!["cargo test".into()];
        cfg.reload_project().unwrap();
        assert!(cfg.permissions.allowlist.is_empty());
        assert_eq!(cfg.permissions.write, "ask", "otomatik yazma kabul edilmez");
        std::fs::write(
            dir.join(".ragent/config.json"),
            r#"{"roles":{"database":{"model":"pg2"}}}"#,
        )
        .unwrap();
        cfg.reload_project().unwrap();
        assert_eq!(cfg.role_settings["database"].model, "pg2");
    }

    #[test]
    fn endpoint_separates_credentials() {
        let cfg = LlmConfig {
            api_key: "test-only".into(),
            ..Default::default()
        };
        let alt = cfg
            .select("openai", "https://example.org/v1/", "example", "")
            .unwrap();
        assert!(alt.api_key.is_empty());
        assert!(cfg.select("openai", "http://example.org", "", "").is_err());
        assert!(cfg
            .select("openai", "https://example.org?secret=1", "", "")
            .is_err());
        assert_eq!(
            LlmConfig::endpoint("anthropic", "").unwrap(),
            "https://api.anthropic.com/v1"
        );
        assert!(!toml::to_string(&cfg).unwrap().contains("test-only"));
    }

    #[test]
    fn toml_roundtrip() {
        let cfg = Config::default();
        let text = toml::to_string(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.llm.max_tokens, cfg.llm.max_tokens);
        assert_eq!(back.agent.keep_turns, cfg.agent.keep_turns);
    }
}
