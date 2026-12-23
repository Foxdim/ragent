use super::Tool;
use super::{edit, grep, info, ls, mem, read, run, runtime, shared, write};
use crate::roles::{Mode, Role};
use serde_json::{json, Value};
use std::sync::Arc;

/// Sabit sirali tool listesi. Sira degistirilmemeli (prefix cache).
pub fn all() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ls::Ls),
        Arc::new(read::Read),
        Arc::new(grep::Grep),
        Arc::new(edit::Edit),
        Arc::new(write::Write),
        Arc::new(run::Run),
        Arc::new(info::Info),
        Arc::new(mem::Mem),
        Arc::new(runtime::Runtime::Search),
        Arc::new(runtime::Runtime::SearchCode),
        Arc::new(runtime::Runtime::Browser),
        Arc::new(shared::Shared),
    ]
}

pub fn all_for_role(role: Role, mode: Mode) -> Vec<Arc<dyn Tool>> {
    all()
        .into_iter()
        .filter(|tool| {
            let name = tool.name();
            if role.is_manager() {
                return mode != Mode::Ask && name == "write_shared";
            }
            if mode == Mode::Ask
                || matches!(
                    role.as_str(),
                    "planner" | "researcher" | "architect" | "reviewer" | "security"
                )
            {
                return matches!(
                    name,
                    "ls" | "read" | "grep" | "info" | "search" | "search_code"
                );
            }
            if name == "run"
                && !matches!(
                    role.as_str(),
                    "general" | "backend" | "frontend" | "tester" | "devops"
                )
            {
                return false;
            }
            name != "write_shared"
        })
        .collect()
}

// Delegation needs the parent session and UI, so Agent handles these calls directly.
pub fn delegation_schema(name: &str) -> Value {
    let description = if name == "ask_agent" {
        "Alt ajana salt okunur soru sor"
    } else {
        "Alt ajana uygulama görevi ver"
    };
    fn_schema(
        name,
        description,
        json!({
            "role":{"type":"string"},
            "task":{"type":"string"}
        }),
        &["role", "task"],
    )
}

pub fn schemas(tools: &[Arc<dyn Tool>]) -> Vec<Value> {
    tools.iter().map(|t| t.schema()).collect()
}

pub fn find<'a>(tools: &'a [Arc<dyn Tool>], name: &str) -> Option<&'a Arc<dyn Tool>> {
    tools.iter().find(|t| t.name() == name)
}

/// Kompakt sema yardimcisi: {"type":"function","function":{...}}
pub fn fn_schema(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": {
                "type": "object",
                "properties": properties,
                "required": required,
            }
        }
    })
}
