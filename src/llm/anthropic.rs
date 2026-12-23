use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::sse::SseParser;
use super::{Completion, Llm, Message, ToolCall, Usage, UsageDetails};

fn map_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|t| match t.get("function") {
            Some(f) => {
                let mut m = json!({
                    "name": f["name"].as_str()?,
                    "input_schema": f.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object"})),
                });
                if let Some(d) = f["description"].as_str() {
                    m["description"] = json!(d);
                }
                Some(m)
            }
            None => Some(t.clone()),
        })
        .collect()
}

fn push_blocks(out: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if let Some(last) = out.last_mut() {
        if last["role"].as_str() == Some(role) {
            if let Some(arr) = last["content"].as_array_mut() {
                arr.extend(blocks);
                return;
            }
        }
    }
    out.push(json!({"role": role, "content": blocks}));
}

fn map_messages(messages: &[Message]) -> (Option<String>, Vec<Value>) {
    let mut system: Vec<String> = vec![];
    let mut out: Vec<Value> = vec![];
    for m in messages {
        match m.role.as_str() {
            "system" => {
                if let Some(c) = &m.content {
                    if !c.is_empty() {
                        system.push(c.clone());
                    }
                }
            }
            "assistant" => {
                let mut blocks = vec![];
                if let Some(c) = &m.content {
                    if !c.is_empty() {
                        blocks.push(json!({"type": "text", "text": c}));
                    }
                }
                if let Some(calls) = &m.tool_calls {
                    for tc in calls {
                        let input: Value = serde_json::from_str(&tc.function.arguments)
                            .unwrap_or_else(|_| json!({}));
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": tc.id,
                            "name": tc.function.name,
                            "input": input,
                        }));
                    }
                }
                if blocks.is_empty() {
                    blocks.push(json!({"type": "text", "text": ""}));
                }
                push_blocks(&mut out, "assistant", blocks);
            }
            "tool" => {
                let block = json!({
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content.clone().unwrap_or_default(),
                });
                push_blocks(&mut out, "user", vec![block]);
            }
            role => {
                let blocks =
                    vec![json!({"type": "text", "text": m.content.clone().unwrap_or_default()})];
                push_blocks(&mut out, role, blocks);
            }
        }
    }
    let system = if system.is_empty() {
        None
    } else {
        Some(system.join("\n\n"))
    };
    (system, out)
}

fn take_usage(v: &Value, input: &mut u64, output: &mut u64, cached: &mut Option<u64>) {
    if let Some(x) = v.get("input_tokens").and_then(|x| x.as_u64()) {
        *input = x;
    }
    if let Some(x) = v.get("output_tokens").and_then(|x| x.as_u64()) {
        *output = x;
    }
    if let Some(x) = v.get("cache_read_input_tokens").and_then(|x| x.as_u64()) {
        *cached = Some(x);
    }
}

fn build_usage(input: u64, output: u64, cached: Option<u64>) -> Option<Usage> {
    if input == 0 && output == 0 && cached.is_none() {
        return None;
    }
    Some(Usage {
        prompt_tokens: input,
        completion_tokens: output,
        prompt_tokens_details: cached.map(|c| UsageDetails {
            cached_tokens: Some(c),
        }),
    })
}

impl Llm {
    fn anthropic_body(&self, messages: &[Message], tools: Option<&[Value]>, stream: bool) -> Value {
        let (system, msgs) = map_messages(messages);
        let mut body = json!({
            "model": self.cfg.model,
            "messages": msgs,
            "max_tokens": self.cfg.max_tokens,
            "stream": stream,
        });
        if let Some(s) = system {
            body["system"] = json!(s);
        }
        if self.cfg.temperature != 0.0 {
            body["temperature"] = json!(self.cfg.temperature);
        }
        if let Some(tools) = tools {
            let mapped = map_tools(tools);
            if !mapped.is_empty() {
                body["tools"] = Value::Array(mapped);
            }
        }
        body
    }

    pub(super) async fn anthropic_once(
        &self,
        messages: &[Message],
        tools: Option<&[Value]>,
        on_delta: &mut (dyn FnMut(&str) + Send),
        cancel: &CancellationToken,
    ) -> Result<Completion> {
        let body = self.anthropic_body(messages, tools, true);
        let url = format!("{}/messages", self.cfg.base_url.trim_end_matches('/'));
        let req = self
            .client
            .post(&url)
            .header("content-type", "application/json")
            .header("x-api-key", &self.cfg.api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .timeout(Duration::from_secs(self.cfg.timeout_s));

        let resp = tokio::select! {
            r = req.send() => r.context("baglanti hatasi")?,
            _ = cancel.cancelled() => bail!("iptal edildi"),
        };

        let status = resp.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            bail!("sunucu hatasi: {}", status.as_u16());
        }
        if !status.is_success() {
            bail!("Model sunucusu: HTTP {status}");
        }

        let is_sse = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.contains("text/event-stream"))
            .unwrap_or(false);

        if !is_sse {
            let text = tokio::select! {
                r = resp.text() => r?,
                _ = cancel.cancelled() => bail!("iptal edildi"),
            };
            let v: Value = serde_json::from_str(&text).context("yanit JSON degil")?;
            let mut input = 0u64;
            let mut output = 0u64;
            let mut cached = None;
            if let Some(u) = v.get("usage") {
                take_usage(u, &mut input, &mut output, &mut cached);
            }
            let mut content = String::new();
            let mut calls: Vec<ToolCall> = vec![];
            let blocks = v["content"].as_array().context("bos yanit")?;
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => content.push_str(block["text"].as_str().unwrap_or("")),
                    Some("tool_use") => {
                        let args = block.get("input").cloned().unwrap_or_else(|| json!({}));
                        calls.push(ToolCall::new(
                            block["id"].as_str().unwrap_or_default(),
                            block["name"].as_str().unwrap_or_default(),
                            serde_json::to_string(&args).unwrap_or_default(),
                        ));
                    }
                    _ => {}
                }
            }
            if !content.is_empty() {
                on_delta(&content);
            }
            return Ok(Completion {
                content,
                tool_calls: calls,
                usage: build_usage(input, output, cached),
                timings: None,
            });
        }

        let mut stream = resp.bytes_stream();
        let mut parser = SseParser::new();
        let mut content = String::new();
        let mut calls: Vec<ToolCall> = vec![];
        let mut input = 0u64;
        let mut output = 0u64;
        let mut cached = None;

        loop {
            let next = tokio::select! {
                r = StreamExt::next(&mut stream) => r,
                _ = cancel.cancelled() => bail!("iptal edildi"),
            };
            let eof = next.is_none();
            let events = match next {
                Some(Ok(bytes)) => parser.push(bytes),
                Some(Err(_)) => bail!("Model yanıtı kesildi"),
                None => parser.push("\n\n"),
            };
            let mut done = false;
            for data in events {
                if data == "[DONE]" {
                    done = true;
                    break;
                }
                let v: Value = serde_json::from_str(&data).context("Geçersiz model yanıtı")?;
                match v["type"].as_str() {
                    Some("content_block_start") => {
                        let b = &v["content_block"];
                        if b["type"].as_str() == Some("tool_use") {
                            calls.push(ToolCall::new(
                                b["id"].as_str().unwrap_or_default(),
                                b["name"].as_str().unwrap_or_default(),
                                "",
                            ));
                        }
                    }
                    Some("content_block_delta") => {
                        let d = &v["delta"];
                        match d["type"].as_str() {
                            Some("text_delta") => {
                                let t = d["text"].as_str().unwrap_or_default();
                                content.push_str(t);
                                on_delta(t);
                            }
                            Some("input_json_delta") => {
                                let last = calls.last_mut().context("beklenmeyen araç parçası")?;
                                last.function
                                    .arguments
                                    .push_str(d["partial_json"].as_str().unwrap_or_default());
                            }
                            _ => {}
                        }
                    }
                    Some("message_start") => {
                        if let Some(u) = v.get("message").and_then(|m| m.get("usage")) {
                            take_usage(u, &mut input, &mut output, &mut cached);
                        }
                    }
                    Some("message_delta") => {
                        if let Some(u) = v.get("usage") {
                            take_usage(u, &mut input, &mut output, &mut cached);
                        }
                    }
                    Some("error") => bail!("Model yanıt hatası"),
                    Some("message_stop") => done = true,
                    _ => {}
                }
                if done {
                    break;
                }
            }
            if done || eof {
                return Ok(Completion {
                    content,
                    tool_calls: calls,
                    usage: build_usage(input, output, cached),
                    timings: None,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LlmConfig;
    use axum::extract::State;
    use axum::http::{header, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::post;
    use axum::Router;
    use std::sync::{Arc, Mutex};

    type Slot = Arc<Mutex<Option<String>>>;

    #[derive(Clone)]
    struct Cap {
        body: Slot,
        key: Slot,
        responder: Arc<dyn Fn(String) -> Response + Send + Sync>,
    }

    async fn handler(
        State(cap): State<Cap>,
        headers: axum::http::HeaderMap,
        body: String,
    ) -> Response {
        *cap.body.lock().unwrap() = Some(body.clone());
        *cap.key.lock().unwrap() = Some(
            headers
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned(),
        );
        (cap.responder)(body)
    }

    async fn spawn(
        responder: impl Fn(String) -> Response + Send + Sync + 'static,
    ) -> (String, Cap) {
        let cap = Cap {
            body: Arc::new(Mutex::new(None)),
            key: Arc::new(Mutex::new(None)),
            responder: Arc::new(responder),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/v1/messages", post(handler))
            .with_state(cap.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), cap)
    }

    fn llm(base: &str) -> Llm {
        Llm::new(LlmConfig {
            provider: "anthropic".into(),
            base_url: base.into(),
            api_key: "test-key".into(),
            model: "claude-x".into(),
            ..Default::default()
        })
        .unwrap()
    }

    fn sse_events() -> String {
        let ev = |v: Value| format!("data: {v}\n\n");
        let mut s = String::new();
        s.push_str(&ev(json!({"type": "message_start", "message": {"usage": {"input_tokens": 25, "cache_read_input_tokens": 5}}})));
        s.push_str(&ev(json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})));
        s.push_str(&ev(json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "merh"}})));
        s.push_str(&ev(json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "aba"}})));
        s.push_str(&ev(json!({"type": "content_block_stop", "index": 0})));
        s.push_str(&ev(json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "tu_1", "name": "read", "input": {}}})));
        s.push_str(&ev(json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": r#"{"path""#}})));
        s.push_str(&ev(json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": r#":"a.rs"}"#}})));
        s.push_str(&ev(json!({"type": "content_block_stop", "index": 1})));
        s.push_str(&ev(json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 42}})));
        s.push_str(&ev(json!({"type": "message_stop"})));
        s
    }

    #[tokio::test]
    async fn anthropic_stream_tool_roundtrip() {
        let sse = sse_events();
        let (base, cap) = spawn(move |_| {
            ([(header::CONTENT_TYPE, "text/event-stream")], sse.clone()).into_response()
        })
        .await;
        let llm = llm(&base);
        let msgs = vec![
            Message::system("sen yardimcisın"),
            Message::user("a.rs oku"),
        ];
        let tools = vec![json!({
            "type": "function",
            "function": {
                "name": "read",
                "description": "dosya oku",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}
            }
        })];
        let token = CancellationToken::new();
        let mut deltas = vec![];
        let c = llm
            .anthropic_once(
                &msgs,
                Some(&tools),
                &mut |s: &str| deltas.push(s.to_string()),
                &token,
            )
            .await
            .unwrap();
        assert_eq!(c.content, "merhaba");
        assert_eq!(deltas, vec!["merh".to_string(), "aba".to_string()]);
        assert_eq!(c.tool_calls.len(), 1);
        assert_eq!(c.tool_calls[0].id, "tu_1");
        assert_eq!(c.tool_calls[0].ty, "function");
        assert_eq!(c.tool_calls[0].function.name, "read");
        assert_eq!(c.tool_calls[0].function.arguments, r#"{"path":"a.rs"}"#);
        let u = c.usage.as_ref().unwrap();
        assert_eq!(u.prompt_tokens, 25);
        assert_eq!(u.completion_tokens, 42);
        assert_eq!(
            u.prompt_tokens_details.as_ref().unwrap().cached_tokens,
            Some(5)
        );

        let body: Value = serde_json::from_str(&cap.body.lock().unwrap().clone().unwrap()).unwrap();
        assert_eq!(body["system"], "sen yardimcisın");
        assert_eq!(body["stream"], true);
        assert!(body.get("stream_options").is_none());
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert_eq!(body["tools"][0]["name"], "read");
        assert_eq!(
            body["tools"][0]["input_schema"]["properties"]["path"]["type"],
            "string"
        );
        assert_eq!(cap.key.lock().unwrap().as_deref(), Some("test-key"));
    }

    #[tokio::test]
    async fn anthropic_tool_results_grouped_json_fallback() {
        let (base, cap) = spawn(|_| {
            (
                StatusCode::OK,
                axum::Json(json!({
                    "content": [{"type": "text", "text": "tamam"}],
                    "usage": {"input_tokens": 10, "output_tokens": 3}
                })),
            )
                .into_response()
        })
        .await;
        let llm = llm(&base);
        let msgs = vec![
            Message::system("s"),
            Message::user("ls calistir"),
            Message::assistant(
                None,
                Some(vec![
                    ToolCall::new("c1", "ls", "{}"),
                    ToolCall::new("c2", "ls", "{}"),
                ]),
            ),
            Message::tool("c1", "ls", "dosya1"),
            Message::tool("c2", "ls", "dosya2"),
        ];
        let mut deltas = vec![];
        let c = llm
            .anthropic_once(
                &msgs,
                None,
                &mut |s: &str| deltas.push(s.to_string()),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(c.content, "tamam");
        assert_eq!(deltas, vec!["tamam".to_string()]);
        assert!(c.tool_calls.is_empty());
        let u = c.usage.as_ref().unwrap();
        assert_eq!((u.prompt_tokens, u.completion_tokens), (10, 3));

        let body: Value = serde_json::from_str(&cap.body.lock().unwrap().clone().unwrap()).unwrap();
        let msgs_body = body["messages"].as_array().unwrap();
        assert_eq!(msgs_body.len(), 3);
        assert_eq!(msgs_body[0]["role"], "user");
        assert_eq!(msgs_body[1]["role"], "assistant");
        assert_eq!(msgs_body[1]["content"][0]["type"], "tool_use");
        assert_eq!(msgs_body[1]["content"][0]["id"], "c1");
        assert_eq!(msgs_body[1]["content"][1]["id"], "c2");
        assert_eq!(msgs_body[2]["role"], "user");
        let results = msgs_body[2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|b| b["type"] == "tool_result"));
        assert_eq!(results[0]["tool_use_id"], "c1");
        assert_eq!(results[1]["tool_use_id"], "c2");
        assert_eq!(results[0]["content"], "dosya1");
    }

    #[tokio::test]
    async fn anthropic_errors_are_safe_and_retryable() {
        let (base429, _) =
            spawn(|_| (StatusCode::TOO_MANY_REQUESTS, "govde gizli").into_response()).await;
        let e = llm(&base429)
            .anthropic_once(
                &[Message::user("x")],
                None,
                &mut |_s: &str| {},
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        let s = format!("{e:#}");
        assert!(s.contains("sunucu hatasi: 429"));
        assert!(!s.contains("gizli"));
        assert!(super::super::is_retryable(&e));

        let (base500, _) =
            spawn(|_| (StatusCode::INTERNAL_SERVER_ERROR, "icu gizli").into_response()).await;
        let e = llm(&base500)
            .anthropic_once(
                &[Message::user("x")],
                None,
                &mut |_s: &str| {},
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(format!("{e:#}").contains("sunucu hatasi: 500"));

        let (base401, _) =
            spawn(|_| (StatusCode::UNAUTHORIZED, "anahtar gizli").into_response()).await;
        let e = llm(&base401)
            .anthropic_once(
                &[Message::user("x")],
                None,
                &mut |_s: &str| {},
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        let s = format!("{e:#}");
        assert!(s.contains("401"));
        assert!(!s.contains("anahtar gizli"));
        assert!(!super::super::is_retryable(&e));
    }

    #[test]
    fn anthropic_maps_system_tools_and_roles() {
        let (system, msgs) = map_messages(&[
            Message::system("a"),
            Message::system("b"),
            Message::user("u"),
            Message::assistant(
                Some("dusun".to_string()),
                Some(vec![ToolCall::new("c1", "f", r#"{"x":1}"#)]),
            ),
        ]);
        assert_eq!(system.as_deref(), Some("a\n\nb"));
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[1]["content"][0]["type"], "text");
        assert_eq!(msgs[1]["content"][1]["type"], "tool_use");
        assert_eq!(msgs[1]["content"][1]["input"]["x"], 1);

        let tools = map_tools(&[json!({
            "type": "function",
            "function": {"name": "g", "parameters": {"type": "object"}}
        })]);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "g");
        assert!(tools[0].get("description").is_none());
    }
}
