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

// Large instrumented builds repeat the same absolute directory in thousands
// of paths. Group by directory without losing any artifact names.
fn inventory(paths: Vec<PathBuf>) -> Value {
    if paths.len() <= 256 {
        return json!(paths);
    }
    let mut directories = BTreeMap::new();
    for path in &paths {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            directories
                .entry(parent)
                .or_insert_with(Vec::new)
                .push(name.to_string_lossy());
        }
    }
    json!({"by_directory": directories})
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
        "artifacts": inventory(files(&run.coverage)),
        "build": run.tools.build.directory,
        "notes": inventory(notes),
        "binaries": run.tools.build.binaries,
        "tools": tools,
    }))
}
