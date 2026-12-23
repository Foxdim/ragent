use owo_colors::OwoColorize;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, Mutex};

pub type Event = (Value, Option<oneshot::Sender<bool>>);

#[derive(Debug, Clone, Default)]
pub struct Ui {
    pub quiet: bool,
    pub stats: bool,
    pub web: Option<mpsc::UnboundedSender<Event>>,
    pub approval_lock: Arc<Mutex<()>>,
}

impl Ui {
    pub fn event(&self, event: Value) {
        if let Some(tx) = &self.web {
            let _ = tx.send((event, None));
        }
    }
    pub fn line(&self, s: &str) {
        println!("{s}");
    }

    pub fn dim(&self, s: &str) {
        println!("{}", s.dimmed());
    }

    pub fn err(&self, s: &str) {
        eprintln!("{}", s.red());
    }

    pub fn assistant_delta(&self, s: &str) {
        if self.quiet {
            return;
        }
        if let Some(tx) = &self.web {
            let _ = tx.send((json!({"delta":s}), None));
            return;
        }
        let mut out = std::io::stdout();
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
    }

    pub fn newline(&self) {
        if self.web.is_none() && !self.quiet {
            println!();
        }
    }

    pub fn metrics(&self, s: &str) {
        if self.stats {
            println!("{}", s.blue());
        }
    }

    pub fn tool_line(&self, s: &str) {
        if let Some(tx) = &self.web {
            let _ = tx.send((json!({"tool":s}), None));
        } else if self.stats {
            println!("{}", s.yellow());
        }
    }

    /// Single-use approval.
    pub async fn confirm(&self, name: &str, args: &Value) -> bool {
        let _guard = self.approval_lock.lock().await;
        if let Some(tx) = &self.web {
            let (reply, rx) = oneshot::channel();
            let _ = tx.send((json!({"ask":name,"args":args}), Some(reply)));
            return rx.await.unwrap_or(false);
        }
        let prompt = format!("{name} {args}");
        print!("{} [y/n] ", prompt.yellow());
        std::io::stdout().flush().ok();
        let mut buf = String::new();
        std::io::stdin().read_line(&mut buf).is_ok() && buf.trim() == "y"
    }
}
