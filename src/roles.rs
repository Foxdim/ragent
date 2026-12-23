use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Manager,
    Planner,
    Backend,
    Frontend,
    Tester,
    Docs,
    General,
}

impl Role {
    pub const ALL: [Role; 7] = [
        Role::Manager,
        Role::Planner,
        Role::Backend,
        Role::Frontend,
        Role::Tester,
        Role::Docs,
        Role::General,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manager => "manager",
            Self::Planner => "planner",
            Self::Backend => "backend",
            Self::Frontend => "frontend",
            Self::Tester => "tester",
            Self::Docs => "docs",
            Self::General => "general",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|role| role.as_str() == value.trim().to_ascii_lowercase())
            .ok_or_else(|| anyhow::anyhow!("Bilinmeyen rol: {value}"))
    }

    pub fn is_manager(self) -> bool {
        self == Self::Manager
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
    pub fn as_str(self) -> &'static str {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleSettings {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub fallback_model: String,
    pub write: String,
    pub exec: String,
    pub max_attempts: u32,
}

impl Default for RoleSettings {
    fn default() -> Self {
        Self {
            provider: String::new(),
            base_url: String::new(),
            model: String::new(),
            fallback_model: String::new(),
            write: String::new(),
            exec: String::new(),
            max_attempts: 3,
        }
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
    fn roles_and_modes_are_stable() {
        assert_eq!(Role::parse("backend").unwrap(), Role::Backend);
        assert_eq!(Mode::parse("GOAL").unwrap(), Mode::Goal);
        assert!(Role::parse("unknown").is_err());
    }

    #[test]
    fn delegation_depth_and_cycles_are_rejected() {
        let stack = vec!["manager".to_string(), "backend".to_string()];
        assert!(validate_delegation(1, &stack, Role::Tester).is_ok());
        assert!(validate_delegation(2, &stack, Role::Tester).is_err());
        assert!(validate_delegation(1, &stack, Role::Backend).is_err());
    }
}
