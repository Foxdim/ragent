mod anthropic;
pub mod fallback;
pub mod sse;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sse::SseParser;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use crate::config::LlmConfig;

// ---------- Tel mesaj tipleri (OpenAI uyumlu, alan sirasi sabit) ----------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub function: FunctionCall,
}

impl ToolCall {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            ty: "function".into(),
            function: FunctionCall {
                name: name.into(),
                arguments: arguments.into(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }
    }
    pub fn assistant(content: Option<String>, tool_calls: Option<Vec<ToolCall>>) -> Self {
        Self {
            role: "assistant".into(),
            content,
            tool_calls,
            tool_call_id: None,
            name: None,
        }
    }
    pub fn tool(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            name: Some(name.into()),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UsageDetails {
    #[serde(default)]
    pub cached_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub prompt_tokens_details: Option<UsageDetails>,
}

/// llama.cpp `timings` alani (opsiyonel).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LlamaTimings {
    #[serde(default)]
    pub prompt_n: Option<u64>,
    #[serde(default)]
    pub cache_n: Option<u64>,
    #[serde(default)]
    pub prompt_per_second: Option<f64>,
    #[serde(default)]
    pub predicted_per_second: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<Usage>,
    pub timings: Option<LlamaTimings>,
}

// ---------- Akumulator: parcali delta'lari birlestir ----------

#[derive(Debug, Default)]
pub struct Accumulator {
    pub content: String,
    pub calls: Vec<ToolCall>,
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    timings: Option<LlamaTimings>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
}

#[derive(Deserialize, Default)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<TcDelta>>,
}

#[derive(Deserialize)]
struct TcDelta {
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<FnDelta>,
}

#[derive(Deserialize)]
struct FnDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    fn merge_chunk(&mut self, chunk: &Chunk) {
        for choice in &chunk.choices {
            if let Some(c) = &choice.delta.content {
                self.content.push_str(c);
            }
            if let Some(tcs) = &choice.delta.tool_calls {
                for tc in tcs {
                    while self.calls.len() <= tc.index {
                        self.calls.push(ToolCall {
                            id: String::new(),
                            ty: "function".into(),
                            function: FunctionCall {
                                name: String::new(),
                                arguments: String::new(),
                            },
                        });
                    }
                    let slot = &mut self.calls[tc.index];
                    if let Some(id) = &tc.id {
                        if !id.is_empty() {
                            slot.id = id.clone();
                        }
                    }
                    if let Some(fd) = &tc.function {
                        if let Some(n) = &fd.name {
                            slot.function.name.push_str(n);
                        }
                        if let Some(a) = &fd.arguments {
                            slot.function.arguments.push_str(a);
                        }
                    }
                }
            }
        }
    }

    pub fn into_completion(
        self,
        usage: Option<Usage>,
        timings: Option<LlamaTimings>,
    ) -> Completion {
        Completion {
            content: self.content,
            tool_calls: self.calls,
            usage,
            timings,
        }
    }
}

// ---------- Client ----------

#[derive(Clone)]
pub struct Llm {
    client: reqwest::Client,
    cfg: LlmConfig,
    sem: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Llm {
    pub fn new(mut cfg: LlmConfig) -> Result<Self> {
        cfg.base_url = LlmConfig::endpoint(&cfg.provider, &cfg.base_url)?;
        if cfg.concurrency == 0 {
            cfg.concurrency = if crate::config::is_local_endpoint(&cfg.base_url) {
                1
            } else {
                4
            };
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .tcp_nodelay(true)
            .build()
            .context("http client olusturulamadi")?;
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(cfg.concurrency.clamp(1, 16)));
        Ok(Self { client, cfg, sem })
    }

    /// Ayni model uzerinden eszamanlı istek limiti (RAGENT_PROMPT.md §10).
    pub fn concurrency(&self) -> usize {
        self.cfg.concurrency
    }

    pub fn cfg(&self) -> &LlmConfig {
        &self.cfg
    }

    pub async fn models(&self) -> Result<Vec<String>> {
        self.require_credentials()?;
        let url = format!("{}/models", self.cfg.base_url.trim_end_matches('/'));
        let mut req = self.client.get(url).timeout(Duration::from_secs(12));
        if self.cfg.provider == "anthropic" {
            req = req
                .header("x-api-key", &self.cfg.api_key)
                .header("anthropic-version", "2023-06-01")
                .query(&[("limit", 1000)]);
        } else if !self.cfg.api_key.is_empty() {
            req = req.bearer_auth(&self.cfg.api_key);
        }
        let response = req.send().await.context("Sağlayıcıya bağlanılamadı")?;
        anyhow::ensure!(
            response.status().is_success(),
            "Model listesi: HTTP {}",
            response.status()
        );
        let data: Value = response.json().await.context("Geçersiz model listesi")?;
        let list = data["data"].as_array().context("Model listesi alınamadı")?;
        Ok(list
            .iter()
            .filter_map(|m| m["id"].as_str().map(str::to_owned))
            .collect())
    }

    fn require_credentials(&self) -> Result<()> {
        if self.cfg.base_url == LlmConfig::endpoint(&self.cfg.provider, "")?
            && self.cfg.api_key.is_empty()
        {
            bail!("Seçilen sağlayıcı için API anahtarı gerekli");
        }
        Ok(())
    }

    /// Istek govdesi. extra_body config'ten birlestirilir (cache_prompt vb).
    pub fn build_body(&self, messages: &[Message], tools: Option<&[Value]>, stream: bool) -> Value {
        let mut body = json!({
            "model": self.cfg.model,
            "messages": messages,
            "stream": stream,
        });
        if self.cfg.base_url == "https://api.openai.com/v1" {
            body["max_completion_tokens"] = json!(self.cfg.max_tokens);
        } else {
            body["temperature"] = json!(self.cfg.temperature);
            body["max_tokens"] = json!(self.cfg.max_tokens);
        }
        if stream {
            body["stream_options"] = json!({ "include_usage": true });
        }
        if let Some(tools) = tools {
            if !tools.is_empty() {
                body["tools"] = Value::Array(tools.to_vec());
            }
        }
        if let Some(obj) = body.as_object_mut() {
            for (k, v) in &self.cfg.extra_body {
                obj.insert(k.clone(), v.clone());
            }
        }
        body
    }

    fn url(&self) -> String {
        format!(
            "{}/chat/completions",
            self.cfg.base_url.trim_end_matches('/')
        )
    }

    /// Akisli sohbet. on_delta her content parcasini aninda alir.
    /// Ag hatasi / 429 / 5xx icin 2 yeniden deneme (ustel bekleme).
    pub async fn chat(
        &self,
        messages: &[Message],
        tools: Option<&[Value]>,
        mut on_delta: impl FnMut(&str) + Send,
        cancel: &CancellationToken,
    ) -> Result<Completion> {
        anyhow::ensure!(
            !self.cfg.model.is_empty(),
            "Önce bir sağlayıcı ve model seçin"
        );
        self.require_credentials()?;
        // Model bazlı eşzamanlılık: izin sayısı aşılmazsa bekle.
        let _permit = tokio::select! {
            permit = self.sem.acquire() => permit.context("llm kapatildi")?,
            _ = cancel.cancelled() => bail!("iptal edildi"),
        };
        let mut last_err = None;
        let attempts = self.cfg.max_attempts.clamp(1, 3);
        for attempt in 0..attempts {
            if attempt > 0 {
                let backoff = Duration::from_millis(500 * 2u64.pow(attempt - 1));
                tokio::select! {
                    _ = tokio::time::sleep(backoff) => {}
                    _ = cancel.cancelled() => bail!("iptal edildi"),
                }
            }
            let fallback;
            let model =
                if attempt > 0 && attempt + 1 == attempts && !self.cfg.fallback_model.is_empty() {
                    let mut cfg = self.cfg.clone();
                    cfg.model = cfg.fallback_model.clone();
                    fallback = Self::new(cfg)?;
                    &fallback
                } else {
                    self
                };
            match model
                .chat_once(messages, tools, &mut on_delta, cancel)
                .await
            {
                Ok(c) => return Ok(c),
                Err(e) => {
                    if cancel.is_cancelled() {
                        bail!("iptal edildi");
                    }
                    if !is_retryable(&e) {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        }
        // Tekrarlayan başarısızlıkta güçlü modele yükselt (§10 escalation).
        if !self.cfg.escalation_model.is_empty() && last_err.as_ref().is_some_and(is_retryable) {
            let mut cfg = self.cfg.clone();
            cfg.model = cfg.escalation_model.clone();
            let escalated = Self::new(cfg)?;
            let result = escalated
                .chat_once(messages, tools, &mut on_delta, cancel)
                .await;
            if result.is_ok() {
                return result;
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("bilinmeyen hata")))
    }

    async fn chat_once(
        &self,
        messages: &[Message],
        tools: Option<&[Value]>,
        on_delta: &mut (dyn FnMut(&str) + Send),
        cancel: &CancellationToken,
    ) -> Result<Completion> {
        if self.cfg.provider == "anthropic" {
            return self.anthropic_once(messages, tools, on_delta, cancel).await;
        }
        let body = self.build_body(messages, tools, true);
        let mut req = self
            .client
            .post(self.url())
            .header("content-type", "application/json")
            .json(&body)
            .timeout(Duration::from_secs(self.cfg.timeout_s));
        if !self.cfg.api_key.is_empty() {
            req = req.bearer_auth(&self.cfg.api_key);
        }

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
            // Bazı sunucular stream istegini JSON olarak dondurur.
            let text = tokio::select! {
                r = resp.text() => r?,
                _ = cancel.cancelled() => bail!("iptal edildi"),
            };
            let v: Value = serde_json::from_str(&text).context("yanit JSON degil")?;
            let usage =
                serde_json::from_value::<Usage>(v.get("usage").cloned().unwrap_or(Value::Null))
                    .ok();
            let timings = serde_json::from_value::<LlamaTimings>(
                v.get("timings").cloned().unwrap_or(Value::Null),
            )
            .ok();
            let msg = v
                .get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("message"))
                .ok_or_else(|| anyhow!("bos yanit"))?;
            let content = msg
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string();
            if !content.is_empty() {
                on_delta(&content);
            }
            let tool_calls = msg
                .get("tool_calls")
                .and_then(|t| serde_json::from_value::<Vec<ToolCall>>(t.clone()).ok())
                .unwrap_or_default();
            return Ok(Completion {
                content,
                tool_calls,
                usage,
                timings,
            });
        }

        // SSE akisi.
        let mut stream = resp.bytes_stream();
        let mut parser = SseParser::new();
        let mut acc = Accumulator::new();
        let mut usage = None;
        let mut timings = None;

        loop {
            let next = tokio::select! {
                r = futures_util::StreamExt::next(&mut stream) => r,
                _ = cancel.cancelled() => {
                    bail!("iptal edildi")
                }
            };
            let eof = next.is_none();
            let events = match next {
                Some(Ok(bytes)) => parser.push(bytes),
                Some(Err(_)) => bail!("Model yanıtı kesildi"),
                None => parser.push("\n\n"),
            };
            for data in events {
                if data == "[DONE]" {
                    return Ok(acc.into_completion(usage, timings));
                }
                let chunk: Chunk = serde_json::from_str(&data).context("Geçersiz model yanıtı")?;
                anyhow::ensure!(
                    chunk
                        .choices
                        .iter()
                        .flat_map(|c| c.delta.tool_calls.iter().flatten())
                        .all(|t| t.index < 128),
                    "Geçersiz araç numarası"
                );
                let before = acc.content.len();
                acc.merge_chunk(&chunk);
                usage = chunk.usage.or(usage);
                timings = chunk.timings.or(timings);
                if acc.content.len() > before {
                    on_delta(&acc.content[before..]);
                }
            }
            if eof {
                return Ok(acc.into_completion(usage, timings));
            }
        }
    }
}

fn is_retryable(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}");
    s.contains("baglanti hatasi")
        || s.contains("sunucu hatasi")
        || s.contains("timed out")
        || s.contains("operation timed out")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_is_stable_and_merges_extra_body() {
        let mut cfg = LlmConfig::default();
        cfg.extra_body
            .insert("cache_prompt".into(), Value::Bool(true));
        let llm = Llm::new(cfg).unwrap();
        let msgs = vec![Message::system("s"), Message::user("u")];
        let b1 = llm.build_body(&msgs, None, true);
        let b2 = llm.build_body(&msgs, None, true);
        assert_eq!(
            b1.to_string(),
            b2.to_string(),
            "ayni girdi -> byte-byte ayni govde"
        );
        assert_eq!(b1["cache_prompt"], Value::Bool(true));
        assert_eq!(b1["stream_options"]["include_usage"], Value::Bool(true));
    }

    #[test]
    fn tools_array_order_preserved() {
        let llm = Llm::new(LlmConfig::default()).unwrap();
        let tools = vec![json!({"n": "a"}), json!({"n": "b"}), json!({"n": "c"})];
        let body = llm.build_body(&[], Some(&tools), false);
        let arr = body["tools"].as_array().unwrap();
        assert_eq!(arr[0]["n"], "a");
        assert_eq!(arr[2]["n"], "c");
    }

    #[test]
    fn message_serialization_skips_none() {
        let m = Message::user("selam");
        let s = serde_json::to_string(&m).unwrap();
        assert_eq!(s, r#"{"role":"user","content":"selam"}"#);
    }

    #[test]
    fn accumulator_merges_split_tool_call() {
        let mut acc = Accumulator::new();
        let c1: Chunk = serde_json::from_str(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"re","arguments":"{\"path\""}}]}}]}"#,
        )
        .unwrap();
        let c2: Chunk = serde_json::from_str(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"ad","arguments":":\"x.rs\"}"}}]}}]}"#,
        )
        .unwrap();
        acc.merge_chunk(&c1);
        acc.merge_chunk(&c2);
        assert_eq!(acc.calls.len(), 1);
        assert_eq!(acc.calls[0].id, "c1");
        assert_eq!(acc.calls[0].function.name, "read");
        assert_eq!(acc.calls[0].function.arguments, r#"{"path":"x.rs"}"#);
    }

    #[test]
    fn accumulator_parallel_tool_calls() {
        let mut acc = Accumulator::new();
        let c: Chunk = serde_json::from_str(
            r#"{"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"a","function":{"name":"ls","arguments":"{}"}},
                {"index":1,"id":"b","function":{"name":"read","arguments":"{}"}}
            ]}}]}"#,
        )
        .unwrap();
        acc.merge_chunk(&c);
        assert_eq!(acc.calls.len(), 2);
        assert_eq!(acc.calls[0].function.name, "ls");
        assert_eq!(acc.calls[1].function.name, "read");
    }

    #[test]
    fn retryable_detection() {
        assert!(is_retryable(&anyhow!("baglanti hatasi: x")));
        assert!(is_retryable(&anyhow!("sunucu hatasi: 500")));
        assert!(!is_retryable(&anyhow!("http 404: not found")));
    }

    #[test]
    fn local_default_concurrency_is_one_and_remote_four() {
        let local = Llm::new(LlmConfig {
            base_url: "http://127.0.0.1:8080/v1".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(local.concurrency(), 1);
        let remote = Llm::new(LlmConfig {
            base_url: "https://example.org/v1".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(remote.concurrency(), 4);
    }

    #[tokio::test]
    async fn semaphore_limits_concurrent_chats() {
        let llm = Llm::new(LlmConfig {
            base_url: "http://127.0.0.1:9/v1".into(),
            concurrency: 1,
            model: "m".into(),
            timeout_s: 1,
            ..Default::default()
        })
        .unwrap();
        let cancel = CancellationToken::new();
        // Port 9 kapalı: ilk istek bağlanma hatasıyla biterken ikincisi izne hazır olmalı.
        let first = tokio::spawn({
            let llm = llm.clone();
            let cancel = cancel.clone();
            async move {
                llm.chat(&[Message::user("a")], None, |_| {}, &cancel)
                    .await
                    .is_err()
            }
        });
        let second = tokio::spawn({
            let llm = llm.clone();
            let cancel = cancel.clone();
            async move {
                llm.chat(&[Message::user("b")], None, |_| {}, &cancel)
                    .await
                    .is_err()
            }
        });
        assert!(first.await.unwrap());
        assert!(second.await.unwrap());
    }
}
