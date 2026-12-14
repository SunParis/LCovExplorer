//! Collection plan records, model requests, and validation before execution.

use super::execution;
use super::task::Task;
use crate::contract;
use crate::model::{self, Model};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Deserialize)]
struct Plan {
    tasks: Vec<Task>,
}

const INSTRUCTIONS: &str = "Plan project-wide line coverage collection using the configured tools, versions, help and artifact inventory. Return one JSON object matching the plan schema. Use absolute paths and keep generated files directly inside the workspace. Use the configured tool name (map key) in tool, and pass argv without an executable or shell. Import existing reports with empty steps and report.path in inputs. Group independent artifact families and avoid counting raw and derived reports twice.
For GCC pairs in the same directories, prefer a minimal lcov capture over the common root with the configured gcov. Include lone matching gcno baselines when supported. Add a separate build-directory option only for separated notes. Preserve function coverage metadata. If generated build sources cannot be opened, use a matching source mapping or filter to existing source directories and disclose the skipped scope. For LLVM merge raw profiles then export LCOV with the matching binaries. Export all instrumented paths, including build-relative paths, for local intersection. For a single coverage.py database, run coverage json --data-file INPUT -o OUTPUT at the source root. Combine only multiple shards, with --keep and a temporary --data-file.
For unsupported artifacts return unsupported (diagnostics with paths) and plan (the schema object or null). For repairs return only the failed task with its original ID. Use the new workspace, the failing command and the actual parser or tool error. Prioritize fatal diagnostics over preceding warnings. Remove unused options. For an empty LLVM report remove filename filters and export all files before local path resolution. Correct the cause or use another supported export strategy. Never replace a failed measurement with empty or invented data.";

fn rejection(context: &mut Value, raw: &str, error: &str) {
    context["error"] = json!(error);
    context["rejected_reply"] = json!(raw.chars().take(2000).collect::<String>());
}

fn decode(reply: &str) -> Result<(Vec<Task>, Vec<String>)> {
    let value = model::parse_json(reply)?;
    let mut diagnostics = Vec::new();
    let value = if value.get("unsupported").is_some() {
        diagnostics = serde_json::from_value(value["unsupported"].clone())?;
        if value.get("plan") == Some(&Value::Null) && !diagnostics.is_empty() {
            // A supported response can explicitly decline every artifact.
            return Ok((Vec::new(), diagnostics));
        }
        value["plan"].clone()
    } else {
        value
    };
    contract::validate(contract::PLAN, &value)?;
    Ok((serde_json::from_value::<Plan>(value)?.tasks, diagnostics))
}

pub(super) fn initial(
    model: &dyn Model,
    context: &Value,
    workspace: &Path,
) -> Result<(Vec<Task>, Vec<String>)> {
    let (tasks, diagnostics) = model::ask_checked(
        model,
        INSTRUCTIONS,
        context,
        |reply, _| {
            let (tasks, diagnostics) = decode(reply)?;
            let mut ids = BTreeSet::new();
            let mut destinations = BTreeSet::new();
            for task in &tasks {
                ensure!(ids.insert(&task.id), "duplicate task ID {}", task.id);
                for path in execution::output_paths(task, workspace)? {
                    ensure!(
                        destinations.insert(path.clone()),
                        "conflicting output {}",
                        path.display()
                    );
                }
            }
            Ok((tasks, diagnostics))
        },
        |context, raw, error| {
            rejection(context, raw, error);
            Ok(())
        },
    )
    .with_context(|| format!("collection plan for {}", context["coverage"]))?;
    ensure!(
        !tasks.is_empty(),
        "unsupported coverage: {}",
        diagnostics.join(", ")
    );
    Ok((tasks, diagnostics))
}

pub(super) fn repaired_task(
    model: &dyn Model,
    feedback: &Value,
    failed: &Task,
    workspace: &mut tempfile::TempDir,
    diagnostics: &mut Vec<String>,
) -> Result<Task> {
    let (fixed, unsupported) = model::ask_checked(
        model,
        INSTRUCTIONS,
        feedback,
        |reply, context| {
            let (mut tasks, unsupported) = decode(reply)?;
            if tasks.is_empty() {
                return Ok((None, unsupported));
            }
            ensure!(
                tasks.len() == 1 && tasks[0].id == failed.id,
                "repair must retain task ID"
            );
            let fixed = tasks.remove(0);
            let path = context["workspace"]
                .as_str()
                .context("missing repair workspace")?;
            execution::output_paths(&fixed, Path::new(path))?;
            Ok((Some(fixed), unsupported))
        },
        |context, raw, error| {
            let parent = workspace
                .path()
                .parent()
                .context("missing workspace parent")?;
            *workspace = tempfile::tempdir_in(parent)?;
            context["workspace"] = json!(workspace.path());
            context["history"]
                .as_array_mut()
                .context("missing repair history")?
                .push(json!({"task": failed, "error": error}));
            rejection(context, raw, error);
            Ok(())
        },
    )?;
    for message in unsupported {
        if !diagnostics.contains(&message) {
            diagnostics.push(message);
        }
    }
    fixed.context("planner could not recover this artifact group")
}
