//! Resolves one complete set of flags or one TOML file into analysis settings.

use anyhow::{Context, Result, ensure};
use clap::Args;
use lcov_explorer::{
    config::{Build, Inputs, Mapping, Run, Toolchain, read_toml},
    model::{Client, DEFAULT_MAX_RETRIES, Settings},
    source::Source,
};
use std::{collections::BTreeMap, env, path::PathBuf};

#[derive(Args)]
#[command(
    override_usage = "lcov-explorer analyze --config <FILE>\n       lcov-explorer analyze --source <DIR> --coverage <DIR> --target <TEXT> --model-url <URL> --model-name <NAME> --api-key <KEY> [OPTIONS]"
)]
pub(super) struct AnalyzeArgs {
    /// Read all analysis settings from this TOML file.
    #[arg(long, exclusive = true, value_name = "FILE")]
    config: Option<PathBuf>,
    #[command(flatten)]
    flags: Option<Flags>,
}

#[derive(Args)]
struct Flags {
    /// Root of the source revision used to produce coverage.
    #[arg(long)]
    source: PathBuf,
    /// Directory containing raw coverage artifacts or exported reports.
    #[arg(long)]
    coverage: PathBuf,
    /// Natural-language description of the component.
    #[arg(long)]
    target: String,
    /// Sampling seed for the weighted draws (default 42).
    #[arg(long)]
    seed: Option<u64>,
    /// Base URL or full chat completions or Responses URL.
    #[arg(long)]
    model_url: String,
    /// Model identifier accepted by the endpoint.
    #[arg(long)]
    model_name: String,
    /// Bearer credential for the model endpoint.
    #[arg(long)]
    api_key: String,
    /// Reasoning effort for models that support it.
    #[arg(long)]
    effort: Option<String>,
    /// Additional attempts per model call (default 10). Use 0 for one attempt.
    #[arg(long)]
    max_retries: Option<usize>,
    /// Configure a named executable. Repeat for each tool.
    #[arg(long, value_name = "NAME=PATH", value_parser = parse_pair)]
    tool: Vec<(String, PathBuf)>,
    /// Directory containing build-time coverage mappings.
    #[arg(long)]
    build_directory: Option<PathBuf>,
    /// Instrumented binary or library. Repeat for each binary.
    #[arg(long)]
    binary: Vec<PathBuf>,
    /// Rewrite a build-time source prefix to a local path. Repeat for each pair.
    #[arg(long, value_name = "FROM=TO", value_parser = parse_pair)]
    source_map: Vec<(String, PathBuf)>,
}

fn parse_pair(value: &str) -> Result<(String, PathBuf), String> {
    let (key, path) = value.split_once('=').unwrap_or_default();
    if key.is_empty() || path.is_empty() {
        return Err("expected two nonempty values separated by '='".into());
    }
    Ok((key.into(), path.into()))
}

impl Flags {
    fn into_inputs(self) -> Result<Inputs> {
        let mut tools = BTreeMap::new();
        for (name, path) in self.tool {
            ensure!(!tools.contains_key(&name), "duplicate tool name: {name}");
            tools.insert(name, path);
        }
        let source_map = self
            .source_map
            .into_iter()
            .map(|(from, to)| Mapping {
                from: from.into(),
                to,
            })
            .collect();
        Ok(Inputs {
            source: self.source,
            coverage: self.coverage,
            target: self.target,
            seed: self.seed,
            llm: Settings {
                url: self.model_url,
                model_name: self.model_name,
                api_key: self.api_key,
                effort: self.effort,
                max_retries: self.max_retries.unwrap_or(DEFAULT_MAX_RETRIES),
            },
            toolchain: Toolchain {
                tools,
                build: Build {
                    directory: self.build_directory,
                    binaries: self.binary,
                },
                source_map,
            },
        })
    }
}

impl AnalyzeArgs {
    pub(super) fn load(self) -> Result<(Run, Client, Source)> {
        let (inputs, base, private) = if let Some(config) = self.config {
            let path = config
                .canonicalize()
                .with_context(|| format!("locate configuration {}", config.display()))?;
            let base = path
                .parent()
                .context("missing configuration directory")?
                .to_owned();
            (read_toml(&path)?, base, Some(path))
        } else {
            let flags = self.flags.context("missing analysis flags")?;
            (flags.into_inputs()?, env::current_dir()?, None)
        };
        let (run, client) = Run::load(inputs, &base)?;
        let tree = Source::open(&run.source, private.as_slice())?;
        Ok((run, client, tree))
    }
}
