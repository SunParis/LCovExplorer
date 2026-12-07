//! TOML input shared by the toolchain and model configuration loaders.

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use std::fs;
use std::path::Path;

/// Deserializes a TOML file and identifies it by path in diagnostics.
/// Parse errors omit the original text because configuration may contain credentials.
pub fn read_toml<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    toml::from_str(&text)
        .map_err(|_| anyhow::anyhow!("invalid configuration in {}", path.display()))
}
