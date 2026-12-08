//! OpenAI-compatible model transport used by the analysis stages.
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client as Http;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

// A retry follows the initial call. Successful source queries use a separate budget.
pub(crate) const MAX_RETRIES: usize = 10;

/// Model transport shared by the concurrent discovery and collection stages.
pub trait Model: Sync {
    /// Sends stage instructions and structured context, returning the reply text.
    /// The calling stage parses and validates the reply against its own contract.
    fn ask(&self, instructions: &str, data: &Value) -> Result<String>;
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
}

/// Blocking client for OpenAI-compatible chat completions and Responses endpoints.
pub struct Client {
    http: Http,
    settings: Settings,
}

impl Client {
    /// Initializes the transport without making a model request.
    pub fn new(settings: Settings) -> Result<Self> {
        let http = Http::builder().timeout(Duration::from_secs(180)).build()?;
        Ok(Self { http, settings })
    }

    fn post_json(&self, url: &str, body: &Value, stage: &str) -> Result<Value> {
        for attempt in 0..=MAX_RETRIES {
            let mut delay = (1u64 << attempt).min(30);
            let response = self
                .http
                .post(url)
                .bearer_auth(&self.settings.api_key)
                .json(body)
                .send();
            // Include the body read in the attempt: a server may send headers and then stall.
            let bytes = response.and_then(|reply| {
                if let Some(seconds) = reply
                    .headers()
                    .get("retry-after")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse().ok())
                {
                    delay = seconds;
                }
                reply.error_for_status()?.bytes()
            });
            match bytes {
                Ok(bytes) => return serde_json::from_slice(&bytes).context("model response JSON"),
                Err(error) => {
                    let transient = error.is_timeout()
                        || error.is_connect()
                        || error.is_body()
                        || error.status().is_some_and(|s| {
                            matches!(s.as_u16(), 408 | 429 | 500 | 502 | 503 | 504)
                        });
                    let error = anyhow::Error::from(error.without_url());
                    if !transient || attempt == MAX_RETRIES || delay > 60 {
                        bail!(
                            "{stage} model request failed on attempt {}: {error:#}",
                            attempt + 1
                        );
                    }
                    eprintln!(
                        "{stage}: model request failed ({error:#}), retry {}/{MAX_RETRIES} in {delay}s",
                        attempt + 1
                    );
                    std::thread::sleep(Duration::from_secs(delay));
                }
            }
        }
        unreachable!("the last request either returns a response or an error")
    }
}

impl Model for Client {
    fn ask(&self, instructions: &str, data: &Value) -> Result<String> {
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
        let result = self.post_json(&url, &body, data["stage"].as_str().unwrap_or("model"))?;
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
