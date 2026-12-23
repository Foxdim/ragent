use super::Tool;
use super::{edit, grep, info, ls, mem, read, run, runtime, write};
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
        Arc::new(runtime::Runtime::Browser),
    ]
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
