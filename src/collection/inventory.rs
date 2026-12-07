//! Gather the local artifact paths and tool capabilities supplied to the planner.

use crate::{config::Run, contract};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

fn files(root: &Path) -> Vec<PathBuf> {
    WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .collect()
}

fn probe(path: &Path, args: &[&str]) -> String {
    match Command::new(path).args(args).output() {
        Ok(output) => format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
        .chars()
        .take(6000)
        .collect(),
        Err(error) => error.to_string(),
    }
}

fn tool_details(path: &Path) -> Value {
    // These tools document the collection flags in subcommand help.
    let subcommands: &[&str] = match path.file_name().and_then(|name| name.to_str()) {
        Some("coverage" | "coverage3") => &["json", "combine"],
        Some("llvm-cov") => &["export"],
        Some("llvm-profdata") => &["merge"],
        _ => &[],
    };
    let details: BTreeMap<_, _> = subcommands
        .iter()
        .map(|sub| (sub, probe(path, &[sub, "--help"])))
        .collect();
    json!({
        "path": path,
        "version": probe(path, &["--version"]),
        "help": probe(path, &["--help"]),
        "subcommands": details,
    })
}

pub(super) fn planning_context(run: &Run, workspace: &Path) -> Result<Value> {
    let tools: BTreeMap<_, _> = run
        .tools
        .tools
        .iter()
        .map(|(name, path)| (name, tool_details(path)))
        .collect();
    let notes: Vec<_> = run
        .tools
        .build
        .directory
        .as_deref()
        .map(files)
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "gcno"))
        .collect();
    Ok(json!({
        "stage": "collection",
        "schema": serde_json::from_str::<Value>(contract::PLAN)?,
        "workspace": workspace,
        "source": run.source,
        "coverage": run.coverage,
        "artifacts": files(&run.coverage),
        "build": run.tools.build.directory,
        "notes": notes,
        "binaries": run.tools.build.binaries,
        "tools": tools,
    }))
}
