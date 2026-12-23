use axum::{routing::post, Json, Router};
use fox::{agent::Agent, config::Config, session::Session, ui::Ui};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn tool_turn_keeps_context_and_respects_denial() -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let mut cfg = Config::default();
    cfg.llm.model = "test".into();
    cfg.llm.base_url = format!("http://{}/v1", listener.local_addr()?);
    cfg.permissions.write = "deny".into();
    cfg.cwd = std::env::temp_dir().join(format!(
        "fox-turn-{}-{}",
        std::process::id(),
        listener.local_addr()?.port()
    ));
    let app = Router::new().route("/v1/chat/completions", post(|Json(body): Json<Value>| async move {
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1]["content"], "test");
        assert!(body["tools"].as_array().unwrap().iter().any(|tool| tool["function"]["name"] == "search"));
        let answer = if messages.len() == 2 {
            json!({"tool_calls":[{"type":"function","id":"w","function":{"name":"write","arguments":r#"{"path":"example.txt","content":"test"}"#}}]})
        } else {
            assert_eq!(messages[3]["role"], "tool");
            assert_eq!(messages[3]["tool_call_id"], "w");
            assert!(messages[3]["content"].as_str().unwrap().contains("İzin yok"));
            json!({"content":"İşlem engellendi"})
        };
        Json(json!({"choices":[{"message":answer}]}))
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let session = Session::new(&cfg.cwd)?;
    let mut agent = Agent::new(cfg.clone(), session)?;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = Ui {
        stats: false,
        web: Some(tx),
        ..Default::default()
    };
    let cancel = CancellationToken::new();
    assert!(agent.turn(" ", &ui, &cancel).await.is_err());
    agent.turn("test", &ui, &cancel).await?;
    server.abort();
    let saved = Session::load(&cfg.cwd, &agent.session.id)?;
    assert_eq!(saved.messages.len(), 5);
    assert_eq!(
        saved.messages[4].content.as_deref(),
        Some("İşlem engellendi")
    );
    assert!(!cfg.cwd.join("example.txt").exists());
    assert!(Session::load(&cfg.cwd, "../outside").is_err());
    std::fs::remove_file(saved.path)?;
    std::fs::remove_dir(cfg.cwd.join(".agent/sessions"))?;
    std::fs::remove_file(cfg.cwd.join(".agent/.gitignore"))?;
    std::fs::remove_dir(cfg.cwd.join(".agent"))?;
    std::fs::remove_dir(cfg.cwd)?;
    Ok(())
}
