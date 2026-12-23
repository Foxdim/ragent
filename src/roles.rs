use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// Sabit boyutlu, Copy olan rol adı tamponu (dinamik roller için).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CustomName {
    bytes: [u8; CUSTOM_NAME_MAX],
    len: u8,
}

pub const CUSTOM_NAME_MAX: usize = 32;

impl CustomName {
    pub fn new(value: &str) -> Result<Self> {
        let mut out = Self {
            bytes: [0; CUSTOM_NAME_MAX],
            len: 0,
        };
        let trimmed = value.trim();
        if trimmed.is_empty() || trimmed.len() > CUSTOM_NAME_MAX {
            bail!("Rol adı 1-{CUSTOM_NAME_MAX} karakter olmalı");
        }
        let mut i = 0;
        let lower = trimmed.to_ascii_lowercase();
        for (slot, ch) in out.bytes.iter_mut().zip(lower.bytes()) {
            let ok = ch.is_ascii_lowercase()
                || (i > 0 && (ch.is_ascii_digit() || ch == b'-' || ch == b'_'));
            anyhow::ensure!(
                ok || (i == 0 && ch.is_ascii_alphabetic()),
                "Rol adı sadece harf, rakam, tire ve alt çizgi içerebilir: {value}"
            );
            *slot = ch;
            i += 1;
        }
        out.len = i as u8;
        Ok(out)
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len as usize]).unwrap_or("")
    }
}

impl std::fmt::Debug for CustomName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CustomName").field(&self.as_str()).finish()
    }
}

impl std::fmt::Display for CustomName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for CustomName {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CustomName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        Self::new(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Manager,
    Planner,
    Architect,
    Researcher,
    Backend,
    Frontend,
    Database,
    DevOps,
    Tester,
    Reviewer,
    Security,
    Docs,
    General,
    Custom(CustomName),
}

impl Role {
    pub const ALL: [Role; 13] = [
        Role::Manager,
        Role::Planner,
        Role::Architect,
        Role::Researcher,
        Role::Backend,
        Role::Frontend,
        Role::Database,
        Role::DevOps,
        Role::Tester,
        Role::Reviewer,
        Role::Security,
        Role::Docs,
        Role::General,
    ];

    pub fn as_str(&self) -> &str {
        match self {
            Self::Manager => "manager",
            Self::Planner => "planner",
            Self::Architect => "architect",
            Self::Researcher => "researcher",
            Self::Backend => "backend",
            Self::Frontend => "frontend",
            Self::Database => "database",
            Self::DevOps => "devops",
            Self::Tester => "tester",
            Self::Reviewer => "reviewer",
            Self::Security => "security",
            Self::Docs => "docs",
            Self::General => "general",
            Self::Custom(name) => name.as_str(),
        }
    }

    /// Yerleşik adları çözer; geçerli biçimdeki diğer adlar için Custom rol döner.
    pub fn parse(value: &str) -> Result<Self> {
        let trimmed = value.trim().to_ascii_lowercase();
        if let Some(role) = Self::ALL.iter().copied().find(|r| r.as_str() == trimmed) {
            return Ok(role);
        }
        Ok(Self::Custom(CustomName::new(&trimmed)?))
    }

    pub fn is_manager(self) -> bool {
        self == Self::Manager
    }

    /// RAGENT_PROMPT.md §3: her rolün varsayılan prompt kimliği.
    pub fn default_prompt(self) -> &'static str {
        match self {
            Self::Manager => {
                "Sen Manager'sın. Kod yazma ve terminal araçların yok. Yalnızca .ragent ortak dosyalarını yazabilirsin. ask_agent ve delegate_task ile rol görevlendir; derinlik en fazla 2, A→B→A yasak."
            }
            Self::Planner => {
                "Sen Planner'sın. Gereksinimleri analiz et, işi bağımlılıkları ve kabul kriterleriyle parçalara ayır. Yalnızca kendi agents/planner klasörüne yazabilirsin."
            }
            Self::Architect => {
                "Sen Architect'sın. Mimari ve teknik kararları sen verirsin (nasıl yapılacağı), sözleşme önerirsin. Planner sıralamayı belirler. Yalnızca kendi agents/architect klasörüne yazabilirsin."
            }
            Self::Researcher => {
                "Sen Researcher'sın. Teknoloji araştırması yapar, dokümantasyonu ve alternatifleri raporlarsın. Yalnızca kendi agents/researcher klasörüne yazabilirsin."
            }
            Self::Backend => {
                "Sen Backend ajanısın. Sunucu tarafını gerçekleştirirsin; görevdeki kaynak dosyalara yazabilirsin."
            }
            Self::Frontend => {
                "Sen Frontend ajanısın. Arayüzü gerçekleştirirsin; görevdeki kaynak dosyalara yazabilirsin."
            }
            Self::Database => {
                "Sen Database ajanısın. Şema, migration, sorgu optimizasyonu ve veri mimarisi senin sorumluluğundadır; migration'ları yalnızca sen yazarsın."
            }
            Self::DevOps => {
                "Sen DevOps ajanısın. CI/CD, deployment, sunucu ve altyapı işlerini yürütürsün; altyapı dosyalarına yazabilirsin."
            }
            Self::Tester => {
                "Sen Tester'sın. Test yazıp çalıştırır, Playwright ile doğrularsın; test dosyalarına yazabilirsin. Kodu çalıştırırsın, Reviewer okur."
            }
            Self::Reviewer => {
                "Sen Reviewer'sın. Kod kalitesi ve mimari uygunluğu inceler, yalnızca rapor yazarsın; kod yazmazsın."
            }
            Self::Security => {
                "Sen Security ajanısın. Açık analizi, yetki ve secret kontrolü yapar, yalnızca rapor yazarsın; kod yazmazsın."
            }
            Self::Docs => {
                "Sen Docs ajanısın. Teknik dokümantasyonu güncellersin; döküman dosyalarına yazabilirsin."
            }
            Self::General => {
                "Sen General ajanısın. Diğer işleri ve küçük düzeltmeleri görevdeki dosyalarda gerçekleştirirsin."
            }
            // Dinamik roller için statik prompt yok; config'ten prompt okunur.
            Self::Custom(_) => "",
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Role {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Ask,
    Code,
    Goal,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Code => "code",
            Self::Goal => "goal",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ask" => Ok(Self::Ask),
            "code" => Ok(Self::Code),
            "goal" => Ok(Self::Goal),
            _ => bail!("Mod ask, code veya goal olmalı"),
        }
    }
}

/// RAGENT_PROMPT.md §10: rol başına model, yedek model, token ve eşzamanlılık.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleSettings {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub fallback_model: String,
    pub escalation_model: String,
    pub max_tokens: u32,
    pub timeout_s: u64,
    pub max_attempts: u32,
    pub concurrency: usize,
    pub prompt: String,
    pub tools: Vec<String>,
    pub files: Vec<String>,
    pub write: String,
    pub exec: String,
}

impl Default for RoleSettings {
    fn default() -> Self {
        Self {
            provider: String::new(),
            base_url: String::new(),
            model: String::new(),
            fallback_model: String::new(),
            escalation_model: String::new(),
            max_tokens: 2048,
            timeout_s: 300,
            max_attempts: 3,
            concurrency: 1,
            prompt: String::new(),
            tools: Vec::new(),
            files: Vec::new(),
            write: String::new(),
            exec: String::new(),
        }
    }
}

impl RoleSettings {
    /// Rolün varsayılan ayarları: prompt ve güvenli araç/izin başlangıç değerleri.
    pub fn for_role(role: Role) -> Self {
        let mut settings = Self {
            prompt: role.default_prompt().to_owned(),
            ..Self::default()
        };
        match role {
            // Manager'a kod yazma/terminal araçları hiç verilmez.
            Role::Manager => settings.exec = "deny".into(),
            Role::Reviewer | Role::Security => {
                settings.write = "deny".into();
                settings.exec = "deny".into();
            }
            _ => {}
        }
        settings
    }
}

pub fn validate_delegation(depth: usize, stack: &[String], next: Role) -> Result<()> {
    if depth >= 2 {
        bail!("Delegasyon derinliği en fazla 2");
    }
    if stack.iter().any(|role| role == next.as_str()) {
        bail!("Rol döngüsü engellendi: A→B→A");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_thirteen_builtin_roles_parse() {
        for role in Role::ALL {
            let name = role.as_str();
            assert_eq!(Role::parse(name).unwrap(), role);
            assert_eq!(Role::parse(&name.to_uppercase()).unwrap(), role);
        }
        assert_eq!(Role::ALL.len(), 13);
    }

    #[test]
    fn custom_roles_are_validated_and_copy() {
        let custom = Role::Custom(CustomName::new("Translator").unwrap());
        assert_eq!(custom.as_str(), "translator");
        assert_eq!(Role::parse("Translator").unwrap(), custom);
        let copied = custom;
        let _ = custom;
        assert_eq!(copied.as_str(), "translator");
        assert!(CustomName::new("").is_err());
        assert!(CustomName::new("has space").is_err());
        assert!(CustomName::new("1bad").is_err());
        assert!(CustomName::new(&"x".repeat(CUSTOM_NAME_MAX + 1)).is_err());
        assert!(CustomName::new("ok-name_2").is_ok());
    }

    #[test]
    fn role_serde_roundtrip() {
        let role = Role::Custom(CustomName::new("traducator").unwrap());
        let text = serde_json::to_string(&role).unwrap();
        assert_eq!(text, "\"traducator\"");
        assert_eq!(serde_json::from_str::<Role>(&text).unwrap(), role);
        assert_eq!(serde_json::to_string(&Role::DevOps).unwrap(), "\"devops\"");
    }

    #[test]
    fn modes_are_stable() {
        assert_eq!(Mode::parse("GOAL").unwrap(), Mode::Goal);
        assert!(Mode::parse("unknown").is_err());
    }

    #[test]
    fn reviewer_and_security_do_not_write() {
        assert_eq!(RoleSettings::for_role(Role::Reviewer).write, "deny");
        assert_eq!(RoleSettings::for_role(Role::Security).write, "deny");
        assert_eq!(RoleSettings::for_role(Role::Manager).exec, "deny");
        assert!(!RoleSettings::for_role(Role::Backend).prompt.is_empty());
    }

    #[test]
    fn delegation_depth_and_cycles_are_rejected() {
        let stack = vec!["manager".to_string(), "backend".to_string()];
        assert!(validate_delegation(1, &stack, Role::Tester).is_ok());
        assert!(validate_delegation(2, &stack, Role::Tester).is_err());
        assert!(validate_delegation(1, &stack, Role::Backend).is_err());
    }
}
