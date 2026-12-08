//! Collection plan records, model requests, and validation before execution.

use super::execution;
use super::task::Task;
use crate::contract;
use crate::model::{self, Model};
use anyhow::{Result, bail, ensure};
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

pub(super) fn ask(model: &dyn Model, context: &Value) -> Result<String> {
    model.ask(INSTRUCTIONS, context)
}

fn decode(reply: &str) -> Result<(Vec<Task>, Vec<String>)> {
    let value = model::parse_json(reply)?;
    let mut diagnostics = Vec::new();
    let value = if value.get("unsupported").is_some() {
        diagnostics = serde_json::from_value(value["unsupported"].clone())?;
        if value["plan"].is_null() {
            bail!("unsupported coverage: {}", diagnostics.join(", "));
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
    context: &mut Value,
    workspace: &Path,
) -> Result<(Vec<Task>, Vec<String>)> {
    let mut last = String::new();
    for _ in 0..=model::MAX_RETRIES {
        let reply = ask(model, context)?;
        let attempt = decode(&reply).and_then(|(tasks, diagnostics)| {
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
        });
        match attempt {
            Ok(plan) => return Ok(plan),
            Err(error) => {
                let message = format!("{error:#}");
                if message == last {
                    break;
                }
                eprintln!("Collection plan rejected: {message}");
                last = message;
                context["error"] = json!(last);
                context["rejected_reply"] = json!(reply.chars().take(2000).collect::<String>());
            }
        }
    }
    bail!("collection plan for {}: {last}", context["coverage"])
}

pub(super) fn repaired_task(
    reply: &str,
    failed: &Task,
    workspace: &Path,
    diagnostics: &mut Vec<String>,
) -> Result<Task> {
    let (mut tasks, unsupported) = decode(reply)?;
    ensure!(
        tasks.len() == 1 && tasks[0].id == failed.id,
        "repair must retain task ID"
    );
    let fixed = tasks.remove(0);
    execution::output_paths(&fixed, workspace)?;
    for message in unsupported {
        if !diagnostics.contains(&message) {
            diagnostics.push(message);
        }
    }
    Ok(fixed)
}
