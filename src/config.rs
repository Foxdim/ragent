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
    pub max_attempts: u32,
    pub temperature: f32,
    pub max_tokens: u32,
    pub ctx_size: u32,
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
            max_attempts: 3,
            temperature: 0.2,
            max_tokens: 2048,
            ctx_size: 32768,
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
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            write: "ask".into(),
            exec: "ask".into(),
            allow_outside: false,
            read_outside: false,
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

        // FOX_CWD: run.bat cagrildigi dizini buraya koyar.
        if let Ok(cwd) = std::env::var("FOX_CWD") {
            if !cwd.is_empty() {
                cfg.cwd = PathBuf::from(cwd);
            }
        }

        // Env eslemesi.
        if let Ok(port) = std::env::var("FOX_PORT") {
            cfg.gui.port = port.parse().context("FOX_PORT geçersiz")?;
        }
        if let Ok(v) = std::env::var("FOX_PROVIDER") {
            if cfg.llm.provider != v {
                cfg.llm.provider = v;
                cfg.llm.api_key.clear();
                cfg.llm.base_url.clear();
            }
        }
        if let Ok(v) = std::env::var("FOX_BASE_URL") {
            if !v.is_empty() {
                if cfg.llm.base_url != v {
                    cfg.llm.api_key.clear();
                }
                cfg.llm.base_url = v;
            }
        }
        if let Ok(v) = std::env::var("FOX_API_KEY") {
            cfg.llm.api_key = v;
        }
        if let Ok(v) = std::env::var("FOX_MODEL") {
            if !v.is_empty() {
                cfg.llm.model = v;
            }
        }
        if let Ok(v) = std::env::var("FOX_CTX") {
            if let Ok(n) = v.parse() {
                cfg.llm.ctx_size = n;
            }
        }
        if let Ok(v) = std::env::var("FOX_FALLBACK_MODEL") {
            if !v.is_empty() {
                cfg.llm.fallback_model = v;
            }
        }
        if let Ok(v) = std::env::var("FOX_GUI_HOST") {
            if !v.is_empty() {
                cfg.gui.host = v;
            }
        }
        if let Ok(v) = std::env::var("FOX_GUI_PASSWORD") {
            cfg.gui.password = v;
        }
        cfg.ragent_root = if let Ok(v) = std::env::var("FOX_RAGENT_ROOT") {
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
            reject_sensitive_keys(&value, "config.json")?;
            if let Some(roles) = value["roles"].as_object() {
                for (name, settings) in roles {
                    Role::parse(name)?;
                    let parsed: RoleSettings = serde_json::from_value(settings.clone())?;
                    cfg.role_settings.insert(name.clone(), parsed);
                }
            }
            if !value["orchestrator"].is_null() {
                cfg.orchestrator = serde_json::from_value(value["orchestrator"].clone())?;
            }
            if !value["index"].is_null() {
                cfg.indexing = serde_json::from_value(value["index"].clone())?;
            }
        }

        Ok(cfg)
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
        assert!(cfg.llm.extra_body.is_empty());
        assert!(cfg.llm.base_url.is_empty());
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
