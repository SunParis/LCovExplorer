//! Input validation and per-run storage.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub use crate::config_file::read_toml;

/// Seed used by both input modes when the caller omits it.
pub const DEFAULT_SEED: u64 = 42;

/// Complete analysis settings before local paths are resolved.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    /// Root of the source revision used to produce the coverage artifacts.
    pub source: PathBuf,
    /// Directory containing raw artifacts or exported reports.
    pub coverage: PathBuf,
    /// Natural-language component description.
    pub target: String,
    /// Optional seed for the two weighted draws.
    pub seed: Option<u64>,
    /// Model endpoint and credentials.
    pub llm: crate::model::Settings,
    /// Tools and build metadata used by the collection planner.
    #[serde(default)]
    pub toolchain: Toolchain,
}

/// Build artifacts that help collection tools interpret runtime counters.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Build {
    /// Directory to search for coverage mappings, such as GCC notes files.
    pub directory: Option<PathBuf>,
    /// Instrumented binaries and libraries corresponding to the measured build.
    #[serde(default)]
    pub binaries: Vec<PathBuf>,
}

/// Rewrites a build-time source prefix to its location in the local checkout.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    /// Original prefix, matched on whole path components.
    pub from: PathBuf,
    /// Local replacement for the prefix. Relative values use the input mode's base directory.
    pub to: PathBuf,
}

/// Tool names and filesystem locations available to the coverage planner.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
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
    /// Toolchain with absolute local paths.
    pub tools: Toolchain,
    /// The user's original component description.
    pub target: String,
    /// Requested sampling seed. Selection uses `DEFAULT_SEED` when this is absent.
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
    pub fn load(input: Inputs, base: &Path) -> Result<(Self, crate::model::Client)> {
        ensure!(!input.target.trim().is_empty(), "empty target");
        let source = directory(&base.join(input.source))?;
        let coverage = directory(&base.join(input.coverage))?;
        let mut tools = input.toolchain;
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
        let client = crate::model::Client::new(input.llm)?;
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
