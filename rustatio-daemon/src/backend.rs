//! How the daemon talks to the app: its REST API (`/api/...`) and the stream of its logs.
//!
//! The daemon only depends on the [`Backend`] trait; [`HttpBackend`] speaks to the server, or to
//! the loopback bridge of the desktop app, which expose the same routes.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream};
use futures_util::StreamExt;
use serde_json::Value;

use crate::logger::DaemonLog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

impl Method {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// Lines of the log stream of the app (server-sent events), as received.
pub type LogLines = BoxStream<'static, Result<String, String>>;

#[async_trait]
pub trait Backend: Send + Sync {
    /// The app answers its health check.
    async fn health(&self) -> bool;

    /// Calls `/api/<endpoint>`. The answer is the JSON of a successful call that carries data,
    /// `None` when the call failed or answered without data.
    async fn request(
        &self,
        method: Method,
        endpoint: &str,
        payload: Option<Value>,
    ) -> Option<Value>;

    /// Connects to `/api/logs`.
    async fn logs(&self) -> Result<LogLines, String>;
}

const MAX_ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(3);

pub struct HttpBackend {
    base_url: String,
    token: Option<String>,
    client: reqwest::Client,
    log: Arc<DaemonLog>,
}

impl HttpBackend {
    pub fn new(base_url: &str, token: Option<String>, log: Arc<DaemonLog>) -> Self {
        // The app is on this machine: never go through a proxy
        let client = reqwest::Client::builder().no_proxy().build().unwrap_or_default();
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.filter(|token| !token.is_empty()),
            client,
            log,
        }
    }

    fn builder(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        let builder = self.client.request(method, url).header("Accept", "application/json");
        match &self.token {
            Some(token) => builder.bearer_auth(token),
            None => builder,
        }
    }

    async fn attempt(
        &self,
        method: Method,
        url: &str,
        payload: Option<&Value>,
    ) -> Result<Option<Value>, String> {
        let verb = match method {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        };
        let mut request = self.builder(verb, url).timeout(REQUEST_TIMEOUT);
        if let (Some(payload), Method::Post | Method::Patch) = (payload, method) {
            request = request.json(payload);
        }

        let response = request.send().await.map_err(|e| e.to_string())?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }
        let data: Value = response.json().await.map_err(|e| e.to_string())?;
        self.log
            .log(&format!("API Response <- {} {url} Status: {status}", method.as_str()), "trace");
        Ok(Some(data))
    }
}

/// What a successful answer is worth: the JSON when it carries data, nothing otherwise.
fn answer_of(data: Value) -> Result<Option<Value>, ()> {
    let carries_data = |keys: &[&str]| keys.iter().any(|key| data.get(key).is_some());
    if data.get("success") == Some(&Value::Bool(true)) {
        return Ok(carries_data(&["data", "stats", "config"]).then_some(data));
    }
    if carries_data(&["data"]) {
        return Ok(Some(data));
    }
    // Neither a success nor data: try again
    Err(())
}

#[async_trait]
impl Backend for HttpBackend {
    async fn health(&self) -> bool {
        let url = format!("{}/health", self.base_url);
        let Ok(response) =
            self.builder(reqwest::Method::GET, &url).timeout(HEALTH_TIMEOUT).send().await
        else {
            return false;
        };
        response.text().await.is_ok_and(|text| text == "OK")
    }

    async fn request(
        &self,
        method: Method,
        endpoint: &str,
        payload: Option<Value>,
    ) -> Option<Value> {
        let url = format!("{}/api/{endpoint}", self.base_url);
        self.log.log(
            &format!("API Request -> {} {url} with payload: {payload:?}", method.as_str()),
            "trace",
        );

        for attempt in 1..=MAX_ATTEMPTS {
            match self.attempt(method, &url, payload.as_ref()).await {
                Ok(Some(data)) => {
                    if let Ok(answer) = answer_of(data) {
                        return answer;
                    }
                }
                Ok(None) => {}
                Err(error) if attempt == MAX_ATTEMPTS => {
                    self.log.log(
                        &format!(
                            "Failed to {} {endpoint} after {MAX_ATTEMPTS} attempts. Error: {error}",
                            method.as_str()
                        ),
                        "f_error",
                    );
                }
                Err(_) => {
                    self.log.log(
                        &format!(
                            "Attempt {attempt} failed for {} {endpoint}. Retrying in 2 seconds...",
                            method.as_str()
                        ),
                        "f_error",
                    );
                    tokio::time::sleep(RETRY_DELAY).await;
                }
            }
        }
        None
    }

    async fn logs(&self) -> Result<LogLines, String> {
        let url = format!("{}/api/logs", self.base_url);
        let response = self
            .builder(reqwest::Method::GET, &url)
            .header("Accept", "text/event-stream")
            .header("Cache-Control", "no-cache")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        Ok(lines_of(response.bytes_stream()))
    }
}

struct LineReader {
    bytes: BoxStream<'static, reqwest::Result<bytes::Bytes>>,
    buffer: Vec<u8>,
    ready: VecDeque<String>,
    failed: bool,
}

/// Splits a byte stream into lines (`\n` or `\r\n`).
fn lines_of(
    bytes: impl futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Send + 'static,
) -> LogLines {
    let reader = LineReader {
        bytes: bytes.boxed(),
        buffer: Vec::new(),
        ready: VecDeque::new(),
        failed: false,
    };

    stream::unfold(reader, |mut reader| async move {
        loop {
            if let Some(line) = reader.ready.pop_front() {
                return Some((Ok(line), reader));
            }
            if reader.failed {
                return None;
            }
            match reader.bytes.next().await {
                Some(Ok(chunk)) => {
                    reader.buffer.extend_from_slice(&chunk);
                    while let Some(end) = reader.buffer.iter().position(|byte| *byte == b'\n') {
                        let line: Vec<u8> = reader.buffer.drain(..=end).collect();
                        let text = String::from_utf8_lossy(&line);
                        reader.ready.push_back(text.trim_end_matches(['\r', '\n']).to_string());
                    }
                }
                Some(Err(e)) => {
                    reader.failed = true;
                    return Some((Err(e.to_string()), reader));
                }
                None => return None,
            }
        }
    })
    .boxed()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_success_with_data_is_an_answer() {
        let answer = answer_of(json!({ "success": true, "data": [1] })).unwrap();
        assert_eq!(answer, Some(json!({ "success": true, "data": [1] })));
        assert!(answer_of(json!({ "success": true, "stats": {} })).unwrap().is_some());
    }

    #[test]
    fn a_success_without_data_is_not() {
        assert_eq!(answer_of(json!({ "success": true })).unwrap(), None);
    }

    #[test]
    fn data_without_success_is_an_answer_and_anything_else_is_retried() {
        assert!(answer_of(json!({ "data": [] })).unwrap().is_some());
        assert!(answer_of(json!({ "success": false, "error": "x" })).is_err());
        assert!(answer_of(json!([])).is_err());
    }

    #[tokio::test]
    async fn lines_are_rebuilt_from_chunks() {
        let chunks = vec![
            Ok(bytes::Bytes::from("data: {\"a\"")),
            Ok(bytes::Bytes::from(":1}\r\n\r\n: keep")),
            Ok(bytes::Bytes::from("alive\ndata: 2\n")),
        ];
        let lines: Vec<_> = lines_of(stream::iter(chunks)).collect().await;
        let lines: Vec<String> = lines.into_iter().map(Result::unwrap).collect();
        assert_eq!(lines, vec!["data: {\"a\":1}", "", ": keepalive", "data: 2"]);
    }
}
