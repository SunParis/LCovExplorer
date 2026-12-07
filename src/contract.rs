//! Validation of the JSON Schema vocabulary used by the bundled model contracts.
use anyhow::{Context, Result, ensure};
use serde_json::Value;

/// Schema for a model-generated, versioned coverage collection plan.
pub const PLAN: &str = include_str!("../docs/design/contracts/collection-plan.schema.json");
/// Schema for a source-backed explanation of a sampled function.
pub const EXPLANATION: &str = include_str!("../docs/design/contracts/explanation.schema.json");

/// Checks a model reply against the schema vocabulary used by the bundled contracts.
/// Callers check filesystem paths and measured line numbers separately.
pub fn validate(contract: &str, value: &Value) -> Result<()> {
    let root: Value = serde_json::from_str(contract)?;
    check(&root, &root, value, "$")
}

fn check(root: &Value, rule: &Value, value: &Value, path: &str) -> Result<()> {
    if let Some(reference) = rule["$ref"].as_str() {
        let target = root
            .pointer(reference.trim_start_matches('#'))
            .context("unknown schema reference")?;
        return check(root, target, value, path);
    }
    if let Some(exact) = rule.get("const") {
        ensure!(exact == value, "{path}: expected {exact}");
    }
    if let Some(choices) = rule["enum"].as_array() {
        ensure!(choices.contains(value), "{path}: unsupported value");
    }
    match rule["type"].as_str() {
        Some("object") => {
            let obj = value
                .as_object()
                .with_context(|| format!("{path}: expected object"))?;
            if let Some(keys) = rule["required"].as_array() {
                for key in keys.iter().filter_map(Value::as_str) {
                    ensure!(obj.contains_key(key), "{path}: missing {key}");
                }
            }
            for (key, v) in obj {
                if let Some(property) = rule["properties"].get(key) {
                    check(root, property, v, &format!("{path}.{key}"))?;
                } else {
                    ensure!(
                        rule["additionalProperties"] != false,
                        "{path}: unknown {key}"
                    );
                }
            }
        }
        Some("array") => {
            let items = value
                .as_array()
                .with_context(|| format!("{path}: expected array"))?;
            ensure!(
                items.len() >= rule["minItems"].as_u64().unwrap_or(0) as usize,
                "{path}: too few items"
            );
            for (i, item) in items.iter().enumerate() {
                if rule["uniqueItems"] == true {
                    ensure!(!items[..i].contains(item), "{path}: duplicate item");
                }
                check(root, &rule["items"], item, &format!("{path}[{i}]"))?;
            }
        }
        Some("string") => {
            let text = value
                .as_str()
                .with_context(|| format!("{path}: expected string"))?;
            ensure!(
                text.chars().count() >= rule["minLength"].as_u64().unwrap_or(0) as usize,
                "{path}: empty string"
            );
        }
        Some("integer") => {
            let n = value
                .as_i64()
                .with_context(|| format!("{path}: expected integer"))?;
            ensure!(
                n >= rule["minimum"].as_i64().unwrap_or(i64::MIN),
                "{path}: below minimum"
            );
        }
        _ => {}
    }
    Ok(())
}
