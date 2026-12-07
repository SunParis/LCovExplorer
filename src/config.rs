//! Input validation and per-run storage.
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

#[derive(Args)]
pub struct Inputs {
    #[arg(long)]
    pub model: PathBuf,
    #[arg(long)]
    pub source: PathBuf,
    #[arg(long)]
    pub coverage: PathBuf,
    #[arg(long)]
    pub toolchain: PathBuf,
    #[arg(long)]
    pub target: String,
    #[arg(long)]
    pub seed: Option<u64>,
}

#[derive(Deserialize, Default)]
pub struct Build {
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub binaries: Vec<PathBuf>,
}

#[derive(Deserialize)]
pub struct Mapping {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Deserialize, Default)]
pub struct Toolchain {
    #[serde(default)]
    pub tools: BTreeMap<String, PathBuf>,
    #[serde(default)]
    pub build: Build,
    #[serde(default)]
    pub source_map: Vec<Mapping>,
}

pub struct Run {
    pub source: PathBuf,
    pub coverage: PathBuf,
    pub tools: Toolchain,
    pub target: String,
    pub seed: Option<u64>,
    pub work: TempDir,
}

pub enum Outcome {
    Complete(String),
    Clarification(String),
    NoCandidates(String),
}

pub fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    // TOML errors can include the original line, including credentials.
    toml::from_str(&text)
        .map_err(|_| anyhow::anyhow!("invalid configuration in {}", path.display()))
}

fn directory(path: &Path) -> Result<PathBuf> {
    let full = path
        .canonicalize()
        .with_context(|| format!("resolve {}", path.display()))?;
    ensure!(full.is_dir(), "expected directory: {}", path.display());
    Ok(full)
}

impl Run {
    pub fn load(input: Inputs) -> Result<(Self, crate::model::Client)> {
        ensure!(!input.target.trim().is_empty(), "empty target");
        let source = directory(&input.source)?;
        let coverage = directory(&input.coverage)?;
        let config = input
            .toolchain
            .canonicalize()
            .with_context(|| format!("resolve {}", input.toolchain.display()))?;
        let base = config.parent().context("missing toolchain directory")?;
        let mut tools: Toolchain = read_toml(&config)?;
        for path in tools
            .tools
            .values_mut()
            .chain(tools.build.directory.iter_mut())
            .chain(tools.build.binaries.iter_mut())
        {
            *path = base.join(&*path);
        }
        for mapping in &mut tools.source_map {
            mapping.to = base.join(&mapping.to);
        }
        let client = crate::model::Client::load(&input.model)?;
        Ok((
            Self {
                source,
                coverage,
                tools,
                target: input.target,
                seed: input.seed,
                work: tempfile::tempdir()?,
            },
            client,
        ))
    }
}
