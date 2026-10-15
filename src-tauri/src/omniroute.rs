//! OmniRoute adapter over its OpenAI-compatible HTTP surface:
//! `GET /v1/models` and `POST /v1/chat/completions`. No provider-specific endpoints.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OmniConfig {
    pub base_url: String,
    pub model: String,
    pub connect_timeout_secs: u64,
    pub request_timeout_secs: u64,
    pub max_retries: u32,
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum OmniError {
    Connectivity(String),
    Timeout(String),
    Auth(String),
    RateLimited(String),
    Provider(String),
    Malformed(String),
    Config(String),
}

impl std::fmt::Display for OmniError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use OmniError::*;
        match self {
            Connectivity(m) => write!(f, "Cannot reach OmniRoute: {m}"),
            Timeout(m) => write!(f, "OmniRoute request timed out: {m}"),
            Auth(m) => write!(f, "OmniRoute rejected the credentials (check the API key): {m}"),
            RateLimited(m) => write!(f, "Rate limited by OmniRoute/provider: {m}"),
            Provider(m) => write!(f, "Provider/model error: {m}"),
            Malformed(m) => write!(f, "Malformed response from OmniRoute: {m}"),
            Config(m) => write!(f, "Configuration error: {m}"),
        }
    }
}

impl OmniError {
    fn retryable(&self) -> bool {
        matches!(self, OmniError::Connectivity(_) | OmniError::Timeout(_) | OmniError::RateLimited(_))
            || matches!(self, OmniError::Provider(m) if m.starts_with("HTTP 5"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Msg {
    pub role: String,
    pub content: String,
}

pub fn msg(role: &str, content: impl Into<String>) -> Msg {
    Msg { role: role.into(), content: content.into() }
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatResult {
    pub content: String,
    pub finish_reason: Option<String>,
    /// Model name the server reports having used (may differ for router combos).
    pub response_model: Option<String>,
    pub usage: Value,
}

/// True for loopback endpoints; anything else counts as an external provider.
pub fn is_local(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase()))
        .map(|h| h == "localhost" || h == "127.0.0.1" || h == "::1" || h.ends_with(".localhost"))
        .unwrap_or(false)
}

fn endpoint(base: &str, path: &str) -> Result<String, OmniError> {
    let base = base.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(base).map_err(|e| OmniError::Config(format!("invalid base URL '{base}': {e}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(OmniError::Config("base URL must be http or https".into()));
    }
    // Accept base URLs given with or without the /v1 suffix.
    let base = base.strip_suffix("/v1").unwrap_or(base);
    Ok(format!("{base}{path}"))
}

fn client(cfg: &OmniConfig, timeout: Duration) -> Result<reqwest::Client, OmniError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(cfg.connect_timeout_secs.max(1)))
        .timeout(timeout)
        .build()
        .map_err(|e| OmniError::Config(e.to_string()))
}

fn classify_send(e: reqwest::Error) -> OmniError {
    if e.is_timeout() {
        OmniError::Timeout(e.to_string())
    } else {
        OmniError::Connectivity(e.to_string())
    }
}

async fn classify_status(resp: reqwest::Response) -> Result<Value, OmniError> {
    let status = resp.status();
    let body = resp.text().await.map_err(classify_send)?;
    let snippet: String = body.chars().take(600).collect();
    match status.as_u16() {
        200..=299 => serde_json::from_str(&body)
            .map_err(|e| OmniError::Malformed(format!("response is not JSON ({e}): {snippet}"))),
        401 | 403 => Err(OmniError::Auth(format!("HTTP {status}: {snippet}"))),
        429 => Err(OmniError::RateLimited(format!("HTTP {status}: {snippet}"))),
        _ => Err(OmniError::Provider(format!("HTTP {status}: {snippet}"))),
    }
}

async fn with_retries<F, Fut, T>(max_retries: u32, mut f: F) -> Result<T, OmniError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, OmniError>>,
{
    let mut attempt = 0;
    loop {
        match f().await {
            Err(e) if e.retryable() && attempt < max_retries => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(500 * 2u64.pow(attempt.min(4)))).await;
            }
            other => return other,
        }
    }
}

pub async fn list_models(cfg: &OmniConfig, api_key: Option<&str>) -> Result<Vec<String>, OmniError> {
    let url = endpoint(&cfg.base_url, "/v1/models")?;
    let http = client(cfg, Duration::from_secs(cfg.connect_timeout_secs.max(1) + 15))?;
    let v = with_retries(cfg.max_retries, || async {
        let mut req = http.get(&url);
        if let Some(k) = api_key {
            req = req.bearer_auth(k);
        }
        classify_status(req.send().await.map_err(classify_send)?).await
    })
    .await?;
    let data = v
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| OmniError::Malformed("models response has no 'data' array".into()))?;
    Ok(data.iter().filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(String::from)).collect())
}

pub async fn chat(cfg: &OmniConfig, api_key: Option<&str>, messages: &[Msg]) -> Result<ChatResult, OmniError> {
    if cfg.model.trim().is_empty() {
        return Err(OmniError::Config("no draft model selected".into()));
    }
    let url = endpoint(&cfg.base_url, "/v1/chat/completions")?;
    let http = client(cfg, Duration::from_secs(cfg.request_timeout_secs.max(5)))?;
    let mut body = json!({ "model": cfg.model, "messages": messages, "stream": false });
    if let Some(t) = cfg.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(m) = cfg.max_tokens {
        body["max_tokens"] = json!(m);
    }
    let v = with_retries(cfg.max_retries, || async {
        let mut req = http.post(&url).json(&body);
        if let Some(k) = api_key {
            req = req.bearer_auth(k);
        }
        classify_status(req.send().await.map_err(classify_send)?).await
    })
    .await?;
    if let Some(err) = v.get("error") {
        return Err(OmniError::Provider(format!("error object in response: {err}")));
    }
    let choice = v
        .get("choices")
        .and_then(|c| c.get(0))
        .ok_or_else(|| OmniError::Malformed("response has no choices".into()))?;
    let content = choice
        .pointer("/message/content")
        .and_then(|c| c.as_str())
        .ok_or_else(|| OmniError::Malformed("choice has no message content".into()))?
        .to_string();
    if content.trim().is_empty() {
        return Err(OmniError::Malformed("model returned empty content".into()));
    }
    Ok(ChatResult {
        content,
        finish_reason: choice.get("finish_reason").and_then(|f| f.as_str()).map(String::from),
        response_model: v.get("model").and_then(|m| m.as_str()).map(String::from),
        usage: v.get("usage").cloned().unwrap_or(Value::Null),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn cfg(url: &str) -> OmniConfig {
        OmniConfig {
            base_url: url.into(),
            model: "test-model".into(),
            connect_timeout_secs: 2,
            request_timeout_secs: 5,
            max_retries: 1,
            temperature: None,
            max_tokens: None,
        }
    }

    #[test]
    fn locality() {
        assert!(is_local("http://localhost:20128"));
        assert!(is_local("http://127.0.0.1:20128/v1"));
        assert!(is_local("http://[::1]:20128"));
        assert!(!is_local("https://api.example.com"));
        assert!(!is_local("not a url"));
    }

    #[tokio::test]
    async fn lists_models_with_bearer() {
        let s = MockServer::start().await;
        Mock::given(method("GET")).and(path("/v1/models")).and(header("authorization", "Bearer k123"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[{"id":"a"},{"id":"b"}]})))
            .mount(&s).await;
        assert_eq!(list_models(&cfg(&s.uri()), Some("k123")).await.unwrap(), vec!["a", "b"]);
        // base URL given with /v1 suffix also works
        assert_eq!(list_models(&cfg(&format!("{}/v1", s.uri())), Some("k123")).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn classifies_errors() {
        let s = MockServer::start().await;
        Mock::given(method("POST")).and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
            .mount(&s).await;
        let e = chat(&cfg(&s.uri()), Some("x"), &[msg("user", "hi")]).await.unwrap_err();
        assert!(matches!(e, OmniError::Auth(_)), "{e:?}");

        let s = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(429)).expect(2).mount(&s).await;
        let e = chat(&cfg(&s.uri()), None, &[msg("user", "hi")]).await.unwrap_err();
        assert!(matches!(e, OmniError::RateLimited(_)), "{e:?}"); // retried once (bounded), then reported

        let s = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_string("<html>")).mount(&s).await;
        let e = chat(&cfg(&s.uri()), None, &[msg("user", "hi")]).await.unwrap_err();
        assert!(matches!(e, OmniError::Malformed(_)), "{e:?}");

        let s = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"choices":[]}))).mount(&s).await;
        let e = chat(&cfg(&s.uri()), None, &[msg("user", "hi")]).await.unwrap_err();
        assert!(matches!(e, OmniError::Malformed(_)), "{e:?}");

        let s = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(400).set_body_string("unknown model")).expect(1).mount(&s).await;
        let e = chat(&cfg(&s.uri()), None, &[msg("user", "hi")]).await.unwrap_err();
        assert!(matches!(e, OmniError::Provider(_)), "{e:?}"); // 4xx not retried
    }

    #[tokio::test]
    async fn connection_refused_is_connectivity() {
        // Port 9 on loopback is almost never listening.
        let e = list_models(&cfg("http://127.0.0.1:9"), None).await.unwrap_err();
        assert!(matches!(e, OmniError::Connectivity(_) | OmniError::Timeout(_)), "{e:?}");
    }

    #[tokio::test]
    async fn chat_ok_reports_finish_reason_and_model() {
        let s = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model":"routed-model","choices":[{"message":{"content":"hello"},"finish_reason":"length"}]
        }))).mount(&s).await;
        let r = chat(&cfg(&s.uri()), None, &[msg("user", "hi")]).await.unwrap();
        assert_eq!(r.content, "hello");
        assert_eq!(r.finish_reason.as_deref(), Some("length"));
        assert_eq!(r.response_model.as_deref(), Some("routed-model"));
    }
}
