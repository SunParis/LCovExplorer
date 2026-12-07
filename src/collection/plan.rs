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

fn request(model: &dyn Model, data: &Value) -> Result<(Vec<Task>, Vec<String>)> {
    let instruction = "Plan line coverage collection using only the listed configured tools, their actual versions and provided artifacts. Return JSON matching schema. All generated files must be directly inside workspace. Named tool argv excludes executable. Use existing reports with steps:[] and report.path in inputs. Use absolute paths. Group per independent artifact family; do not count raw and derived reports twice. Account for lone matching gcno baseline, separated build directory, and matched LLVM binaries. For a single coverage.py database, use coverage json --data-file INPUT -o OUTPUT with cwd at source root. Combine only multiple shards, with --keep and a temporary --data-file. If a group cannot yield line records return an object with unsupported (an array of diagnostic strings with artifact paths) and plan (the schema object or null). For repairs return only the failed task, keep its ID and use the new workspace.";
    let value = model::parse_json(&model.ask(instruction, data)?)?;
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
    for _ in 0..2 {
        let attempt = request(model, context).and_then(|(tasks, diagnostics)| {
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
            Err(error) => context["error"] = json!(format!("{error:#}")),
        }
    }
    bail!(
        "collection plan for {}: {}",
        context["artifacts"],
        context["error"]
    )
}

pub(super) fn repair(
    model: &dyn Model,
    mut context: Value,
    failed: &Task,
    error: &anyhow::Error,
    workspace: &Path,
    diagnostics: &mut Vec<String>,
) -> Result<Task> {
    context["workspace"] = json!(workspace);
    context["failed_task"] = json!(failed);
    context["error"] = json!(format!("{error:#}"));
    let (mut tasks, unsupported) = request(model, &context)?;
    // The repair may recover only part of the original artifact group.
    diagnostics.extend(unsupported);
    ensure!(
        tasks.len() == 1 && tasks[0].id == failed.id,
        "repair must retain task ID"
    );
    let fixed = tasks.remove(0);
    execution::output_paths(&fixed, workspace)?;
    Ok(fixed)
}
