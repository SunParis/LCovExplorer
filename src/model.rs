//! OpenAI-compatible model transport used by the analysis stages.
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client as Http;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

/// Model transport shared by the concurrent discovery and collection stages.
pub trait Model: Sync {
    /// Sends stage instructions and structured context, returning the reply text.
    /// The calling stage parses and validates the reply against its own contract.
    fn ask(&self, instructions: &str, data: &Value) -> Result<String>;
}

#[derive(Deserialize)]
struct File {
    llm: Settings,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Settings {
    url: String,
    api_key: String,
    model_name: String,
    effort: Option<String>,
}

/// Blocking client for OpenAI-compatible chat completions and Responses endpoints.
pub struct Client {
    http: Http,
    settings: Settings,
}

impl Client {
    /// Loads endpoint settings and credentials from the configuration's `[llm]` table.
    pub fn load(path: &Path) -> Result<Self> {
        let file: File = crate::config_file::read_toml(path)?;
        let http = Http::builder().timeout(Duration::from_secs(180)).build()?;
        Ok(Self {
            http,
            settings: file.llm,
        })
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
        let mut attempt = 0;
        let reply = loop {
            let reply = self
                .http
                .post(&url)
                .bearer_auth(&cfg.api_key)
                .json(&body)
                .send()
                .context("model transport")?;
            let status = reply.status();
            if status.is_success() {
                break reply;
            }
            if attempt < 2 && matches!(status.as_u16(), 429 | 502 | 503 | 504) {
                let seconds = reply
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(5 << attempt);
                if seconds <= 60 {
                    eprintln!("Model service returned {status}. Retrying in {seconds}s.");
                    std::thread::sleep(Duration::from_secs(seconds));
                    attempt += 1;
                    continue;
                }
            }
            bail!("model service returned {status}");
        };
        let result: Value = reply.json().context("model response JSON")?;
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
