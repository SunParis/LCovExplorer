//! OpenAI-compatible model transport used by the analysis stages.
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client as Http;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

pub trait Model: Sync {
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

pub struct Client {
    http: Http,
    settings: Settings,
}

impl Client {
    pub fn load(path: &Path) -> Result<Self> {
        let file: File = crate::config::read_toml(path)?;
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
        if let Some(effort) = &cfg.effort {
            if responses {
                body["reasoning"] = json!({"effort":effort});
            } else {
                body["reasoning_effort"] = json!(effort);
            }
        }
        let reply = self
            .http
            .post(url)
            .bearer_auth(&cfg.api_key)
            .json(&body)
            .send()
            .context("model transport")?;
        if !reply.status().is_success() {
            bail!("model service returned {}", reply.status());
        }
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
