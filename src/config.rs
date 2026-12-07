//! Input validation and per-run storage.
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Command-line inputs for one analysis, before paths are resolved.
#[derive(Args)]
pub struct Inputs {
    /// TOML file containing the model endpoint and credentials.
    #[arg(long)]
    pub model: PathBuf,
    /// Root of the source revision used to produce the coverage artifacts.
    #[arg(long)]
    pub source: PathBuf,
    /// Directory containing raw coverage artifacts or exported line reports.
    #[arg(long)]
    pub coverage: PathBuf,
    /// TOML file specifying collection tools and build-to-source path mappings.
    #[arg(long)]
    pub toolchain: PathBuf,
    /// Natural-language description used to locate the component.
    #[arg(long)]
    pub target: String,
    /// Optional seed for the two weighted draws.
    #[arg(long)]
    pub seed: Option<u64>,
}

/// Build artifacts that help collection tools interpret runtime counters.
#[derive(Deserialize, Default)]
pub struct Build {
    /// Directory to search for coverage mappings, such as GCC notes files.
    pub directory: Option<PathBuf>,
    /// Instrumented binaries and libraries corresponding to the measured build.
    #[serde(default)]
    pub binaries: Vec<PathBuf>,
}

/// Rewrites a build-time source prefix to its location in the local checkout.
#[derive(Deserialize)]
pub struct Mapping {
    /// Original prefix, matched on whole path components.
    pub from: PathBuf,
    /// Local replacement for the prefix. Relative values use the toolchain file's directory.
    pub to: PathBuf,
}

/// Tool names and filesystem locations available to the coverage planner.
#[derive(Deserialize, Default)]
pub struct Toolchain {
    /// Maps names used in plan steps to executable paths.
    #[serde(default)]
    pub tools: BTreeMap<String, PathBuf>,
    /// Additional build inputs stored separately from the runtime coverage data.
    #[serde(default)]
    pub build: Build,
    /// Source prefix mappings. The longest matching prefix takes precedence.
    #[serde(default)]
    pub source_map: Vec<Mapping>,
}

/// Resolved inputs and temporary storage shared by the stages of one analysis.
pub struct Run {
    /// Canonical source root for component paths and report citations.
    pub source: PathBuf,
    /// Canonical artifact directory inventoried by the collector.
    pub coverage: PathBuf,
    /// Toolchain with relative local paths resolved against its configuration file.
    pub tools: Toolchain,
    /// The user's original component description.
    pub target: String,
    /// Requested sampling seed. Selection generates one when this is absent.
    pub seed: Option<u64>,
    /// Owns the temporary directory containing collection attempts and generated reports.
    pub work: TempDir,
}

/// Caller-visible results of an analysis. Operational failures travel through `Result`.
pub enum Outcome {
    /// Validated Markdown report for the selected function.
    Complete(String),
    /// Candidate descriptions and paths for the caller to disambiguate.
    Clarification(String),
    /// The stage and reason that no function could be selected.
    NoCandidates(String),
}

/// Deserializes a TOML file and identifies it by path in diagnostics.
/// Parse errors omit the original text because configuration may contain credentials.
pub fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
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
    /// Resolves the input roots and toolchain paths and initializes the model client.
    /// The returned run owns a fresh workspace. Loading configuration sends no model request.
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
