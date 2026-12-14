//! OpenAI-compatible model transport with a client-wide retry policy.
mod retry;

use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::Client as Http;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

pub use retry::RetryExhausted;
pub(crate) use retry::ask_checked;

/// Additional attempts per call when the client configuration omits the limit.
pub const DEFAULT_MAX_RETRIES: usize = 10;

fn default_max_retries() -> usize {
    DEFAULT_MAX_RETRIES
}

/// Model transport shared by the concurrent discovery and collection stages.
pub trait Model: Sync {
    /// Performs one transport attempt. The model layer owns retries and validation.
    fn request_once(&self, instructions: &str, data: &Value) -> Result<String>;

    /// Returns the retry limit configured for this model.
    fn max_retries(&self) -> usize {
        DEFAULT_MAX_RETRIES
    }

    /// Accepts any reply text and uses the client's configured retry count.
    ///
    /// # Errors
    ///
    /// Returns permanent errors immediately. The error includes
    /// [`RetryExhausted`] when all attempts have failed.
    fn ask(&self, instructions: &str, data: &Value) -> Result<String> {
        self.ask_with_validator(instructions, data, None)
    }

    /// Sends a request with an optional predicate on the returned text.
    ///
    /// A missing validator accepts every text reply. Rejected replies and
    /// transient failures share the client's limit for this call.
    ///
    /// # Errors
    ///
    /// Returns permanent errors immediately. The error includes
    /// [`RetryExhausted`] when all attempts have failed.
    fn ask_with_validator(
        &self,
        instructions: &str,
        data: &Value,
        validate: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<String> {
        retry::call(
            self,
            instructions,
            data,
            |text, _| {
                ensure!(
                    validate.is_none_or(|accept| accept(text)),
                    "model output rejected"
                );
                Ok(text.to_owned())
            },
            None,
        )
    }
}

/// Connection and inference settings for one analysis.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Settings {
    /// Base URL or full chat completions or Responses endpoint.
    pub url: String,
    /// Bearer credential sent to the endpoint.
    pub api_key: String,
    /// Model identifier accepted by the endpoint.
    pub model_name: String,
    /// Reasoning effort for models that support it.
    pub effort: Option<String>,
    /// Additional attempts per call. Zero permits only the initial attempt.
    #[serde(default = "default_max_retries")]
    pub max_retries: usize,
}

/// Blocking client for OpenAI-compatible chat completions and Responses endpoints.
pub struct Client {
    http: Http,
    settings: Settings,
}

impl Client {
    /// Initializes the transport without making a model request.
    pub fn new(settings: Settings) -> Result<Self> {
        let http = Http::builder()
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(180))
            .build()?;
        Ok(Self { http, settings })
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<Value> {
        let reply = self
            .http
            .post(url)
            .bearer_auth(&self.settings.api_key)
            .json(body)
            .send()
            .map_err(reqwest::Error::without_url)?;
        let delay = reply
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok());
        // A server can send headers and stall before delivering the body.
        let bytes = reply
            .error_for_status()
            .and_then(|reply| reply.bytes())
            .map_err(|error| retry::http_error(error, delay))?;
        serde_json::from_slice(&bytes).context("model response JSON")
    }
}

impl Model for Client {
    fn max_retries(&self) -> usize {
        self.settings.max_retries
    }

    fn request_once(&self, instructions: &str, data: &Value) -> Result<String> {
        let cfg = &self.settings;
        let base = cfg.url.trim_end_matches('/');
        let url = if base.ends_with("/chat/completions") || base.ends_with("/responses") {
            base.to_owned()
        } else if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        };
        let responses = url.ends_with("/responses");
        let mut body = if responses {
            json!({"model":cfg.model_name,"instructions":instructions,"input":data.to_string()})
        } else {
            json!({"model":cfg.model_name,"messages":[{"role":"system","content":instructions},{"role":"user","content":data.to_string()}]})
        };
        if data.get("stage").is_some() {
            if responses {
                body["text"] = json!({"format":{"type":"json_object"}});
            } else {
                body["response_format"] = json!({"type":"json_object"});
            }
        }
        if let Some(effort) = &cfg.effort {
            if responses {
                body["reasoning"] = json!({"effort":effort});
            } else {
                body["reasoning_effort"] = json!(effort);
            }
        }
        let result = self.post_json(&url, &body)?;
        if let Some(text) = result
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
        {
            return Ok(text.to_owned());
        }
        if let Some(items) = result["output"].as_array() {
            let text: String = items
                .iter()
                .filter_map(|v| v["content"].as_array())
                .flatten()
                .filter_map(|v| v["text"].as_str())
                .collect();
            if !text.is_empty() {
                return Ok(text);
            }
        }
        bail!("model response has no text")
    }
}

/// Accept a JSON reply, including a single Markdown code fence.
pub fn parse_json(text: &str) -> Result<Value> {
    let text = text.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .and_then(|v| v.strip_suffix("```"))
        .unwrap_or(text);
    serde_json::from_str(text.trim()).context("invalid model JSON")
}

#[cfg(test)]
mod tests;
